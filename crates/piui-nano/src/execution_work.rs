//! Checkpoint transport and ownership messages under a pinned host grant.
//! A native process can start only through the application's execution gate.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use piui_contracts::native_work::{self, Route as NativeRoute};
use piui_remote_host::identity::Spki;
use piui_remote_host::ids::{CommandId, GrantId};
use piui_remote_host::tls::PeerKeyStatus;
use piui_remote_host::work_transfer::{
    Activation, Cancelled, Handover, OwnershipStore, Ready, Released, TransferError,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use thiserror::Error;
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::execution_hosts::{
    ExecutionHostRelay, HostChannel, HostEventStream, HostRelayError, RelayEvent,
};
use crate::net::MAX_API_BODY;

mod inbox;
#[cfg(test)]
mod tests;

#[derive(Debug, Error)]
pub enum WorkWireError {
    #[error(transparent)]
    Relay(#[from] HostRelayError),
    #[error(transparent)]
    Ownership(#[from] TransferError),
    #[error("the peer sent an invalid work transfer message")]
    Protocol,
    #[error("the work checkpoint is unavailable or incomplete")]
    Storage(#[from] io::Error),
    /// The receiving host did not prove, on this channel, that it accepts the
    /// checkpoint version. Nothing was offered, so the source stays active.
    #[error("the receiving host does not support this work checkpoint")]
    UnsupportedPeer,
}

/// Checkpoint manifest versions every build of this module can receive.
const BASE_CHECKPOINT_VERSIONS: [u8; 2] = [1, 2];
/// The manifest version that carries one active Nano Fusion pair.
pub const FUSION_CHECKPOINT_VERSION: u8 = 3;

/// What a receiving host proved on one channel, before any offer was made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerCapabilities {
    versions: Vec<u8>,
}

impl PeerCapabilities {
    /// The strictly ascending checkpoint manifest versions the peer accepts.
    pub fn checkpoint_versions(&self) -> &[u8] {
        &self.versions
    }

    pub fn supports_checkpoint(&self, version: u8) -> bool {
        self.versions.contains(&version)
    }

    /// Whether the peer restores an active Fusion pair (manifest version 3).
    pub fn supports_fusion(&self) -> bool {
        self.supports_checkpoint(FUSION_CHECKPOINT_VERSION)
    }
}

/// Check a previously staged source checkpoint without changing its contents.
/// A replay is admissible only if its manifest and every named object remain.
pub async fn verify_checkpoint(root: &Path, digest: &[u8; 32]) -> Result<(), WorkWireError> {
    verify_staged(root, digest, false, false).await.map(|_| ())
}

/// Like `verify_checkpoint`, but also admits a version 3 Fusion checkpoint, so
/// a pair source can replay what it sealed. Legacy callers keep failing closed.
pub async fn verify_checkpoint_with_fusion(
    root: &Path,
    digest: &[u8; 32],
) -> Result<(), WorkWireError> {
    verify_staged(root, digest, true, false).await.map(|_| ())
}

pub async fn verify_native_checkpoint(
    root: &Path,
    digest: &[u8; 32],
) -> Result<NativeRoute, WorkWireError> {
    verify_staged(root, digest, false, true)
        .await?
        .ok_or(WorkWireError::Protocol)
}

async fn verify_staged(
    root: &Path,
    digest: &[u8; 32],
    fusion: bool,
    native: bool,
) -> Result<Option<NativeRoute>, WorkWireError> {
    if !fs::symlink_metadata(root).await?.is_dir() {
        return Err(WorkWireError::Protocol);
    }
    let root = fs::canonicalize(root).await?;
    let manifest = root.join("manifest.json");
    let objects = root.join("objects");
    if !fs::symlink_metadata(&manifest).await?.is_file()
        || fs::canonicalize(&manifest).await? != manifest
        || !fs::symlink_metadata(&objects).await?.is_dir()
        || fs::canonicalize(&objects).await? != objects
    {
        return Err(WorkWireError::Protocol);
    }
    let manifest = fs::read(&manifest).await?;
    let checkpoint = inbox::inspect(&manifest, digest, fusion, native)?;
    for (hash, size) in checkpoint.objects {
        if !inbox::stored_file(&objects.join(&hash), &hash, size).await? {
            return Err(WorkWireError::Protocol);
        }
    }
    Ok(checkpoint.native)
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
enum Message {
    NativeCapabilityRequest {
        channel: String,
        route: NativeRoute,
    },
    NativeCapability {
        channel: String,
        route: NativeRoute,
        accepted: bool,
    },
    /// Sent by a pair source on a fresh channel before the offer. Peers that
    /// predate it fail to decode it and close the channel.
    CapabilityRequest {
        channel: String,
    },
    Capabilities {
        channel: String,
        versions: Vec<u8>,
    },
    Offer {
        offer: Handover,
    },
    Lineage {
        release: Released,
    },
    Admitted {
        id: CommandId,
    },
    Manifest {
        data: String,
        last: bool,
    },
    Needs {
        objects: Vec<String>,
        last: bool,
    },
    Chunk {
        sha256: String,
        data: String,
    },
    Ready {
        ready: Ready,
    },
    Released {
        release: Released,
    },
    Active {
        id: CommandId,
    },
    Cancelled {
        cancellation: Cancelled,
    },
    CancelAcknowledged {
        id: CommandId,
    },
}

/// The host dispatches one transfer on this stream at a time and closes its
/// channel on any error. Additional streams replace one another server-side.
pub struct WorkChannel<'a> {
    connection: HostChannel,
    relay: &'a ExecutionHostRelay,
    events: &'a mut HostEventStream,
    other_event: &'a mut (dyn FnMut(RelayEvent) + Send),
    grant: GrantId,
    own: Spki,
    peer: Spki,
    /// The capability proof of this very channel and none other.
    proven: Option<PeerCapabilities>,
    native: Option<NativeRoute>,
    /// Set once an offer or a probe ran on this channel.
    started: bool,
}

pub enum IncomingWork {
    Offer(IncomingOffer),
    Cancel(Cancelled),
}

pub struct IncomingOffer {
    offer: Handover,
    history: Vec<Released>,
    fusion: bool,
    native: Option<NativeRoute>,
}

impl IncomingOffer {
    pub fn handover(&self) -> &Handover {
        &self.offer
    }

    /// Whether this offer was admitted by a receiver that accepts a Fusion pair.
    pub fn accepts_fusion(&self) -> bool {
        self.fusion
    }

    pub fn native_route(&self) -> Option<NativeRoute> {
        self.native
    }
}

impl<'a> WorkChannel<'a> {
    pub(crate) fn new(
        connection: HostChannel,
        relay: &'a ExecutionHostRelay,
        events: &'a mut HostEventStream,
        grant: GrantId,
        other_event: &'a mut (dyn FnMut(RelayEvent) + Send),
    ) -> Result<Self, WorkWireError> {
        let endpoints = connection.endpoints().ok_or(WorkWireError::Protocol)?;
        if endpoints.peer_key != PeerKeyStatus::Pinned {
            return Err(WorkWireError::Protocol);
        }
        let (own, peer) = (endpoints.own_spki.clone(), endpoints.peer_spki.clone());
        Ok(Self {
            connection,
            relay,
            events,
            other_event,
            grant,
            own,
            peer,
            proven: None,
            native: None,
            started: false,
        })
    }

    /// Proves the intended provider and authority on this exact pinned
    /// channel, before the source freezes or allocates a handover.
    pub async fn probe_native(&mut self, route: NativeRoute) -> Result<(), WorkWireError> {
        if self.started {
            return Err(WorkWireError::Protocol);
        }
        self.started = true;
        let channel = self.connection.id().to_owned();
        self.send(Message::NativeCapabilityRequest {
            channel: channel.clone(),
            route,
        })
        .await
        .map_err(unsupported_on_close)?;
        match self.receive().await.map_err(unsupported_on_close)? {
            Message::NativeCapability {
                channel: answered,
                route: echoed,
                accepted,
            } if answered == channel && echoed == route => {
                if !accepted {
                    return Err(WorkWireError::UnsupportedPeer);
                }
                self.native = Some(route);
                Ok(())
            }
            _ => Err(WorkWireError::Protocol),
        }
    }

    /// Asks the peer, on this channel, which checkpoint versions it restores.
    /// A pair source calls this before sealing so an unsupported peer is
    /// rejected while the work is still running. It must be the first message
    /// on the channel, and `stage_on_peer` accepts a version 3 manifest only
    /// with the proof from this same channel. A receiver that predates the
    /// request closes the channel, which is reported as `UnsupportedPeer`.
    pub async fn probe_capabilities(&mut self) -> Result<PeerCapabilities, WorkWireError> {
        if self.started {
            return Err(WorkWireError::Protocol);
        }
        self.started = true;
        let channel = self.connection.id().to_owned();
        self.send(Message::CapabilityRequest {
            channel: channel.clone(),
        })
        .await
        .map_err(unsupported_on_close)?;
        match self.receive().await.map_err(unsupported_on_close)? {
            Message::Capabilities {
                channel: answered,
                versions,
            } if answered == channel
                && versions.windows(2).all(|pair| pair[0] < pair[1])
                && BASE_CHECKPOINT_VERSIONS
                    .iter()
                    .all(|version| versions.contains(version)) =>
            {
                let proof = PeerCapabilities { versions };
                self.proven = Some(proof.clone());
                Ok(proof)
            }
            _ => Err(WorkWireError::Protocol),
        }
    }

    /// Copies a checkpoint sealed under the application's source execution gate.
    pub async fn stage_on_peer(
        &mut self,
        store: &mut OwnershipStore<'_>,
        offer: &Handover,
        source: &Path,
    ) -> Result<Ready, WorkWireError> {
        self.check_direction(offer)?;
        let history = store.ownership_history(offer)?;
        let manifest = fs::read(source.join("manifest.json")).await?;
        let checkpoint = inbox::inspect(&manifest, &offer.manifest_sha256, true, true)?;
        if checkpoint.native != self.native {
            return Err(WorkWireError::UnsupportedPeer);
        }
        // A version 3 pair is offered only to a peer that proved, on this very
        // channel and before the source froze, that it restores one.
        if checkpoint.version == FUSION_CHECKPOINT_VERSION
            && !self
                .proven
                .as_ref()
                .is_some_and(PeerCapabilities::supports_fusion)
        {
            return Err(WorkWireError::UnsupportedPeer);
        }
        let objects = checkpoint.objects;
        self.started = true;
        self.send(Message::Offer {
            offer: offer.clone(),
        })
        .await?;
        for release in history {
            self.send(Message::Lineage { release }).await?;
        }
        if !matches!(self.receive().await?, Message::Admitted { id } if id == offer.id) {
            return Err(WorkWireError::Protocol);
        }
        let buffer_size = encoded_data_size(&Message::Manifest {
            data: String::new(),
            last: false,
        })?;
        let mut parts = manifest.chunks(buffer_size).peekable();
        while let Some(part) = parts.next() {
            self.send(Message::Manifest {
                data: BASE64.encode(part),
                last: parts.peek().is_none(),
            })
            .await?;
        }
        let mut seen = BTreeSet::new();
        // Complete the list before sending files so both SSE writers can progress.
        let mut needed = Vec::new();
        loop {
            let Message::Needs {
                objects: requested,
                last,
            } = self.receive().await?
            else {
                return Err(WorkWireError::Protocol);
            };
            for sha256 in requested {
                let size = *objects.get(&sha256).ok_or(WorkWireError::Protocol)?;
                if !seen.insert(sha256.clone()) {
                    return Err(WorkWireError::Protocol);
                }
                needed.push((sha256, size));
            }
            if last {
                break;
            }
        }
        for (sha256, size) in needed {
            self.send_object(source, sha256, size).await?;
        }
        match self.receive().await? {
            Message::Ready { ready } => Ok(ready),
            _ => Err(WorkWireError::Protocol),
        }
    }

    async fn send_object(
        &mut self,
        source: &Path,
        sha256: String,
        size: u64,
    ) -> Result<(), WorkWireError> {
        let mut file = File::open(source.join("objects").join(&sha256)).await?;
        if file.metadata().await?.len() != size {
            return Err(WorkWireError::Protocol);
        }
        let buffer_size = encoded_data_size(&Message::Chunk {
            sha256: sha256.clone(),
            data: String::new(),
        })?;
        let mut buffer = vec![0; buffer_size];
        let mut remaining = size;
        let mut hash = Sha256::new();
        while remaining > 0 {
            let count = remaining.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..count]).await?;
            hash.update(&buffer[..count]);
            self.send(Message::Chunk {
                sha256: sha256.clone(),
                data: BASE64.encode(&buffer[..count]),
            })
            .await?;
            remaining -= count as u64;
        }
        if format!("{:x}", hash.finalize()) != sha256 {
            return Err(WorkWireError::Protocol);
        }
        Ok(())
    }

    /// Validate both device identities and lineage before asking for local
    /// admission. This function does not write any of the peer's files.
    ///
    /// This legacy entry never accepts a Fusion pair: it answers a capability
    /// probe with versions 1 and 2 only and refuses a version 3 manifest before
    /// a single object is requested.
    pub async fn receive_offer(
        &mut self,
        store: &mut OwnershipStore<'_>,
    ) -> Result<IncomingWork, WorkWireError> {
        self.receive_offer_with_fusion(store, false).await
    }

    /// Same as `receive_offer`, but `accept_fusion` selects whether this host
    /// restores an active Nano Fusion pair (manifest version 3). The choice is
    /// advertised to a probing source and enforced again on the manifest, so a
    /// source that skips the probe still cannot send a pair to `false`.
    pub async fn receive_offer_with_fusion(
        &mut self,
        store: &mut OwnershipStore<'_>,
        accept_fusion: bool,
    ) -> Result<IncomingWork, WorkWireError> {
        self.receive_offer_with_native(store, accept_fusion, |_| async { false })
            .await
    }

    /// Accepts a native offer only after the receiving application has
    /// confirmed its executable, credentials and local authority.
    pub async fn receive_offer_with_native<F>(
        &mut self,
        store: &mut OwnershipStore<'_>,
        accept_fusion: bool,
        preflight: impl FnOnce(NativeRoute) -> F,
    ) -> Result<IncomingWork, WorkWireError>
    where
        F: std::future::Future<Output = bool>,
    {
        self.receive_offer_with_admission(store, accept_fusion, || true, preflight)
            .await
    }

    /// Runs the current legacy account check before advertising capabilities
    /// and again before admitting an offer. Cancellation is always available.
    pub async fn receive_offer_with_admission<F>(
        &mut self,
        store: &mut OwnershipStore<'_>,
        accept_fusion: bool,
        legacy_ready: impl Fn() -> bool,
        preflight: impl FnOnce(NativeRoute) -> F,
    ) -> Result<IncomingWork, WorkWireError>
    where
        F: std::future::Future<Output = bool>,
    {
        let mut first = self.receive().await?;
        let mut native = None;
        if let Message::CapabilityRequest { channel } = first {
            if channel != self.connection.id() {
                return Err(WorkWireError::Protocol);
            }
            if !legacy_ready() {
                return Err(WorkWireError::UnsupportedPeer);
            }
            let mut versions = BASE_CHECKPOINT_VERSIONS.to_vec();
            if accept_fusion {
                versions.push(FUSION_CHECKPOINT_VERSION);
            }
            self.send(Message::Capabilities { channel, versions })
                .await?;
            first = self.receive().await?;
        } else if let Message::NativeCapabilityRequest { channel, route } = first {
            if channel != self.connection.id() {
                return Err(WorkWireError::Protocol);
            }
            let accepted = preflight(route).await;
            self.send(Message::NativeCapability {
                channel,
                route,
                accepted,
            })
            .await?;
            if !accepted {
                return Err(WorkWireError::UnsupportedPeer);
            }
            native = Some(route);
            first = self.receive().await?;
        }
        match first {
            Message::Offer { offer } => {
                if offer.source != self.peer || offer.target != self.own {
                    return Err(WorkWireError::Protocol);
                }
                if native.is_none() && !legacy_ready() {
                    return Err(WorkWireError::UnsupportedPeer);
                }
                let mut history = Vec::new();
                for _ in 0..offer.generation {
                    let Message::Lineage { release } = self.receive().await? else {
                        return Err(WorkWireError::Protocol);
                    };
                    history.push(release);
                }
                store.check_incoming(&offer, &self.peer, &history)?;
                Ok(IncomingWork::Offer(IncomingOffer {
                    offer,
                    history,
                    fusion: accept_fusion,
                    native,
                }))
            }
            Message::Cancelled { cancellation } => Ok(IncomingWork::Cancel(cancellation)),
            _ => Err(WorkWireError::Protocol),
        }
    }

    /// Called after local incoming-work admission. This only stages files.
    pub async fn receive_checkpoint(
        &mut self,
        incoming: &IncomingOffer,
        private_root: &Path,
    ) -> Result<PathBuf, WorkWireError> {
        self.send(Message::Admitted {
            id: incoming.offer.id,
        })
        .await?;
        let mut manifest = Vec::new();
        loop {
            let Message::Manifest { data, last } = self.receive().await? else {
                return Err(WorkWireError::Protocol);
            };
            let data = BASE64.decode(data).map_err(|_| WorkWireError::Protocol)?;
            if data.is_empty() {
                return Err(WorkWireError::Protocol);
            }
            manifest
                .try_reserve(data.len())
                .map_err(|_| WorkWireError::Protocol)?;
            manifest.extend_from_slice(&data);
            if last {
                break;
            }
        }
        let checkpoint = inbox::inspect(
            &manifest,
            &incoming.offer.manifest_sha256,
            incoming.fusion,
            incoming.native.is_some(),
        )?;
        if checkpoint.native != incoming.native {
            return Err(WorkWireError::Protocol);
        }
        inbox::receive(
            self,
            &incoming.offer,
            &manifest,
            &checkpoint.objects,
            private_root,
        )
        .await
    }

    /// Call under the local execution gate after the harness verifies and
    /// prepares the checkpoint. Native launch is a separate operation.
    pub async fn accept_from_peer(
        &mut self,
        store: &mut OwnershipStore<'_>,
        incoming: &IncomingOffer,
        prepared_digest: [u8; 32],
    ) -> Result<Activation, WorkWireError> {
        self.accept_from_peer_with_admission(store, incoming, prepared_digest, || true)
            .await
    }

    /// Rechecks local authority immediately before sending signed Ready.
    pub async fn accept_from_peer_with_admission(
        &mut self,
        store: &mut OwnershipStore<'_>,
        incoming: &IncomingOffer,
        prepared_digest: [u8; 32],
        ready_to_release: impl Fn() -> bool,
    ) -> Result<Activation, WorkWireError> {
        if !ready_to_release() {
            return Err(WorkWireError::UnsupportedPeer);
        }
        let ready = store.prepare(
            &incoming.offer,
            &self.peer,
            prepared_digest,
            &incoming.history,
        )?;
        if !ready_to_release() {
            return Err(WorkWireError::UnsupportedPeer);
        }
        self.send(Message::Ready { ready }).await?;
        let Message::Released { release } = self.receive().await? else {
            return Err(WorkWireError::Protocol);
        };
        if release.handover() != &incoming.offer {
            return Err(WorkWireError::Protocol);
        }
        store.accept(&release, &self.peer).map_err(Into::into)
    }

    /// Call while holding the source gate after fully stopping the process.
    /// A relay error can occur after the durable release has committed.
    pub async fn release_after_stop(
        &mut self,
        store: &mut OwnershipStore<'_>,
        offer: &Handover,
        ready: &Ready,
    ) -> Result<(), WorkWireError> {
        self.check_direction(offer)?;
        let release = store.release_after_stop(offer, ready)?;
        self.send(Message::Released { release }).await?;
        match self.receive().await? {
            Message::Active { id } if id == offer.id => {
                store.acknowledge_activation(offer, &self.peer)?;
                Ok(())
            }
            _ => Err(WorkWireError::Protocol),
        }
    }

    /// Call only after the local application's native launch reconciles.
    pub async fn acknowledge_active(
        &mut self,
        store: &mut OwnershipStore<'_>,
        incoming: &IncomingOffer,
    ) -> Result<(), WorkWireError> {
        if incoming.offer.source != self.peer
            || incoming.offer.target != self.own
            || !store.owns_received(&incoming.offer)?
        {
            return Err(WorkWireError::Protocol);
        }
        self.send(Message::Active {
            id: incoming.offer.id,
        })
        .await
    }

    pub async fn deliver_cancel(
        &mut self,
        store: &mut OwnershipStore<'_>,
        cancellation: Cancelled,
    ) -> Result<(), WorkWireError> {
        let offer = cancellation.handover().clone();
        self.check_direction(&offer)?;
        self.send(Message::Cancelled { cancellation }).await?;
        match self.receive().await? {
            Message::CancelAcknowledged { id } if id == offer.id => store
                .acknowledge_cancellation(&offer, &self.peer)
                .map_err(Into::into),
            _ => Err(WorkWireError::Protocol),
        }
    }

    pub async fn acknowledge_cancel(
        &mut self,
        store: &mut OwnershipStore<'_>,
        cancellation: &Cancelled,
    ) -> Result<(), WorkWireError> {
        store.cancel_prepared(cancellation, &self.peer)?;
        self.send(Message::CancelAcknowledged {
            id: cancellation.handover().id,
        })
        .await
    }

    pub async fn close(mut self) -> Result<(), WorkWireError> {
        self.connection.close(self.relay).await.map_err(Into::into)
    }

    fn check_direction(&self, offer: &Handover) -> Result<(), WorkWireError> {
        if offer.source != self.own || offer.target != self.peer {
            return Err(WorkWireError::Protocol);
        }
        Ok(())
    }

    async fn send(&mut self, message: Message) -> Result<(), WorkWireError> {
        let bytes = serde_json::to_vec(&message).map_err(|_| WorkWireError::Protocol)?;
        self.connection.send(&bytes)?;
        self.connection.flush(self.relay).await?;
        Ok(())
    }

    async fn receive(&mut self) -> Result<Message, WorkWireError> {
        loop {
            if let Some(message) = self.connection.take_message() {
                return serde_json::from_slice(&message).map_err(|_| WorkWireError::Protocol);
            }
            match self.events.next().await? {
                RelayEvent::Frames { channel_id, frames } if channel_id == self.connection.id() => {
                    self.connection.receive(&channel_id, &frames)?;
                    self.connection.flush(self.relay).await?;
                }
                RelayEvent::ChannelClosed { channel_id } if channel_id == self.connection.id() => {
                    return Err(HostRelayError::Missing.into());
                }
                event => {
                    let revoked = matches!(&event, RelayEvent::GrantRevoked { grant_id, .. } if grant_id == &self.grant);
                    (self.other_event)(event);
                    if revoked {
                        return Err(HostRelayError::Missing.into());
                    }
                }
            }
        }
    }
}

/// Only a closed channel during the probe means the peer predates it.
fn unsupported_on_close(error: WorkWireError) -> WorkWireError {
    match error {
        WorkWireError::Relay(HostRelayError::Missing) => WorkWireError::UnsupportedPeer,
        other => other,
    }
}

fn encoded_data_size(message: &Message) -> Result<usize, WorkWireError> {
    let envelope = serde_json::to_vec(message).map_err(|_| WorkWireError::Protocol)?;
    // The per-document limit pays for both the envelope and base64.
    Ok((MAX_API_BODY - envelope.len()) / 4 * 3)
}
