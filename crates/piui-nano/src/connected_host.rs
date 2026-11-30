//! A connected Nano device, shared by GUI and headless host drivers.
//! Overrides and scope grants come from the local owner, never the relay.

use std::path::{Path, PathBuf};

use piui_remote_host::identity::{CustodyError, IdentityKey};
use piui_remote_host::ids::{GrantId, HostId};
use piui_remote_host::tls::PeerKeyPolicy;
use piui_remote_host::work_transfer::{OwnershipStore, TransferError};
use thiserror::Error;

use crate::NanoAccount;
use crate::execution_hosts::{
    ChannelPurpose, ExecutionHost, ExecutionHostRelay, HostChannel, HostEventStream,
    HostRegistration, HostRelayError, RelayEvent,
};
use crate::execution_identity::host_key_custody;
use crate::execution_pairing::{ExecutionPairingError, ExecutionPairingStore};
use crate::execution_work::{WorkChannel, WorkWireError};

#[derive(Debug, Error)]
pub enum ConnectedHostError {
    #[error(transparent)]
    Relay(#[from] HostRelayError),
    #[error(transparent)]
    Pairing(#[from] ExecutionPairingError),
    #[error(transparent)]
    Transfer(#[from] WorkWireError),
    #[error(transparent)]
    Owner(#[from] TransferError),
    #[error(transparent)]
    Identity(#[from] CustodyError),
    #[error("the installation's private execution storage is unavailable")]
    Storage,
    #[error("the execution channel lacks an active local device grant")]
    Grant,
}

pub struct ConnectedExecutionHost {
    relay: ExecutionHostRelay,
    root: PathBuf,
    key: IdentityKey,
    registration: HostRegistration,
    pairings: ExecutionPairingStore,
}

impl ConnectedExecutionHost {
    /// Call only after the local owner enables connected execution and grants
    /// the role. The fixed root is an existing application-owned directory.
    pub async fn register(
        account: &NanoAccount,
        safe_mode: bool,
        private_root: &Path,
    ) -> Result<Self, ConnectedHostError> {
        let relay = ExecutionHostRelay::new(account, safe_mode)?;
        let (issuer, device) = relay.current_pairing_device()?;
        let issuer = url::Url::parse(&issuer).map_err(|_| ConnectedHostError::Storage)?;
        let root = tokio::fs::canonicalize(private_root)
            .await
            .map_err(|_| ConnectedHostError::Storage)?;
        let owned = root.clone();
        let key = tokio::task::spawn_blocking(move || host_key_custody(&owned)?.load_or_create())
            .await
            .map_err(|_| ConnectedHostError::Storage)??;
        let registration = relay.register(key.spki()).await?;
        let pairings =
            ExecutionPairingStore::open(&root, &issuer, registration.account_id.clone(), device)?;
        Ok(Self {
            relay,
            root,
            key,
            registration,
            pairings,
        })
    }

    /// No channel may be re-used across a stream replacement. Compare the
    /// relay's authoritative grant directory before opening fresh channels.
    pub async fn stream(&mut self) -> Result<HostEventStream, ConnectedHostError> {
        let mut stream = self.relay.stream().await?;
        let ready = stream.next().await?;
        if !matches!(ready, RelayEvent::Ready { .. }) {
            return Err(HostRelayError::Protocol.into());
        }
        self.apply_directory_event(&ready).await?;
        Ok(stream)
    }

    pub async fn apply_directory_event(
        &mut self,
        event: &RelayEvent,
    ) -> Result<(), ConnectedHostError> {
        self.pairings
            .apply_relay_event(&self.relay, Some(&self.registration), event)
            .await?;
        Ok(())
    }

    pub fn owner_store(&self) -> Result<OwnershipStore<'_>, ConnectedHostError> {
        Ok(OwnershipStore::open(
            &self.root.join("ownership.sqlite3"),
            &self.key,
        )?)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn identity(&self) -> &IdentityKey {
        &self.key
    }

    pub fn registration(&self) -> &HostRegistration {
        &self.registration
    }

    /// Pairing uses typed prompts supplied by the local host driver.
    pub fn pairing_context(
        &mut self,
    ) -> (
        &ExecutionHostRelay,
        &IdentityKey,
        &HostRegistration,
        &mut ExecutionPairingStore,
    ) {
        (
            &self.relay,
            &self.key,
            &self.registration,
            &mut self.pairings,
        )
    }

    pub async fn directory(&self) -> Result<Vec<ExecutionHost>, ConnectedHostError> {
        Ok(self.relay.list().await?)
    }

    pub fn paired(&self, remote: &ExecutionHost) -> bool {
        remote
            .grant_id
            .as_ref()
            .and_then(|grant| self.pairings.pin(&remote.host_id, grant))
            .is_some_and(|pin| pin == &remote.identity_spki)
    }

    pub async fn open_work_channel<'a>(
        &'a self,
        stream: &'a mut HostEventStream,
        target: &HostId,
        grant: GrantId,
        other_event: &'a mut (dyn FnMut(RelayEvent) + Send),
    ) -> Result<WorkChannel<'a>, ConnectedHostError> {
        let pin = self
            .pairings
            .pin(target, &grant)
            .ok_or(ConnectedHostError::Grant)?
            .clone();
        let id = self
            .relay
            .open_channel(
                target,
                ChannelPurpose::Grant {
                    grant_id: grant.clone(),
                },
            )
            .await?;
        let mut channel = HostChannel::controller(id, &self.key, PeerKeyPolicy::Pinned(pin))?;
        if let Err(error) = channel
            .wait_for_handshake(&self.relay, stream, other_event)
            .await
        {
            let _ = channel.close(&self.relay).await;
            return Err(error.into());
        }
        Ok(WorkChannel::new(
            channel,
            &self.relay,
            stream,
            grant,
            other_event,
        )?)
    }

    /// The relay event grants no local authority. It must match the exact
    /// active binding and the TLS handshake must prove its controller key.
    pub async fn accept_work_channel<'a>(
        &'a self,
        stream: &'a mut HostEventStream,
        event: RelayEvent,
        other_event: &'a mut (dyn FnMut(RelayEvent) + Send),
    ) -> Result<WorkChannel<'a>, ConnectedHostError> {
        let RelayEvent::ChannelOpen {
            channel_id,
            host_id,
            controller_device_id,
            purpose: ChannelPurpose::Grant { grant_id },
        } = event
        else {
            return Err(ConnectedHostError::Grant);
        };
        let Some(grant) = self.pairings.grant(&grant_id).filter(|grant| {
            host_id == self.registration.host_id
                && grant.host_id == host_id
                && grant.controller_device_id == controller_device_id
        }) else {
            let _ = self.relay.close_channel(&channel_id).await;
            return Err(ConnectedHostError::Grant);
        };
        let mut channel = HostChannel::target(
            channel_id,
            &self.key,
            PeerKeyPolicy::Pinned(grant.controller_spki.clone()),
        )?;
        if let Err(error) = channel
            .wait_for_handshake(&self.relay, stream, other_event)
            .await
        {
            let _ = channel.close(&self.relay).await;
            return Err(error.into());
        }
        Ok(WorkChannel::new(
            channel,
            &self.relay,
            stream,
            grant_id,
            other_event,
        )?)
    }
}
