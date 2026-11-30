//! One explicit, local pairing in which this headless host is the controller of
//! the Desktop that sent a work item, so that the work can later be handed back
//! through a pinned grant.
//!
//! The existing pairing of this host as a target stays as it is: Desktop
//! remains the controller of work sent here. This is a second, separate pair
//! in the other direction. It reuses `ExecutionPairingRelay::pair_controller`
//! and the same pinned-grant store, and it is started only by the owner's
//! `pair-return` command: the owner sees this host's one-time code, enters it
//! on Desktop, and then confirms the Desktop key by typing a fixed word. The
//! key must be the one the sender signed into the transfer.

use piui_nano::connected_host::ConnectedExecutionHost;
use piui_nano::execution_hosts::{ExecutionHost, HostEventStream, RelayEvent};
use piui_nano::execution_pairing::ExecutionPairingRelay;
use piui_remote_host::identity::Spki;
use piui_remote_host::ids::{CommandId, HostId};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};

use crate::{Error, Settings, terminal};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Pairing {
    /// A new grant was created and pinned just now.
    Created,
    /// This host already holds a pinned grant for that Desktop.
    Existing,
}

#[derive(Debug)]
pub(crate) enum Selection<'a> {
    Pair(&'a ExecutionHost),
    AlreadyPaired,
    Unavailable(&'static str),
}

/// The one online device that registered under the sender's signed key. A
/// name, an address or a relay-supplied hint never selects the device.
pub(crate) fn select<'a>(
    directory: &'a [ExecutionHost],
    sender: &Spki,
    own: &HostId,
    paired: impl Fn(&ExecutionHost) -> bool,
) -> Selection<'a> {
    let mut found = directory
        .iter()
        .filter(|candidate| &candidate.identity_spki == sender && &candidate.host_id != own);
    let Some(first) = found.next() else {
        return Selection::Unavailable("no device is registered under the key that sent this work");
    };
    if found.next().is_some() {
        return Selection::Unavailable("two registrations use the sending device's key");
    }
    if paired(first) {
        return Selection::AlreadyPaired;
    }
    if first.grant_id.is_some() {
        return Selection::Unavailable(
            "the sending device already holds a grant for this host that this host has no pin for; revoke it in Nano Desktop first",
        );
    }
    if !first.online {
        return Selection::Unavailable("the sending device is offline");
    }
    Selection::Pair(first)
}

/// The key fingerprint the pairing protocol shows to its controller.
pub(crate) fn fingerprint(key: &Spki) -> String {
    format!("{:x}", Sha256::digest(key.as_der()))
}

/// Pair with the Desktop that sent transfer `id`. `directory` receives relay
/// events the caller must still apply to its directory state.
pub(crate) async fn pair_return(
    host: &mut ConnectedExecutionHost,
    settings: &Settings,
    stream: &mut HostEventStream,
    id: CommandId,
    console: Option<&mut terminal::Console>,
    directory: &mut Vec<RelayEvent>,
) -> Result<Pairing, Error> {
    let record = crate::admitted(host, settings, id)?;
    let sender = record.handover.source.clone();
    let listed = host.directory().await?;
    let target = match select(
        &listed,
        &sender,
        &host.registration().host_id,
        |candidate| host.paired(candidate),
    ) {
        Selection::Pair(candidate) => candidate.host_id.clone(),
        Selection::AlreadyPaired => return Ok(Pairing::Existing),
        Selection::Unavailable(reason) => return Err(Error::ReturnPairing(reason)),
    };
    let expected = fingerprint(&sender);
    let (tx, rx) = mpsc::unbounded_channel();
    let (_cancel, cancelled) = oneshot::channel();
    let (relay, key, _registration, store) = host.pairing_context();
    let deferred = &mut *directory;
    let remote = target.clone();
    let pairing = async move {
        ExecutionPairingRelay::new(relay, stream, |event| {
            crate::keep_directory(event, deferred)
        })
        .pair_controller(store, key, remote, &tx, cancelled)
        .await
    };
    let (result, ()) = tokio::join!(pairing, terminal::controller_prompts(rx, expected, console));
    let grant = result?;
    // The protocol confirmed this key by fingerprint; the stored pin must be it.
    let (_, _, _, store) = host.pairing_context();
    if store.pin(&target, &grant) != Some(&sender) {
        return Err(Error::ReturnPairing(
            "the stored pin is not the key that sent this work",
        ));
    }
    Ok(Pairing::Created)
}

#[cfg(test)]
mod tests {
    use piui_remote_host::identity::IdentityKey;
    use piui_remote_host::ids::{DeviceId, GrantId};

    use super::*;

    fn device(spki: &Spki, host: &str, online: bool, grant: bool) -> ExecutionHost {
        ExecutionHost {
            host_id: HostId::parse(host).unwrap(),
            device_id: DeviceId::parse("dev_EBESExQVFhcYGRobHB0eHw").unwrap(),
            name: "Desktop".to_owned(),
            identity_spki: spki.clone(),
            online,
            grant_id: grant.then(|| GrantId::generate().unwrap()),
        }
    }

    const DESKTOP: &str = "hst_AAECAwQFBgcICQoLDA0ODw";
    const OTHER: &str = "hst_EBESExQVFhcYGRobHB0eHw";

    fn reason(selection: Selection<'_>) -> &'static str {
        match selection {
            Selection::Unavailable(reason) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn only_the_online_device_with_the_signed_senders_key_is_paired() {
        let sender = IdentityKey::generate().unwrap();
        let stranger = IdentityKey::generate().unwrap();
        let own = HostId::parse(OTHER).unwrap();
        let never = |_: &ExecutionHost| false;
        let sender = sender.spki();

        // A look-alike under another key is never chosen.
        let listing = [device(stranger.spki(), DESKTOP, true, false)];
        assert!(reason(select(&listing, sender, &own, never)).contains("no device"));

        let listing = [
            device(stranger.spki(), OTHER, true, false),
            device(sender, DESKTOP, true, false),
        ];
        let Selection::Pair(chosen) = select(&listing, sender, &own, never) else {
            panic!("the sender's key is online and unpaired");
        };
        assert_eq!(&chosen.identity_spki, sender);

        // This host's own registration is never a pairing target.
        let itself = [device(sender, OTHER, true, false)];
        assert!(reason(select(&itself, sender, &own, never)).contains("no device"));

        // Offline, or ambiguous, is refused with its own cause.
        let offline = [device(sender, DESKTOP, false, false)];
        assert!(reason(select(&offline, sender, &own, never)).contains("offline"));
        let twice = [
            device(sender, DESKTOP, true, false),
            device(sender, "hst_ICEiIyQlJicoKSorLC0uLw", true, false),
        ];
        assert!(reason(select(&twice, sender, &own, never)).contains("two registrations"));
    }

    #[test]
    fn an_existing_pin_is_reported_and_a_grant_without_a_pin_is_refused() {
        let sender = IdentityKey::generate().unwrap();
        let sender = sender.spki();
        let own = HostId::parse(OTHER).unwrap();
        let listing = [device(sender, DESKTOP, true, true)];
        assert!(matches!(
            select(&listing, sender, &own, |_| true),
            Selection::AlreadyPaired
        ));
        // The relay lists a grant this host cannot prove: revoke, never reuse.
        assert!(reason(select(&listing, sender, &own, |_| false)).contains("revoke"));
    }

    #[test]
    fn the_fingerprint_is_the_digest_the_pairing_protocol_displays() {
        let key = IdentityKey::generate().unwrap();
        let text = fingerprint(key.spki());
        assert_eq!(text.len(), 64);
        assert!(text.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(text, format!("{:x}", Sha256::digest(key.spki().as_der())));
        let other = IdentityKey::generate().unwrap();
        assert_ne!(text, fingerprint(other.spki()));
    }
}
