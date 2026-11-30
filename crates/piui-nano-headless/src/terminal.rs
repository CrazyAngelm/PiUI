use std::io::{self, BufRead, IsTerminal, Write as _};
use std::path::Path;

use piui_nano::execution_pairing::{ControllerPairingPrompt, TargetPairingPrompt};
use piui_nano::{NanoAccount, NanoAccountStateV1, TransferId};
use piui_remote_host::ids::CommandId;
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use crate::permission::Permission;
use crate::{Error, expect_account};

pub(crate) fn interactive() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}

pub(crate) struct Console(mpsc::Receiver<Zeroizing<String>>);

impl Console {
    pub fn open() -> Result<Self, Error> {
        if !interactive() {
            return Err(Error::TerminalRequired);
        }
        // One terminal reader handles both conversation input and consent.
        // Keep one next line ready while the foreground handles the last one.
        let (tx, rx) = mpsc::channel(1);
        std::thread::Builder::new()
            .spawn(move || {
                let mut input = io::stdin().lock();
                while let Some(line) = read_line(&mut input) {
                    if tx.blocking_send(line).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| Error::TerminalRequired)?;
        Ok(Self(rx))
    }
}

pub(crate) async fn console_line(console: Option<&mut Console>) -> Option<Zeroizing<String>> {
    console?.0.recv().await
}

pub(crate) fn parse_prompt(line: &str) -> Option<(CommandId, &str)> {
    let rest = line.trim().strip_prefix("prompt ")?.trim_start();
    let (id, text) = rest.split_once(char::is_whitespace)?;
    let text = text.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    if text.is_empty() || text.starts_with(['/', '!']) {
        return None;
    }
    Some((CommandId::parse(id).ok()?, text))
}

/// `return <transfer UUID>` and nothing else: handing work back is an explicit
/// local command, never something a model or a peer can type for the owner.
pub(crate) fn parse_return(line: &str) -> Option<CommandId> {
    parse_transfer_command(line, "return")
}

/// `cancel-return <transfer UUID>`: abandon a return that was not released.
pub(crate) fn parse_cancel_return(line: &str) -> Option<CommandId> {
    parse_transfer_command(line, "cancel-return")
}

/// `pair-return <transfer UUID>`: pair with the Desktop that sent this work,
/// so that the work can be handed back to it.
pub(crate) fn parse_pair_return(line: &str) -> Option<CommandId> {
    parse_transfer_command(line, "pair-return")
}

fn parse_transfer_command(line: &str, command: &str) -> Option<CommandId> {
    let id = line.trim().strip_prefix(command)?.strip_prefix(' ')?.trim();
    CommandId::parse(id).ok()
}

pub(crate) async fn login(account: &NanoAccount, email: &str) -> Result<(), Error> {
    if account.status().state == NanoAccountStateV1::SignedIn {
        return expect_account(account, email);
    }
    if !interactive() {
        return Err(Error::Refused);
    }
    let mut changes = account.subscribe();
    account.begin_execution_host_sign_in(Box::new(|url| {
        let callback = url.query_pairs().find(|(name, _)| name == "redirect_uri").map(|(_, value)| value).ok_or(())?;
        let port = callback.strip_prefix("http://127.0.0.1:")
            .and_then(|text| text.strip_suffix("/callback")).and_then(|text| text.parse::<u16>().ok()).ok_or(())?;
        let mut tty = io::stderr().lock();
        writeln!(tty, "Open this URL in your browser and sign in to the selected Nano account:\n{url}").map_err(|_| ())?;
        writeln!(tty, "From another machine, first run:\n  ssh -N -L 127.0.0.1:{port}:127.0.0.1:{port} <server>").map_err(|_| ())?;
        tty.flush().map_err(|_| ())
    }))?;
    loop {
        let state = changes.borrow_and_update().state;
        if state != NanoAccountStateV1::SigningIn {
            break;
        }
        changes.changed().await.map_err(|_| Error::Account)?;
    }
    if let Err(error) = expect_account(account, email) {
        let _ = account.sign_out(true).await;
        return Err(error);
    }
    println!("Nano connected-host sign-in complete.");
    for workspace in &account.status().workspaces {
        if !workspace.id.chars().any(char::is_control) {
            println!("Workspace: {}", workspace.id);
        }
    }
    Ok(())
}

pub(crate) async fn pairing_prompts(
    mut prompts: mpsc::UnboundedReceiver<TargetPairingPrompt>,
    mut console: Option<&mut Console>,
) {
    while let Some(prompt) = prompts.recv().await {
        match prompt {
            TargetPairingPrompt::EnterCode { mut answer } => {
                tokio::select! {
                    biased;
                    _ = answer.closed() => {}
                    code = read("Enter the pairing code shown on your controlling device:", console.as_deref_mut()) => {
                        if let Some(code) = code { let _ = answer.send(code); }
                    }
                }
            }
            TargetPairingPrompt::InvalidCode => eprintln!("The pairing code did not match."),
            TargetPairingPrompt::CodeMatched => {
                eprintln!("Codes match. Confirm the match on the controlling device.")
            }
        }
    }
}

pub(crate) async fn approve_transfer(
    id: CommandId,
    ceiling: Permission,
    console: Option<&mut Console>,
) -> bool {
    if !interactive() {
        eprintln!("Nano transfer {id} requires local admission.");
        return false;
    }
    let answer = if console.is_some() {
        format!("accept {id}")
    } else {
        "yes".to_owned()
    };
    let prompt = if ceiling == Permission::ReadOnly {
        format!(
            "Restore and start Nano transfer {id} as read-only work? Type {answer} to admit it:"
        )
    } else {
        format!(
            "Restore and start Nano transfer {id}? It runs read-only unless its sender signed a higher mode and --permission {} allows it; you are asked again before any higher mode. Type {answer} to admit it:",
            ceiling.as_str()
        )
    };
    read(&prompt, console)
        .await
        .is_some_and(|line| line.as_str() == answer)
}

/// The local opt-in of a Fusion pair: it names the project folder and the one
/// mode both roles run in, so a habitual "yes" never starts it. Fusion never
/// starts without a terminal.
pub(crate) async fn approve_fusion(
    project: &Path,
    mode: Permission,
    console: Option<&mut Console>,
) -> bool {
    if !interactive() {
        eprintln!("Nano Fusion requires local admission at a terminal.");
        return false;
    }
    let answer = format!("fusion {}", mode.as_str());
    let prompt = format!(
        "Start local Nano Fusion in {}? A lead and a sidekick agent each get their own history there, and both run {}. Type {answer} to admit it, anything else to refuse:",
        project.display(),
        mode.as_str()
    );
    read(&prompt, console)
        .await
        .is_some_and(|line| line.as_str() == answer)
}

/// A separate, explicit local decision for any mode above read-only. The
/// answer names the mode and the transfer, so a habitual "yes" never grants it.
pub(crate) async fn approve_permission(
    id: CommandId,
    mode: Permission,
    console: Option<&mut Console>,
) -> bool {
    if !interactive() {
        eprintln!(
            "Nano transfer {id} needs local approval of {} permission.",
            mode.as_str()
        );
        return false;
    }
    let answer = format!("{} {id}", mode.as_str());
    let prompt = format!(
        "Nano transfer {id} is signed for {} permission and --permission allows it. Type {answer} to run it that way, anything else to refuse:",
        mode.as_str()
    );
    ask_exact(&prompt, &answer, console).await
}

/// The same separate, explicit local decision for a Nano Web dialog. A Web
/// dialog carries no signed mode, and its saved messages and attachments are
/// data from outside this host, so `--permission` alone never lifts it above
/// read-only: the person answers here, naming the mode and the dialog. The
/// answer is asked again every time a session of the dialog starts, so a
/// restart never keeps an earlier grant.
pub(crate) async fn approve_web_permission(
    id: &TransferId,
    mode: Permission,
    console: Option<&mut Console>,
) -> bool {
    if !interactive() {
        eprintln!(
            "Nano Web transfer {} needs local approval of {} permission.",
            id.as_str(),
            mode.as_str()
        );
        return false;
    }
    let answer = web_grant(id, mode);
    let prompt = format!(
        "Nano Web transfer {} would run with {} permission because --permission allows it. Its saved messages and files come from Nano Web and nobody signed them for this host. Type {answer} to run it that way, anything else to refuse and start nothing:",
        id.as_str(),
        mode.as_str()
    );
    ask_exact(&prompt, &answer, console).await
}

/// The exact line that grants `mode` to one Web dialog.
fn web_grant(id: &TransferId, mode: Permission) -> String {
    format!("{} {}", mode.as_str(), id.as_str())
}

/// The explicit local decision to send a copy of a session to Nano Web
/// (`web-send`). `prompt` names the destination workspace and account and
/// lists every file with its exact byte size; the answer is one exact line
/// that names the source and the workspace again, so a habitual "yes" or an
/// empty line sends nothing. Without a terminal there is no consent.
pub(crate) async fn approve_web_send(
    prompt: &str,
    answer: &str,
    console: Option<&mut Console>,
) -> bool {
    if !interactive() {
        eprintln!("Sending a session to Nano Web needs your approval at a local terminal.");
        return false;
    }
    ask_exact(prompt, answer, console).await
}

/// Only the exact line is an answer; a habitual "yes" or an empty line is not.
async fn ask_exact(prompt: &str, answer: &str, console: Option<&mut Console>) -> bool {
    read(prompt, console)
        .await
        .is_some_and(|line| line.as_str() == answer)
}

/// The controller side of `pair-return`: show this host's one-time code, then
/// ask for an explicit confirmation of the exact Desktop key that sent the work.
/// `expected` is the fingerprint of that signed sender key, never a relay hint.
pub(crate) async fn controller_prompts(
    mut prompts: mpsc::UnboundedReceiver<ControllerPairingPrompt>,
    expected: String,
    mut console: Option<&mut Console>,
) {
    while let Some(prompt) = prompts.recv().await {
        match prompt {
            ControllerPairingPrompt::ShowCode(code) => eprintln!(
                "Pairing code: {code}\nEnter it on Nano Desktop, which must be waiting to receive work. Show it to nobody else."
            ),
            ControllerPairingPrompt::ConfirmTarget {
                fingerprint,
                mut answer,
            } => {
                if fingerprint != expected {
                    eprintln!(
                        "The device that answered is not the Desktop that sent this work. Pairing refused."
                    );
                    let _ = answer.send(false);
                    continue;
                }
                let question = format!(
                    "Nano Desktop key fingerprint {fingerprint} is the sender of this work. Type pair once Desktop shows that the codes match:"
                );
                tokio::select! {
                    biased;
                    () = answer.closed() => {}
                    line = read(&question, console.as_deref_mut()) => {
                        let _ = answer.send(line.is_some_and(|line| line.as_str() == "pair"));
                    }
                }
            }
        }
    }
}

async fn read(prompt: &str, console: Option<&mut Console>) -> Option<Zeroizing<String>> {
    if let Some(console) = console {
        eprintln!("{prompt}");
        return console.0.recv().await;
    }
    if !interactive() {
        return None;
    }
    eprintln!("{prompt}");
    let (tx, rx) = oneshot::channel();
    // A blocked terminal read cannot keep the async host alive on shutdown.
    std::thread::Builder::new()
        .spawn(move || {
            if let Some(line) = read_line(&mut io::stdin().lock()) {
                let _ = tx.send(line);
            }
        })
        .ok()?;
    rx.await.ok()
}

fn read_line(input: &mut impl BufRead) -> Option<Zeroizing<String>> {
    let mut line = Zeroizing::new(String::new());
    if input.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let len = line.trim_end_matches(['\r', '\n']).len();
    line.truncate(len);
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_is_one_exact_transfer_id() {
        let id = CommandId::generate();
        assert_eq!(parse_return(&format!("return {id}")), Some(id));
        assert_eq!(parse_return(&format!("  return   {id}  ")), Some(id));
        assert!(parse_return(&format!("return {id} now")).is_none());
        assert!(parse_return(&format!("return{id}")).is_none());
        assert!(parse_return(&format!("prompt {id} return")).is_none());
        assert!(parse_return(&format!("RETURN {id}")).is_none());
        assert!(parse_return("return").is_none());
        assert!(parse_return("return not-a-transfer").is_none());
    }

    #[test]
    fn local_return_commands_each_take_one_exact_transfer_id() {
        let id = CommandId::generate();
        assert_eq!(parse_pair_return(&format!("pair-return {id}")), Some(id));
        assert_eq!(
            parse_cancel_return(&format!(" cancel-return  {id} ")),
            Some(id)
        );
        // No command reads another command's line.
        assert!(parse_return(&format!("pair-return {id}")).is_none());
        assert!(parse_return(&format!("cancel-return {id}")).is_none());
        assert!(parse_pair_return(&format!("return {id}")).is_none());
        assert!(parse_cancel_return(&format!("return {id}")).is_none());
        for line in [
            format!("pair-return{id}"),
            format!("pair-return {id} now"),
            format!("PAIR-RETURN {id}"),
            "pair-return".to_owned(),
            "pair-return not-a-transfer".to_owned(),
        ] {
            assert!(parse_pair_return(&line).is_none(), "{line}");
        }
        assert!(parse_cancel_return(&format!("cancel-return {id} {id}")).is_none());
    }

    #[test]
    fn a_web_grant_names_the_mode_and_the_dialog() {
        let id = TransferId::parse("ctr_AAECAwQFBgcICQoLDA0ODw").expect("transfer id");
        assert_eq!(
            web_grant(&id, Permission::FullAccess),
            "full-access ctr_AAECAwQFBgcICQoLDA0ODw"
        );
    }

    #[tokio::test]
    async fn only_the_exact_send_line_is_an_answer() {
        let answer = "send ctr_AAECAwQFBgcICQoLDA0ODw to ws_team";
        for (line, sent) in [
            (answer, true),
            ("yes", false),
            ("y", false),
            ("send", false),
            ("send ctr_AAECAwQFBgcICQoLDA0ODw to ws_other", false),
            ("send ctr_BAECAwQFBgcICQoLDA0ODw to ws_team", false),
            ("send ctr_AAECAwQFBgcICQoLDA0ODw to ws_team now", false),
            ("", false),
        ] {
            let (input, lines) = mpsc::channel(1);
            let mut console = Console(lines);
            assert!(input.send(Zeroizing::new(line.into())).await.is_ok());
            assert_eq!(
                ask_exact("question", answer, Some(&mut console)).await,
                sent,
                "{line:?}"
            );
        }
        // A closed terminal is a refusal, never consent.
        let (input, lines) = mpsc::channel::<Zeroizing<String>>(1);
        drop(input);
        let mut console = Console(lines);
        assert!(!ask_exact("question", answer, Some(&mut console)).await);
    }

    #[tokio::test]
    async fn only_the_exact_grant_line_is_an_answer() {
        let answer = "full-access ctr_AAECAwQFBgcICQoLDA0ODw";
        for (line, granted) in [
            (answer, true),
            ("yes", false),
            ("full-access", false),
            ("full-access ctr_BAECAwQFBgcICQoLDA0ODw", false),
            ("", false),
            ("full-access ctr_AAECAwQFBgcICQoLDA0ODw now", false),
        ] {
            let (input, lines) = mpsc::channel(1);
            let mut console = Console(lines);
            assert!(input.send(Zeroizing::new(line.into())).await.is_ok());
            assert_eq!(
                ask_exact("question", answer, Some(&mut console)).await,
                granted,
                "{line:?}"
            );
        }
        // A closed terminal is a refusal, never a grant.
        let (input, lines) = mpsc::channel::<Zeroizing<String>>(1);
        drop(input);
        let mut console = Console(lines);
        assert!(!ask_exact("question", answer, Some(&mut console)).await);
    }

    #[tokio::test]
    async fn a_different_desktop_key_is_refused_without_asking_the_owner() {
        let (prompts, receiver) = mpsc::unbounded_channel();
        let (answer, verdict) = oneshot::channel();
        assert!(
            prompts
                .send(ControllerPairingPrompt::ConfirmTarget {
                    fingerprint: "another-key".into(),
                    answer,
                })
                .is_ok()
        );
        drop(prompts);
        // With no console and no terminal in the test, only an automatic
        // refusal can answer; any prompt would leave the verdict unset.
        controller_prompts(receiver, "expected-key".into(), None).await;
        assert!(!verdict.await.unwrap());
    }

    #[tokio::test]
    async fn cancelled_pairing_returns_without_consuming_the_next_terminal_command() {
        let (input, lines) = mpsc::channel(1);
        let mut console = Console(lines);
        let (prompts, receiver) = mpsc::unbounded_channel();
        let (answer, peer) = oneshot::channel();
        assert!(
            prompts
                .send(TargetPairingPrompt::EnterCode { answer })
                .is_ok()
        );
        {
            let mut waiting = std::pin::pin!(pairing_prompts(receiver, Some(&mut console)));
            tokio::select! {
                biased;
                () = &mut waiting => panic!("the live pairing must await its terminal answer"),
                () = tokio::task::yield_now() => {}
            }
            drop(peer);
            drop(prompts);
            waiting.await;
        }
        assert!(
            input
                .send(Zeroizing::new("next local command".into()))
                .await
                .is_ok()
        );
        assert_eq!(
            console.0.recv().await.unwrap().as_str(),
            "next local command"
        );
    }
}
