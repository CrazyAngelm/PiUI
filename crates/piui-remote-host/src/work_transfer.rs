//! Durable activation for a verified work checkpoint. The host must hold its
//! execution gate while sealing, stop the source runtime and verify the final
//! manifest before offering it. Grants and native process lifecycle belong to
//! the host. A database lives in private application data and is never copied
//! with the workspace.

use std::path::Path;

use ring::signature;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::b64;
use crate::identity::{IdentityKey, Spki};
use crate::ids::{CommandId, GrantId, HostId};

/// A work identity belongs to its creator even on a device seeing it for the
/// first time. Another paired device cannot start a new chain for this ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkId {
    origin: Spki,
    nonce: CommandId,
}

impl WorkId {
    fn storage_key(&self) -> String {
        format!("{}.{}", self.origin.to_text(), self.nonce)
    }
}

/// The checkpoint named by a handover between two already pinned devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Handover {
    pub id: CommandId,
    pub work_id: WorkId,
    #[serde(with = "decimal_generation")]
    pub generation: u64,
    pub source: Spki,
    pub target: Spki,
    pub manifest_sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ready {
    handover: Handover,
    signature: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Released {
    handover: Handover,
    signature: String,
}

impl Released {
    pub fn handover(&self) -> &Handover {
        &self.handover
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cancelled {
    handover: Handover,
    signature: String,
}

impl Cancelled {
    pub fn handover(&self) -> &Handover {
        &self.handover
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activation {
    Accepted,
    AlreadyAccepted,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetryDestination {
    pub host: HostId,
    pub grant: GrantId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutgoingRecovery {
    /// The source durably released this exact offer. An offer alone only
    /// reserves the local work and can still be cancelled.
    pub released: bool,
    pub activated: bool,
    pub destination: Option<RetryDestination>,
}

#[derive(Debug, Error)]
pub enum TransferError {
    #[error("could not access the work owner store")]
    Store(#[from] rusqlite::Error),
    #[error("invalid work owner record")]
    Record(#[from] serde_json::Error),
    #[error("the work owner store belongs to a different device")]
    WrongIdentity,
    #[error("the transfer proof does not match the pinned peers or checkpoint")]
    Proof,
    #[error("the work is in a different ownership state")]
    State,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase", deny_unknown_fields)]
enum Owner {
    Local {
        generation: u64,
        received: Option<Handover>,
        outgoing: Option<Handover>,
    },
    Prepared {
        offer: Handover,
        previous: Option<Handover>,
        history: Vec<Released>,
    },
    Sent {
        offer: Handover,
    },
}

/// Current ownership of managed work on one device.
pub struct OwnershipStore<'a> {
    connection: Connection,
    identity: &'a IdentityKey,
}

impl<'a> OwnershipStore<'a> {
    /// Open a local store in a private application directory.
    pub fn open(path: &Path, identity: &'a IdentityKey) -> Result<Self, TransferError> {
        let mut connection = Connection::open(path)?;
        connection.pragma_update(None, "journal_mode", "DELETE")?;
        connection.pragma_update(None, "synchronous", "EXTRA")?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS device (slot INTEGER PRIMARY KEY CHECK (slot = 1), pin TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS work (id TEXT PRIMARY KEY, owner TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS lineage (id TEXT PRIMARY KEY, releases TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS cancelled (
                 id TEXT PRIMARY KEY, offer TEXT NOT NULL, pending INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS outgoing_receipt (
                 id TEXT PRIMARY KEY, offer TEXT NOT NULL, destination TEXT, active INTEGER NOT NULL CHECK(active IN (0, 1))
             );",
        )?;
        let pin = identity.spki().to_text();
        tx.execute(
            "INSERT OR IGNORE INTO device (slot, pin) VALUES (1, ?1)",
            [&pin],
        )?;
        let recorded: String = tx.query_row("SELECT pin FROM device", [], |row| row.get(0))?;
        if recorded != pin {
            return Err(TransferError::WrongIdentity);
        }
        tx.commit()?;
        Ok(Self {
            connection,
            identity,
        })
    }

    /// Allocate a new logical work identity. An import uses the source identity
    /// through the handover methods and cannot register arbitrary local work.
    pub fn create_work(&self) -> Result<WorkId, TransferError> {
        let id = WorkId {
            origin: self.identity.spki().clone(),
            nonce: CommandId::generate(),
        };
        self.connection.execute(
            "INSERT INTO work (id, owner) VALUES (?1, ?2)",
            params![
                id.storage_key(),
                serde_json::to_string(&Owner::Local {
                    generation: 0,
                    received: None,
                    outgoing: None,
                })?
            ],
        )?;
        Ok(id)
    }

    /// Called under the host's execution gate before starting or sending work.
    pub fn can_execute(&self, work_id: &WorkId) -> Result<bool, TransferError> {
        Ok(matches!(
            read_owner(&self.connection, work_id)?,
            Some(Owner::Local { outgoing: None, .. })
        ))
    }

    /// Read-only admission for a local session already bound to an exact
    /// generation. A stale row from a previous move stays fenced when the
    /// same work comes back to this device later.
    pub fn can_execute_generation_at(
        path: &Path,
        identity: &Spki,
        work_id: &WorkId,
        generation: u64,
    ) -> Result<bool, TransferError> {
        let connection = open_read_only_device(path, identity)?;
        Ok(matches!(
            read_owner(&connection, work_id)?,
            Some(Owner::Local { generation: current, outgoing: None, .. }) if current == generation
        ))
    }

    /// Recover the local outbound status of this exact catalog generation.
    /// Device and grant ids help identify a retry. They confer no authority
    /// to send it, and never bypass the current paired-channel checks.
    pub fn recover_generation_at(
        path: &Path,
        identity: &Spki,
        work_id: &WorkId,
        generation: u64,
    ) -> Result<Option<OutgoingRecovery>, TransferError> {
        let mut connection = open_read_only_device(path, identity)?;
        let tx = connection.transaction()?;
        let (offer, sent) = match read_owner(&tx, work_id)? {
            Some(Owner::Sent { offer }) if offer.generation == generation => (offer, true),
            Some(Owner::Prepared {
                previous: Some(offer),
                ..
            }) if offer.generation == generation => (offer, true),
            Some(Owner::Local {
                generation: current,
                outgoing: Some(offer),
                ..
            }) if current == generation && offer.generation == generation => (offer, false),
            _ => return Ok(None),
        };
        if &offer.source != identity || &offer.work_id != work_id {
            return Err(TransferError::Proof);
        }
        let have_receipts: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='outgoing_receipt')",
            [],
            |row| row.get(0),
        )?;
        let mut recovery = OutgoingRecovery {
            released: sent,
            activated: false,
            destination: None,
        };
        if have_receipts {
            let receipt: Option<(String, Option<String>, bool)> = tx
                .query_row(
                    "SELECT offer, destination, active FROM outgoing_receipt WHERE id=?1",
                    [offer.id.text()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            if let Some((saved, destination, activated)) = receipt {
                if serde_json::from_str::<Handover>(&saved)? != offer || (activated && !sent) {
                    return Err(TransferError::Proof);
                }
                recovery.activated = activated;
                recovery.destination =
                    destination.and_then(|json| serde_json::from_str(&json).ok());
            }
        }
        Ok(Some(recovery))
    }

    /// Whether this exact incoming generation still belongs to this host
    /// and is eligible for local execution. Older grants cannot use this
    /// to acknowledge another generation as active.
    pub fn owns_received(&self, offer: &Handover) -> Result<bool, TransferError> {
        Ok(matches!(
            read_owner(&self.connection, &offer.work_id)?,
            Some(Owner::Local {
                received: Some(current),
                outgoing: None,
                ..
            }) if current == *offer
        ))
    }

    /// Read-only form of `owns_received` for a caller that has no identity
    /// key, such as restoring a catalog row at startup. The store must belong
    /// to exactly `identity`, and the recorded accepted offer must equal
    /// `offer` byte for byte. It opens nothing for writing and creates nothing.
    pub fn owns_received_at(
        path: &Path,
        identity: &Spki,
        offer: &Handover,
    ) -> Result<bool, TransferError> {
        let connection = open_read_only_device(path, identity)?;
        Ok(matches!(
            read_owner(&connection, &offer.work_id)?,
            Some(Owner::Local {
                received: Some(current),
                outgoing: None,
                ..
            }) if current == *offer
        ))
    }

    /// Reserve the final, sealed checkpoint and fence new source execution.
    pub fn offer(
        &mut self,
        work_id: &WorkId,
        target_pin: &Spki,
        manifest_sha256: [u8; 32],
    ) -> Result<Handover, TransferError> {
        if target_pin == self.identity.spki() {
            return Err(TransferError::Proof);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let offer = match read_owner(&tx, work_id)? {
            Some(
                Owner::Sent { offer }
                | Owner::Local {
                    outgoing: Some(offer),
                    ..
                },
            ) if &offer.target == target_pin && offer.manifest_sha256 == manifest_sha256 => offer,
            Some(Owner::Local {
                generation,
                received,
                outgoing: None,
            }) => {
                let offer = Handover {
                    id: CommandId::generate(),
                    work_id: work_id.clone(),
                    generation,
                    source: self.identity.spki().clone(),
                    target: target_pin.clone(),
                    manifest_sha256,
                };
                next_generation(&offer)?;
                write_owner(
                    &tx,
                    &offer,
                    Owner::Local {
                        generation,
                        received,
                        outgoing: Some(offer.clone()),
                    },
                )?;
                offer
            }
            _ => return Err(TransferError::State),
        };
        tx.commit()?;
        Ok(offer)
    }

    /// Recover the exact offer after restarting during an outgoing handover.
    pub fn outgoing(&self, work_id: &WorkId) -> Result<Option<Handover>, TransferError> {
        Ok(match read_owner(&self.connection, work_id)? {
            Some(Owner::Local { outgoing, .. }) => outgoing,
            Some(Owner::Sent { offer }) => Some(offer),
            _ => None,
        })
    }

    /// Remember the directory identifiers which a controller validated
    /// against the exact peer pin in the current channel. They are useful for
    /// local recovery even when the server is unavailable.
    pub fn remember_destination(
        &mut self,
        offer: &Handover,
        authenticated_peer: &Spki,
        destination: &RetryDestination,
    ) -> Result<(), TransferError> {
        self.record_outgoing_receipt(offer, authenticated_peer, Some(destination))
    }

    /// Called only when the pinned channel authenticates Active for this
    /// exact sent offer. A receipt cannot turn a reservation into a release.
    pub fn acknowledge_activation(
        &mut self,
        offer: &Handover,
        authenticated_peer: &Spki,
    ) -> Result<(), TransferError> {
        self.record_outgoing_receipt(offer, authenticated_peer, None)
    }

    fn record_outgoing_receipt(
        &mut self,
        offer: &Handover,
        authenticated_peer: &Spki,
        destination: Option<&RetryDestination>,
    ) -> Result<(), TransferError> {
        if &offer.source != self.identity.spki() || &offer.target != authenticated_peer {
            return Err(TransferError::Proof);
        }
        let activated = destination.is_none();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        match read_owner(&tx, &offer.work_id)? {
            Some(Owner::Sent { offer: sent }) if sent == *offer => {}
            Some(Owner::Local {
                generation,
                outgoing: Some(pending),
                ..
            }) if !activated && generation == offer.generation && pending == *offer => {}
            _ => return Err(TransferError::State),
        }
        let updated = tx.execute(
            "INSERT INTO outgoing_receipt (id, offer, destination, active) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                active = max(outgoing_receipt.active, excluded.active),
                destination = coalesce(excluded.destination, outgoing_receipt.destination)
             WHERE outgoing_receipt.offer = excluded.offer",
            params![
                offer.id.text(),
                serde_json::to_string(offer)?,
                destination.map(serde_json::to_string).transpose()?,
                activated,
            ],
        )?;
        if updated != 1 {
            return Err(TransferError::Proof);
        }
        tx.commit()?;
        Ok(())
    }

    /// The signed releases leading to the owner of an outgoing offer.
    pub fn ownership_history(&self, offer: &Handover) -> Result<Vec<Released>, TransferError> {
        if self.outgoing(&offer.work_id)?.as_ref() != Some(offer) {
            return Err(TransferError::State);
        }
        let history: Option<String> = self
            .connection
            .query_row(
                "SELECT releases FROM lineage WHERE id = ?1",
                [offer.work_id.storage_key()],
                |row| row.get(0),
            )
            .optional()?;
        let history = history
            .map(|json| serde_json::from_str::<Vec<Released>>(&json))
            .transpose()?
            .unwrap_or_default();
        verify_history(offer, &history)?;
        Ok(history)
    }

    /// Called once the target has verified and durably staged the exact
    /// manifest. The source pin is taken from an authorized pinned channel.
    pub fn prepare(
        &mut self,
        offer: &Handover,
        source_pin: &Spki,
        staged_manifest: [u8; 32],
        history: &[Released],
    ) -> Result<Ready, TransferError> {
        if offer.manifest_sha256 != staged_manifest {
            return Err(TransferError::Proof);
        }
        self.check_incoming(offer, source_pin, history)?;
        let next = next_generation(offer)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if read_cancelled(&tx, offer)?.is_some() {
            return Err(TransferError::State);
        }
        let may_stage = match read_owner(&tx, &offer.work_id)? {
            None => Some(None),
            Some(Owner::Sent { offer: old })
                if history.iter().any(|release| release.handover == old) =>
            {
                Some(Some(old))
            }
            Some(Owner::Prepared { offer: old, .. }) => {
                if old != *offer {
                    return Err(TransferError::State);
                }
                None
            }
            Some(Owner::Local {
                received,
                generation,
                ..
            }) => {
                if received.as_ref() != Some(offer) || generation != next {
                    return Err(TransferError::State);
                }
                None
            }
            _ => return Err(TransferError::State),
        };
        if let Some(previous) = may_stage {
            write_owner(
                &tx,
                offer,
                Owner::Prepared {
                    offer: offer.clone(),
                    previous,
                    history: history.to_vec(),
                },
            )?;
        }
        tx.commit()?;
        Ok(Ready {
            handover: offer.clone(),
            signature: sign(self.identity, b"ready", offer)?,
        })
    }

    /// Validate an incoming claim before allocating staging space. Preparing
    /// still checks the current writable state in its own transaction.
    pub fn check_incoming(
        &self,
        offer: &Handover,
        source_pin: &Spki,
        history: &[Released],
    ) -> Result<(), TransferError> {
        if &offer.source != source_pin
            || &offer.target != self.identity.spki()
            || offer.source == offer.target
        {
            return Err(TransferError::Proof);
        }
        next_generation(offer)?;
        verify_history(offer, history)?;
        if read_cancelled(&self.connection, offer)?.is_some() {
            return Err(TransferError::State);
        }
        Ok(())
    }

    /// Abandon an uncommitted outgoing offer. A persistent cancellation can
    /// be sent to the target again without undoing any committed release.
    pub fn cancel_outgoing(&mut self, offer: &Handover) -> Result<Cancelled, TransferError> {
        if &offer.source != self.identity.spki() {
            return Err(TransferError::Proof);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if read_cancelled(&tx, offer)?.is_none() {
            let Some(Owner::Local {
                generation,
                received,
                outgoing: Some(pending),
            }) = read_owner(&tx, &offer.work_id)?
            else {
                return Err(TransferError::State);
            };
            if pending != *offer {
                return Err(TransferError::State);
            }
            write_owner(
                &tx,
                offer,
                Owner::Local {
                    generation,
                    received,
                    outgoing: None,
                },
            )?;
            write_cancelled(&tx, offer, true)?;
        }
        tx.commit()?;
        Ok(Cancelled {
            handover: offer.clone(),
            signature: sign(self.identity, b"cancel", offer)?,
        })
    }

    /// Cancellations still awaiting the target's durable acknowledgement.
    pub fn pending_cancellations(&self) -> Result<Vec<Cancelled>, TransferError> {
        let mut statement = self
            .connection
            .prepare("SELECT offer FROM cancelled WHERE pending = 1")?;
        let mut rows = statement.query([])?;
        let mut cancellations = Vec::new();
        while let Some(row) = rows.next()? {
            let offer: String = row.get(0)?;
            let handover = serde_json::from_str(&offer)?;
            let signature = sign(self.identity, b"cancel", &handover)?;
            cancellations.push(Cancelled {
                handover,
                signature,
            });
        }
        Ok(cancellations)
    }

    /// Record an acknowledgement received over the target's current pinned
    /// channel. The cancellation tombstone still rejects late messages.
    pub fn acknowledge_cancellation(
        &mut self,
        offer: &Handover,
        target_pin: &Spki,
    ) -> Result<(), TransferError> {
        if &offer.target != target_pin || &offer.source != self.identity.spki() {
            return Err(TransferError::Proof);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if read_cancelled(&tx, offer)?.is_none() {
            return Err(TransferError::State);
        }
        tx.execute(
            "UPDATE cancelled SET pending = 0 WHERE id = ?1",
            [offer.id.text()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Clear a staged offer using a signed cancellation from the source.
    /// Retain the cancelled ID so an old prepare message cannot stage it again.
    pub fn cancel_prepared(
        &mut self,
        cancellation: &Cancelled,
        source_pin: &Spki,
    ) -> Result<(), TransferError> {
        let offer = &cancellation.handover;
        if &offer.source != source_pin || &offer.target != self.identity.spki() {
            return Err(TransferError::Proof);
        }
        verify(source_pin, b"cancel", offer, &cancellation.signature)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if read_cancelled(&tx, offer)?.is_none() {
            match read_owner(&tx, &offer.work_id)? {
                Some(Owner::Prepared {
                    offer: staged,
                    previous,
                    ..
                }) if staged == *offer => {
                    if let Some(previous) = previous {
                        write_owner(&tx, offer, Owner::Sent { offer: previous })?;
                    } else {
                        tx.execute(
                            "DELETE FROM work WHERE id = ?1",
                            [offer.work_id.storage_key()],
                        )?;
                    }
                }
                Some(Owner::Local {
                    received: Some(received),
                    ..
                }) if received == *offer => {
                    return Err(TransferError::State);
                }
                _ => {}
            }
            write_cancelled(&tx, offer, false)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Call after verified quiescence, with the source execution gate held.
    /// A signed release becomes available only after the local fence commits.
    pub fn release_after_stop(
        &mut self,
        offer: &Handover,
        ready: &Ready,
    ) -> Result<Released, TransferError> {
        if &offer.source != self.identity.spki()
            || ready.handover != *offer
            || offer.source == offer.target
        {
            return Err(TransferError::Proof);
        }
        verify(&offer.target, b"ready", offer, &ready.signature)?;
        next_generation(offer)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        match read_owner(&tx, &offer.work_id)? {
            Some(Owner::Local {
                generation,
                outgoing: Some(pending),
                ..
            }) if generation == offer.generation && pending == *offer => {
                write_owner(
                    &tx,
                    offer,
                    Owner::Sent {
                        offer: offer.clone(),
                    },
                )?;
            }
            Some(Owner::Sent { offer: old }) if old == *offer => {}
            _ => return Err(TransferError::State),
        }
        tx.commit()?;
        Ok(Released {
            handover: offer.clone(),
            signature: sign(self.identity, b"release", offer)?,
        })
    }

    /// Establish local ownership before the host attempts to start a runtime.
    /// A retry reports the saved outcome. The host must reconcile the original
    /// launch intent with native state before attempting an uncertain launch.
    pub fn accept(
        &mut self,
        release: &Released,
        source_pin: &Spki,
    ) -> Result<Activation, TransferError> {
        let offer = &release.handover;
        if &offer.source != source_pin || &offer.target != self.identity.spki() {
            return Err(TransferError::Proof);
        }
        verify(source_pin, b"release", offer, &release.signature)?;
        let generation = next_generation(offer)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = match read_owner(&tx, &offer.work_id)? {
            Some(Owner::Prepared {
                offer: staged,
                mut history,
                ..
            }) if staged == *offer => {
                history.push(release.clone());
                tx.execute(
                    "INSERT INTO lineage (id, releases) VALUES (?1, ?2)
                     ON CONFLICT(id) DO UPDATE SET releases = excluded.releases",
                    params![
                        offer.work_id.storage_key(),
                        serde_json::to_string(&history)?
                    ],
                )?;
                write_owner(
                    &tx,
                    offer,
                    Owner::Local {
                        generation,
                        received: Some(offer.clone()),
                        outgoing: None,
                    },
                )?;
                Activation::Accepted
            }
            Some(Owner::Local {
                generation: current,
                received: Some(staged),
                ..
            }) if staged == *offer && current == generation => Activation::AlreadyAccepted,
            _ => return Err(TransferError::State),
        };
        tx.commit()?;
        Ok(result)
    }
}

fn read_cancelled(db: &Connection, offer: &Handover) -> Result<Option<()>, TransferError> {
    let stored: Option<String> = db
        .query_row(
            "SELECT offer FROM cancelled WHERE id = ?1",
            [offer.id.text()],
            |row| row.get(0),
        )
        .optional()?;
    match stored {
        None => Ok(None),
        Some(stored) if serde_json::from_str::<Handover>(&stored)? == *offer => Ok(Some(())),
        Some(_) => Err(TransferError::State),
    }
}

fn write_cancelled(
    tx: &Transaction<'_>,
    offer: &Handover,
    pending: bool,
) -> Result<(), TransferError> {
    tx.execute(
        "INSERT INTO cancelled (id, offer, pending) VALUES (?1, ?2, ?3)",
        params![offer.id.text(), serde_json::to_string(offer)?, pending],
    )?;
    Ok(())
}

fn open_read_only_device(path: &Path, identity: &Spki) -> Result<Connection, TransferError> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let pin: String = connection.query_row("SELECT pin FROM device WHERE slot = 1", [], |row| {
        row.get(0)
    })?;
    if pin != identity.to_text() {
        return Err(TransferError::WrongIdentity);
    }
    Ok(connection)
}

fn read_owner(db: &Connection, id: &WorkId) -> Result<Option<Owner>, TransferError> {
    let record: Option<String> = db
        .query_row(
            "SELECT owner FROM work WHERE id = ?1",
            [id.storage_key()],
            |row| row.get(0),
        )
        .optional()?;
    record
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(Into::into)
}

fn write_owner(tx: &Transaction<'_>, offer: &Handover, owner: Owner) -> Result<(), TransferError> {
    tx.execute(
        "INSERT INTO work (id, owner) VALUES (?1, ?2)
         ON CONFLICT(id) DO UPDATE SET owner = excluded.owner",
        params![offer.work_id.storage_key(), serde_json::to_string(&owner)?],
    )?;
    Ok(())
}

fn verify_history(offer: &Handover, history: &[Released]) -> Result<(), TransferError> {
    if u64::try_from(history.len()).ok() != Some(offer.generation) {
        return Err(TransferError::Proof);
    }
    let mut owner = &offer.source;
    for (index, release) in history.iter().enumerate().rev() {
        let previous = &release.handover;
        if &previous.target != owner
            || previous.source == previous.target
            || previous.work_id != offer.work_id
            || u64::try_from(index).ok() != Some(previous.generation)
        {
            return Err(TransferError::Proof);
        }
        verify(&previous.source, b"release", previous, &release.signature)?;
        owner = &previous.source;
    }
    if owner != &offer.work_id.origin {
        return Err(TransferError::Proof);
    }
    Ok(())
}

fn next_generation(offer: &Handover) -> Result<u64, TransferError> {
    offer.generation.checked_add(1).ok_or(TransferError::State)
}

fn signed_bytes(domain: &[u8], offer: &Handover) -> Result<Vec<u8>, TransferError> {
    let mut bytes = b"nano-host/1\0work-transfer\0".to_vec();
    bytes.extend_from_slice(domain);
    bytes.push(0);
    serde_json::to_writer(&mut bytes, offer)?;
    Ok(bytes)
}

fn sign(identity: &IdentityKey, domain: &[u8], offer: &Handover) -> Result<String, TransferError> {
    let bytes = signed_bytes(domain, offer)?;
    identity
        .sign(&bytes)
        .map(|signature| b64::encode(&signature))
        .ok_or(TransferError::Proof)
}

fn verify(pin: &Spki, domain: &[u8], offer: &Handover, proof: &str) -> Result<(), TransferError> {
    let proof = b64::decode(proof).ok_or(TransferError::Proof)?;
    let bytes = signed_bytes(domain, offer)?;
    signature::UnparsedPublicKey::new(&signature::ED25519, pin.ed25519_key())
        .verify(&bytes, &proof)
        .map_err(|_| TransferError::Proof)
}

#[cfg(test)]
mod tests;

mod decimal_generation {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        let generation: u64 = text.parse().map_err(D::Error::custom)?;
        if generation.to_string() != text {
            return Err(D::Error::custom("non-canonical work generation"));
        }
        Ok(generation)
    }
}
