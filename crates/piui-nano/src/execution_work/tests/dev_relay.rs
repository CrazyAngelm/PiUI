//! A -> B -> A through the actual development relay (`tools/nano-dev-server`
//! with `--execution-hosts`), not through `FakeNano`.
//!
//! Real here: the dev server process, the loopback OAuth redirect with PKCE
//! (a scripted consent stands in for the browser, no browser is launched),
//! `NanoAccount` for two devices, host registration, the pairing ceremony in
//! both directions, directory discovery, grant channels (TLS 1.3 pinned to the
//! pairing keys over the real SSE + POST relay), `WorkChannel` object transfer
//! and the ownership store with its signed generations.
//!
//! Optional, with `PIUI_TEST_NANO_CLI`: real Git capture on A, the real Nano
//! Harness `transfer prepare` on B and again on A, and one real Pi turn on B
//! against a local synthetic model.
//!
//! Synthetic, never a user path or credential: two generated identity keys,
//! memory credential stores, temporary directories only. The tests are
//! `#[ignore]`d because they need an installed Node:
//!
//! ```text
//! PIUI_TEST_NANO_NODE=/abs/node \
//!   cargo test -p piui-nano --lib execution_work::tests::dev_relay -- --ignored --test-threads=1
//! ```
//!
//! Add `PIUI_TEST_NANO_CLI=/abs/path/to/package/cli.js` (the verified
//! `@nanoagents/nano-harness` package) for the real harness test.

use std::io::{BufRead as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use piui_contracts::native_work::{HistoryFormat, Permission, Route};
use piui_remote_host::identity::{IdentityKey, Spki};
use piui_remote_host::ids::{DeviceId, GrantId};
use piui_remote_host::tls::PeerKeyPolicy;
use piui_remote_host::work_transfer::{
    Activation, Handover, OwnershipStore, Ready, RetryDestination, WorkId,
};
use piui_runtime::work_checkpoint::{PreparedCheckpoint, prepare_installed_checkpoint};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::fs;
use tokio::sync::{mpsc, oneshot};
use url::Url;
use zeroize::Zeroizing;

use super::git;
use crate::config::NanoConfig;
use crate::execution_hosts::{
    ChannelPurpose, ExecutionHostRelay, HostChannel, HostEventStream, HostRegistration, RelayEvent,
};
use crate::execution_pairing::{
    ControllerPairingPrompt, ExecutionPairingRelay, ExecutionPairingStore, TargetPairingPrompt,
};
use crate::execution_work::{
    IncomingWork, WorkChannel, WorkWireError, verify_checkpoint, verify_native_checkpoint,
};
use crate::net::MAX_API_BODY;
use crate::status::NanoAccountStateV1;
use crate::store::{CredentialStore, MemoryStore};
use crate::testing::wait_for;
use crate::{NanoAccount, OpenBrowser};

const NATIVE_ID: &str = "01992858-7a9b-7b51-8262-430a9956ea75";
const A_UNTRACKED: &[u8] = b"untracked note from A";
const B_UNTRACKED: &[u8] = b"untracked note from B";
const EDITED: &[u8] = b"edited on B";
const PI_REPLY: &str = "A synthetic response from the local fixture.";
const CLAUDE_ROUTE: Route = Route {
    format: HistoryFormat::ClaudeTranscriptV1,
    permission_mode: Permission::ReadOnly,
};
const STEP: Duration = Duration::from_secs(90);

#[tokio::test]
#[ignore = "set PIUI_TEST_NANO_NODE to the verified Node executable that runs the dev server"]
async fn a_b_a_over_the_dev_relay_with_synthetic_checkpoints() {
    scenario(&env_path("PIUI_TEST_NANO_NODE"), None, None).await;
}

#[tokio::test]
#[ignore = "set PIUI_TEST_NANO_NODE to the verified Node executable that runs the dev server"]
async fn a_b_a_over_the_dev_relay_with_synthetic_claude_history() {
    scenario(&env_path("PIUI_TEST_NANO_NODE"), None, Some(CLAUDE_ROUTE)).await;
}

#[tokio::test]
#[ignore = "set PIUI_TEST_NANO_NODE and PIUI_TEST_NANO_CLI (verified package cli.js); needs git"]
async fn a_b_a_over_the_dev_relay_with_the_real_nano_harness() {
    let node = env_path("PIUI_TEST_NANO_NODE");
    let cli = env_path("PIUI_TEST_NANO_CLI");
    let package: Value = serde_json::from_slice(
        &std::fs::read(cli.with_file_name("package.json")).expect("package.json beside cli.js"),
    )
    .expect("package.json");
    assert_eq!(package["name"], "@nanoagents/nano-harness");
    scenario(
        &node,
        Some(Installed {
            node: node.clone(),
            cli,
        }),
        None,
    )
    .await;
}

struct Installed {
    node: PathBuf,
    cli: PathBuf,
}

fn env_path(name: &str) -> PathBuf {
    let value = PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("set {name}")));
    assert!(value.is_absolute(), "{name} must be an absolute path");
    let canonical = std::fs::canonicalize(&value).unwrap_or_else(|_| panic!("{name} must exist"));
    assert!(canonical.is_file(), "{name} must be a file");
    canonical
}

// ---------------------------------------------------------------------------
// The server process.

/// The dev server child. It stops when this value drops or the test dies
/// (the launcher exits when its stdin closes).
struct DevServer {
    child: Child,
    _stdin: ChildStdin,
    _stdout: std::io::BufReader<ChildStdout>,
    origin: String,
}

impl DevServer {
    async fn start(node: &Path) -> Self {
        let launcher = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/nano-dev-server/test-launch-execution-hosts.mjs");
        assert!(
            launcher.is_file(),
            "the launcher script is part of the repository"
        );
        let mut child = Command::new(node)
            .arg(&launcher)
            .arg("--stdin-lifecycle")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start Node");
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let read = tokio::task::spawn_blocking(move || {
            let mut reader = std::io::BufReader::new(stdout);
            let mut line = String::new();
            reader.read_line(&mut line).map(|_| (line, reader))
        });
        let outcome = tokio::time::timeout(Duration::from_secs(30), read).await;
        let (line, reader) = match outcome {
            Ok(Ok(Ok(started))) => started,
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the dev server did not announce its origin");
            }
        };
        let announced: Value = serde_json::from_str(line.trim()).expect("one JSON line");
        let origin = announced["origin"].as_str().expect("origin").to_owned();
        assert!(
            origin.starts_with("http://127.0.0.1:"),
            "loopback only: {origin}"
        );
        Self {
            child,
            _stdin: stdin,
            _stdout: reader,
            origin,
        }
    }
}

impl Drop for DevServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------------------------
// OAuth without a browser: the same three HTTP requests a browser would make.

fn http_exchange(port: u16, request: &str) -> String {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect loopback");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    stream.write_all(request.as_bytes()).expect("write request");
    let mut answer = String::new();
    // `Connection: close`; a read error after the answer keeps what was read.
    let _ = stream.read_to_string(&mut answer);
    answer
}

fn header_value<'a>(answer: &'a str, name: &str) -> Option<&'a str> {
    answer.lines().find_map(|line| {
        line.split_once(':')
            .filter(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim())
    })
}

/// Approve the consent page of the dev server, then follow its redirect to the
/// loopback listener of the account, as the system browser would.
fn consent(authorization: &Url) {
    let port = authorization.port().expect("issuer port");
    let target = format!(
        "{}?{}",
        authorization.path(),
        authorization.query().expect("query")
    );
    let page = http_exchange(
        port,
        &format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
    );
    let transaction = page
        .split("name=\"txn\" value=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the consent page carries a transaction")
        .to_owned();
    let form = format!("txn={transaction}&decision=approve");
    let approved = http_exchange(
        port,
        &format!(
            "POST /connect/authorize HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\
             Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{form}",
            form.len()
        ),
    );
    assert!(approved.starts_with("HTTP/1.1 302"), "approval redirects");
    let callback =
        Url::parse(header_value(&approved, "location").expect("redirect")).expect("callback URL");
    let callback_port = callback.port().expect("callback port");
    let callback_target = format!(
        "{}?{}",
        callback.path(),
        callback.query().expect("callback query")
    );
    let delivered = http_exchange(
        callback_port,
        &format!(
            "GET {callback_target} HTTP/1.1\r\nHost: 127.0.0.1:{callback_port}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(
        delivered.starts_with("HTTP/1.1 200"),
        "the listener accepted the callback"
    );
}

fn scripted_consent() -> OpenBrowser {
    Box::new(|url: &Url| -> Result<(), ()> {
        let url = url.clone();
        std::thread::spawn(move || consent(&url));
        Ok(())
    })
}

async fn sign_in(origin: &str) -> NanoAccount {
    let config = NanoConfig::from_parts(Some(origin), "0.3.0").expect("loopback issuer");
    let store: Arc<dyn CredentialStore> = Arc::new(MemoryStore::new());
    let account = NanoAccount::with_store(config, None, Some(store)).expect("account");
    let started = account
        .begin_execution_host_sign_in(scripted_consent())
        .expect("begin sign-in with the execution roles");
    assert_eq!(started.state, NanoAccountStateV1::SigningIn);
    let finished = wait_for(&account, |status| {
        status.state == NanoAccountStateV1::SignedIn || status.last_error.is_some()
    })
    .await;
    assert_eq!(finished.state, NanoAccountStateV1::SignedIn, "{finished:?}");
    assert!(
        finished
            .capabilities
            .is_some_and(|caps| caps.execution_hosts)
    );
    account
}

// ---------------------------------------------------------------------------
// Two devices of one account.

struct Peer {
    label: &'static str,
    relay: ExecutionHostRelay,
    key: IdentityKey,
    registration: HostRegistration,
    device: DeviceId,
    root: PathBuf,
    events: HostEventStream,
    pairings: ExecutionPairingStore,
    _account: NanoAccount,
    _temp: tempfile::TempDir,
}

impl Peer {
    async fn start(label: &'static str, origin: &str) -> Self {
        let account = sign_in(origin).await;
        let relay = ExecutionHostRelay::new(&account, false).expect("relay");
        let key = IdentityKey::generate().expect("identity key");
        let registration = relay.register(key.spki()).await.expect("register host");
        let (issuer, device) = relay.current_pairing_device().expect("device binding");
        let temp = tempfile::tempdir().expect("private root");
        let root = std::fs::canonicalize(temp.path()).expect("canonical root");
        let pairings = ExecutionPairingStore::open(
            &root,
            &Url::parse(&issuer).expect("issuer"),
            registration.account_id.clone(),
            device.clone(),
        )
        .expect("pairing store");
        let mut events = relay.stream().await.expect("event stream");
        assert!(matches!(events.next().await, Ok(RelayEvent::Ready { .. })));
        Self {
            label,
            relay,
            key,
            registration,
            device,
            root,
            events,
            pairings,
            _account: account,
            _temp: temp,
        }
    }

    fn owner_db(&self) -> PathBuf {
        self.root.join("ownership.sqlite3")
    }

    fn owner(&self) -> OwnershipStore<'_> {
        OwnershipStore::open(&self.owner_db(), &self.key).expect("ownership store")
    }

    fn can_execute(&self, work: &WorkId) -> bool {
        self.owner().can_execute(work).expect("owner state")
    }
}

/// The next channel offer. Directory notices (`host-changed`) and closures of
/// finished channels are skipped, as the host's own dispatcher does.
async fn next_channel_open(events: &mut HostEventStream) -> RelayEvent {
    loop {
        if let event @ RelayEvent::ChannelOpen { .. } =
            events.next().await.expect("the relay stream stays live")
        {
            return event;
        }
    }
}

/// The full pairing ceremony of the application over the dev relay, with the
/// local consent of both owners scripted (wrong code first, then the right one).
async fn pair(controller: &mut Peer, target: &mut Peer) -> GrantId {
    let target_host = target.registration.host_id.clone();
    let fingerprint = format!("{:x}", Sha256::digest(target.key.spki().as_der()));
    let (controller_prompts, mut controller_ui) = mpsc::unbounded_channel();
    let (target_prompts, mut target_ui) = mpsc::unbounded_channel();
    let (_keep_controller, controller_cancelled) = oneshot::channel::<()>();
    let (_keep_target, target_cancelled) = oneshot::channel::<()>();
    let (c_relay, c_key, c_events, c_pairings) = (
        &controller.relay,
        &controller.key,
        &mut controller.events,
        &mut controller.pairings,
    );
    let (t_relay, t_key, t_events, t_pairings, t_registration) = (
        &target.relay,
        &target.key,
        &mut target.events,
        &mut target.pairings,
        &target.registration,
    );
    let controller_run = async move {
        let mut paired = ExecutionPairingRelay::new(c_relay, c_events, |_| {});
        paired
            .pair_controller(
                c_pairings,
                c_key,
                target_host,
                &controller_prompts,
                controller_cancelled,
            )
            .await
    };
    let target_run = async move {
        let offer = next_channel_open(t_events).await;
        let mut paired = ExecutionPairingRelay::new(t_relay, t_events, |_| {});
        paired
            .pair_target(
                t_pairings,
                t_key,
                t_registration,
                offer,
                &target_prompts,
                target_cancelled,
            )
            .await
    };
    let owners = async {
        let Some(ControllerPairingPrompt::ShowCode(code)) = controller_ui.recv().await else {
            panic!("the code is displayed on the controller");
        };
        let Some(TargetPairingPrompt::EnterCode { answer }) = target_ui.recv().await else {
            panic!("the code is typed on the target");
        };
        assert!(answer.send(Zeroizing::new("123".to_owned())).is_ok());
        assert!(matches!(
            target_ui.recv().await,
            Some(TargetPairingPrompt::InvalidCode)
        ));
        let Some(TargetPairingPrompt::EnterCode { answer }) = target_ui.recv().await else {
            panic!("a malformed code can be corrected");
        };
        assert!(answer.send(Zeroizing::new(code.to_string())).is_ok());
        assert!(matches!(
            target_ui.recv().await,
            Some(TargetPairingPrompt::CodeMatched)
        ));
        let Some(ControllerPairingPrompt::ConfirmTarget {
            fingerprint: shown,
            answer,
        }) = controller_ui.recv().await
        else {
            panic!("the controller owner confirms separately");
        };
        assert_eq!(shown, fingerprint);
        assert!(answer.send(true).is_ok());
    };
    let (paired_controller, paired_target, ()) = tokio::time::timeout(STEP, async {
        tokio::join!(controller_run, target_run, owners)
    })
    .await
    .expect("pairing settles");
    let grant = paired_controller.expect("controller paired");
    let record = paired_target.expect("target paired");
    assert_eq!(record.grant_id, grant);
    // Only the local records carry trust.
    assert_eq!(
        controller
            .pairings
            .pin(&target.registration.host_id, &grant),
        Some(target.key.spki())
    );
    assert_eq!(
        target
            .pairings
            .grant(&grant)
            .map(|record| &record.controller_spki),
        Some(controller.key.spki())
    );
    assert_eq!(record.controller_device_id, controller.device);
    grant
}

// ---------------------------------------------------------------------------
// One transfer over a grant channel.

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ack {
    Confirm,
    /// The target accepts, then drops the channel before it says Active.
    Lose,
}

struct Pushed {
    ready: Option<Ready>,
    release: Result<(), WorkWireError>,
}

struct Pulled {
    stage: PathBuf,
    activation: Activation,
    prepared: Option<PreparedCheckpoint>,
}

/// The controller: finds the target in the relay directory, opens its grant
/// channel pinned to the local pairing record, then stages and releases.
async fn push(
    src: &mut Peer,
    dst_key: &Spki,
    offer: &Handover,
    staging: &Path,
    native: Option<Route>,
) -> Pushed {
    let relay = &src.relay;
    let key = &src.key;
    let events = &mut src.events;
    let hosts = relay.list().await.expect("directory");
    let mut matching = hosts.iter().filter(|host| &host.identity_spki == dst_key);
    let host = matching.next().expect("the target is in the directory");
    assert!(
        matching.next().is_none(),
        "one directory entry for this key"
    );
    assert!(host.online);
    let grant = host
        .grant_id
        .clone()
        .expect("the directory names this controller's grant");
    let pin = src
        .pairings
        .pin(&host.host_id, &grant)
        .expect("a local pin")
        .clone();
    assert_eq!(&pin, dst_key);
    verify_staged_format(staging, &offer.manifest_sha256, native).await;
    let mut owner = OwnershipStore::open(&src.root.join("ownership.sqlite3"), key).expect("owner");
    owner
        .remember_destination(
            offer,
            dst_key,
            &RetryDestination {
                host: host.host_id.clone(),
                grant: grant.clone(),
            },
        )
        .expect("remember the destination");
    let id = relay
        .open_channel(
            &host.host_id,
            ChannelPurpose::Grant {
                grant_id: grant.clone(),
            },
        )
        .await
        .expect("open grant channel");
    let mut connection =
        HostChannel::controller(id, key, PeerKeyPolicy::Pinned(pin)).expect("channel");
    connection
        .wait_for_handshake(relay, events, &mut |_| {})
        .await
        .expect("pinned handshake");
    let mut ignored = |_: RelayEvent| {};
    let mut channel =
        WorkChannel::new(connection, relay, events, grant, &mut ignored).expect("work channel");
    if let Some(route) = native {
        channel
            .probe_native(route)
            .await
            .expect("approved Claude route");
    }
    let ready = match channel.stage_on_peer(&mut owner, offer, staging).await {
        Ok(ready) => ready,
        Err(error) => {
            let _ = channel.close().await;
            return Pushed {
                ready: None,
                release: Err(error),
            };
        }
    };
    let release = channel.release_after_stop(&mut owner, offer, &ready).await;
    let _ = channel.close().await;
    Pushed {
        ready: Some(ready),
        release,
    }
}

/// The target: admits the channel only for an active local grant of exactly
/// that controller, receives the objects, optionally prepares them with the
/// real harness, accepts, and then confirms (or loses) the activation.
async fn pull(
    dst: &mut Peer,
    src_key: &Spki,
    offer: &Handover,
    manifest: &[u8],
    ack: Ack,
    installed: Option<&Installed>,
    native: Option<Route>,
) -> Pulled {
    let relay = &dst.relay;
    let key = &dst.key;
    let events = &mut dst.events;
    let RelayEvent::ChannelOpen {
        channel_id,
        host_id,
        controller_device_id,
        purpose: ChannelPurpose::Grant { grant_id },
    } = next_channel_open(events).await
    else {
        panic!("a grant channel");
    };
    let grant = dst
        .pairings
        .grant(&grant_id)
        .expect("an active local grant")
        .clone();
    assert_eq!(host_id, dst.registration.host_id);
    assert_eq!(grant.host_id, host_id);
    assert_eq!(grant.controller_device_id, controller_device_id);
    assert_eq!(&grant.controller_spki, src_key);
    let mut connection = HostChannel::target(
        channel_id,
        key,
        PeerKeyPolicy::Pinned(grant.controller_spki.clone()),
    )
    .expect("channel");
    connection
        .wait_for_handshake(relay, events, &mut |_| {})
        .await
        .expect("pinned handshake");
    let mut ignored = |_: RelayEvent| {};
    let mut channel =
        WorkChannel::new(connection, relay, events, grant_id, &mut ignored).expect("work channel");
    let mut owner = OwnershipStore::open(&dst.root.join("ownership.sqlite3"), key).expect("owner");
    let IncomingWork::Offer(incoming) = channel
        .receive_offer_with_native(
            &mut owner,
            false,
            |route| async move { native == Some(route) },
        )
        .await
        .expect("offer")
    else {
        panic!("an offer");
    };
    assert_eq!(incoming.handover(), offer);
    let stage = channel
        .receive_checkpoint(&incoming, &dst.root)
        .await
        .expect("objects");
    assert_eq!(
        fs::read(stage.join("manifest.json"))
            .await
            .expect("manifest"),
        manifest
    );
    verify_staged_format(&stage, &offer.manifest_sha256, native).await;
    let prepared = match installed {
        Some(installed) => Some(
            prepare_installed_checkpoint(
                &installed.node,
                &installed.cli,
                &dst.root,
                &offer.id.text(),
                offer.manifest_sha256,
            )
            .await
            .expect("the real Nano Harness prepares the checkpoint"),
        ),
        None => None,
    };
    let activation = channel
        .accept_from_peer(&mut owner, &incoming, offer.manifest_sha256)
        .await
        .expect("accept");
    assert!(owner.owns_received(offer).expect("owner state"));
    match ack {
        Ack::Confirm => channel
            .acknowledge_active(&mut owner, &incoming)
            .await
            .expect("active"),
        Ack::Lose => channel
            .close()
            .await
            .expect("drop the channel before Active"),
    }
    Pulled {
        stage,
        activation,
        prepared,
    }
}

async fn transfer(
    src: &mut Peer,
    dst: &mut Peer,
    offer: &Handover,
    staging: &Path,
    ack: Ack,
    installed: Option<&Installed>,
    native: Option<Route>,
) -> (Pushed, Pulled) {
    assert_eq!(offer.source, *src.key.spki());
    assert_eq!(offer.target, *dst.key.spki());
    let (from, to) = (src.label, dst.label);
    let dst_key = dst.key.spki().clone();
    let src_key = src.key.spki().clone();
    let manifest = fs::read(staging.join("manifest.json"))
        .await
        .expect("sealed manifest");
    tokio::time::timeout(STEP, async {
        tokio::join!(
            push(src, &dst_key, offer, staging, native),
            pull(dst, &src_key, offer, &manifest, ack, installed, native)
        )
    })
    .await
    .unwrap_or_else(|_| panic!("the {from} -> {to} transfer settles"))
}

// ---------------------------------------------------------------------------
// Checkpoints.

fn native_history(cwd: &Path, reply: Option<&str>) -> String {
    let timestamp = "2026-01-01T00:00:00.000Z";
    let mut text = format!(
        "{}\n{}\n",
        json!({ "type": "session", "version": 3, "id": NATIVE_ID, "timestamp": timestamp, "cwd": cwd }),
        json!({
            "type": "message", "id": "deaf1000", "parentId": null, "timestamp": timestamp,
            "message": {"role": "user", "timestamp": 1767225600000u64,
                "content": [{"type": "text", "text": "Continue this work."}]}
        })
    );
    if let Some(reply) = reply {
        text.push_str(&format!(
            "{}\n",
            json!({
                "type": "message", "id": "cafe2000", "parentId": "deaf1000", "timestamp": timestamp,
                "message": {"role": "assistant", "timestamp": 1767225601000u64,
                    "content": [{"type": "text", "text": reply}]}
            })
        ));
    }
    text
}

struct Parts {
    history: Vec<u8>,
    file: Vec<u8>,
    report: Vec<u8>,
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

async fn verify_staged_format(path: &Path, digest: &[u8; 32], native: Option<Route>) {
    if let Some(route) = native {
        assert_eq!(
            verify_native_checkpoint(path, digest)
                .await
                .expect("native checkpoint"),
            route
        );
    } else {
        verify_checkpoint(path, digest)
            .await
            .expect("Pi checkpoint");
    }
}

fn claude_history(cwd: &Path, include_reply: bool) -> Vec<u8> {
    let prompt = json!({"type":"user", "sessionId":NATIVE_ID, "cwd":cwd, "message":{"role":"user", "content":"Continue this work."}});
    let mut text = format!("{prompt}\n");
    if include_reply {
        let reply = json!({"type":"assistant", "sessionId":NATIVE_ID, "message":{"role":"assistant", "content":[{"type":"text", "text": PI_REPLY}]}});
        text.push_str(&format!("{reply}\n"));
    }
    text.into_bytes()
}

/// A sealed checkpoint without Git. Only the relay and ownership are exercised.
async fn write_synthetic(staging: &Path, parts: &Parts, native: Option<Route>) -> Vec<u8> {
    let describe = |bytes: &[u8]| json!({ "sha256": hash(bytes), "size": bytes.len() });
    let mut file = describe(&parts.file);
    file["path"] = json!("project/file.txt");
    let mut attachment = describe(&parts.report);
    attachment["id"] = json!("report");
    attachment["path"] = json!("report.bin");
    let mut manifest = json!({
        "version": 1, "nativeId": NATIVE_ID, "checkpoint": describe(&parts.history),
        "files": [file], "attachments": [attachment],
    });
    if let Some(route) = native {
        assert_eq!(route, CLAUDE_ROUTE);
        manifest["version"] = json!(4);
        manifest["permissionMode"] = json!(route.permission_mode);
        manifest["native"] = json!({ "format": route.format, "version": "2.1.332" });
    }
    let manifest = serde_json::to_vec(&manifest).expect("manifest");
    fs::create_dir(staging.join("objects"))
        .await
        .expect("objects");
    for bytes in [&parts.history, &parts.file, &parts.report] {
        fs::write(staging.join("objects").join(hash(bytes)), bytes)
            .await
            .expect("object");
    }
    fs::write(staging.join("manifest.json"), &manifest)
        .await
        .expect("manifest");
    manifest
}

fn assert_git_state(project: &Path, head: &str, worktree: &[u8], untracked: &[(&str, &[u8])]) {
    assert_eq!(
        String::from_utf8(git(project, &["rev-parse", "HEAD"]))
            .expect("utf8")
            .trim(),
        head
    );
    assert_eq!(
        git(project, &["symbolic-ref", "HEAD"]),
        b"refs/heads/private-branch\n"
    );
    assert_eq!(git(project, &["show", ":file.txt"]), b"index");
    assert_eq!(git(project, &["ls-files"]), b"file.txt\n");
    assert_eq!(
        std::fs::read(project.join("file.txt")).expect("tracked file"),
        worktree
    );
    let others = String::from_utf8(git(
        project,
        &["ls-files", "--others", "--exclude-standard"],
    ))
    .expect("utf8");
    for (name, bytes) in untracked {
        assert!(
            others.lines().any(|line| line == *name),
            "{name} stays untracked"
        );
        assert_eq!(
            std::fs::read(project.join(name)).expect("untracked file"),
            *bytes
        );
    }
}

/// Real Git on A: a private branch, an unpublished commit, a staged and a
/// differing working copy, and an untracked file. Returns the exact HEAD.
async fn capture_origin(workspace: &Path, staging: &Path, report: &[u8]) -> String {
    use piui_runtime::git::GitRunner;
    use piui_runtime::work_checkpoint::{AttachmentSource, capture_git_work};

    let project = workspace.join("project");
    let hooks = workspace.join("hooks");
    fs::create_dir(&project).await.expect("project");
    fs::create_dir(&hooks).await.expect("hooks");
    git(&project, &["init", "-b", "private-branch"]);
    fs::write(project.join("file.txt"), b"committed")
        .await
        .expect("file");
    git(&project, &["add", "file.txt"]);
    git(&project, &["commit", "-m", "Unpublished initial commit"]);
    fs::write(project.join("file.txt"), b"index")
        .await
        .expect("file");
    git(&project, &["add", "file.txt"]);
    fs::write(project.join("file.txt"), b"worktree")
        .await
        .expect("file");
    fs::write(project.join("notes.txt"), A_UNTRACKED)
        .await
        .expect("untracked");
    let history = workspace.join("session.jsonl");
    fs::write(&history, native_history(&project, None))
        .await
        .expect("history");
    let report_path = workspace.join("report.bin");
    fs::write(&report_path, report).await.expect("report");
    let sources = [AttachmentSource {
        id: "report",
        path: "report.bin",
        source: &report_path,
    }];
    capture_git_work(
        &GitRunner::resolve(hooks).expect("git"),
        &project,
        NATIVE_ID,
        &history,
        &sources,
        staging,
    )
    .await
    .expect("capture on A");
    let head = String::from_utf8(git(&project, &["rev-parse", "HEAD"]))
        .expect("utf8")
        .trim()
        .to_owned();
    assert_git_state(&project, &head, b"worktree", &[("notes.txt", A_UNTRACKED)]);
    head
}

/// B's final checkpoint from its restored project and native history.
async fn capture_return(root: &Path, staging: &Path, prepared: &PreparedCheckpoint) {
    use piui_runtime::git::GitRunner;
    use piui_runtime::work_checkpoint::{AttachmentSource, capture_git_work};

    let hooks = root.join("git-hooks");
    fs::create_dir_all(&hooks).await.expect("hooks");
    assert_eq!(prepared.attachments.len(), 1);
    assert_eq!(prepared.attachments[0].id, "report");
    let sources = [AttachmentSource {
        id: "report",
        path: "report.bin",
        source: &prepared.attachments[0].path,
    }];
    capture_git_work(
        &GitRunner::resolve(hooks).expect("git"),
        &prepared.project_path,
        &prepared.native_id,
        &prepared.native_path,
        &sources,
        staging,
    )
    .await
    .expect("capture on B");
}

// ---------------------------------------------------------------------------
// One real Pi turn on B, against a local synthetic model.

async fn pi_turn(installed: &Installed, root: &Path, prepared: &PreparedCheckpoint) {
    use crate::agent_dir::prepare_pi_bundled_assets;
    use piui_runtime::nano::{NANO_BUNDLED_ASSETS, NANO_GUARD_EXTENSION_SOURCE};
    use piui_runtime::workspace_runtime::{
        BlockKind, BlockStatus, HarnessKind, NanoRelayKey, NanoRuntimeLaunch, NativeEvent,
        NativeRuntime, NativeRuntimeConfig, PermissionMode, PromptMode, SessionStatus, TurnOutcome,
        WorkspaceModel,
    };

    let builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        let mut builder = builder;
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
    };
    let agent_dir = root.join("agent");
    builder.create(&agent_dir).expect("private agent directory");
    let mode: crate::NanoModeV1 = serde_json::from_value(json!({
        "id": "auto", "name": "Auto", "tier": "mixed", "available": true, "input": ["text"], "reasoning": false,
    }))
    .expect("local entitlement fixture");
    let model = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("model port");
    let model_url = format!("http://{}/v1", model.local_addr().expect("model address"));
    let gateway = tokio::spawn(answer_model(model));
    let agent =
        crate::prepare_pi_agent_dir(&agent_dir, &model_url, &[mode], NANO_GUARD_EXTENSION_SOURCE)
            .expect("agent directory");
    prepare_pi_bundled_assets(&agent_dir, NANO_BUNDLED_ASSETS).expect("bundled assets");
    let config = NativeRuntimeConfig {
        harness: HarnessKind::Nano,
        cwd: prepared.project_path.clone(),
        session_dir: prepared
            .native_path
            .parent()
            .expect("session directory")
            .to_owned(),
        native_id: Some(prepared.native_id.clone()),
        native_path: Some(prepared.native_path.clone()),
        fork: None,
        title: None,
        model: Some(WorkspaceModel {
            id: "auto".into(),
            provider: Some("nano".into()),
            name: "Auto".into(),
            thinking_levels: None,
        }),
        thinking_level: None,
        instructions: None,
        base_instructions: None,
        service_tier: None,
        resource_rules: None,
        permission_mode: PermissionMode::ReadOnly,
        network_access: false,
        allowed_tools: None,
        native_subagents: None,
        background_tasks: None,
        daemon_socket: None,
        package_root: None,
        agent_dir: None,
        kernel_python: None,
        coordination: false,
        plugin_mcp_servers: Vec::new(),
        host_tools: Vec::new(),
        nano: Some(NanoRuntimeLaunch {
            agent_dir,
            bundle_cache_dir: root.to_owned(),
            guard_extension: Some(agent.guard_path),
            relay_key: NanoRelayKey::new("synthetic-nano-credential"),
        }),
    };
    let (runtime, mut events) =
        NativeRuntime::spawn_installed_nano(config, &installed.node, &installed.cli)
            .await
            .expect("the pinned Nano Harness starts");
    let mut confirmed = false;
    while let Some(event) = events.try_recv() {
        match event {
            NativeEvent::Binding {
                native_id,
                native_path,
            } => {
                let same = native_path
                    .and_then(|path| std::fs::canonicalize(path).ok())
                    .is_some_and(|path| path == prepared.native_path);
                assert!(
                    native_id == prepared.native_id && same,
                    "the restored identity and file"
                );
                confirmed = true;
            }
            NativeEvent::Status {
                status: SessionStatus::Failed | SessionStatus::Closed,
            } => panic!("native startup failed"),
            _ => {}
        }
    }
    assert!(
        confirmed,
        "the native session bound the exact restored file"
    );
    let prompt = "Continue on device B and summarize the report.";
    events
        .buffer_while(runtime.prompt(prompt.to_owned(), PromptMode::Prompt))
        .await
        .expect("prompt");
    let mut answered = false;
    loop {
        match events.recv().await.expect("the native turn stays readable") {
            NativeEvent::Block { block }
                if block.kind == BlockKind::Assistant && block.status == BlockStatus::Complete =>
            {
                answered |= block.text.as_deref() == Some(PI_REPLY);
            }
            NativeEvent::TurnCompleted { outcome } => {
                assert_eq!(outcome, TurnOutcome::Succeeded);
                break;
            }
            NativeEvent::Status {
                status: SessionStatus::Failed | SessionStatus::Closed,
            } => panic!("the native turn did not run"),
            _ => {}
        }
    }
    assert!(answered);
    let seen = gateway.await.expect("model task").to_string();
    // The model saw A's history, which crossed the relay, and B's new prompt.
    assert!(seen.contains("Continue this work."));
    assert!(seen.contains(prompt));
    runtime
        .terminate()
        .await
        .expect("stop Pi before the checkpoint");
}

async fn answer_model(server: tokio::net::TcpListener) -> Value {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

    let (socket, _) = server.accept().await.expect("model request");
    let mut socket = BufReader::new(socket);
    let mut request = String::new();
    socket.read_line(&mut request).await.expect("request line");
    assert!(request.starts_with("POST /v1/chat/completions HTTP/"));
    let mut content_length = None;
    loop {
        let mut line = String::new();
        assert!(socket.read_line(&mut line).await.expect("header") > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = size.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; content_length.expect("request body")];
    socket.read_exact(&mut body).await.expect("body");
    let first = json!({"id":"fixture", "object":"chat.completion.chunk", "created":1, "model":"auto",
        "choices":[{"index":0,"delta":{"role":"assistant", "content": PI_REPLY},"finish_reason":null}]});
    let finish = json!({"id":"fixture", "object":"chat.completion.chunk", "created":1, "model":"auto",
        "choices":[{"index":0,"delta":{},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":2,"completion_tokens":2,"total_tokens":4}});
    let reply = format!("data: {first}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    );
    socket
        .get_mut()
        .write_all(response.as_bytes())
        .await
        .expect("answer");
    serde_json::from_slice(&body).expect("request JSON")
}

// ---------------------------------------------------------------------------
// The scenario.

fn digest_of(manifest: &[u8]) -> [u8; 32] {
    Sha256::digest(manifest).into()
}

async fn scenario(node: &Path, installed: Option<Installed>, native: Option<Route>) {
    let server = DevServer::start(node).await;
    let mut a = Peer::start("A", &server.origin).await;
    let mut b = Peer::start("B", &server.origin).await;
    assert_eq!(
        a.registration.account_id, b.registration.account_id,
        "one account, two devices"
    );
    assert_ne!(a.registration.host_id, b.registration.host_id);
    assert_ne!(a.device, b.device);
    let (a_spki, b_spki) = (a.key.spki().clone(), b.key.spki().clone());

    // Explicit trust in both directions through the real ceremony; discovery
    // alone grants nothing, and a grant is for exactly one controller.
    let a_controls_b = pair(&mut a, &mut b).await;
    let b_controls_a = pair(&mut b, &mut a).await;
    assert_ne!(a_controls_b, b_controls_a);
    let directory = a.relay.list().await.expect("directory");
    let seen_b = directory
        .iter()
        .find(|host| host.identity_spki == b_spki)
        .expect("B is discoverable");
    assert_eq!(seen_b.host_id, b.registration.host_id);
    assert_eq!(seen_b.grant_id.as_ref(), Some(&a_controls_b));
    assert!(seen_b.online);
    assert!(
        directory
            .iter()
            .find(|host| host.identity_spki == a_spki)
            .is_some_and(|host| host.grant_id.is_none()),
        "A holds no grant on itself"
    );

    // ---- Turn 1 on A: a sealed checkpoint, then A's workspace is gone.
    let unit = b"fixture attachment bytes. ";
    let report = unit.repeat(MAX_API_BODY / unit.len() + 1);
    let report_hash = hash(&report);
    let work = a.owner().create_work().expect("work");
    let stage0 = a.root.join("outbox-0");
    std::fs::create_dir(&stage0).expect("outbox");
    let workspace = tempfile::tempdir().expect("A's source workspace");
    let workspace_path = std::fs::canonicalize(workspace.path()).expect("workspace path");
    let (head, manifest0) = if installed.is_some() {
        let head = capture_origin(&workspace_path, &stage0, &report).await;
        (
            Some(head),
            std::fs::read(stage0.join("manifest.json")).expect("manifest"),
        )
    } else {
        let parts = Parts {
            history: if native.is_some() {
                claude_history(&workspace_path, false)
            } else {
                native_history(&workspace_path, None).into_bytes()
            },
            file: b"worktree".to_vec(),
            report: report.clone(),
        };
        (None, write_synthetic(&stage0, &parts, native).await)
    };
    // Only this test's own directory goes; nothing else is touched.
    workspace
        .close()
        .expect("remove the test-created source directory");
    assert!(
        !workspace_path.exists(),
        "the source workspace no longer exists"
    );
    let digest0 = digest_of(&manifest0);
    let offer0 = a.owner().offer(&work, &b_spki, digest0).expect("offer");
    assert_eq!(offer0.generation, 0);
    assert!(
        !a.can_execute(&work) && !b.can_execute(&work),
        "fenced while in flight"
    );

    // ---- Leg 1, lost acknowledgement: B owns, A cannot know.
    let (sent, received) = transfer(
        &mut a,
        &mut b,
        &offer0,
        &stage0,
        Ack::Lose,
        installed.as_ref(),
        native,
    )
    .await;
    assert!(sent.release.is_err(), "A never saw Active");
    assert_eq!(received.activation, Activation::Accepted);
    assert!(!a.can_execute(&work), "A stays fenced");
    assert!(
        b.owner().owns_received(&offer0).expect("owner state"),
        "B owns generation 0's work"
    );
    assert!(b.can_execute(&work));
    let retry = RetryDestination {
        host: b.registration.host_id.clone(),
        grant: a_controls_b.clone(),
    };
    let lost = OwnershipStore::recover_generation_at(&a.owner_db(), &a_spki, &work, 0)
        .expect("recovery")
        .expect("this exact sent offer");
    assert!(!lost.activated);
    assert_eq!(lost.destination.as_ref(), Some(&retry));
    assert!(
        a.owner().ownership_history(&offer0).is_ok(),
        "the sent offer is still replayable"
    );
    let prepared_b = received.prepared;
    let object = received.stage.join("objects").join(&report_hash);
    let before = std::fs::metadata(&object)
        .expect("received object")
        .modified()
        .expect("mtime");

    // ---- Replay of the same signed offer: no second owner, nothing re-sent.
    let again = a
        .owner()
        .offer(&work, &b_spki, digest0)
        .expect("same offer");
    assert_eq!(again, offer0);
    let (sent, replayed) =
        transfer(&mut a, &mut b, &offer0, &stage0, Ack::Confirm, None, native).await;
    sent.release.expect("the replay settles the release");
    assert_eq!(replayed.activation, Activation::AlreadyAccepted);
    assert_eq!(replayed.stage, received.stage);
    assert_eq!(
        std::fs::metadata(&object)
            .expect("object")
            .modified()
            .expect("mtime"),
        before,
        "a received object is not written again"
    );
    let recovered = OwnershipStore::recover_generation_at(&a.owner_db(), &a_spki, &work, 0)
        .expect("recovery")
        .expect("sent offer");
    assert!(recovered.activated);
    assert!(!a.can_execute(&work) && b.can_execute(&work));
    // The old signed release, kept while A is still `Sent`, to try later.
    let released0 = a
        .owner()
        .release_after_stop(&offer0, &sent.ready.expect("ready"))
        .expect("the same release");

    // ---- Turn 2 on B (a different device and path than A's removed workspace).
    let stage1 = b.root.join("outbox-1");
    std::fs::create_dir(&stage1).expect("outbox");
    let manifest1 = if let Some(installed) = &installed {
        let prepared = prepared_b
            .as_ref()
            .expect("B prepared the checkpoint with the harness");
        assert_ne!(prepared.project_path, workspace_path.join("project"));
        let head = head.as_deref().expect("A's HEAD");
        assert_git_state(
            &prepared.project_path,
            head,
            b"worktree",
            &[("notes.txt", A_UNTRACKED)],
        );
        assert_eq!(
            std::fs::read(&prepared.attachments[0].path).expect("attachment"),
            report
        );
        assert!(
            std::fs::read_to_string(&prepared.native_path)
                .expect("history")
                .contains("Continue this work.")
        );
        pi_turn(installed, &b.root, prepared).await;
        std::fs::write(prepared.project_path.join("file.txt"), EDITED).expect("edit");
        std::fs::write(prepared.project_path.join("b-only.txt"), B_UNTRACKED).expect("new file");
        capture_return(&b.root, &stage1, prepared).await;
        std::fs::read(stage1.join("manifest.json")).expect("manifest")
    } else {
        let parts = Parts {
            history: if native.is_some() {
                claude_history(&workspace_path, true)
            } else {
                native_history(&b.root, Some(PI_REPLY)).into_bytes()
            },
            file: EDITED.to_vec(),
            report: report.clone(),
        };
        write_synthetic(&stage1, &parts, native).await
    };
    let digest1 = digest_of(&manifest1);
    let offer1 = b
        .owner()
        .offer(&work, &a_spki, digest1)
        .expect("return offer");
    assert_eq!(offer1.generation, 1, "a new ownership sequence");
    assert_eq!(offer1.work_id, offer0.work_id);
    assert_ne!(offer1.id, offer0.id);
    assert_eq!(offer1.source, b_spki);
    assert_eq!(offer1.target, a_spki);
    assert!(
        !a.can_execute(&work) && !b.can_execute(&work),
        "B is fenced while it returns the work"
    );

    // ---- Leg 2: B returns the edit over B's own grant on A. The signed
    // lineage carries A's earlier release.
    let (sent, back) = transfer(
        &mut b,
        &mut a,
        &offer1,
        &stage1,
        Ack::Confirm,
        installed.as_ref(),
        native,
    )
    .await;
    sent.release.expect("B saw Active");
    assert_eq!(back.activation, Activation::Accepted);
    assert_eq!(
        std::fs::read(back.stage.join("objects").join(&report_hash)).expect("attachment object"),
        report
    );
    assert_eq!(
        std::fs::read(back.stage.join("manifest.json")).expect("manifest"),
        manifest1
    );
    match &installed {
        Some(_) => {
            let prepared = back
                .prepared
                .as_ref()
                .expect("A prepared the returned checkpoint");
            let head = head.as_deref().expect("A's HEAD");
            // The exact HEAD and index survive both hops; the working copy
            // and the untracked set carry B's edit.
            assert_git_state(
                &prepared.project_path,
                head,
                EDITED,
                &[("notes.txt", A_UNTRACKED), ("b-only.txt", B_UNTRACKED)],
            );
            assert_eq!(
                std::fs::read(&prepared.attachments[0].path).expect("attachment"),
                report
            );
            let history = std::fs::read_to_string(&prepared.native_path).expect("history");
            assert!(history.contains("Continue this work."));
            assert!(history.contains(PI_REPLY), "Pi's turn on B came back");
        }
        None => {
            let parts_edited = hash(EDITED);
            assert_eq!(
                std::fs::read(back.stage.join("objects").join(parts_edited)).expect("edited file"),
                EDITED
            );
            if native.is_some() {
                for (stage, expected) in [
                    (&received.stage, claude_history(&workspace_path, false)),
                    (&back.stage, claude_history(&workspace_path, true)),
                ] {
                    assert_eq!(
                        std::fs::read(stage.join("objects").join(hash(&expected)))
                            .expect("Claude history"),
                        expected
                    );
                }
            }
        }
    }

    // ---- One owner, a new sequence, and every old generation is refused.
    assert!(a.can_execute(&work), "A owns the returned work");
    assert!(!b.can_execute(&work), "B no longer does");
    assert!(a.owner().owns_received(&offer1).expect("owner state"));
    assert!(
        !a.owner().owns_received(&offer0).expect("owner state"),
        "generation 0 is no longer A's"
    );
    assert!(
        !b.owner().owns_received(&offer0).expect("owner state"),
        "B's old receipt is superseded"
    );
    assert!(!b.owner().owns_received(&offer1).expect("owner state"));
    assert!(!OwnershipStore::owns_received_at(&b.owner_db(), &b_spki, &offer0).expect("read-only"));
    assert!(OwnershipStore::owns_received_at(&a.owner_db(), &a_spki, &offer1).expect("read-only"));
    for (generation, expected) in [(0, false), (1, false), (2, true)] {
        assert_eq!(
            OwnershipStore::can_execute_generation_at(&a.owner_db(), &a_spki, &work, generation)
                .expect("read-only"),
            expected,
            "A at generation {generation}"
        );
    }
    let returned = OwnershipStore::recover_generation_at(&b.owner_db(), &b_spki, &work, 1)
        .expect("recovery")
        .expect("B's sent offer");
    assert!(returned.activated);
    // A signed old release cannot reactivate anything, in either direction.
    assert!(b.owner().accept(&released0, &a_spki).is_err());
    assert!(a.owner().accept(&released0, &a_spki).is_err());
    // An old offer can neither be sent again nor staged on the target again.
    assert!(a.owner().ownership_history(&offer0).is_err());
    assert!(b.owner().prepare(&offer0, &a_spki, digest0, &[]).is_err());
    assert!(
        OwnershipStore::recover_generation_at(&a.owner_db(), &a_spki, &work, 0)
            .expect("recovery")
            .is_none(),
        "A's generation 0 is history, not an outgoing offer"
    );
}
