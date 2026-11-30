//! Local consent and durable trust for the Nano execution-host pairing channel.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use piui_remote_host::identity::{IdentityKey, Spki};
use piui_remote_host::ids::{AccountId, DeviceId, GrantId, HostId};
use piui_remote_host::pairing::{
    ControllerPairing, ControllerStep, PairingError, PairingIdentity, SasCode, TargetPairing,
    TargetStep, VerifiedTarget,
};
use piui_remote_host::policy::{GrantRecord, GrantState};
use piui_remote_host::tls::{ChannelEndpoints, PeerKeyPolicy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use crate::execution_hosts::{
    ChannelPurpose, ExecutionHostRelay, HostChannel, HostEventStream, HostRegistration,
    HostRelayError, RelayEvent, RelayGrant,
};
use crate::fsutil::atomic_write;

#[derive(Debug, Error)]
pub enum ExecutionPairingError {
    #[error(transparent)]
    Relay(#[from] HostRelayError),
    #[error(transparent)]
    Pairing(#[from] PairingError),
    #[error("pairing was closed locally")]
    Cancelled,
    #[error("the pairing channel does not match this signed-in host")]
    Binding,
    #[error("pairing already exists for this host or controller")]
    AlreadyPaired,
    #[error("the target key differs from this installation's remembered key")]
    ChangedIdentity,
    #[error("the local pairing records could not be read or saved")]
    Storage,
}

/// Prompts go only to the local controller's native consent surface.
pub enum ControllerPairingPrompt {
    /// Display this one-time code on the controller only.
    ShowCode(SasCode),
    /// Ask whether the other physical device showed a match. Display the
    /// verified TLS key fingerprint alongside the question.
    ConfirmTarget {
        fingerprint: String,
        answer: oneshot::Sender<bool>,
    },
}

/// Prompts go only to the local target's native consent surface.
pub enum TargetPairingPrompt {
    EnterCode {
        answer: oneshot::Sender<Zeroizing<String>>,
    },
    InvalidCode,
    /// Show this only after the typed code matched. The controller has its
    /// own separate consent prompt before either device grants authority.
    CodeMatched,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoreBinding {
    issuer: String,
    account_id: AccountId,
    local_device_id: DeviceId,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ControllerPin {
    target_spki: Spki,
    grant_id: Option<GrantId>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PairingRecords {
    binding: StoreBinding,
    pins: BTreeMap<HostId, ControllerPin>,
    grants: BTreeMap<GrantId, GrantRecord>,
}

/// Owns the public trust records for one signed-in installation. Open under
/// host-managed application data, never under a project or supplied by a peer.
pub struct ExecutionPairingStore {
    path: PathBuf,
    _lock: File,
    records: PairingRecords,
    revocation_dirty: bool,
}

impl ExecutionPairingStore {
    /// The issuer, account and device IDs are from local signed-in account data.
    pub fn open(
        root: &Path,
        issuer: &url::Url,
        account_id: AccountId,
        local_device_id: DeviceId,
    ) -> Result<Self, ExecutionPairingError> {
        let root = fs::canonicalize(root).map_err(|_| ExecutionPairingError::Storage)?;
        let binding = StoreBinding {
            issuer: issuer.origin().ascii_serialization(),
            account_id,
            local_device_id,
        };
        let digest = Sha256::digest(
            serde_json::to_vec(&binding).map_err(|_| ExecutionPairingError::Storage)?,
        );
        let path = root.join(format!("execution-pairing-{digest:x}.json"));
        let lock = open_store_lock(&path.with_extension("lock"))?;
        let records = match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() && !is_reparse(&metadata) => {
                let bytes = fs::read(&path).map_err(|_| ExecutionPairingError::Storage)?;
                serde_json::from_slice::<PairingRecords>(&bytes)
                    .map_err(|_| ExecutionPairingError::Storage)?
            }
            Err(error) if error.kind() == ErrorKind::NotFound => PairingRecords {
                binding: binding.clone(),
                pins: BTreeMap::new(),
                grants: BTreeMap::new(),
            },
            _ => return Err(ExecutionPairingError::Storage),
        };
        if records.binding != binding
            || records
                .grants
                .iter()
                .any(|(id, grant)| id != &grant.grant_id || grant.account_id != binding.account_id)
        {
            return Err(ExecutionPairingError::Storage);
        }
        Ok(Self {
            path,
            _lock: lock,
            records,
            revocation_dirty: false,
        })
    }

    /// The TLS target key only for the grant acknowledged over the paired channel.
    pub fn pin(&self, host: &HostId, grant: &GrantId) -> Option<&Spki> {
        let pin = self.records.pins.get(host)?;
        (pin.grant_id.as_ref() == Some(grant)).then_some(&pin.target_spki)
    }

    /// The target's active record. Pending registrations confer no authority.
    pub fn grant(&self, grant: &GrantId) -> Option<&GrantRecord> {
        self.records
            .grants
            .get(grant)
            .filter(|record| record.state == GrantState::Active)
    }

    /// Observe the old key after a grant is revoked. `pin` still requires
    /// an active grant, so this read-only history cannot open a channel.
    pub fn remembered_target_key(&self, host: &HostId) -> Option<&Spki> {
        self.records.pins.get(host).map(|pin| &pin.target_spki)
    }

    /// A local owner can forget a retired key before pairing a replacement.
    /// The exact key shown to the owner must still be the remembered key.
    pub fn forget_retired_target(
        &mut self,
        host: &HostId,
        expected: &Spki,
    ) -> Result<(), ExecutionPairingError> {
        let Some(pin) = self.records.pins.get(host) else {
            return Ok(());
        };
        if pin.grant_id.is_some() {
            return Err(ExecutionPairingError::AlreadyPaired);
        }
        if &pin.target_spki != expected {
            return Err(ExecutionPairingError::ChangedIdentity);
        }
        let mut next = self.records.clone();
        next.pins.remove(host);
        self.save(next)
    }

    /// Apply authoritative directory events before handling channels. `local`
    /// is the authenticated registration for this device when it serves as a
    /// target. Errors require the host to stop using this store on the link.
    pub async fn apply_relay_event(
        &mut self,
        relay: &ExecutionHostRelay,
        local: Option<&HostRegistration>,
        event: &RelayEvent,
    ) -> Result<(), ExecutionPairingError> {
        self.check_relay(relay)?;
        if local
            .is_some_and(|registration| registration.account_id != self.records.binding.account_id)
        {
            return Err(ExecutionPairingError::Binding);
        }
        match event {
            RelayEvent::Ready { grants } => {
                self.reconcile_ready(local, grants)?;
                let Some(local) = local else {
                    return Ok(());
                };
                // A cancelled, ambiguous registration can reach the server
                // after the first delete. A later Ready retries that delete.
                for entry in grants {
                    if entry.host_id == local.host_id
                        && self
                            .records
                            .grants
                            .get(&entry.grant_id)
                            .is_some_and(|record| {
                                record.state == GrantState::Revoking
                                    && record.host_id == entry.host_id
                                    && record.controller_device_id == entry.controller_device_id
                            })
                    {
                        relay.revoke_grant(None, &entry.grant_id).await?;
                    }
                }
                Ok(())
            }
            RelayEvent::GrantRevoked { host_id, grant_id } => {
                let mut next = self.records.clone();
                if next
                    .grants
                    .get(grant_id)
                    .is_some_and(|grant| grant.host_id == *host_id)
                {
                    next.grants.remove(grant_id);
                }
                if let Some(pin) = next.pins.get_mut(host_id)
                    && pin.grant_id.as_ref() == Some(grant_id)
                {
                    pin.grant_id = None;
                }
                self.save_relay_update(next)
            }
            _ => Ok(()),
        }
    }

    /// Public records for the currently registered target, including records
    /// with no authority. The local owner may choose an abandoned pair here.
    pub fn target_grants<'a>(
        &'a self,
        local: &'a HostRegistration,
    ) -> impl Iterator<Item = &'a GrantRecord> {
        self.records
            .grants
            .values()
            .filter(|grant| grant.account_id == local.account_id && grant.host_id == local.host_id)
    }

    /// Revoke a confirmed or uncertain pair by explicit local-owner decision.
    /// The local grant stops authorizing before contact with the relay.
    pub async fn revoke_target_grant(
        &mut self,
        relay: &ExecutionHostRelay,
        local: &HostRegistration,
        grant_id: &GrantId,
    ) -> Result<(), ExecutionPairingError> {
        let mut next = self.records.clone();
        let grant = next
            .grants
            .get_mut(grant_id)
            .ok_or(HostRelayError::Missing)?;
        if grant.host_id != local.host_id || grant.account_id != local.account_id {
            return Err(ExecutionPairingError::Binding);
        }
        grant.state = GrantState::Revoking;
        self.save_relay_update(next)?;
        self.check_relay(relay)?;
        relay.revoke_grant(None, grant_id).await?;
        Ok(())
    }

    fn reconcile_ready(
        &mut self,
        local: Option<&HostRegistration>,
        registered: &[RelayGrant],
    ) -> Result<(), ExecutionPairingError> {
        let mut next = self.records.clone();
        let linked = |host: &HostId, grant: &GrantId, device: &DeviceId| {
            registered.iter().any(|server| {
                &server.grant_id == grant
                    && &server.host_id == host
                    && &server.controller_device_id == device
            })
        };
        for (host, pin) in &mut next.pins {
            if pin
                .grant_id
                .as_ref()
                .is_some_and(|grant| !linked(host, grant, &self.records.binding.local_device_id))
            {
                pin.grant_id = None;
            }
        }
        next.grants.retain(|id, grant| {
            let current_host =
                local.is_some_and(|registration| registration.host_id == grant.host_id);
            let confirmed = current_host && linked(&grant.host_id, id, &grant.controller_device_id);
            if grant.state == GrantState::PendingRegistration && confirmed {
                grant.state = GrantState::Active;
            }
            grant.state != GrantState::Active || confirmed
        });
        self.save_relay_update(next)
    }

    fn save_relay_update(&mut self, next: PairingRecords) -> Result<(), ExecutionPairingError> {
        if next == self.records && !self.revocation_dirty {
            return Ok(());
        }
        // Retire local authority even if the disk update fails. Newly active
        // pending grants only take effect after the durable write succeeds.
        self.records
            .grants
            .retain(|id, _| next.grants.contains_key(id));
        for (id, grant) in &mut self.records.grants {
            if next
                .grants
                .get(id)
                .is_some_and(|next| next.state == GrantState::Revoking)
            {
                grant.state = GrantState::Revoking;
            }
        }
        for (host, pin) in &mut self.records.pins {
            if next
                .pins
                .get(host)
                .is_some_and(|next| next.grant_id.is_none())
            {
                pin.grant_id = None;
            }
        }
        self.revocation_dirty = true;
        self.save(next)
    }

    fn check_relay(&self, relay: &ExecutionHostRelay) -> Result<(), ExecutionPairingError> {
        let (issuer, device) = relay.current_pairing_device()?;
        if issuer != self.records.binding.issuer || device != self.records.binding.local_device_id {
            return Err(ExecutionPairingError::Binding);
        }
        Ok(())
    }

    fn save_pin(&mut self, verified: &VerifiedTarget) -> Result<(), ExecutionPairingError> {
        let mut next = self.records.clone();
        if let Some(pin) = next.pins.get(&verified.identity.host_id) {
            if pin.grant_id.is_some() {
                return Err(ExecutionPairingError::AlreadyPaired);
            }
            if pin.target_spki != verified.target_spki {
                return Err(ExecutionPairingError::ChangedIdentity);
            }
        }
        next.pins.insert(
            verified.identity.host_id.clone(),
            ControllerPin {
                target_spki: verified.target_spki.clone(),
                grant_id: None,
            },
        );
        self.save(next)
    }

    fn bind_pin(&mut self, host: &HostId, grant_id: GrantId) -> Result<(), ExecutionPairingError> {
        let mut next = self.records.clone();
        let pin = next
            .pins
            .get_mut(host)
            .ok_or(ExecutionPairingError::Storage)?;
        pin.grant_id = Some(grant_id);
        self.save(next)
    }

    fn save_grant(&mut self, grant: GrantRecord) -> Result<(), ExecutionPairingError> {
        let mut next = self.records.clone();
        if next.grants.values().any(|record| {
            record.grant_id != grant.grant_id
                && record.host_id == grant.host_id
                && record.controller_device_id == grant.controller_device_id
                && record.state != GrantState::Revoking
        }) {
            return Err(ExecutionPairingError::AlreadyPaired);
        }
        next.grants.insert(grant.grant_id.clone(), grant);
        self.save(next)
    }

    fn save(&mut self, next: PairingRecords) -> Result<(), ExecutionPairingError> {
        let bytes = serde_json::to_vec(&next).map_err(|_| ExecutionPairingError::Storage)?;
        atomic_write(&self.path, &bytes).map_err(|_| ExecutionPairingError::Storage)?;
        #[cfg(unix)]
        File::open(self.path.parent().ok_or(ExecutionPairingError::Storage)?)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| ExecutionPairingError::Storage)?;
        self.records = next;
        self.revocation_dirty = false;
        Ok(())
    }
}

fn open_store_lock(path: &Path) -> Result<File, ExecutionPairingError> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW).mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let lock = options
        .open(path)
        .map_err(|_| ExecutionPairingError::Storage)?;
    let metadata = lock
        .metadata()
        .map_err(|_| ExecutionPairingError::Storage)?;
    if !metadata.is_file() || metadata.len() != 0 || is_reparse(&metadata) {
        return Err(ExecutionPairingError::Storage);
    }
    lock.try_lock()
        .map_err(|_| ExecutionPairingError::Storage)?;
    Ok(lock)
}

fn is_reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Drives one pairing attempt over the actual authenticated SSE stream. The
/// host dispatches unrelated events instead of losing them during pairing.
pub struct ExecutionPairingRelay<'a, F> {
    relay: &'a ExecutionHostRelay,
    stream: &'a mut HostEventStream,
    other_event: F,
}

impl<'a, F: FnMut(RelayEvent)> ExecutionPairingRelay<'a, F> {
    pub fn new(
        relay: &'a ExecutionHostRelay,
        stream: &'a mut HostEventStream,
        other_event: F,
    ) -> Self {
        Self {
            relay,
            stream,
            other_event,
        }
    }

    /// Call after the controller explicitly selected this target device.
    pub async fn pair_controller(
        &mut self,
        store: &mut ExecutionPairingStore,
        key: &IdentityKey,
        host_id: HostId,
        prompts: &mpsc::UnboundedSender<ControllerPairingPrompt>,
        mut cancelled: oneshot::Receiver<()>,
    ) -> Result<GrantId, ExecutionPairingError> {
        store.check_relay(self.relay)?;
        if store
            .records
            .pins
            .get(&host_id)
            .is_some_and(|pin| pin.grant_id.is_some())
        {
            return Err(ExecutionPairingError::AlreadyPaired);
        }
        let channel_id = tokio::select! {
            biased;
            _ = &mut cancelled => return Err(ExecutionPairingError::Cancelled),
            result = self.relay.open_channel(&host_id, ChannelPurpose::Pairing) => result?,
        };
        let channel =
            HostChannel::controller(channel_id.clone(), key, PeerKeyPolicy::ObserveForPairing)?;
        let identity = PairingIdentity {
            account_id: store.records.binding.account_id.clone(),
            controller_device_id: store.records.binding.local_device_id.clone(),
            host_id,
        };
        let mut link = PairingLink::new(self, channel);
        let result = tokio::select! {
            biased;
            _ = &mut cancelled => Err(ExecutionPairingError::Cancelled),
            result = link.controller(store, identity, prompts) => result,
        };
        link.finish(result).await
    }

    /// Call for a pairing offer received in this target's owner-opened window.
    pub async fn pair_target(
        &mut self,
        store: &mut ExecutionPairingStore,
        key: &IdentityKey,
        registration: &HostRegistration,
        offer: RelayEvent,
        prompts: &mpsc::UnboundedSender<TargetPairingPrompt>,
        mut cancelled: oneshot::Receiver<()>,
    ) -> Result<GrantRecord, ExecutionPairingError> {
        store.check_relay(self.relay)?;
        let RelayEvent::ChannelOpen {
            channel_id,
            host_id,
            controller_device_id,
            purpose: ChannelPurpose::Pairing,
        } = offer
        else {
            return Err(ExecutionPairingError::Binding);
        };
        if host_id != registration.host_id
            || registration.account_id != store.records.binding.account_id
            || controller_device_id == store.records.binding.local_device_id
        {
            return Err(ExecutionPairingError::Binding);
        }
        let channel =
            HostChannel::target(channel_id.clone(), key, PeerKeyPolicy::ObserveForPairing)?;
        let identity = PairingIdentity {
            account_id: registration.account_id.clone(),
            host_id,
            controller_device_id,
        };
        let mut link = PairingLink::new(self, channel);
        let mut issued = None;
        let mut result = tokio::select! {
            biased;
            _ = &mut cancelled => Err(ExecutionPairingError::Cancelled),
            result = link.target(store, identity, prompts, &mut issued) => result,
        };
        if matches!(result, Err(ExecutionPairingError::Cancelled))
            && let Some(grant_id) = issued
        {
            // Cancelling by the local owner differs from a broken ACK. A
            // broken ACK leaves the already-consented grant discoverable.
            match store
                .revoke_target_grant(link.io.relay, registration, &grant_id)
                .await
            {
                Ok(()) | Err(ExecutionPairingError::Relay(_)) => {}
                Err(error) => result = Err(error),
            }
        }
        link.finish(result).await
    }
}

struct PairingLink<'a, 'b, F> {
    io: &'b mut ExecutionPairingRelay<'a, F>,
    channel: HostChannel,
}

impl<'a, 'b, F: FnMut(RelayEvent)> PairingLink<'a, 'b, F> {
    fn new(io: &'b mut ExecutionPairingRelay<'a, F>, channel: HostChannel) -> Self {
        Self { io, channel }
    }

    async fn controller(
        &mut self,
        store: &mut ExecutionPairingStore,
        identity: PairingIdentity,
        prompts: &mpsc::UnboundedSender<ControllerPairingPrompt>,
    ) -> Result<GrantId, ExecutionPairingError> {
        let endpoints = self.handshake().await?;
        let host = identity.host_id.clone();
        let (mut pairing, first) = ControllerPairing::start(&endpoints, identity)?;
        self.send(&first).await?;
        loop {
            match pairing.receive(&self.message().await?)? {
                ControllerStep::Send(bytes) => self.send(&bytes).await?,
                ControllerStep::ShowCode(code) => prompts
                    .send(ControllerPairingPrompt::ShowCode(code))
                    .map_err(|_| ExecutionPairingError::Cancelled)?,
                ControllerStep::AskOwner => {
                    let (answer, user) = oneshot::channel();
                    let fingerprint =
                        format!("{:x}", Sha256::digest(endpoints.target_spki().as_der()));
                    prompts
                        .send(ControllerPairingPrompt::ConfirmTarget {
                            fingerprint,
                            answer,
                        })
                        .map_err(|_| ExecutionPairingError::Cancelled)?;
                    let pin = pairing.confirm_target(self.owner_answer(user).await?)?;
                    store.check_relay(self.io.relay)?;
                    store.save_pin(&pin)?;
                    self.send(&pairing.pin_stored()?).await?;
                }
                ControllerStep::Paired(grant_id) => {
                    store.check_relay(self.io.relay)?;
                    store.bind_pin(&host, grant_id.clone())?;
                    return Ok(grant_id);
                }
            }
        }
    }

    async fn target(
        &mut self,
        store: &mut ExecutionPairingStore,
        identity: PairingIdentity,
        prompts: &mpsc::UnboundedSender<TargetPairingPrompt>,
        issued: &mut Option<GrantId>,
    ) -> Result<GrantRecord, ExecutionPairingError> {
        let endpoints = self.handshake().await?;
        let mut pairing = TargetPairing::new(&endpoints, identity)?;
        loop {
            match pairing.receive(&self.message().await?)? {
                TargetStep::Send(bytes) => self.send(&bytes).await?,
                TargetStep::SendAndAskForCode(bytes) => {
                    self.send(&bytes).await?;
                    let reply = loop {
                        let (answer, user) = oneshot::channel();
                        prompts
                            .send(TargetPairingPrompt::EnterCode { answer })
                            .map_err(|_| ExecutionPairingError::Cancelled)?;
                        match pairing.enter_code(&self.owner_answer(user).await?) {
                            Ok(reply) => break reply,
                            Err(PairingError::InvalidCode) => prompts
                                .send(TargetPairingPrompt::InvalidCode)
                                .map_err(|_| ExecutionPairingError::Cancelled)?,
                            Err(error) => return Err(error.into()),
                        }
                    };
                    prompts
                        .send(TargetPairingPrompt::CodeMatched)
                        .map_err(|_| ExecutionPairingError::Cancelled)?;
                    self.send(&reply).await?;
                }
                TargetStep::RegisterGrant(verified) => {
                    store.check_relay(self.io.relay)?;
                    let mut grant = GrantRecord::pending(&verified);
                    store.save_grant(grant.clone())?;
                    *issued = Some(grant.grant_id.clone());
                    self.io
                        .relay
                        .register_grant(&grant.grant_id, &grant.controller_device_id)
                        .await?;
                    store.check_relay(self.io.relay)?;
                    grant.state = GrantState::Active;
                    store.save_grant(grant.clone())?;
                    self.send(&pairing.grant_registered()?).await?;
                    return Ok(grant);
                }
            }
        }
    }

    async fn handshake(&mut self) -> Result<ChannelEndpoints, ExecutionPairingError> {
        Ok(self
            .channel
            .wait_for_handshake(self.io.relay, self.io.stream, &mut self.io.other_event)
            .await?)
    }

    async fn owner_answer<T>(
        &mut self,
        mut user: oneshot::Receiver<T>,
    ) -> Result<T, ExecutionPairingError> {
        tokio::select! {
            biased;
            message = self.message() => {
                // Any pairing data during a local consent prompt terminates the attempt.
                message?;
                Err(ExecutionPairingError::Cancelled)
            }
            answer = &mut user => answer.map_err(|_| ExecutionPairingError::Cancelled),
        }
    }

    async fn message(&mut self) -> Result<Vec<u8>, ExecutionPairingError> {
        loop {
            if let Some(bytes) = self.channel.take_message() {
                return Ok(bytes);
            }
            self.read().await?;
        }
    }

    async fn read(&mut self) -> Result<(), ExecutionPairingError> {
        self.channel
            .receive_next(self.io.relay, self.io.stream, &mut self.io.other_event)
            .await?;
        Ok(())
    }

    async fn send(&mut self, bytes: &[u8]) -> Result<(), ExecutionPairingError> {
        self.channel.send(bytes)?;
        self.channel.flush(self.io.relay).await?;
        Ok(())
    }

    async fn finish<T>(
        &mut self,
        result: Result<T, ExecutionPairingError>,
    ) -> Result<T, ExecutionPairingError> {
        if let Err(ExecutionPairingError::Pairing(PairingError::Aborted {
            notify_peer: Some(bytes),
            ..
        })) = &result
        {
            let _ = self.send(bytes).await;
        }
        let _ = self.channel.close(self.io.relay).await;
        result
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::testing::{EXECUTION_HOST_ID, FakeNano};
    use tokio::sync::Notify;

    #[tokio::test]
    async fn paired_peers_persist_the_pin_and_grant_over_tcp_relay() {
        try_pair(true, false).await;
    }

    #[tokio::test]
    async fn matching_code_without_controller_consent_never_registers() {
        try_pair(false, false).await;
    }

    #[tokio::test]
    async fn cancellation_during_registration_retries_revocation_and_allows_fresh_pairing() {
        try_pair(true, true).await;
    }

    async fn try_pair(approved: bool, cancel_registration: bool) {
        let controller_server = FakeNano::start().await;
        let target_server = FakeNano::start().await;
        controller_server.connect_execution_hosts(&target_server);
        let (controller_account, _) = controller_server.signed_in().await;
        let (target_account, _) = target_server.signed_in().await;
        let controller_relay = ExecutionHostRelay::new(&controller_account, false).expect("relay");
        let target_relay = ExecutionHostRelay::new(&target_account, false).expect("relay");
        let registration = HostRegistration {
            host_id: HostId::parse(EXECUTION_HOST_ID).expect("host ID"),
            account_id: AccountId::parse("synthetic-account").expect("account ID"),
        };
        let controller_root = tempfile::tempdir().expect("controller store");
        let target_root = tempfile::tempdir().expect("target store");
        let open_store = |root: &Path, relay: &ExecutionHostRelay| {
            let (issuer, device_id) = relay.current_pairing_device().expect("binding");
            ExecutionPairingStore::open(
                root,
                &url::Url::parse(&issuer).expect("issuer"),
                registration.account_id.clone(),
                device_id,
            )
            .expect("pairing store")
        };
        let mut controller_store = open_store(controller_root.path(), &controller_relay);
        let mut target_store = open_store(target_root.path(), &target_relay);
        let seen_registration = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&seen_registration);
        let requested = Arc::new(Notify::new());
        let registration_observed = Arc::clone(&requested);
        let gate = Arc::new(Notify::new());
        if cancel_registration {
            target_server.state().execution_host_registration_gate = Some(Arc::clone(&gate));
        }
        let controller_path = controller_store.path.clone();
        let target_path = target_store.path.clone();
        let expected_host = registration.host_id.clone();
        target_server.state().execution_host_registration_observer = Some(Box::new(move |grant| {
            let target: PairingRecords =
                serde_json::from_slice(&fs::read(&target_path).expect("target file"))
                    .expect("records");
            let grant = GrantId::parse(grant).expect("grant id");
            assert_eq!(
                target.grants.get(&grant).expect("pending grant").state,
                GrantState::PendingRegistration
            );
            let controller: PairingRecords =
                serde_json::from_slice(&fs::read(&controller_path).expect("controller file"))
                    .expect("records");
            assert!(
                controller
                    .pins
                    .get(&expected_host)
                    .expect("persisted pin")
                    .grant_id
                    .is_none()
            );
            observed.store(true, Ordering::SeqCst);
            registration_observed.notify_one();
        }));

        let controller_key = IdentityKey::generate().expect("controller key");
        let target_key = IdentityKey::generate().expect("target key");
        let (controller_result, target_result) = drive_pair(
            Peer {
                relay: &controller_relay,
                store: &mut controller_store,
                key: &controller_key,
            },
            Peer {
                relay: &target_relay,
                store: &mut target_store,
                key: &target_key,
            },
            &registration,
            approved,
            cancel_registration.then_some(requested),
        )
        .await;
        assert_eq!(seen_registration.load(Ordering::SeqCst), approved);

        if cancel_registration {
            gate.notify_waiters();
            assert!(matches!(
                target_result,
                Err(ExecutionPairingError::Cancelled)
            ));
            assert!(controller_result.is_err());
            let revoked = target_store
                .target_grants(&registration)
                .next()
                .expect("revocation record")
                .clone();
            assert_eq!(revoked.state, GrantState::Revoking);
            assert!(target_store.grant(&revoked.grant_id).is_none());
            assert_eq!(
                target_server.state().execution_host_revocations,
                [revoked.grant_id.to_string()]
            );
            drop(target_store);
            let mut target_store = open_store(target_root.path(), &target_relay);
            target_store
                .apply_relay_event(
                    &target_relay,
                    Some(&registration),
                    &RelayEvent::Ready {
                        grants: vec![RelayGrant {
                            host_id: revoked.host_id.clone(),
                            grant_id: revoked.grant_id.clone(),
                            controller_device_id: revoked.controller_device_id.clone(),
                        }],
                    },
                )
                .await
                .expect("retry ambiguous remote registration");
            assert!(target_store.grant(&revoked.grant_id).is_none());
            assert_eq!(target_server.state().execution_host_revocations.len(), 2);
            target_server.state().execution_host_registration_gate = None;
            target_server.state().execution_host_registration_observer = None;
            controller_server.connect_execution_hosts(&target_server);
            let (controller_result, target_result) = drive_pair(
                Peer {
                    relay: &controller_relay,
                    store: &mut controller_store,
                    key: &controller_key,
                },
                Peer {
                    relay: &target_relay,
                    store: &mut target_store,
                    key: &target_key,
                },
                &registration,
                true,
                None,
            )
            .await;
            let id = controller_result.expect("fresh consent paired again");
            assert_ne!(id, revoked.grant_id);
            assert_eq!(target_result.expect("fresh target grant").grant_id, id);
            assert!(target_store.grant(&revoked.grant_id).is_none());
            assert!(target_store.grant(&id).is_some());
        } else if approved {
            let id = controller_result.expect("paired controller");
            let grant = target_result.expect("paired target");
            assert_eq!(grant.grant_id, id);
            assert_eq!(grant.state, GrantState::Active);
            drop(controller_store);
            drop(target_store);
            let mut controller_store = open_store(controller_root.path(), &controller_relay);
            let mut target_store = open_store(target_root.path(), &target_relay);
            assert_eq!(
                controller_store.pin(&registration.host_id, &id),
                Some(target_key.spki())
            );
            assert_eq!(
                target_store.grant(&id).expect("grant").controller_spki,
                *controller_key.spki()
            );
            let mut pending = grant;
            pending.state = GrantState::PendingRegistration;
            target_store
                .save_grant(pending.clone())
                .expect("recoverable record");
            assert!(target_store.grant(&id).is_none());
            let ready = RelayEvent::Ready {
                grants: vec![RelayGrant {
                    host_id: pending.host_id,
                    grant_id: pending.grant_id,
                    controller_device_id: pending.controller_device_id,
                }],
            };
            target_store
                .apply_relay_event(&target_relay, Some(&registration), &ready)
                .await
                .expect("recover delivered registration");
            controller_store
                .apply_relay_event(&controller_relay, None, &ready)
                .await
                .expect("keep exact live controller grant");
            assert!(target_store.grant(&id).is_some());
            assert!(controller_store.pin(&registration.host_id, &id).is_some());
            let another_host = HostId::parse("hst_EBESExQVFhcYGRobHB0eHw").expect("other host");
            let wrong = RelayEvent::GrantRevoked {
                host_id: another_host,
                grant_id: id.clone(),
            };
            target_store
                .apply_relay_event(&target_relay, Some(&registration), &wrong)
                .await
                .expect("separate host grant");
            controller_store
                .apply_relay_event(&controller_relay, None, &wrong)
                .await
                .expect("separate host pin");
            assert!(target_store.grant(&id).is_some());
            assert!(controller_store.pin(&registration.host_id, &id).is_some());
            let revoked = RelayEvent::GrantRevoked {
                host_id: registration.host_id.clone(),
                grant_id: id.clone(),
            };
            controller_store
                .apply_relay_event(&controller_relay, None, &revoked)
                .await
                .expect("remove pin authority");
            target_store
                .apply_relay_event(
                    &target_relay,
                    Some(&registration),
                    &RelayEvent::Ready { grants: vec![] },
                )
                .await
                .expect("remove absent active grant");
            drop(controller_store);
            drop(target_store);
            let controller_store = open_store(controller_root.path(), &controller_relay);
            let target_store = open_store(target_root.path(), &target_relay);
            assert!(controller_store.pin(&registration.host_id, &id).is_none());
            assert_eq!(
                controller_store.remembered_target_key(&registration.host_id),
                Some(target_key.spki())
            );
            assert!(target_store.grant(&id).is_none());
        } else {
            assert!(controller_result.is_err());
            assert!(target_result.is_err());
            assert!(!controller_store.path.exists());
            assert!(!target_store.path.exists());
        }
    }

    struct Peer<'a> {
        relay: &'a ExecutionHostRelay,
        store: &'a mut ExecutionPairingStore,
        key: &'a IdentityKey,
    }

    async fn drive_pair(
        controller: Peer<'_>,
        target: Peer<'_>,
        registration: &HostRegistration,
        approved: bool,
        cancel_when_registered: Option<Arc<Notify>>,
    ) -> (
        Result<GrantId, ExecutionPairingError>,
        Result<GrantRecord, ExecutionPairingError>,
    ) {
        let mut controller_events = controller.relay.stream().await.expect("relay stream");
        let mut target_events = target.relay.stream().await.expect("relay stream");
        assert!(matches!(
            controller_events.next().await,
            Ok(RelayEvent::Ready { .. })
        ));
        assert!(matches!(
            target_events.next().await,
            Ok(RelayEvent::Ready { .. })
        ));
        let (controller_prompts, mut controller_ui) = mpsc::unbounded_channel();
        let (target_prompts, mut target_ui) = mpsc::unbounded_channel();
        let (_cancel_controller, controller_cancelled) = oneshot::channel();
        let (cancel_target, target_cancelled) = oneshot::channel();
        let mut cancel_target = Some(cancel_target);

        let controller_run = async {
            let mut paired =
                ExecutionPairingRelay::new(controller.relay, &mut controller_events, |_| {});
            paired
                .pair_controller(
                    controller.store,
                    controller.key,
                    registration.host_id.clone(),
                    &controller_prompts,
                    controller_cancelled,
                )
                .await
        };
        let target_run = async {
            let offer = target_events.next().await.expect("pairing offer");
            let mut paired = ExecutionPairingRelay::new(target.relay, &mut target_events, |_| {});
            paired
                .pair_target(
                    target.store,
                    target.key,
                    registration,
                    offer,
                    &target_prompts,
                    target_cancelled,
                )
                .await
        };
        let user = async {
            let Some(ControllerPairingPrompt::ShowCode(code)) = controller_ui.recv().await else {
                panic!("display the code on the controller");
            };
            let Some(TargetPairingPrompt::EnterCode { answer }) = target_ui.recv().await else {
                panic!("request the typed code on the target");
            };
            assert!(answer.send(Zeroizing::new("123".to_owned())).is_ok());
            assert!(matches!(
                target_ui.recv().await,
                Some(TargetPairingPrompt::InvalidCode)
            ));
            let Some(TargetPairingPrompt::EnterCode { answer }) = target_ui.recv().await else {
                panic!("allow correction of malformed input");
            };
            assert!(answer.send(Zeroizing::new(code.to_string())).is_ok());
            assert!(matches!(
                target_ui.recv().await,
                Some(TargetPairingPrompt::CodeMatched)
            ));
            let Some(ControllerPairingPrompt::ConfirmTarget {
                fingerprint,
                answer,
            }) = controller_ui.recv().await
            else {
                panic!("require an independent owner confirmation");
            };
            assert_eq!(
                fingerprint,
                format!("{:x}", Sha256::digest(target.key.spki().as_der()))
            );
            assert!(answer.send(approved).is_ok());
            if let Some(wait) = cancel_when_registered {
                wait.notified().await;
                assert!(
                    cancel_target
                        .take()
                        .expect("target cancel sender")
                        .send(())
                        .is_ok()
                );
            }
        };
        let (controller_result, target_result, ()) =
            tokio::time::timeout(crate::net::API_TIMEOUT, async {
                tokio::join!(controller_run, target_run, user)
            })
            .await
            .expect("pairing must settle");

        (controller_result, target_result)
    }
}
