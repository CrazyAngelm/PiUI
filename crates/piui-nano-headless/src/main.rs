//! The local, headless driver of Nano Harness connected execution.

mod admission;
mod fusion_local;
mod handback;
mod native;
mod permission;
mod recovery;
mod return_pairing;
mod terminal;
mod web_import;
mod web_send;
mod web_session;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use piui_nano::connected_host::{ConnectedExecutionHost, ConnectedHostError};
use piui_nano::execution_hosts::{
    ChannelPurpose, ExecutionHostRelay, HostEventStream, HostRelayError, RelayEvent,
};
use piui_nano::execution_pairing::{ExecutionPairingError, ExecutionPairingRelay};
use piui_nano::execution_work::{IncomingOffer, IncomingWork, WorkChannel, WorkWireError};
use piui_nano::store::default_os_store;
use piui_nano::{
    NanoAccount, NanoAccountStateV1, NanoConfig, NanoCredentialStoreV1, NanoError, NanoModeV1,
    Relay,
};
use piui_remote_host::ids::{CommandId, DeviceId};
use piui_remote_host::work_transfer::OwnershipStore;
use piui_runtime::work_checkpoint::{self, FUSION_MANIFEST_VERSION, PreparedCheckpoint};
use thiserror::Error;
use tokio::sync::{OnceCell, mpsc, oneshot};

use crate::admission::Admission;
use crate::fusion_local::handoff::{self, Pairs};
use crate::permission::Permission;

const USAGE: &str = "Nano Harness connected host

  nano-harness host login --email <account-email>
  nano-harness host logout --email <account-email>
  nano-harness-host native-login <codex|antigravity>
  nano-harness host serve --email <account-email> --workspace <id> --mode <mode> [--pair <dev_id>] [--accept-controller <dev_id>] [--accept-transfer <uuid>] [--resume <uuid>]... [--permission <read-only|native|full-access>] [--interactive]
  nano-harness host fusion --email <account-email> --workspace <id> --mode <mode> --project <absolute-dir> [--permission <read-only|full-access>]
  (host serve --fusion ... is the same command; transfer options are refused)
  Add --accept-antigravity-native to serve to accept native-review Antigravity transfers.
  Add --accept-codex-workspace-write to serve to accept signed Codex workspace-write transfers.

With --interactive:
  pair                  allow one pairing attempt and enter the code shown on the sending device
  cancel-pair           close pairing if no attempt has started
  prompt <uuid> <text>   send a prompt to a running transfer (for a received Fusion pair: to its lead)
  pair-return <uuid>     pair with the Desktop that sent the work, so it can be handed back
  return <uuid>          hand the work, or the whole received Fusion pair, back to its sender, or reconcile a return
  cancel-return <uuid>   abandon a return that was not released and keep the work here
  fusion <uuid> state | stop | resume | prompt <text>
  fusion <uuid> reconcile|abandon|check-delivery|deliver-again|dismiss-report <round>
                         work with a Fusion pair received from another device as one transfer (it arrives paused,
                         read-only, and only runs after you type fusion <uuid> resume or send the lead a prompt)
  web-inbox              list the Nano Web dialogs waiting for this account and workspace (downloads nothing)
  web-accept <ctr_id>    restore and verify one Web dialog in a private directory, then confirm it to the server
  web-prompt <ctr_id> <text>
                         start or continue a session on that restored dialog with your own prompt (a permission above read-only is asked here first)
  web-send <uuid | ctr_id> [--file <relative-path>]... [--attachment <id>]...
                         send a copy of one live, idle session as a new Nano Web dialog, after your typed approval here
                         (a received Fusion pair is not a source)
";

// The existing Nano desktop supervisor's remote link RESTART_DELAY
// (apps/desktop/src-tauri/src/nano/remote_core.rs).
const RECONNECT_DELAY: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
enum Error {
    #[error("invalid Nano Harness host arguments; run nano-harness host --help")]
    Usage,
    #[error(
        "the headless installation needs a private application directory, a trusted Nano package and exclusive local access"
    )]
    Local,
    #[error("the expected Nano account is not signed in with durable OS credential storage")]
    Account,
    #[error("the selected Nano workspace or mode is unavailable")]
    Workspace,
    #[error("the owner did not admit this checkpoint")]
    Refused,
    #[error("the prepared native session could not be confirmed as started")]
    Startup,
    #[error("the requested permission is unavailable: {0}")]
    Permission(&'static str),
    #[error("the controller pairing for return did not start: {0}")]
    ReturnPairing(&'static str),
    #[error("--interactive requires a local terminal on stdin and stderr")]
    TerminalRequired,
    #[error("a Fusion pair cannot be transferred, resumed or handed back by this host")]
    FusionTransfer,
    #[error("Fusion did not start: {0}")]
    Fusion(&'static str),
    #[error("the work was not handed back: {0}")]
    Handback(&'static str),
    #[error(transparent)]
    Nano(#[from] NanoError),
    #[error(transparent)]
    Host(#[from] ConnectedHostError),
    #[error(transparent)]
    Relay(#[from] HostRelayError),
    #[error(transparent)]
    Pairing(#[from] ExecutionPairingError),
    #[error(transparent)]
    Work(#[from] WorkWireError),
}

struct Installation {
    root: PathBuf,
    _lock: File,
}

#[derive(Clone)]
struct Settings {
    email: String,
    workspace: String,
    mode: String,
    pair: Option<DeviceId>,
    accept_controller: Option<DeviceId>,
    transfer: Option<CommandId>,
    resume: Vec<CommandId>,
    /// The local ceiling: a transfer never runs above it, whatever its sender
    /// signed. Read-only unless the owner chooses otherwise.
    permission: Permission,
    interactive: bool,
    accept_antigravity_native: bool,
    accept_codex_workspace_write: bool,
    native: native::Installed,
}

impl Settings {
    fn ceiling(&self, format: Option<work_checkpoint::NativeHistoryFormat>) -> Permission {
        use work_checkpoint::NativeHistoryFormat;
        match format {
            Some(NativeHistoryFormat::AntigravityConversationV1)
                if self.accept_antigravity_native =>
            {
                Permission::Native
            }
            Some(NativeHistoryFormat::CodexRolloutV1) if self.accept_codex_workspace_write => {
                Permission::WorkspaceWrite
            }
            Some(_) => Permission::ReadOnly,
            None => self.permission,
        }
    }
}

enum Command {
    Help,
    Login(String),
    Logout(String),
    NativeLogin(work_checkpoint::NativeHistoryFormat),
    Serve(Box<Settings>),
    /// The opt-in local Fusion pair (`host fusion`, `host serve --fusion`).
    Fusion(Box<fusion_local::Local>),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    match tokio::select! {
        result = run() => result,
        _ = tokio::signal::ctrl_c() => Ok(()),
    } {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Error> {
    let command = command(std::env::args_os().skip(1), terminal::interactive())?;
    if matches!(command, Command::Help) {
        print!("{USAGE}");
        return Ok(());
    }
    let installation = Installation::open()?;
    if let Command::NativeLogin(provider) = command {
        let profile = work_checkpoint::managed_native_profile(&installation.root, provider)
            .map_err(|_| Error::Local)?;
        let (launch, environment) =
            piui_runtime::workspace_runtime::resolve_work_vendor_login(provider, &profile)
                .map_err(|_| Error::Startup)?;
        let status = tokio::process::Command::new(launch.program)
            .args(launch.args)
            .current_dir(profile)
            .env_clear()
            .envs(environment)
            .kill_on_drop(true)
            .status()
            .await
            .map_err(|_| Error::Startup)?;
        return if status.success() {
            Ok(())
        } else {
            Err(Error::Startup)
        };
    }
    let config = NanoConfig::resolve(env!("CARGO_PKG_VERSION"), cfg!(debug_assertions))?;
    let store = default_os_store(&format!("{}#nano-harness-headless", config.origin()));
    let account = NanoAccount::with_store(config, None, store)?;
    account.restore().await;
    match command {
        Command::Login(email) => terminal::login(&account, &email).await,
        Command::Logout(email) => {
            expect_account(&account, &email)?;
            account.sign_out(true).await?;
            Ok(())
        }
        Command::Serve(settings) => serve(&account, &installation.root, *settings).await,
        Command::Fusion(local) => fusion_local::run(&account, &installation.root, *local).await,
        Command::Help | Command::NativeLogin(_) => Ok(()),
    }
}

fn command(args: impl IntoIterator<Item = OsString>, is_terminal: bool) -> Result<Command, Error> {
    let mut args = args.into_iter();
    let operation = args.next().unwrap_or_else(|| "--help".into());
    if operation == "--help" || operation == "-h" {
        return Ok(Command::Help);
    }
    if operation == "native-login" {
        if !is_terminal {
            return Err(Error::TerminalRequired);
        }
        let provider = match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
            Some("codex") => work_checkpoint::NativeHistoryFormat::CodexRolloutV1,
            Some("antigravity") => work_checkpoint::NativeHistoryFormat::AntigravityConversationV1,
            _ => return Err(Error::Usage),
        };
        return if args.next().is_none() {
            Ok(Command::NativeLogin(provider))
        } else {
            Err(Error::Usage)
        };
    }
    let mut options = BTreeMap::new();
    let mut interactive = false;
    let mut fusion = false;
    let mut accept_antigravity_native = false;
    let mut accept_codex_workspace_write = false;
    let mut resume = Vec::new();
    while let Some(name) = args.next() {
        let name = name.into_string().map_err(|_| Error::Usage)?;
        if name == "--interactive" {
            if interactive || operation != "serve" {
                return Err(Error::Usage);
            }
            interactive = true;
            continue;
        }
        if name == "--fusion" {
            if fusion || operation != "serve" {
                return Err(Error::Usage);
            }
            fusion = true;
            continue;
        }
        let native_opt_in = match name.as_str() {
            "--accept-antigravity-native" => Some(&mut accept_antigravity_native),
            "--accept-codex-workspace-write" => Some(&mut accept_codex_workspace_write),
            _ => None,
        };
        if let Some(enabled) = native_opt_in {
            if *enabled || operation != "serve" {
                return Err(Error::Usage);
            }
            *enabled = true;
            continue;
        }
        let value = args.next().ok_or(Error::Usage)?;
        if name == "--resume" {
            let id = value
                .to_str()
                .and_then(|text| CommandId::parse(text).ok())
                .ok_or(Error::Usage)?;
            if !(operation == "serve" || operation == "fusion") || resume.contains(&id) {
                return Err(Error::Usage);
            }
            resume.push(id);
            continue;
        }
        if !name.starts_with("--") || options.insert(name, value).is_some() {
            return Err(Error::Usage);
        }
    }
    let fusion = fusion || operation == "fusion";
    if (interactive || fusion) && !is_terminal {
        return Err(Error::TerminalRequired);
    }
    let email = text_option(&mut options, "--email")?.ok_or(Error::Usage)?;
    let result = if operation == "login" {
        Command::Login(email)
    } else if operation == "logout" {
        Command::Logout(email)
    } else if operation == "serve" || operation == "fusion" {
        let workspace = text_option(&mut options, "--workspace")?.ok_or(Error::Usage)?;
        let mode = text_option(&mut options, "--mode")?.ok_or(Error::Usage)?;
        let pair = text_option(&mut options, "--pair")?
            .map(|value| DeviceId::parse(&value).map_err(|_| Error::Usage))
            .transpose()?;
        let accept_controller = text_option(&mut options, "--accept-controller")?
            .map(|value| DeviceId::parse(&value).map_err(|_| Error::Usage))
            .transpose()?;
        let transfer = text_option(&mut options, "--accept-transfer")?
            .map(|value| CommandId::parse(&value).map_err(|_| Error::Usage))
            .transpose()?;
        // A Fusion pair is its own local session: it is never received from,
        // resumed for or handed back to another device. Refused before the
        // installation is even inspected.
        if fusion
            && (pair.is_some()
                || accept_controller.is_some()
                || transfer.is_some()
                || accept_antigravity_native
                || accept_codex_workspace_write
                || !resume.is_empty())
        {
            return Err(Error::FusionTransfer);
        }
        let ceiling = match text_option(&mut options, "--permission")? {
            Some(text) => Permission::parse(&text).ok_or(Error::Usage)?,
            None => Permission::ReadOnly,
        };
        // Refuse a ceiling that can never be honored instead of letting every
        // transfer quietly run read-only under it.
        if ceiling == Permission::Native {
            permission::approval_chain().map_err(Error::Permission)?;
        }
        let project = if fusion {
            Some(text_option(&mut options, "--project")?.ok_or(Error::Usage)?)
        } else {
            None
        };
        let node = options.remove("--node").ok_or(Error::Usage)?.into();
        let package = options.remove("--package").ok_or(Error::Usage)?.into();
        let settings = Settings {
            email,
            workspace,
            mode,
            pair,
            accept_controller,
            transfer,
            resume,
            permission: ceiling,
            interactive: interactive || fusion,
            accept_antigravity_native,
            accept_codex_workspace_write,
            native: native::Installed::open(node, package)?,
        };
        match project {
            Some(project) => Command::Fusion(Box::new(fusion_local::local(settings, &project)?)),
            None => Command::Serve(Box::new(settings)),
        }
    } else {
        return Err(Error::Usage);
    };
    if !options.is_empty() {
        return Err(Error::Usage);
    }
    Ok(result)
}

fn text_option(
    options: &mut BTreeMap<String, OsString>,
    name: &str,
) -> Result<Option<String>, Error> {
    options
        .remove(name)
        .map(|value| {
            let value = value.into_string().map_err(|_| Error::Usage)?;
            if value.trim().is_empty()
                || value.starts_with("--")
                || value.chars().any(char::is_control)
            {
                return Err(Error::Usage);
            }
            Ok(value)
        })
        .transpose()
}

impl Installation {
    fn open() -> Result<Self, Error> {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or(Error::Local)?;
        let home = fs::canonicalize(home).map_err(|_| Error::Local)?;
        let root = private_directory(&home.join(".nano-harness-host"))?;
        let lock_path = root.join("host.lock");
        if fs::symlink_metadata(&lock_path).is_ok_and(|meta| !meta.is_file() || is_link(&meta)) {
            return Err(Error::Local);
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
            .map_err(|_| Error::Local)?;
        if !lock
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() == 0)
        {
            return Err(Error::Local);
        }
        lock.try_lock().map_err(|_| Error::Local)?;
        Ok(Self { root, _lock: lock })
    }
}

fn private_directory(path: &Path) -> Result<PathBuf, Error> {
    let builder = DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        let mut builder = builder;
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
    };
    match builder.create(path) {
        Ok(()) => (),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => (),
        Err(_) => return Err(Error::Local),
    }
    let metadata = fs::symlink_metadata(path).map_err(|_| Error::Local)?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err(Error::Local);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 || metadata.uid() != rustix::process::geteuid().as_raw() {
            return Err(Error::Local);
        }
    }
    Ok(path.to_owned())
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

fn expect_account(account: &NanoAccount, expected: &str) -> Result<(), Error> {
    expect_account_status(&account.status(), expected)
}

fn expect_account_status(
    status: &piui_nano::NanoAccountStatusV1,
    expected: &str,
) -> Result<(), Error> {
    if status.state != NanoAccountStateV1::SignedIn
        || status.credential_store != Some(NanoCredentialStoreV1::Os)
        || !status
            .user
            .as_ref()
            .and_then(|user| user.email.as_deref())
            .is_some_and(|email| email.eq_ignore_ascii_case(expected))
    {
        return Err(Error::Account);
    }
    Ok(())
}

async fn serve(account: &NanoAccount, root: &Path, settings: Settings) -> Result<(), Error> {
    // The received pairs outlive no way out of this function: whatever ends
    // the host (an error, a revoked device, a dropped future on Ctrl-C) stops
    // both member sessions of every pair. Dropping a pair already aborts its
    // tasks and terminates its process trees; closing them here is the graceful
    // path for an ordinary return.
    let mut pairs = Pairs::default();
    let result = serve_work(account, root, settings, &mut pairs).await;
    pairs.close_all().await;
    result
}

async fn serve_work(
    account: &NanoAccount,
    root: &Path,
    mut settings: Settings,
    pairs: &mut Pairs,
) -> Result<(), Error> {
    expect_account(account, &settings.email)?;
    if settings.pair.is_some() && !terminal::interactive() {
        return Err(Error::Refused);
    }
    native::select_workspace(account, &settings).await?;
    let mut host = ConnectedExecutionHost::register(account, false, root).await?;
    let relay = ExecutionHostRelay::new(account, false)?;
    let model_relay = OnceCell::new();
    let mut running = native::Sessions::default();
    let mut web = web_import::Web::new(
        account,
        root,
        host.registration().account_id.as_str(),
        &settings,
    );
    let mut stream = host.stream().await?;
    let mut console = (settings.interactive || settings.pair.is_some())
        .then(terminal::Console::open)
        .transpose()?;
    let mut console_open = settings.interactive;
    let mut pairing_open = false;
    println!("Nano is online as {}.", host.registration().host_id);
    if console_open {
        eprintln!(
            "To pair with another device, type: pair\nTo send a new prompt, type: prompt <transfer UUID> <text>\nTo pair with the Desktop that sent a transfer, type: pair-return <transfer UUID>\nTo hand finished work back to its sender, type: return <transfer UUID>\nTo keep work here after a return that was not released, type: cancel-return <transfer UUID>\nTo work with a Fusion pair received as a transfer, type: fusion <transfer UUID> state | resume | stop | prompt <text>
To continue a Nano Web dialog here, type: web-inbox, then web-accept <ctr_id>, then web-prompt <ctr_id> <text>
To send a live session to Nano Web as a new dialog, type: web-send <transfer UUID or ctr_id> [--file <relative-path>]... [--attachment <id>]..."
        );
    }
    // Explicit --resume IDs keep their own failure report. Every other exact,
    // still-owned admission of this account and workspace is reopened too,
    // once per work. Reopening never sends a prompt or replays a call.
    let mut restore = settings.resume.clone();
    for id in recoverable_work(&host, &settings)? {
        if !restore.contains(&id) {
            restore.push(id);
        }
    }
    for id in restore {
        let restored = restore_work(
            &host,
            account,
            &settings,
            &model_relay,
            (&mut running, &mut *pairs),
            id,
        )
        .await;
        match restored {
            Ok(()) => println!("Nano resumed transferred work {id}."),
            Err(error) => eprintln!("Nano could not resume transfer {id}: {error}"),
        }
    }
    for id in pending_returns(&host, &settings)? {
        eprintln!(
            "Nano transfer {id} has a return that was never confirmed and runs nowhere. Type return {id} to continue or reconcile it, or cancel-return {id} to keep the work here."
        );
    }
    loop {
        let incoming = tokio::select! {
            event = stream.next() => event,
            line = terminal::console_line(console.as_mut()), if console_open => {
                if let Some(line) = line {
                    if line.trim() == "pair" {
                        pairing_open = true;
                        println!("Pairing is ready. Choose this host on the sending device, then enter its code here. To close pairing, type cancel-pair.");
                    } else if line.trim() == "cancel-pair" {
                        pairing_open = false;
                        println!("Pairing is closed.");
                    } else if let Some(command) = web_import::parse(&line) {
                        let hosting = web_send::Hosting { host: &host, running: &running };
                        web.command(command, &model_relay, console.as_mut(), hosting).await;
                    } else if let Some((id, command)) = handoff::parse(&line) {
                        if !pairs.command(id, command).await {
                            eprintln!("Nano transfer {id} has no Fusion pair running on this host.");
                        }
                    } else if let Some((id, text)) = terminal::parse_prompt(&line) {
                        // The same line for a received pair reaches its lead through
                        // the pair's own idle and owner rules; `text` already refused
                        // anything that looks like a command.
                        if !pairs.prompt(id, text).await {
                            running.submit(id, text.to_owned());
                        }
                    } else if let Some(id) = terminal::parse_return(&line) {
                        let mut directory = Vec::new();
                        let hosting = handback::Hosting {
                            host: &host,
                            account,
                            settings: &settings,
                            model_relay: &model_relay,
                        };
                        let outcome = if is_pair(host.root(), pairs, id) {
                            handback::hand_back_pair(&hosting, &mut stream, pairs, id, &mut directory).await
                        } else {
                            handback::hand_back(&hosting, &mut stream, &mut running, id, &mut directory).await
                        };
                        match outcome {
                            Ok(handback::Outcome::Returned) => println!("Nano handed transfer {id} back to its sender."),
                            Ok(handback::Outcome::Waiting) => eprintln!("Nano transfer {id} waits for the sender to confirm. Repeat the command to reconcile."),
                            Err(error) => eprintln!("Nano could not hand transfer {id} back: {error}"),
                        }
                        apply_directory(&mut host, pairs, directory).await?;
                    } else if let Some(id) = terminal::parse_pair_return(&line) {
                        let mut directory = Vec::new();
                        let outcome = return_pairing::pair_return(
                            &mut host,
                            &settings,
                            &mut stream,
                            id,
                            console.as_mut(),
                            &mut directory,
                        )
                        .await;
                        match outcome {
                            Ok(return_pairing::Pairing::Created) => println!("Nano paired with the Desktop that sent transfer {id}. Type return {id} to hand the work back."),
                            Ok(return_pairing::Pairing::Existing) => println!("Nano is already paired with the Desktop that sent transfer {id}."),
                            Err(error) => eprintln!("Nano could not pair for return of transfer {id}: {error}"),
                        }
                        apply_directory(&mut host, pairs, directory).await?;
                    } else if let Some(id) = terminal::parse_cancel_return(&line) {
                        let mut directory = Vec::new();
                        let hosting = handback::Hosting {
                            host: &host,
                            account,
                            settings: &settings,
                            model_relay: &model_relay,
                        };
                        let outcome = if is_pair(host.root(), pairs, id) {
                            handback::cancel_return_pair(&hosting, &mut stream, pairs, id, &mut directory).await
                        } else {
                            handback::cancel_return(&hosting, &mut stream, &mut running, id, &mut directory).await
                        };
                        match outcome {
                            Ok(handback::CancelOutcome::Nothing) => println!("Nano transfer {id} has no return pending and runs here."),
                            Ok(handback::CancelOutcome::Kept { reopened, awaiting_delivery }) => {
                                println!("Nano cancelled the return of transfer {id}; the work stays on this device{}.", if reopened { " and runs again" } else { ", but could not be reopened now; restart this host to reopen it" });
                                if awaiting_delivery {
                                    eprintln!("The sender has not acknowledged the cancellation yet. Repeat cancel-return {id} or return {id} when it is online.");
                                }
                            }
                            Ok(handback::CancelOutcome::Released { activated }) => eprintln!(
                                "Nano transfer {id} was already released and cannot be cancelled. {} Nothing was started here.",
                                if activated { "The sender confirmed it is active." } else { "The sender has not confirmed it yet; repeat return to reconcile." }
                            ),
                            Err(error) => eprintln!("Nano could not cancel the return of transfer {id}: {error}"),
                        }
                        apply_directory(&mut host, pairs, directory).await?;
                    } else if !line.trim().is_empty() {
                        eprintln!("Type: prompt <transfer UUID> <text>, fusion <transfer UUID> <command>, pair-return, return or cancel-return <transfer UUID>, or web-inbox, web-accept, web-prompt, web-send");
                    }
                } else {
                    console_open = false;
                    pairing_open = false;
                }
                continue;
            }
        };
        let event = match incoming {
            Ok(event) => event,
            Err(HostRelayError::Account(NanoError::Offline)) => {
                stream = reconnect(&mut host).await?;
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        match event {
            event @ RelayEvent::ChannelOpen {
                purpose: ChannelPurpose::Pairing,
                ..
            } => {
                let RelayEvent::ChannelOpen {
                    channel_id,
                    controller_device_id,
                    ..
                } = &event
                else {
                    continue;
                };
                if settings.pair.as_ref() != Some(controller_device_id) && !pairing_open {
                    let _ = relay.close_channel(channel_id).await;
                    continue;
                }
                pairing_open = false;
                let (tx, rx) = mpsc::unbounded_channel();
                let (_cancel, cancellation) = oneshot::channel();
                let mut directory = Vec::new();
                let (pair_relay, key, registration, store) = host.pairing_context();
                let pair_stream = &mut stream;
                let deferred = &mut directory;
                let pairing = async move {
                    ExecutionPairingRelay::new(pair_relay, pair_stream, |event| {
                        keep_directory(event, deferred)
                    })
                    .pair_target(store, key, registration, event, &tx, cancellation)
                    .await
                };
                let (result, ()) =
                    tokio::join!(pairing, terminal::pairing_prompts(rx, console.as_mut()));
                apply_directory(&mut host, pairs, directory).await?;
                match result {
                    Ok(grant) => {
                        settings.pair = None;
                        println!("Paired controller {}.", grant.controller_device_id);
                    }
                    Err(error) => eprintln!("Nano pairing stopped: {error}"),
                }
            }
            event @ RelayEvent::ChannelOpen {
                purpose: ChannelPurpose::Grant { .. },
                ..
            } => {
                let unattended = unattended_controller(&event, settings.accept_controller.as_ref());
                let mut directory = Vec::new();
                let mut other = |event| keep_directory(event, &mut directory);
                if let Ok(mut channel) = host
                    .accept_work_channel(&mut stream, event, &mut other)
                    .await
                {
                    let result = receive_work(
                        &host,
                        &mut channel,
                        account,
                        &settings,
                        &model_relay,
                        (&mut running, &mut *pairs),
                        (unattended, console.as_mut()),
                    )
                    .await;
                    let _ = channel.close().await;
                    if let Err(error) = result {
                        eprintln!("Nano transfer stopped: {error}");
                    }
                }
                apply_directory(&mut host, pairs, directory).await?;
            }
            event => {
                host.apply_directory_event(&event).await?;
                // Re-check the pair as soon as a grant changes.
                if matches!(event, RelayEvent::GrantRevoked { .. }) {
                    sweep_pairs(&host, pairs);
                }
            }
        }
    }
}

async fn reconnect(host: &mut ConnectedExecutionHost) -> Result<HostEventStream, Error> {
    loop {
        tokio::time::sleep(RECONNECT_DELAY).await;
        match host.stream().await {
            Ok(stream) => return Ok(stream),
            Err(ConnectedHostError::Relay(HostRelayError::Account(NanoError::Offline)))
            | Err(ConnectedHostError::Pairing(ExecutionPairingError::Relay(
                HostRelayError::Account(NanoError::Offline),
            ))) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

/// Whether the staged manifest of this transfer names a Fusion pair (manifest
/// version 3 with a `fusion` object). This only chooses *which* restore runs:
/// the checkpoint is verified and prepared afterwards by the code that runs
/// it, and a wrong answer fails closed there (`resume_work` refuses a pair, the
/// pair restore refuses anything that is not one).
fn names_pair(root: &Path, id: CommandId) -> bool {
    #[derive(serde::Deserialize)]
    struct ManifestKind {
        version: u8,
        fusion: Option<BTreeMap<String, serde::de::IgnoredAny>>,
    }

    let path = root
        .join("inbox")
        .join(id.to_string())
        .join("manifest.json");
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return false;
    };
    if !meta.is_file() || is_link(&meta) {
        return false;
    }
    let Ok(file) = fs::File::open(&path) else {
        return false;
    };
    serde_json::from_reader::<_, ManifestKind>(std::io::BufReader::new(file)).is_ok_and(
        |manifest| manifest.version == FUSION_MANIFEST_VERSION && manifest.fusion.is_some(),
    )
}

/// A live pair, or an accepted transfer whose checkpoint is one (for instance
/// after a restart, when only a pending return can still be reconciled).
fn is_pair(root: &Path, pairs: &Pairs, id: CommandId) -> bool {
    pairs.get(id).is_some() || names_pair(root, id)
}

/// Reopens one accepted work after a restart, by what it is: a single session
/// or a whole pair. Neither sends a prompt or replays a call.
async fn restore_work(
    host: &ConnectedExecutionHost,
    account: &NanoAccount,
    settings: &Settings,
    model_relay: &OnceCell<Relay>,
    (running, pairs): (&mut native::Sessions, &mut Pairs),
    id: CommandId,
) -> Result<(), Error> {
    if names_pair(host.root(), id) {
        pairs.resume(host, account, settings, id).await
    } else {
        resume_work(host, account, settings, model_relay, running, id).await
    }
}

/// What a directory change does with one received pair. `running`: its lead
/// session lives; `owned`: the durable record still names this device as the
/// owner of the exact accepted generation.
///
/// A pair that is neither running nor owned is left alone on purpose: it is
/// the frozen state of a return that is fenced or not yet reconciled, and
/// `return` or `cancel-return` decides it.
fn sweep_verdict(running: bool, owned: bool) -> Option<&'static str> {
    match (running, owned) {
        (true, false) => Some("this device no longer owns the work"),
        (false, true) => Some("its lead session ended"),
        (true, true) | (false, false) => None,
    }
}

/// Stops both member sessions of every pair the verdict names. Dropping the
/// pair aborts its tasks and terminates both process trees.
fn sweep_pairs(host: &ConnectedExecutionHost, pairs: &mut Pairs) {
    let db = host.root().join("ownership.sqlite3");
    for id in staged_ids(host.root()) {
        let Some(pair) = pairs.get(id) else { continue };
        let owned = handoff::Owner::new(db.clone(), pair.offer().clone()).holds();
        if let Some(reason) = sweep_verdict(pair.running(), owned) {
            drop(pair);
            pairs.remove(id);
            eprintln!("Nano stopped the Fusion pair of transfer {id}: {reason}.");
        }
    }
}

/// The transfer IDs that have a private work directory.
fn staged_ids(root: &Path) -> Vec<CommandId> {
    let Ok(entries) = fs::read_dir(root.join("work")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let id = CommandId::parse(name).ok()?;
            (id.to_string() == name).then_some(id)
        })
        .collect()
}

/// Applies the deferred directory events (revoked grants), then re-checks
/// every pair: a revocation must not leave a member session running.
async fn apply_directory(
    host: &mut ConnectedExecutionHost,
    pairs: &mut Pairs,
    events: Vec<RelayEvent>,
) -> Result<(), Error> {
    let changed = !events.is_empty();
    for event in events {
        host.apply_directory_event(&event).await?;
    }
    if changed {
        sweep_pairs(host, pairs);
    }
    Ok(())
}

async fn resume_work(
    host: &ConnectedExecutionHost,
    account: &NanoAccount,
    settings: &Settings,
    model_relay: &OnceCell<Relay>,
    running: &mut native::Sessions,
    id: CommandId,
) -> Result<(), Error> {
    let root = host.root();
    let record = admitted(host, settings, id)?;
    let ownership = host.owner_store()?;
    if !ownership
        .owns_received(&record.handover)
        .map_err(ConnectedHostError::from)?
    {
        return Err(Error::Refused);
    }
    let prepared = settings
        .native
        .prepare(root, id, record.handover.manifest_sha256)
        .await?;
    // A pair is restored as a pair (both histories, one journal); one lead
    // session alone would silently drop its sidekick.
    if prepared.fusion.is_some() {
        return Err(Error::Fusion(
            "this checkpoint is a Fusion pair, not a single session",
        ));
    }
    // Never above the sender's signature, this installation's ceiling or what
    // the admission itself allowed: a restart cannot raise the mode.
    let decision = permission::decide_checkpoint(
        prepared.native.as_ref().map(|provider| provider.format),
        Permission::from(prepared.permission_mode),
        settings
            .ceiling(prepared.native.as_ref().map(|provider| provider.format))
            .min(record.permission),
        permission::approval_chain(),
    )
    .ok_or(Error::Refused)?;
    if let Some(reason) = decision.reduced {
        eprintln!(
            "Nano transfer {id} runs {} here: {reason}.",
            decision.mode.as_str()
        );
    }
    running
        .start(
            account,
            settings,
            model_relay,
            root,
            &record.handover,
            (prepared, decision.mode),
        )
        .await
}

/// The local admission of one transfer, only if this account made it for this
/// workspace and it names this device as the target. Ownership is separate.
fn admitted(
    host: &ConnectedExecutionHost,
    settings: &Settings,
    id: CommandId,
) -> Result<Admission, Error> {
    let record = Admission::load(host.root(), id)?;
    if record.account != host.registration().account_id
        || record.workspace != settings.workspace
        || record.handover.target != *host.identity().spki()
    {
        return Err(Error::Refused);
    }
    Ok(record)
}

fn recoverable_work(
    host: &ConnectedExecutionHost,
    settings: &Settings,
) -> Result<Vec<CommandId>, Error> {
    let ownership = host.owner_store()?;
    Ok(recovery::recoverable(
        host.root(),
        &host.registration().account_id,
        &settings.workspace,
        host.identity().spki(),
        &ownership,
    ))
}

fn pending_returns(
    host: &ConnectedExecutionHost,
    settings: &Settings,
) -> Result<Vec<CommandId>, Error> {
    let ownership = host.owner_store()?;
    Ok(recovery::pending_returns(
        host.root(),
        &host.root().join("ownership.sqlite3"),
        (&host.registration().account_id, settings.workspace.as_str()),
        host.identity().spki(),
        &ownership,
    ))
}

fn unattended_controller(event: &RelayEvent, expected: Option<&DeviceId>) -> bool {
    matches!(event, RelayEvent::ChannelOpen {
        purpose: ChannelPurpose::Grant { .. }, controller_device_id, ..
    } if expected == Some(controller_device_id))
}

fn keep_directory(event: RelayEvent, pending: &mut Vec<RelayEvent>) {
    if matches!(event, RelayEvent::GrantRevoked { .. }) {
        pending.push(event);
    }
}

/// Whether this host tells a probing source that it restores a Fusion pair
/// (checkpoint version 3). Only what it can really honor: a pair is run
/// through its console (`--interactive`), and only at the mode the local
/// permission policy yields for a read-only pair: this host has no terminal
/// for native approvals, so nothing above read-only is ever advertised.
fn accepts_fusion(interactive: bool, ceiling: Permission) -> bool {
    let decision = permission::decide(Permission::ReadOnly, ceiling, permission::approval_chain());
    interactive && decision.mode == Permission::ReadOnly && decision.reduced.is_none()
}

async fn receive_work(
    host: &ConnectedExecutionHost,
    channel: &mut WorkChannel<'_>,
    account: &NanoAccount,
    settings: &Settings,
    model_relay: &OnceCell<Relay>,
    (running, pairs): (&mut native::Sessions, &mut Pairs),
    admission: (bool, Option<&mut terminal::Console>),
) -> Result<(), Error> {
    let (unattended, mut console) = admission;
    let mut ownership = host.owner_store()?;
    let fusion = accepts_fusion(settings.interactive, settings.permission);
    let incoming = match channel
        .receive_offer_with_admission(
            &mut ownership,
            fusion,
            || gate_incoming_account(account, settings, false).is_ok(),
            |route| async move {
                native::transport_gate(account, settings).is_ok()
                    && work_checkpoint::preflight_native_route(
                        host.root(),
                        route,
                        settings.accept_antigravity_native,
                    )
                    .await
                    .is_ok()
                    && native::transport_gate(account, settings).is_ok()
            },
        )
        .await?
    {
        IncomingWork::Offer(offer) => offer,
        IncomingWork::Cancel(proof) => {
            channel.acknowledge_cancel(&mut ownership, &proof).await?;
            return Ok(());
        }
    };
    let offer = incoming.handover();
    let native_route = incoming.native_route();
    gate_incoming_account(account, settings, native_route.is_some())?;
    let existing = can_resume_existing(&ownership, offer, running)?;
    let existing_pair = can_resume_pair(&ownership, offer, pairs)?;
    // The exact admission already recorded for this exact offer needs no new
    // local decision when the source repeats it.
    let admitted_before = existing
        || existing_pair
        || recovery::previously_admitted(
            host.root(),
            &host.registration().account_id,
            &settings.workspace,
            offer,
            &ownership,
        );
    // A flag the owner passed (`--accept-transfer`, `--accept-controller`) or an
    // earlier local admission already is the decision. Otherwise ask now.
    let ask = !admitted_before && !unattended && settings.transfer.as_ref() != Some(&offer.id);
    if ask
        && !terminal::approve_transfer(
            offer.id,
            settings.ceiling(native_route.map(|route| route.format)),
            console.as_deref_mut(),
        )
        .await
    {
        return Err(Error::Refused);
    }
    // The workspace's modes: a pair's models must still be offered by them.
    channel.receive_checkpoint(&incoming, host.root()).await?;
    let prepared = settings
        .native
        .prepare(host.root(), offer.id, offer.manifest_sha256)
        .await?;
    if prepared.fusion.is_some() {
        let (_, modes) = native::workspace_gate(account, settings)?;
        let received = Received {
            host,
            account,
            settings,
            modes: &modes,
            existing: existing_pair,
        };
        return receive_pair(
            &received,
            channel,
            &mut ownership,
            &incoming,
            prepared,
            pairs,
        )
        .await;
    }
    // One owner per work, whichever kind of session ran it.
    if pairs.has_work(&offer.work_id) {
        return Err(Error::Startup);
    }
    // The mode comes from the manifest the signed handover commits to, never
    // from the sender's request, and never above this installation's ceiling.
    let decision = permission::decide_checkpoint(
        prepared.native.as_ref().map(|provider| provider.format),
        Permission::from(prepared.permission_mode),
        settings.ceiling(prepared.native.as_ref().map(|provider| provider.format)),
        permission::approval_chain(),
    )
    .ok_or(Error::Refused)?;
    if let Some(reason) = decision.reduced {
        eprintln!(
            "Nano transfer {} runs {} here: {reason}.",
            offer.id,
            decision.mode.as_str()
        );
    }
    // Any mode above read-only is its own local decision for this transfer.
    if ask
        && decision.mode != Permission::ReadOnly
        && !terminal::approve_permission(offer.id, decision.mode, console).await
    {
        return Err(Error::Refused);
    }
    gate_incoming_account(account, settings, prepared.native.is_some())?;
    Admission {
        handover: offer.clone(),
        account: host.registration().account_id.clone(),
        workspace: settings.workspace.clone(),
        permission: decision.mode,
    }
    .write(host.root())?;
    // A replay keeps the first admission's mode when it was lower.
    let mode = decision
        .mode
        .min(Admission::load(host.root(), offer.id)?.permission);
    if prepared.native.is_some() {
        let already_owned = ownership
            .owns_received(offer)
            .map_err(ConnectedHostError::from)?;
        native::preflight_received_native(host.root(), offer, &prepared, mode, already_owned)
            .await?;
    }
    gate_incoming_account(account, settings, prepared.native.is_some())?;
    let activation = channel
        .accept_from_peer_with_admission(
            &mut ownership,
            &incoming,
            prepared.manifest_sha256,
            || gate_incoming_account(account, settings, prepared.native.is_some()).is_ok(),
        )
        .await?;
    let owned = ownership
        .owns_received(offer)
        .map_err(ConnectedHostError::from)?;
    match recovery::plan(activation, owned, existing, running.contains(offer.id)) {
        recovery::Plan::Start => {
            // A first acceptance, or a replay whose native launch never happened.
            // Active follows only a confirmed launch of this exact generation.
            running
                .start(
                    account,
                    settings,
                    model_relay,
                    host.root(),
                    offer,
                    (prepared, mode),
                )
                .await?;
            println!("Nano started transferred work {}.", offer.id);
        }
        // Reconcile the same live native binding if the previous Active ACK was lost.
        recovery::Plan::Live => {}
        recovery::Plan::Refuse => return Err(Error::Startup),
    }
    if !running.contains(offer.id) {
        return Err(Error::Startup);
    }
    channel
        .acknowledge_active(&mut ownership, &incoming)
        .await?;
    Ok(())
}

fn gate_incoming_account(
    account: &NanoAccount,
    settings: &Settings,
    native: bool,
) -> Result<(), Error> {
    if native {
        native::transport_gate(account, settings).map(|_| ())
    } else {
        native::workspace_gate(account, settings).map(|_| ())
    }
}

/// What receiving a pair needs besides the channel.
struct Received<'a> {
    host: &'a ConnectedExecutionHost,
    account: &'a NanoAccount,
    settings: &'a Settings,
    /// The workspace's current modes: each model of the pair must be offered.
    modes: &'a [NanoModeV1],
    /// A live pair already owns this exact offer: the source repeats it.
    existing: bool,
}

/// A staged pair, from the checks that leave the work with its sender to the
/// acknowledgement that it runs here.
///
/// 1. **Before Ready**: the shared rules validate the staged journal against
///    the signed manifest and the workspace (`handoff::admit`). The terminal
///    grants read-only to both roles. A refusal here leaves the source as owner.
/// 2. The durable [`Admission`] is written, then Ready is sent and the release
///    is accepted.
/// 3. The pair starts **once**: the journal is adopted first, then both native
///    sessions are bound. A replay of the same offer finds the pair live and
///    only repeats the acknowledgement; a replay after a crash starts the same
///    pair again from the same durable state.
/// 4. Active is acknowledged only after both bindings are confirmed.
async fn receive_pair(
    received: &Received<'_>,
    channel: &mut WorkChannel<'_>,
    ownership: &mut OwnershipStore<'_>,
    incoming: &IncomingOffer,
    prepared: PreparedCheckpoint,
    pairs: &mut Pairs,
) -> Result<(), Error> {
    let (host, account, settings) = (received.host, received.account, received.settings);
    let offer = incoming.handover();
    let admitted = handoff::admit(&prepared, received.modes)
        .map_err(|refusal| Error::Fusion(refusal.reason()))?;
    // One pair per work, whatever transfer named it (a replay of this very
    // transfer is the same pair).
    if pairs.get(offer.id).is_none() && pairs.has_work(&offer.work_id) {
        return Err(Error::Startup);
    }
    Admission {
        handover: offer.clone(),
        account: host.registration().account_id.clone(),
        workspace: settings.workspace.clone(),
        permission: Permission::ReadOnly,
    }
    .write(host.root())?;
    gate_incoming_account(account, settings, false)?;
    let activation = channel
        .accept_from_peer_with_admission(ownership, incoming, prepared.manifest_sha256, || {
            gate_incoming_account(account, settings, false).is_ok()
        })
        .await?;
    let owned = ownership
        .owns_received(offer)
        .map_err(ConnectedHostError::from)?;
    match recovery::plan(
        activation,
        owned,
        received.existing,
        pairs.contains(offer.id),
    ) {
        recovery::Plan::Start => {
            pairs
                .start(handoff::Start {
                    account,
                    settings,
                    root: host.root(),
                    offer,
                    prepared: &prepared,
                    admitted,
                })
                .await?;
        }
        // The same live pair: only the lost Active acknowledgement is repeated.
        recovery::Plan::Live => {}
        recovery::Plan::Refuse => return Err(Error::Startup),
    }
    if !pairs.contains(offer.id) {
        return Err(Error::Startup);
    }
    channel.acknowledge_active(ownership, incoming).await?;
    Ok(())
}

fn can_resume_existing(
    ownership: &OwnershipStore<'_>,
    offer: &piui_remote_host::work_transfer::Handover,
    running: &native::Sessions,
) -> Result<bool, Error> {
    Ok(running.contains(offer.id)
        && ownership
            .owns_received(offer)
            .map_err(ConnectedHostError::from)?)
}

fn can_resume_pair(
    ownership: &OwnershipStore<'_>,
    offer: &piui_remote_host::work_transfer::Handover,
    pairs: &Pairs,
) -> Result<bool, Error> {
    Ok(pairs.contains(offer.id)
        && ownership
            .owns_received(offer)
            .map_err(ConnectedHostError::from)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(root: &Path, id: CommandId, manifest: &str) {
        let directory = root.join("inbox").join(id.to_string());
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("manifest.json"), manifest).unwrap();
    }

    #[test]
    fn only_a_version_3_manifest_with_a_pair_object_is_a_pair() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let cases = [
            (r#"{"version":3,"fusion":{"protocol":1}}"#, true),
            (r#"{"version":3}"#, false),
            (r#"{"version":3,"fusion":null}"#, false),
            (r#"{"version":2,"fusion":{"protocol":1}}"#, false),
            (r#"{"version":1}"#, false),
            ("not json", false),
        ];
        for (manifest, expected) in cases {
            let id = CommandId::generate();
            stage(&root, id, manifest);
            assert_eq!(names_pair(&root, id), expected, "{manifest}");
        }
        // Nothing staged: not a pair, so a plain restore reports its own error.
        assert!(!names_pair(&root, CommandId::generate()));
    }

    #[test]
    fn a_live_or_staged_pair_routes_a_return_to_the_pair_code() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let pairs = Pairs::default();
        let plain = CommandId::generate();
        stage(&root, plain, r#"{"version":2}"#);
        assert!(!is_pair(&root, &pairs, plain));
        let pair = CommandId::generate();
        stage(&root, pair, r#"{"version":3,"fusion":{}}"#);
        assert!(is_pair(&root, &pairs, pair));
    }

    #[test]
    fn a_sweep_stops_a_pair_that_lost_its_owner_or_its_lead_and_keeps_a_fenced_one() {
        assert_eq!(sweep_verdict(true, true), None);
        assert_eq!(
            sweep_verdict(true, false),
            Some("this device no longer owns the work")
        );
        assert_eq!(sweep_verdict(false, true), Some("its lead session ended"));
        // Frozen for a return that is fenced or not reconciled yet: the owner's
        // `return` or `cancel-return` decides it, never a timer.
        assert_eq!(sweep_verdict(false, false), None);
    }

    #[test]
    fn only_canonical_transfer_directories_name_a_pair() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let id = CommandId::generate();
        fs::create_dir_all(root.join("work").join(id.to_string())).unwrap();
        fs::create_dir_all(root.join("work").join(id.to_string().to_uppercase())).unwrap();
        fs::create_dir_all(root.join("work").join("not-a-transfer")).unwrap();
        // Case-insensitive volumes may fold the two spellings into one entry.
        assert_eq!(staged_ids(&root), vec![id]);
        assert!(staged_ids(&root.join("missing")).is_empty());
    }

    #[test]
    fn a_pair_is_advertised_only_to_a_host_that_can_run_it() {
        for ceiling in [
            Permission::ReadOnly,
            Permission::Native,
            Permission::FullAccess,
        ] {
            assert!(accepts_fusion(true, ceiling), "{ceiling:?}");
            // Nobody could type `fusion <id> resume`: the pair would sit paused.
            assert!(!accepts_fusion(false, ceiling), "{ceiling:?}");
        }
    }

    #[test]
    fn usage_names_the_real_web_send_and_pair_syntax() {
        for line in [
            "web-send <uuid | ctr_id> [--file <relative-path>]... [--attachment <id>]...",
            "fusion <uuid> state | stop | resume | prompt <text>",
            "fusion <uuid> reconcile|abandon|check-delivery|deliver-again|dismiss-report <round>",
            "return <uuid>",
            "cancel-return <uuid>",
        ] {
            assert!(USAGE.contains(line), "{line}");
        }
        assert!(!USAGE.contains("not available from this host"));
        // The syntax it documents is what the console really parses.
        let id = CommandId::generate();
        let line = format!("fusion {id} prompt hello");
        assert_eq!(handoff::parse(&line), Some((id, "prompt hello")));
        assert!(matches!(
            web_import::parse(&format!("web-send {id} --file a.txt --attachment x")),
            Some(web_import::Command::Send(_))
        ));
    }
}
