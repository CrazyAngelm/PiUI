//! The outer relay for connected execution hosts (ADR-080). It carries
//! encrypted transport bytes. Pairing, grants and admission belong to the
//! local host. Authentication stays in the account's Rust HTTP client.

use std::num::NonZeroU32;

use bytes::Bytes;
use piui_remote_host::PROTOCOL;
use piui_remote_host::framing::MessageLimit;
use piui_remote_host::identity::{IdentityKey, Spki};
use piui_remote_host::ids::{AccountId, DeviceId, GrantId, HostId};
use piui_remote_host::relay::{Inbound, MAX_SEQ, Outbound, RelayFrameV1};
use piui_remote_host::tls::{ChannelEndpoints, ChannelError, PeerKeyPolicy, SecureChannel};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::{Method, Response, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;
use tokio::sync::watch;

use crate::account::{AccountGeneration, NanoAccount};
use crate::error::NanoError;
use crate::net::{API_TIMEOUT, MAX_API_BODY, ServerFailure, json_answer};
use crate::status::{NanoAccountStateV1, NanoAccountStatusV1};

#[derive(Debug, Error)]
pub enum HostRelayError {
    #[error(transparent)]
    Account(#[from] NanoError),
    #[error("the execution host is offline")]
    PeerOffline,
    #[error("the execution host, grant or channel no longer exists")]
    Missing,
    #[error("the server's execution-host response is invalid")]
    Protocol,
    #[error(transparent)]
    Tls(#[from] ChannelError),
}

/// One ordered direction pair between local TLS and the opaque relay.
/// The owner chooses pins from verified local grants, not from the directory.
pub struct HostChannel {
    id: String,
    tls: SecureChannel,
    inbound: Inbound,
    outbound: Outbound,
    closed: bool,
}

impl HostChannel {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn controller(
        id: String,
        identity: &IdentityKey,
        peer: PeerKeyPolicy,
    ) -> Result<Self, HostRelayError> {
        Self::new(
            id,
            SecureChannel::controller(identity, peer, message_limit()?)?,
        )
    }

    pub fn target(
        id: String,
        identity: &IdentityKey,
        peer: PeerKeyPolicy,
    ) -> Result<Self, HostRelayError> {
        Self::new(id, SecureChannel::target(identity, peer, message_limit()?)?)
    }

    fn new(id: String, tls: SecureChannel) -> Result<Self, HostRelayError> {
        validate_channel_id(&id)?;
        Ok(Self {
            id,
            tls,
            inbound: Inbound::new(),
            outbound: Outbound::new(),
            closed: false,
        })
    }

    pub fn endpoints(&self) -> Option<&ChannelEndpoints> {
        if self.closed {
            None
        } else {
            self.tls.endpoints()
        }
    }

    /// Feed only the frames of this channel. Replays and broken framing retire it.
    pub fn receive(
        &mut self,
        channel_id: &str,
        frames: &[RelayFrameV1],
    ) -> Result<(), HostRelayError> {
        self.check_open()?;
        if channel_id != self.id || frames.is_empty() {
            self.closed = true;
            return Err(HostRelayError::Protocol);
        }
        for frame in frames {
            let Ok(bytes) = self.inbound.accept(frame) else {
                self.closed = true;
                return Err(HostRelayError::Protocol);
            };
            if let Err(error) = self.tls.receive(&bytes) {
                self.closed = true;
                return Err(error.into());
            }
        }
        Ok(())
    }

    pub fn send(&mut self, payload: &[u8]) -> Result<(), HostRelayError> {
        self.check_open()?;
        self.tls.send(payload)?;
        Ok(())
    }

    pub fn take_message(&mut self) -> Option<Vec<u8>> {
        if self.closed { None } else { self.tls.recv() }
    }

    /// Drive the TLS handshake with the live relay. Other channels' events
    /// remain available to the local dispatcher.
    pub async fn wait_for_handshake(
        &mut self,
        relay: &ExecutionHostRelay,
        stream: &mut HostEventStream,
        other_event: &mut (impl FnMut(RelayEvent) + ?Sized),
    ) -> Result<ChannelEndpoints, HostRelayError> {
        self.flush(relay).await?;
        loop {
            if let Some(endpoints) = self.endpoints() {
                return Ok(endpoints.clone());
            }
            self.receive_next(relay, stream, other_event).await?;
        }
    }

    /// Read and apply the next relay frame for this channel. Closed channels
    /// cannot resume, including when the account changes.
    pub async fn receive_next(
        &mut self,
        relay: &ExecutionHostRelay,
        stream: &mut HostEventStream,
        other_event: &mut (impl FnMut(RelayEvent) + ?Sized),
    ) -> Result<(), HostRelayError> {
        self.check_open()?;
        loop {
            let event = match stream.next().await {
                Ok(event) => event,
                Err(error) => {
                    self.closed = true;
                    return Err(error);
                }
            };
            match event {
                RelayEvent::Frames { channel_id, frames } if channel_id == self.id => {
                    self.receive(&channel_id, &frames)?;
                    return self.flush(relay).await;
                }
                RelayEvent::ChannelClosed { channel_id } if channel_id == self.id => {
                    self.closed = true;
                    return Err(HostRelayError::Missing);
                }
                event => other_event(event),
            }
        }
    }

    pub async fn flush(&mut self, relay: &ExecutionHostRelay) -> Result<(), HostRelayError> {
        self.check_open()?;
        let bytes = self.tls.transmit();
        if bytes.is_empty() {
            return Ok(());
        }
        // The SSE event adds a channel ID and a type to the POST envelope.
        // Budget base64 expansion against the shared API document cap.
        let event = serde_json::json!({
            "type": "frames", "channelId": self.id,
            "frames": [{ "seq": MAX_SEQ, "data": "" }]
        });
        let overhead = serde_json::to_vec(&event)
            .map_err(|_| HostRelayError::Protocol)?
            .len();
        let chunk = (MAX_API_BODY.saturating_sub(overhead) / 4) * 3;
        if chunk == 0 {
            return Err(HostRelayError::Protocol);
        }
        // If this future is cancelled while waiting, transmission is ambiguous.
        // Neither the sequence nor the TLS bytes can be replayed.
        self.closed = true;
        for part in bytes.chunks(chunk) {
            let frame = self
                .outbound
                .frame(part)
                .map_err(|_| HostRelayError::Protocol)?;
            relay.post_frames(&self.id, &[frame]).await?;
        }
        self.closed = false;
        Ok(())
    }

    /// Retires local authority immediately, even if the server is unreachable.
    pub async fn close(&mut self, relay: &ExecutionHostRelay) -> Result<(), HostRelayError> {
        self.closed = true;
        relay.close_channel(&self.id).await
    }

    fn check_open(&self) -> Result<(), HostRelayError> {
        if self.closed {
            Err(HostRelayError::Missing)
        } else {
            Ok(())
        }
    }
}

fn message_limit() -> Result<MessageLimit, HostRelayError> {
    let max = u32::try_from(MAX_API_BODY)
        .ok()
        .and_then(NonZeroU32::new)
        .ok_or(HostRelayError::Protocol)?;
    Ok(MessageLimit::new(max))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostRegistration {
    pub host_id: HostId,
    pub account_id: AccountId,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionHost {
    pub host_id: HostId,
    pub device_id: DeviceId,
    pub name: String,
    pub identity_spki: Spki,
    pub online: bool,
    pub grant_id: Option<GrantId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "purpose",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChannelPurpose {
    Pairing,
    Grant { grant_id: GrantId },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayGrant {
    pub host_id: HostId,
    pub grant_id: GrantId,
    pub controller_device_id: DeviceId,
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum RelayEvent {
    Ready {
        grants: Vec<RelayGrant>,
    },
    ChannelOpen {
        channel_id: String,
        host_id: HostId,
        controller_device_id: DeviceId,
        #[serde(flatten)]
        purpose: ChannelPurpose,
    },
    Frames {
        channel_id: String,
        frames: Vec<RelayFrameV1>,
    },
    ChannelClosed {
        channel_id: String,
    },
    GrantRevoked {
        grant_id: GrantId,
        host_id: HostId,
    },
    HostChanged {
        host_id: HostId,
    },
}

#[derive(Clone)]
pub struct ExecutionHostRelay {
    account: NanoAccount,
    generation: AccountGeneration,
}

impl ExecutionHostRelay {
    /// Opens a client bound to the current signed-in account generation.
    /// This constructor performs no network operation.
    pub fn new(account: &NanoAccount, safe_mode: bool) -> Result<Self, HostRelayError> {
        if safe_mode {
            return Err(NanoError::SafeMode.into());
        }
        let (generation, status) = account.status_with_generation();
        if status.state != NanoAccountStateV1::SignedIn {
            return Err(NanoError::SignInRequired.into());
        }
        if !status.capabilities.is_some_and(|caps| caps.execution_hosts) {
            return Err(NanoError::FeatureUnavailable.into());
        }
        Ok(Self {
            account: account.clone(),
            generation,
        })
    }

    pub(crate) fn current_pairing_device(&self) -> Result<(String, DeviceId), HostRelayError> {
        let (generation, status) = self.account.status_with_generation();
        if generation != self.generation || status.state != NanoAccountStateV1::SignedIn {
            return Err(NanoError::SignInRequired.into());
        }
        let device = status.device.ok_or(HostRelayError::Protocol)?;
        let device_id = DeviceId::parse(&device.id).map_err(|_| HostRelayError::Protocol)?;
        Ok((
            self.account.config().issuer.origin().ascii_serialization(),
            device_id,
        ))
    }

    pub async fn register(&self, key: &Spki) -> Result<HostRegistration, HostRelayError> {
        self.json(
            Method::PUT,
            &["self"],
            Some(serde_json::json!({ "protocol": PROTOCOL, "identitySpki": key })),
        )
        .await
    }

    pub async fn unregister(&self) -> Result<(), HostRelayError> {
        self.no_content(Method::DELETE, &["self"], None).await
    }

    pub async fn register_grant(
        &self,
        grant: &GrantId,
        controller: &DeviceId,
    ) -> Result<(), HostRelayError> {
        self.no_content(
            Method::PUT,
            &["self", "grants", &grant.to_string()],
            Some(serde_json::json!({ "controllerDeviceId": controller })),
        )
        .await
    }

    pub async fn revoke_grant(
        &self,
        host: Option<&HostId>,
        grant: &GrantId,
    ) -> Result<(), HostRelayError> {
        let path = host
            .map(ToString::to_string)
            .unwrap_or_else(|| "self".into());
        self.no_content(Method::DELETE, &[&path, "grants", &grant.to_string()], None)
            .await
    }

    pub async fn list(&self) -> Result<Vec<ExecutionHost>, HostRelayError> {
        #[derive(Deserialize)]
        struct Hosts {
            hosts: Vec<ExecutionHost>,
        }
        Ok(self.json::<Hosts>(Method::GET, &[], None).await?.hosts)
    }

    pub async fn open_channel(
        &self,
        host: &HostId,
        purpose: ChannelPurpose,
    ) -> Result<String, HostRelayError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Open<'a> {
            host_id: &'a HostId,
            #[serde(flatten)]
            purpose: ChannelPurpose,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Channel {
            channel_id: String,
        }
        let body = serde_json::to_value(Open {
            host_id: host,
            purpose,
        })
        .map_err(|_| HostRelayError::Protocol)?;
        let channel = self
            .json::<Channel>(Method::POST, &["channels"], Some(body))
            .await?;
        validate_channel_id(&channel.channel_id)?;
        Ok(channel.channel_id)
    }

    /// The caller serializes posts for each channel direction. A transport
    /// failure retires that channel rather than replaying possibly sent bytes.
    pub async fn post_frames(
        &self,
        channel: &str,
        frames: &[RelayFrameV1],
    ) -> Result<(), HostRelayError> {
        if frames.is_empty() {
            return Err(NanoError::Invalid.into());
        }
        validate_channel_id(channel)?;
        #[derive(Deserialize)]
        struct Delivered {
            status: Delivery,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        enum Delivery {
            Delivered,
        }
        let delivered = self
            .json::<Delivered>(
                Method::POST,
                &["channels", channel, "frames"],
                Some(serde_json::json!({ "frames": frames })),
            )
            .await?;
        match delivered.status {
            Delivery::Delivered => Ok(()),
        }
    }

    pub async fn close_channel(&self, channel: &str) -> Result<(), HostRelayError> {
        validate_channel_id(channel)?;
        self.no_content(Method::DELETE, &["channels", channel], None)
            .await
    }

    pub async fn stream(&self) -> Result<HostEventStream, HostRelayError> {
        let status = self.account.subscribe();
        let response = self.send(Method::GET, &["stream"], None, true).await?;
        let sse = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|value| value.trim() == "text/event-stream");
        if !sse {
            return Err(HostRelayError::Protocol);
        }
        Ok(HostEventStream {
            relay: self.clone(),
            status,
            response,
            buffer: Bytes::new(),
            line: Vec::new(),
            data: Vec::new(),
            ready: false,
        })
    }

    async fn no_content(
        &self,
        method: Method,
        path: &[&str],
        body: Option<serde_json::Value>,
    ) -> Result<(), HostRelayError> {
        if self.send(method, path, body, false).await?.status() != StatusCode::NO_CONTENT {
            return Err(HostRelayError::Protocol);
        }
        Ok(())
    }

    async fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &[&str],
        body: Option<serde_json::Value>,
    ) -> Result<T, HostRelayError> {
        let response = self.send(method, path, body, false).await?;
        let mut status = self.account.subscribe();
        tokio::select! {
            biased;
            _ = self.account_ended(&mut status) => Err(NanoError::SignInRequired.into()),
            result = json_answer(response) => Ok(result?),
        }
    }

    async fn send(
        &self,
        method: Method,
        path: &[&str],
        body: Option<serde_json::Value>,
        stream: bool,
    ) -> Result<Response, HostRelayError> {
        let mut url = self.account.config().issuer.clone();
        url.path_segments_mut()
            .map_err(|_| HostRelayError::Protocol)?
            .clear()
            .extend(["api", "desktop", "v1", "hosts"])
            .extend(path.iter().copied());
        let body = body
            .map(|body| serde_json::to_vec(&body))
            .transpose()
            .map_err(|_| HostRelayError::Protocol)?;
        if body
            .as_ref()
            .is_some_and(|bytes| bytes.len() > MAX_API_BODY)
        {
            return Err(NanoError::Invalid.into());
        }
        let mut status = self.account.subscribe();
        let response = tokio::select! {
            biased;
            _ = self.account_ended(&mut status) => return Err(NanoError::SignInRequired.into()),
            result = self.account.send_link_request(self.generation, |client, token| {
                let request = client.request(method.clone(), url.clone()).bearer_auth(token)
                    .header(ACCEPT, if stream { "text/event-stream" } else { "application/json" });
                let request = if stream { request } else { request.timeout(API_TIMEOUT) };
                match &body {
                    Some(bytes) => request.header(CONTENT_TYPE, "application/json").body(bytes.clone()),
                    None => request,
                }
            }) => result?,
        };
        match response.status() {
            status if status.is_success() => Ok(response),
            StatusCode::CONFLICT => Err(HostRelayError::PeerOffline),
            StatusCode::NOT_FOUND => Err(HostRelayError::Missing),
            _ => Err(ServerFailure::read(response).await.account_error().into()),
        }
    }

    async fn account_ended(&self, status: &mut watch::Receiver<NanoAccountStatusV1>) {
        loop {
            if self.account.generation() != self.generation
                || status.borrow_and_update().state != NanoAccountStateV1::SignedIn
                || status.changed().await.is_err()
            {
                return;
            }
        }
    }
}

pub struct HostEventStream {
    relay: ExecutionHostRelay,
    status: watch::Receiver<NanoAccountStatusV1>,
    response: Response,
    buffer: Bytes,
    line: Vec<u8>,
    data: Vec<u8>,
    ready: bool,
}

impl HostEventStream {
    /// Reads the server's SSE stream. On any error the owner drops this
    /// stream and its channels. It must create fresh TLS sessions on reconnect.
    pub async fn next(&mut self) -> Result<RelayEvent, HostRelayError> {
        loop {
            if self.relay.account.generation() != self.relay.generation {
                return Err(NanoError::SignInRequired.into());
            }
            if self.buffer.is_empty() {
                self.buffer = tokio::select! {
                    biased;
                    _ = self.relay.account_ended(&mut self.status) => return Err(NanoError::SignInRequired.into()),
                    result = self.response.chunk() => result.map_err(|_| NanoError::Offline)?,
                }.ok_or(NanoError::Offline)?;
            }
            let newline = self.buffer.iter().position(|byte| *byte == b'\n');
            let used = newline.map_or(self.buffer.len(), |index| index + 1);
            let part = self.buffer.split_to(used);
            let content = newline.map_or(part.as_ref(), |index| &part[..index]);
            append(&mut self.line, content)?;
            if newline.is_none() {
                continue;
            }
            let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
            if line.is_empty() && !self.data.is_empty() {
                let event = serde_json::from_slice::<RelayEvent>(&self.data)
                    .map_err(|_| HostRelayError::Protocol)?;
                if matches!(event, RelayEvent::Ready { .. }) == self.ready {
                    return Err(HostRelayError::Protocol);
                }
                self.ready = true;
                validate_event(&event)?;
                self.data.clear();
                self.line.clear();
                return Ok(event);
            }
            if let Some(text) = line.strip_prefix(b"data:") {
                if !self.data.is_empty() {
                    append(&mut self.data, b"\n")?;
                }
                append(&mut self.data, text.strip_prefix(b" ").unwrap_or(text))?;
            }
            self.line.clear();
        }
    }
}

fn append(buffer: &mut Vec<u8>, bytes: &[u8]) -> Result<(), HostRelayError> {
    if bytes.len() > MAX_API_BODY.saturating_sub(buffer.len()) {
        return Err(HostRelayError::Protocol);
    }
    buffer.extend_from_slice(bytes);
    Ok(())
}

fn validate_event(event: &RelayEvent) -> Result<(), HostRelayError> {
    match event {
        RelayEvent::ChannelOpen { channel_id, .. }
        | RelayEvent::Frames { channel_id, .. }
        | RelayEvent::ChannelClosed { channel_id } => validate_channel_id(channel_id),
        _ => Ok(()),
    }
}

fn validate_channel_id(value: &str) -> Result<(), HostRelayError> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(HostRelayError::Protocol);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
