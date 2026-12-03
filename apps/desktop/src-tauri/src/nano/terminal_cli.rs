//! Local Linux terminal commands for the running Desktop.

use std::io;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener as StdListener, UnixStream as StdStream};
use std::sync::Arc;

use piui_nano::status::NanoAccountStateV1;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use super::NanoHost;
use super::remote::RemoteHost;
use super::remote_core::{Command, Decision};

const HELP: &str = "\
Usage: nano-desktop [login [CALLBACK_PORT] | status | logout | remote COMMAND]
  login [PORT]                 Print the sign-in URL. For SSH, forward the selected port.
  status                       Show the Nano account and remote access status.
  logout                       Sign out of the running Desktop.
  remote on | off | status     Manage access from Nano Web.
  remote allow CODE            Allow this browser once after comparing its code.
  remote remember CODE         Allow and remember the browser after comparing its code.
  remote deny CODE             Deny the pending browser.";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Request {
    Login(u16),
    Status,
    Logout,
    RemoteStatus,
    RemoteEnabled(bool),
    Decide(BrowserDecision, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum BrowserDecision {
    Allow,
    Remember,
    Deny,
}

fn parse(args: &[&str]) -> Result<Request, &'static str> {
    Ok(match args {
        ["login"] => Request::Login(0),
        ["login", port] => Request::Login(
            port.parse::<std::num::NonZeroU16>()
                .map_err(|_| "Choose a nonzero TCP port for the SSH callback.")?
                .get(),
        ),
        ["status"] => Request::Status,
        ["logout"] => Request::Logout,
        ["remote", "status"] => Request::RemoteStatus,
        ["remote", "on"] => Request::RemoteEnabled(true),
        ["remote", "off"] => Request::RemoteEnabled(false),
        ["remote", verb @ ("allow" | "remember" | "deny"), code]
            if code.len() == 6 && code.bytes().all(|digit| digit.is_ascii_digit()) =>
        {
            let decision = match *verb {
                "allow" => BrowserDecision::Allow,
                "remember" => BrowserDecision::Remember,
                _ => BrowserDecision::Deny,
            };
            Request::Decide(decision, (*code).to_owned())
        }
        _ => return Err("Unrecognized Nano Desktop command or invalid pairing code."),
    })
}

type Reply = Result<String, String>;

pub fn run_terminal_command() -> Option<i32> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match args.first()?.to_str()? {
        "--help" | "-h" => {
            println!("{HELP}");
            return Some(0);
        }
        "login" | "status" | "logout" | "remote" => {}
        _ => return None,
    }
    let args = args
        .iter()
        .map(|arg| arg.to_str().unwrap_or(""))
        .collect::<Vec<_>>();
    let result = parse(&args)
        .map_err(str::to_owned)
        .and_then(|request| tauri::async_runtime::block_on(send(&request)));
    Some(match result {
        Ok(answer) => {
            println!("{answer}");
            0
        }
        Err(error) => {
            eprintln!("{error}");
            1
        }
    })
}

// Abstract sockets disappear when Desktop exits. Both endpoints verify the
// kernel-reported UID before sharing commands or results.
fn address(uid: u32) -> io::Result<SocketAddr> {
    SocketAddr::from_abstract_name(format!("dev.piui.desktop.terminal-v1.{uid}"))
}

fn verify_peer(stream: &UnixStream, uid: u32) -> io::Result<()> {
    if stream.peer_cred()?.uid() == uid {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

async fn send(request: &Request) -> Reply {
    let uid = rustix::process::geteuid().as_raw();
    let stream = StdStream::connect_addr(&address(uid).map_err(|error| error.to_string())?)
        .map_err(|error| format!("Cannot reach Nano Desktop under this user: {error}"))?;
    stream
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    let mut stream = UnixStream::from_std(stream).map_err(|error| error.to_string())?;
    verify_peer(&stream, uid).map_err(|error| error.to_string())?;
    let data = serde_json::to_vec(request).map_err(|error| error.to_string())?;
    stream
        .write_all(&data)
        .await
        .map_err(|error| error.to_string())?;
    stream.shutdown().await.map_err(|error| error.to_string())?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .map_err(|error| error.to_string())?;
    serde_json::from_slice(&response).map_err(|error| error.to_string())?
}

pub(crate) fn install(app: AppHandle) {
    let uid = rustix::process::geteuid().as_raw();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = serve(app, uid).await {
            eprintln!("Nano Desktop terminal channel: {error}");
        }
    });
}

async fn serve(app: AppHandle, uid: u32) -> io::Result<()> {
    let listener = StdListener::bind_addr(&address(uid)?)?;
    listener.set_nonblocking(true)?;
    let listener = UnixListener::from_std(listener)?;
    loop {
        let (mut stream, _) = listener.accept().await?;
        if verify_peer(&stream, uid).is_err() {
            continue;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let mut data = Vec::new();
            if stream.read_to_end(&mut data).await.is_err() {
                return;
            }
            let reply = match serde_json::from_slice(&data) {
                Ok(request) => dispatch(&app, request).await,
                Err(_) => Err("Invalid Nano Desktop terminal request.".to_owned()),
            };
            if let Ok(data) = serde_json::to_vec(&reply) {
                let _ = stream.write_all(&data).await;
            }
        });
    }
}

async fn dispatch(app: &AppHandle, request: Request) -> Reply {
    let nano = app.state::<Arc<NanoHost>>();
    let remote = app.state::<Arc<RemoteHost>>();
    match request {
        Request::Login(port) => {
            let account = nano.live_account().map_err(|error| error.to_string())?;
            if account.status().state == NanoAccountStateV1::SignedIn {
                return Ok("Already signed in to Nano.".to_owned());
            }
            let (url, opened) = tokio::sync::oneshot::channel();
            account
                .begin_terminal_sign_in(
                    Box::new(move |link| url.send(link.to_string()).map_err(|_| ())),
                    port,
                )
                .map_err(|error| error.to_string())?;
            match opened.await {
                Ok(url) => Ok(format!(
                    "Open this URL in your browser:\n{url}\nAfter approval, run nano-desktop status."
                )),
                Err(_) => {
                    let mut status = account.subscribe();
                    let error = status
                        .wait_for(|status| status.state != NanoAccountStateV1::SigningIn)
                        .await
                        .ok()
                        .and_then(|status| status.last_error);
                    Err(error.map_or_else(
                        || {
                            "Nano sign-in could not start. Run nano-desktop status for details."
                                .to_owned()
                        },
                        |error| error.to_string(),
                    ))
                }
            }
        }
        Request::Status => {
            let account = nano.status();
            json(&serde_json::json!({
                "account": account.state,
                "credentialStore": account.credential_store,
                "device": account.device,
                "lastError": account.last_error,
                "remote": remote.status(),
            }))
        }
        Request::Logout => {
            super::commands::nano_account_sign_out_v1(app.clone(), nano)
                .await
                .map_err(|error| error.to_string())?;
            Ok("Signed out of Nano.".to_owned())
        }
        Request::RemoteStatus => json(&remote.status()),
        Request::RemoteEnabled(enabled) => json(
            &remote
                .call(Command::SetEnabled(enabled))
                .await
                .map_err(|error| error.to_string())?,
        ),
        Request::Decide(decision, code) => {
            let pending = remote
                .status()
                .pending
                .filter(|pending| pending.code == code)
                .ok_or_else(|| "That pairing code does not match a pending browser.".to_owned())?;
            let decision = match decision {
                BrowserDecision::Allow => Decision::Once,
                BrowserDecision::Remember => Decision::Always,
                BrowserDecision::Deny => Decision::Deny,
            };
            remote
                .call(Command::Decide {
                    request_id: pending.request_id,
                    decision,
                })
                .await
                .map_err(|error| error.to_string())?;
            Ok("Browser pairing decision recorded.".to_owned())
        }
    }
}

fn json(value: &impl Serialize) -> Reply {
    serde_json::to_string_pretty(value).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_login_and_validates_callback_port_and_pairing_code() {
        assert_eq!(parse(&["login"]), Ok(Request::Login(0)));
        assert_eq!(parse(&["login", "1456"]), Ok(Request::Login(1456)));
        assert!(parse(&["login", "65536"]).is_err());
        assert!(parse(&["login", "0"]).is_err());
        assert_eq!(
            parse(&["remote", "remember", "001234"]),
            Ok(Request::Decide(
                BrowserDecision::Remember,
                "001234".to_owned()
            ))
        );
        assert!(parse(&["remote", "allow", "bad-code"]).is_err());
        assert!(parse(&["remote", "allow"]).is_err());
    }
}
