//! Opt-in background receiving of Nano work on a signed-in Desktop.
//!
//! The person turns it on locally; nothing else can. While it is on, signed
//! in and outside safe mode, the host listens for work from an already paired
//! device through the same relay stream, pinned channel, ownership store and
//! preparation steps as the visible Receive work dialog. Signed out, in safe
//! mode or switched off, it makes no network request at all.
//!
//! Nothing a peer says starts anything. The first offer of a work item from a
//! device that has no standing decision for it is put to the person in a native
//! Yes/No question that names the device. Only Yes lets any file of that
//! offer be written, and Yes also saves a decision for exactly that pair of
//! devices and that work item, so its later returns do not ask again. The
//! question is put before the project folder exists, so Yes names the work and
//! the pair, not a path. Trust is given only to the folder the verified
//! preparation actually produced, after preparation and before the source
//! yields ownership; a decision revoked meanwhile gives none. Turning the
//! option off forgets every saved decision. A refusal is remembered for that
//! pair and work item only until the account status or the switch changes. No
//! timer decides anything. Pairing needs the visible dialog and is ignored here.
//!
//! The visible commands keep priority: they ask the listener to give up the
//! single relay stream the execution host allows per device, and it listens
//! again afterwards.

use std::collections::HashSet;
use std::fs;
use std::future::Future;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use piui_nano::connected_host::ConnectedExecutionHost;
use piui_nano::execution_hosts::{ChannelPurpose, RelayEvent};
use piui_nano::execution_work::{IncomingWork, WorkChannel};
use piui_remote_host::identity::Spki;
use piui_remote_host::work_transfer::Handover;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{Mutex as AsyncMutex, Notify, watch};

use crate::state::HostState;
use crate::workspace_api::{event_publisher, work_transfer::IncomingNanoWork};

use super::NanoHost;
use super::connected_work::{ConnectedWorkError, connect};

const FILE: &str = "nano-background-receive-v1.json";
const MAIN_WINDOW: &str = "main";
const BACKGROUND_EVENT: &str = "piui://nano-execution-background-v1";
/// How long a visible command waits for the listener to give up the stream.
pub(super) const YIELD_WAIT: Duration = Duration::from_secs(5);
const MAX_SCOPES: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    /// `Spki::to_text` of the sending device.
    peer: String,
    /// `Spki::to_text` of the receiving device. A decision saved without it
    /// (older file) never matches and is asked again.
    #[serde(default)]
    target: String,
    /// The serialized logical work identity.
    work: String,
}

impl Scope {
    fn of(offer: &Handover) -> Option<Self> {
        Some(Self {
            peer: offer.source.to_text(),
            target: offer.target.to_text(),
            work: serde_json::to_string(&offer.work_id).ok()?,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Stored {
    version: u8,
    #[serde(default)]
    enabled: bool,
    /// `ru` for Russian wording of the native question; anything else is English.
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    allowed: Vec<Scope>,
}

/// The person's local choice and the decisions made under it. A missing,
/// damaged or unknown file means switched off with no decision.
struct Policy {
    path: PathBuf,
    stored: Mutex<Stored>,
}

impl Policy {
    fn open(app_data_dir: &Path) -> Self {
        let path = app_data_dir.join(FILE);
        let stored = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok())
            .filter(|stored| stored.version == 1)
            .unwrap_or_default();
        Self {
            path,
            stored: Mutex::new(stored),
        }
    }

    fn read(&self) -> Stored {
        self.stored
            .lock()
            .map(|stored| stored.clone())
            .unwrap_or_default()
    }

    fn enabled(&self) -> bool {
        self.read().enabled
    }

    fn wording(&self) -> Wording {
        if self.read().language.as_deref() == Some("ru") {
            Wording::Russian
        } else {
            Wording::English
        }
    }

    fn allows(&self, offer: &Handover) -> bool {
        Scope::of(offer)
            .is_some_and(|scope| !scope.target.is_empty() && self.read().allowed.contains(&scope))
    }

    /// Write first, then replace what memory holds, so a failed write changes
    /// nothing the next check relies on.
    fn change(&self, edit: impl FnOnce(&mut Stored)) -> io::Result<()> {
        let mut current = self.stored.lock().map_err(|_| io::ErrorKind::Other)?;
        let mut next = current.clone();
        edit(&mut next);
        next.version = 1;
        let bytes = serde_json::to_vec(&next).map_err(io::Error::other)?;
        let temporary = self.path.with_extension("json.tmp");
        {
            let mut file = fs::File::create(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        fs::rename(&temporary, &self.path)?;
        *current = next;
        Ok(())
    }

    /// Turning it off revokes every saved decision.
    fn set_enabled(&self, enabled: bool, language: Option<&str>) -> io::Result<()> {
        self.change(|stored| {
            stored.enabled = enabled;
            stored.language = language.filter(|text| *text == "ru").map(str::to_owned);
            if !enabled {
                stored.allowed.clear();
            }
        })
    }

    fn allow(&self, offer: &Handover) -> io::Result<()> {
        let scope = Scope::of(offer).ok_or(io::ErrorKind::InvalidData)?;
        self.change(|stored| {
            if !stored.allowed.contains(&scope) && stored.allowed.len() < MAX_SCOPES {
                stored.allowed.push(scope);
            }
        })?;
        if self.allows(offer) {
            Ok(())
        } else {
            Err(io::ErrorKind::StorageFull.into())
        }
    }
}

/// State shared by the listener, the visible commands and the settings.
pub(super) struct Background {
    policy: Policy,
    /// The switch or the account changed: look again now.
    wake: Notify,
    /// A visible command needs the relay stream.
    yield_request: Notify,
    listening: AtomicBool,
    /// One native question at a time.
    dialog: AsyncMutex<()>,
    /// Refused pairs and work items, forgotten when the account status or the
    /// switch changes.
    refused: Mutex<HashSet<Scope>>,
}

struct Listening<'a>(&'a AtomicBool);

impl<'a> Listening<'a> {
    fn begin(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::Release);
        Self(flag)
    }
}

impl Drop for Listening<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Background {
    pub(super) fn open(app_data_dir: &Path) -> Self {
        Self {
            policy: Policy::open(app_data_dir),
            wake: Notify::new(),
            yield_request: Notify::new(),
            listening: AtomicBool::new(false),
            dialog: AsyncMutex::new(()),
            refused: Mutex::new(HashSet::new()),
        }
    }

    /// Whether the listener, not another visible command, holds the stream.
    pub(super) fn is_listening(&self) -> bool {
        self.listening.load(Ordering::Acquire)
    }

    pub(super) fn request_yield(&self) {
        self.yield_request.notify_one();
    }

    fn refused(&self, offer: &Handover) -> bool {
        // An unreadable state refuses: nothing is asked or admitted.
        let Some(scope) = Scope::of(offer) else {
            return true;
        };
        self.refused
            .lock()
            .map_or(true, |refused| refused.contains(&scope))
    }

    fn refuse(&self, offer: &Handover) {
        if let (Some(scope), Ok(mut refused)) = (Scope::of(offer), self.refused.lock()) {
            refused.insert(scope);
        }
    }

    /// The account status or the switch changed: ask again when work returns.
    fn forget_refusals(&self) {
        if let Ok(mut refused) = self.refused.lock() {
            refused.clear();
        }
    }
}

/// Resolves when the account publishes a new status. If the account cannot be
/// observed it never resolves, so the switch alone wakes the listener.
async fn status_changed<T>(status: &mut Option<watch::Receiver<T>>) {
    if let Some(receiver) = status.as_mut()
        && receiver.changed().await.is_ok()
    {
        return;
    }
    *status = None;
    std::future::pending::<()>().await;
}

/// Waits for the only signals the listener follows while it holds no stream:
/// the local switch or a new account status.
async fn lifecycle_changed<T>(nano: &NanoHost, status: &mut Option<watch::Receiver<T>>) {
    tokio::select! {
        () = nano.background.wake.notified() => {}
        () = status_changed(status) => {}
    }
    nano.background.forget_refusals();
}

/// The only place that decides whether an offer may be received without the
/// visible dialog. A saved decision for this exact pair and work item admits
/// it without asking. Anything else asks, once, and a refusal, a failed save
/// or a pair and work item already refused admits nothing.
async fn admit<Ask, Asking>(background: &Background, offer: &Handover, ask: Ask) -> bool
where
    Ask: FnOnce() -> Asking,
    Asking: Future<Output = bool>,
{
    if background.policy.allows(offer) {
        return true;
    }
    if background.refused(offer) {
        return false;
    }
    if !ask().await {
        background.refuse(offer);
        return false;
    }
    background.policy.allow(offer).is_ok()
}

/// Whether the host may open any connection for background receiving now.
fn may_listen(nano: &NanoHost) -> bool {
    nano.background.policy.enabled() && nano.can_launch()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wording {
    English,
    Russian,
}

impl Wording {
    fn title(self) -> &'static str {
        match self {
            Self::English => "Receive work from another device?",
            Self::Russian => "Принять работу с другого устройства?",
        }
    }

    fn question(self, device: &str, pair: &Pair) -> String {
        let Pair {
            sender,
            receiver,
            work,
        } = pair;
        match self {
            Self::English => format!(
                "The device \u{201c}{device}\u{201d} wants to move a Nano chat and its project files to this computer.\n\nWork (WorkId): {work}\nPair: sender {sender} \u{2192} this computer {receiver}\n\nYes: allow receiving files and trusted launch for exactly this WorkId and this pair of devices. The files are written here; the project folder they produce is trusted only after it has been verified and before the sender gives up the work, and agents can then work on its files within the permissions of the chat. The same pair returning this same work is not asked again. Nothing else is allowed: no other work, no other device. Trust is not a sandbox.\n\nNo: refuse. Nothing is written.\n\nTurning off background receiving in Receive work forgets this choice."
            ),
            Self::Russian => format!(
                "Устройство \u{ab}{device}\u{bb} хочет перенести на этот компьютер чат Nano и файлы проекта.\n\nРабота (WorkId): {work}\nПара: отправитель {sender} \u{2192} этот компьютер {receiver}\n\nДа: разрешить приём файлов и доверенный запуск именно для этого WorkId и этой пары устройств. Файлы будут записаны здесь; папка проекта, которая из них получится, станет доверенной только после проверки и до того, как отправитель уступит работу, и агенты смогут работать с её файлами в рамках разрешений чата. Эта же пара при возврате этой же работы больше не спрашивается. Ничего другого не разрешается: ни другой работы, ни другого устройства. Доверие не является песочницей.\n\nНет: отказаться. Ничего не будет записано.\n\nЕсли выключить фоновый приём в окне «Принять работу», это решение забудется."
            ),
        }
    }
}

/// What the person is asked to approve, as short comparable labels.
struct Pair {
    sender: String,
    receiver: String,
    work: String,
}

impl Pair {
    fn of(offer: &Handover) -> Self {
        Self {
            sender: fingerprint(&offer.source),
            receiver: fingerprint(&offer.target),
            work: Scope::of(offer)
                .map(|scope| label(&scope.work))
                .unwrap_or_default(),
        }
    }
}

fn label(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest[..8]
        .chunks(2)
        .map(|pair| {
            pair.iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("-")
}

/// Short, stable text a person can compare with the other device.
fn fingerprint(peer: &Spki) -> String {
    label(&peer.to_text())
}

async fn native_question(app: &AppHandle, wording: Wording, text: String) -> bool {
    let dialog = rfd::AsyncMessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title(wording.title())
        .set_description(text)
        .set_buttons(rfd::MessageButtons::YesNo);
    #[cfg(windows)]
    let dialog = match Manager::get_window(app, MAIN_WINDOW) {
        Some(window) => dialog.set_parent(&window),
        None => dialog,
    };
    #[cfg(not(windows))]
    let _ = app;
    matches!(dialog.show().await, rfd::MessageDialogResult::Yes)
}

async fn first_trust(
    app: &AppHandle,
    nano: &NanoHost,
    connected: &ConnectedExecutionHost,
    offer: &Handover,
) -> bool {
    let peer = &offer.source;
    // Another question is already open: decline instead of piling them up.
    let Ok(_turn) = nano.background.dialog.try_lock() else {
        return false;
    };
    let device = connected
        .directory()
        .await
        .ok()
        .and_then(|rows| rows.into_iter().find(|row| row.identity_spki == *peer))
        .map(|row| row.name)
        .unwrap_or_else(|| "another device".to_owned());
    let wording = nano.background.policy.wording();
    native_question(app, wording, wording.question(&device, &Pair::of(offer))).await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listen {
    /// A visible command needs the stream.
    Yielded,
    /// Switched off, signed out or in safe mode.
    Stopped,
    Failed,
}

/// Starts the listener after first paint. It does nothing in safe mode and
/// otherwise looks only at local state until the person has switched it on.
pub(crate) fn spawn(app: AppHandle, nano: std::sync::Arc<NanoHost>) {
    if nano.safe_mode {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(super::RESTORE_DELAY * 4).await;
        // The account's own status stream is the only signal besides the switch.
        let mut status = nano.account().ok().map(|account| account.subscribe());
        loop {
            if !may_listen(&nano) {
                lifecycle_changed(&nano, &mut status).await;
                continue;
            }
            let Some(host) = app.try_state::<HostState>() else {
                lifecycle_changed(&nano, &mut status).await;
                continue;
            };
            // Visible commands and this listener share one relay stream.
            let turn = nano.execution_operation.lock().await;
            if !may_listen(&nano) {
                continue;
            }
            let outcome = {
                let _listening = Listening::begin(&nano.background.listening);
                listen(&app, &nano, &host).await
            };
            drop(turn);
            if outcome == Listen::Failed {
                // No invented backoff: listen again on the next switch or
                // account status change.
                lifecycle_changed(&nano, &mut status).await;
            }
        }
    });
}

async fn listen(app: &AppHandle, nano: &NanoHost, host: &State<'_, HostState>) -> Listen {
    let Ok(mut connected) = connect(nano, host).await else {
        return Listen::Failed;
    };
    // Finish what an earlier crash left half done. It needs no sender.
    let _ = host.workspace.recover_incoming_nano_work(host).await;
    let Ok(mut stream) = connected.stream().await else {
        return Listen::Failed;
    };
    let mut status = nano.account().ok().map(|account| account.subscribe());
    loop {
        let event = tokio::select! {
            event = stream.next() => match event {
                Ok(event) => event,
                Err(_) => return Listen::Failed,
            },
            () = nano.background.yield_request.notified() => return Listen::Yielded,
            () = nano.background.wake.notified() => {
                nano.background.forget_refusals();
                if may_listen(nano) { continue } else { return Listen::Stopped }
            }
            () = status_changed(&mut status) => {
                nano.background.forget_refusals();
                if may_listen(nano) { continue } else { return Listen::Stopped }
            }
        };
        match event {
            RelayEvent::ChannelOpen {
                purpose: ChannelPurpose::Pairing,
                ..
            } => {}
            event @ RelayEvent::ChannelOpen {
                purpose: ChannelPurpose::Grant { .. },
                ..
            } => {
                let mut other_events = Vec::new();
                {
                    let mut on_event = |event| other_events.push(event);
                    if let Ok(mut channel) = connected
                        .accept_work_channel(&mut stream, event, &mut on_event)
                        .await
                    {
                        let received =
                            accept_in_background(app, nano, host, &connected, &mut channel).await;
                        let _ = channel.close().await;
                        if let Ok(Some(session_id)) = received {
                            let _ =
                                app.emit_to(MAIN_WINDOW, BACKGROUND_EVENT, Received { session_id });
                        }
                    }
                }
                for event in other_events {
                    if connected.apply_directory_event(&event).await.is_err() {
                        return Listen::Failed;
                    }
                }
            }
            event => {
                if connected.apply_directory_event(&event).await.is_err() {
                    return Listen::Failed;
                }
            }
        }
        if !may_listen(nano) {
            return Listen::Stopped;
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Received {
    session_id: String,
}

fn unavailable<E>(_: E) -> ConnectedWorkError {
    ConnectedWorkError::Unavailable
}

/// The same steps as the visible receive, with the person's decision taken
/// from the policy or the native question instead of the dialog. Returns the
/// new session id when the work was received and activated here.
async fn accept_in_background(
    app: &AppHandle,
    nano: &NanoHost,
    host: &HostState,
    connected: &ConnectedExecutionHost,
    channel: &mut WorkChannel<'_>,
) -> Result<Option<String>, ConnectedWorkError> {
    let mut store = host
        .workspace
        .execution_owner_store(connected.identity())
        .map_err(unavailable)?;
    // The background listener never accepts a Fusion pair: a pair brings two
    // sessions and a permission ceiling the person should see, so it is
    // received in the visible dialog. The source learns this from the
    // capability probe before it freezes anything.
    let incoming = match channel
        .receive_offer_with_fusion(&mut store, false)
        .await
        .map_err(unavailable)?
    {
        IncomingWork::Offer(offer) => offer,
        IncomingWork::Cancel(cancellation) => {
            channel
                .acknowledge_cancel(&mut store, &cancellation)
                .await
                .map_err(unavailable)?;
            let _ = host
                .workspace
                .discard_incoming_nano_intent(&cancellation.handover().id.text());
            return Ok(None);
        }
    };
    let offer = incoming.handover();
    // Before the peer writes a single file here.
    if !admit(&nano.background, offer, || {
        first_trust(app, nano, connected, offer)
    })
    .await
    {
        return Ok(None);
    }
    if !nano.can_launch() {
        return Err(ConnectedWorkError::SignInRequired);
    }
    channel
        .receive_checkpoint(&incoming, connected.root())
        .await
        .map_err(unavailable)?;
    let prepared = piui_runtime::work_checkpoint::prepare_bundled_checkpoint(
        &nano.connector_home("runtime"),
        connected.root(),
        &offer.id.text(),
        offer.manifest_sha256,
    )
    .await
    .map_err(unavailable)?;
    // The Yes covered this pair and work item, not a path. Give trust only to
    // the verified prepared folder, and only if the decision still stands:
    // switching the option off meanwhile forgot it.
    if !nano.background.policy.allows(offer) {
        return Ok(None);
    }
    let workspace_id = host
        .workspace
        .trust_prepared_nano_project(host, offer, &prepared)
        .await
        .map_err(unavailable)?;
    let request = IncomingNanoWork {
        offer,
        prepared: &prepared,
        local_workspace_id: &workspace_id,
    };
    host.workspace
        .preflight_incoming_nano_work(host, &request)
        .await
        .map_err(unavailable)?;
    if !nano.can_launch() {
        return Err(ConnectedWorkError::SignInRequired);
    }
    host.workspace
        .record_incoming_nano_intent(host, connected.identity(), &request)
        .await
        .map_err(unavailable)?;
    channel
        .accept_from_peer(&mut store, &incoming, prepared.manifest_sha256)
        .await
        .map_err(unavailable)?;
    let result = host
        .workspace
        .register_incoming_nano_work(
            host,
            connected.identity(),
            request,
            event_publisher(app.clone()),
            None,
        )
        .await
        .map_err(unavailable)?;
    let _ = channel.acknowledge_active(&mut store, &incoming).await;
    Ok(Some(result.session.id))
}

// ---- Settings commands (local main window only) ----

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundReceive {
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackgroundReceiveRequest {
    enabled: bool,
    language: Option<String>,
}

/// Reads the local switch. It makes no network request.
#[tauri::command]
pub fn nano_execution_background_v1(
    nano: State<'_, std::sync::Arc<NanoHost>>,
) -> BackgroundReceive {
    BackgroundReceive {
        enabled: nano.background.policy.enabled(),
    }
}

/// Switches background receiving on or off. Off forgets every saved decision.
/// Refused in safe mode, where it could never act.
#[tauri::command]
pub fn nano_execution_background_set_v1(
    nano: State<'_, std::sync::Arc<NanoHost>>,
    request: BackgroundReceiveRequest,
) -> Result<BackgroundReceive, ConnectedWorkError> {
    if nano.safe_mode {
        return Err(ConnectedWorkError::SafeMode);
    }
    nano.background
        .policy
        .set_enabled(request.enabled, request.language.as_deref())
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    nano.background.forget_refusals();
    nano.background.wake.notify_one();
    Ok(BackgroundReceive {
        enabled: nano.background.policy.enabled(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use piui_remote_host::identity::IdentityKey;
    use piui_remote_host::work_transfer::OwnershipStore;
    use std::sync::atomic::AtomicUsize;

    /// An offer of a fresh work item from a fresh device.
    fn offer(directory: &Path, name: &str) -> Handover {
        let source = IdentityKey::generate().unwrap();
        let target = IdentityKey::generate().unwrap();
        let mut store = OwnershipStore::open(&directory.join(name), &source).unwrap();
        let work = store.create_work().unwrap();
        store.offer(&work, target.spki(), [9; 32]).unwrap()
    }

    async fn asked(background: &Background, offer: &Handover, answer: bool) -> (bool, usize) {
        let questions = AtomicUsize::new(0);
        let admitted = admit(background, offer, || {
            questions.fetch_add(1, Ordering::Relaxed);
            async move { answer }
        })
        .await;
        (admitted, questions.load(Ordering::Relaxed))
    }

    #[test]
    fn it_is_off_by_default_and_a_damaged_file_cannot_turn_it_on() {
        let directory = tempfile::tempdir().unwrap();
        assert!(!Policy::open(directory.path()).enabled());
        fs::write(
            directory.path().join(FILE),
            br#"{"version":1,"enabled":true,"unknown":1}"#,
        )
        .unwrap();
        assert!(!Policy::open(directory.path()).enabled());
        fs::write(
            directory.path().join(FILE),
            br#"{"version":2,"enabled":true}"#,
        )
        .unwrap();
        assert!(!Policy::open(directory.path()).enabled());

        let policy = Policy::open(directory.path());
        policy.set_enabled(true, Some("ru")).unwrap();
        let restarted = Policy::open(directory.path());
        assert!(restarted.enabled());
        assert_eq!(restarted.wording(), Wording::Russian);
    }

    #[tokio::test]
    async fn a_new_device_is_asked_and_only_a_yes_for_that_work_is_remembered() {
        let directory = tempfile::tempdir().unwrap();
        let background = Background::open(directory.path());
        background.policy.set_enabled(true, None).unwrap();
        let first = offer(directory.path(), "first.sqlite");
        let other = offer(directory.path(), "other.sqlite");

        assert_eq!(asked(&background, &first, true).await, (true, 1));
        // The saved decision admits its own device and work without a question.
        assert_eq!(asked(&background, &first, false).await, (true, 0));
        // Another device, even for another work item of its own, is still new.
        assert_eq!(asked(&background, &other, false).await, (false, 1));
        // A refusal is not asked again and is never saved.
        assert_eq!(asked(&background, &other, true).await, (false, 0));
        assert!(!background.policy.allows(&other));
        // The same device with a different work item is not covered either.
        let mut moved = first.clone();
        moved.work_id = other.work_id.clone();
        assert!(!background.policy.allows(&moved));
        // Nor is the same device and work item offered to another receiver.
        let mut elsewhere = first.clone();
        elsewhere.target = IdentityKey::generate().unwrap().spki().clone();
        assert!(!background.policy.allows(&elsewhere));

        // The decision survives a restart and turning the option off forgets it.
        assert!(Policy::open(directory.path()).allows(&first));
        background.policy.set_enabled(false, None).unwrap();
        assert!(!Policy::open(directory.path()).allows(&first));
    }

    #[tokio::test]
    async fn a_refusal_lasts_until_the_status_or_switch_changes_not_for_a_time() {
        let directory = tempfile::tempdir().unwrap();
        let background = Background::open(directory.path());
        background.policy.set_enabled(true, None).unwrap();
        let refused = offer(directory.path(), "refused.sqlite");
        let mut moved = refused.clone();
        moved.work_id = offer(directory.path(), "moved.sqlite").work_id;

        assert_eq!(asked(&background, &refused, false).await, (false, 1));
        assert_eq!(asked(&background, &refused, true).await, (false, 0));
        // Only that work item was refused; no timer or device-wide block.
        assert_eq!(asked(&background, &moved, false).await, (false, 1));
        // A lifecycle signal, not elapsed time, makes it ask again.
        background.forget_refusals();
        assert_eq!(asked(&background, &refused, true).await, (true, 1));
    }

    #[test]
    fn a_decision_revoked_before_trust_gives_no_trust_and_the_question_names_the_scope() {
        let directory = tempfile::tempdir().unwrap();
        let background = Background::open(directory.path());
        background.policy.set_enabled(true, Some("ru")).unwrap();
        let offered = offer(directory.path(), "revoked.sqlite");
        background.policy.allow(&offered).unwrap();
        assert!(background.policy.allows(&offered));
        // The check made right before the prepared folder is trusted.
        background.policy.set_enabled(false, None).unwrap();
        assert!(!background.policy.allows(&offered));

        let pair = Pair::of(&offered);
        for text in [
            Wording::English.question("Laptop", &pair),
            Wording::Russian.question("Laptop", &pair),
        ] {
            assert!(text.contains(&pair.work) && !pair.work.is_empty());
            assert!(text.contains(&pair.sender) && text.contains(&pair.receiver));
            assert!(text.contains("WorkId"));
        }
        assert!(
            Wording::Russian
                .question("Laptop", &pair)
                .contains("доверенный запуск именно для этого WorkId и этой пары")
        );
    }

    #[tokio::test]
    async fn a_decision_that_cannot_be_saved_admits_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let background = Background::open(&directory.path().join("missing-directory"));
        let unsaved = offer(directory.path(), "unsaved.sqlite");
        assert_eq!(asked(&background, &unsaved, true).await, (false, 1));
        assert!(!background.policy.allows(&unsaved));
    }

    #[test]
    fn signed_out_or_safe_mode_never_listens_even_when_switched_on() {
        let directory = tempfile::tempdir().unwrap();
        for safe_mode in [false, true] {
            let nano = NanoHost::for_tests(directory.path(), safe_mode);
            nano.background.policy.set_enabled(true, None).unwrap();
            assert!(nano.background.policy.enabled());
            assert!(!may_listen(&nano), "safe mode: {safe_mode}");
        }
    }

    #[test]
    fn a_visible_command_is_the_only_reason_to_give_up_the_stream() {
        let directory = tempfile::tempdir().unwrap();
        let background = Background::open(directory.path());
        assert!(!background.is_listening());
        {
            let _listening = Listening::begin(&background.listening);
            assert!(background.is_listening());
        }
        assert!(!background.is_listening());
    }

    #[test]
    fn fingerprints_are_short_and_differ_between_devices() {
        let one = IdentityKey::generate().unwrap();
        let two = IdentityKey::generate().unwrap();
        assert_eq!(fingerprint(one.spki()).len(), 19);
        assert_ne!(fingerprint(one.spki()), fingerprint(two.spki()));
    }
}
