use piui_nano::NanoModeIdV1;
use piui_remote_host::identity::IdentityKey;
use piui_remote_host::ids::{AccountId, DeviceId, GrantId, HostId};
use piui_remote_host::work_transfer::{Activation, OwnershipStore};
use piui_runtime::work_checkpoint::prepare_installed_checkpoint;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

use super::*;

#[test]
fn native_transport_requires_the_selected_workspace_and_legacy_requires_its_mode() {
    let email = "owner@example.test";
    let mut status: piui_nano::NanoAccountStatusV1 = serde_json::from_value(json!({
        "protocol": 1, "revision": 0, "state": "signed-in",
        "server": {"origin": "https://example.test", "development": false},
        "user": {"displayName": "Owner", "email": email},
        "workspaces": [], "selectedWorkspaceId": "expected",
        "credentialStore": "os", "busy": false
    }))
    .unwrap();
    assert!(verify_transport_status(&status, email, "expected").is_ok());
    assert!(matches!(
        workspace_modes(status.clone(), email, "expected", "auto"),
        Err(Error::Workspace)
    ));
    status.selected_workspace_id = Some("switched".into());
    assert!(matches!(
        verify_transport_status(&status, email, "expected"),
        Err(Error::Workspace)
    ));
    status.state = piui_nano::NanoAccountStateV1::SignedOut;
    assert!(matches!(
        verify_transport_status(&status, email, "switched"),
        Err(Error::Account)
    ));
}

#[test]
fn login_requires_an_unambiguous_local_account_selection() {
    let args = |values: &[&str]| {
        values
            .iter()
            .map(std::ffi::OsString::from)
            .collect::<Vec<_>>()
    };
    assert!(matches!(
        crate::command(args(&["login"]), false),
        Err(Error::Usage)
    ));
    assert!(matches!(
        crate::command(args(&["login", "--email", "a", "--email", "b"]), false),
        Err(Error::Usage)
    ));
    assert!(matches!(
        crate::command(args(&["login", "--email", "owner@example.test"]), false),
        Ok(crate::Command::Login(_))
    ));
}

#[test]
fn interactive_is_explicit_and_refuses_streams_before_opening_the_installation() {
    let args = |items: &[&str]| {
        items
            .iter()
            .map(std::ffi::OsString::from)
            .collect::<Vec<_>>()
    };
    assert!(matches!(
        crate::command(args(&["serve", "--interactive"]), false),
        Err(Error::TerminalRequired)
    ));
    assert!(matches!(
        crate::command(args(&["login", "--interactive"]), true),
        Err(Error::Usage)
    ));
    let id = CommandId::generate();
    let line = format!("prompt {id} Read the existing report.");
    assert_eq!(
        crate::terminal::parse_prompt(&line),
        Some((id, "Read the existing report."))
    );
    assert!(crate::terminal::parse_prompt(&format!("accept {id}")).is_none());
    assert!(crate::terminal::parse_prompt(&format!("prompt {id} !pwd")).is_none());
    assert!(crate::terminal::parse_prompt(&format!("prompt {id} \u{feff}!pwd")).is_none());
    assert!(crate::terminal::parse_prompt(&format!("prompt {id} /quit")).is_none());
    assert!(crate::terminal::parse_prompt("prompt stale Read.").is_none());
}

#[test]
fn resume_flags_admit_distinct_ids_and_reject_duplicate_ids() {
    use std::ffi::OsString;

    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().canonicalize().unwrap();
    let node = package.join("node-test-fixture");
    fs::write(&node, "").unwrap();
    fs::write(package.join("cli.js"), "").unwrap();
    fs::write(
        package.join("package.json"),
        r#"{"name":"@nanoagents/nano-harness"}"#,
    )
    .unwrap();
    let first = CommandId::generate();
    let other = CommandId::generate();
    let args = |second: CommandId| -> Vec<OsString> {
        vec![
            "serve".into(),
            "--email".into(),
            "owner@example.test".into(),
            "--workspace".into(),
            "workspace".into(),
            "--mode".into(),
            "auto".into(),
            "--resume".into(),
            first.to_string().into(),
            "--interactive".into(),
            "--resume".into(),
            second.to_string().into(),
            "--node".into(),
            node.as_os_str().into(),
            "--package".into(),
            package.as_os_str().into(),
        ]
    };
    let crate::Command::Serve(settings) = crate::command(args(other), true).unwrap() else {
        panic!("serve command")
    };
    assert_eq!(settings.resume, [first, other]);
    assert!(settings.interactive);
    assert!(matches!(
        crate::command(args(first), true),
        Err(Error::Usage)
    ));
}

#[test]
fn the_permission_ceiling_is_read_only_unless_the_owner_chooses_another() {
    use std::ffi::OsString;

    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().canonicalize().unwrap();
    let node = package.join("node-test-fixture");
    fs::write(&node, "").unwrap();
    fs::write(package.join("cli.js"), "").unwrap();
    fs::write(
        package.join("package.json"),
        r#"{"name":"@nanoagents/nano-harness"}"#,
    )
    .unwrap();
    let settings = |extra: &[&str]| -> Result<Box<crate::Settings>, Error> {
        let mut args: Vec<OsString> = [
            "serve",
            "--email",
            "owner@example.test",
            "--workspace",
            "workspace",
            "--mode",
            "auto",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        args.extend(extra.iter().map(OsString::from));
        args.extend([
            OsString::from("--node"),
            node.as_os_str().into(),
            OsString::from("--package"),
            package.as_os_str().into(),
        ]);
        match crate::command(args, false)? {
            crate::Command::Serve(settings) => Ok(settings),
            _ => panic!("serve command"),
        }
    };
    let serve = |extra: &[&str]| settings(extra).map(|settings| settings.permission);
    // Nothing chosen means read-only; a stronger ceiling must be named.
    assert_eq!(serve(&[]).unwrap(), Permission::ReadOnly);
    assert_eq!(
        serve(&["--permission", "read-only"]).unwrap(),
        Permission::ReadOnly
    );
    assert_eq!(
        serve(&["--permission", "full-access"]).unwrap(),
        Permission::FullAccess
    );
    // Native needs an approval chain this host lacks: refused with the cause.
    assert!(matches!(
        serve(&["--permission", "native"]),
        Err(Error::Permission(reason)) if reason.contains("approval")
    ));
    for bad in ["Native", "workspace-write", "", "--interactive"] {
        assert!(
            matches!(serve(&["--permission", bad]), Err(Error::Usage)),
            "{bad}"
        );
    }
    assert!(matches!(
        serve(&["--permission", "read-only", "--permission", "read-only"]),
        Err(Error::Usage)
    ));
    let codex = Some(NativeHistoryFormat::CodexRolloutV1);
    assert_eq!(
        settings(&["--permission", "full-access"])
            .unwrap()
            .ceiling(codex),
        Permission::ReadOnly
    );
    let opted_in = settings(&["--accept-codex-workspace-write"]).unwrap();
    assert_eq!(opted_in.ceiling(codex), Permission::WorkspaceWrite);
    assert_eq!(opted_in.ceiling(None), Permission::ReadOnly);
    for (signed, expected) in [
        (Permission::ReadOnly, Permission::ReadOnly),
        (Permission::WorkspaceWrite, Permission::WorkspaceWrite),
        (Permission::Native, Permission::ReadOnly),
        (Permission::FullAccess, Permission::ReadOnly),
    ] {
        let decision = crate::permission::decide_checkpoint(
            codex,
            signed,
            opted_in.ceiling(codex),
            crate::permission::approval_chain(),
        )
        .unwrap();
        assert_eq!(decision.mode, expected);
    }
}

#[tokio::test]
async fn a_live_session_reports_the_mode_it_was_started_with() {
    let temp = tempfile::tempdir().unwrap();
    let key = IdentityKey::generate().unwrap();
    let store = OwnershipStore::open(&temp.path().join("work.sqlite3"), &key).unwrap();
    let id = CommandId::generate();
    let mut sessions = Sessions::default();
    assert_eq!(sessions.permission(id), None);
    let (control, _requests) = mpsc::channel(1);
    sessions.0.insert(
        id,
        Session {
            native_provider: false,
            work: store.create_work().unwrap(),
            permission: Permission::ReadOnly,
            runner: tokio::spawn(std::future::pending::<()>()),
            input: None,
            control,
            known: crate::web_send::Known::for_test(temp.path()),
            native_path: temp.path().join("history.jsonl"),
        },
    );
    assert!(sessions.contains(id));
    // The recorded mode of the live process, not the one its sender signed.
    assert_eq!(sessions.permission(id), Some(Permission::ReadOnly));
    assert_eq!(sessions.permission(CommandId::generate()), None);
}

#[test]
fn hand_back_needs_an_idle_session_after_an_explicitly_completed_turn() {
    let mut gate = TurnGate::new();
    // A session that has only started or been restored has completed nothing.
    assert!(!gate.settled());
    gate.prompt_sent();
    assert!(!gate.settled());
    gate.status(SessionStatus::Running);
    gate.turn(TurnOutcome::Succeeded);
    // The turn finished, but the native session is not idle yet.
    assert!(!gate.settled());
    gate.status(SessionStatus::Idle);
    assert!(gate.settled());
    // A new prompt in flight withdraws it until that turn also completes.
    gate.prompt_sent();
    gate.status(SessionStatus::Idle);
    assert!(!gate.settled());
    for outcome in [TurnOutcome::Failed, TurnOutcome::Interrupted] {
        gate.turn(outcome);
        assert!(!gate.settled());
    }
    // Idle may be reported before the completion of the same turn.
    gate.turn(TurnOutcome::Succeeded);
    assert!(gate.settled());
    gate.status(SessionStatus::Running);
    assert!(!gate.settled());
}

#[test]
fn unattended_admission_matches_only_the_configured_grant_controller() {
    use piui_nano::execution_hosts::{ChannelPurpose, RelayEvent};
    let approved = DeviceId::parse("dev_EBESExQVFhcYGRobHB0eHw").unwrap();
    let foreign = DeviceId::parse("dev_AAECAwQFBgcICQoLDA0ODw").unwrap();
    let event = |purpose| RelayEvent::ChannelOpen {
        channel_id: "channel".into(),
        host_id: HostId::parse("hst_AAECAwQFBgcICQoLDA0ODw").unwrap(),
        controller_device_id: approved.clone(),
        purpose,
    };
    let grant = event(ChannelPurpose::Grant {
        grant_id: GrantId::generate().unwrap(),
    });
    assert!(crate::unattended_controller(&grant, Some(&approved)));
    assert!(!crate::unattended_controller(&grant, Some(&foreign)));
    assert!(!crate::unattended_controller(&grant, None));
    assert!(!crate::unattended_controller(
        &event(ChannelPurpose::Pairing),
        Some(&approved)
    ));
}

#[tokio::test]
#[ignore = "set PIUI_TEST_NANO_NODE and PIUI_TEST_NANO_PACKAGE to the verified installed harness"]
async fn real_installed_nano_restores_the_owned_native_session() {
    let node = std::env::var_os("PIUI_TEST_NANO_NODE")
        .expect("test Node")
        .into();
    let package = std::env::var_os("PIUI_TEST_NANO_PACKAGE")
        .expect("test package")
        .into();
    let installed = Installed::open(node, package).expect("verified installed fixture");
    let temp = tempfile::tempdir().expect("fixture root");
    let parent = temp.path().canonicalize().expect("absolute fixture root");
    let root = private_directory(&parent.join("nano")).expect("private target");
    let from_key = IdentityKey::generate().expect("source key");
    let target_key = IdentityKey::generate().expect("target key");
    let mut source =
        OwnershipStore::open(&parent.join("source.sqlite3"), &from_key).expect("source state");
    let mut target =
        OwnershipStore::open(&root.join("ownership.sqlite3"), &target_key).expect("target state");
    let work = source.create_work().expect("local work");
    let native_id = "01992858-7a9b-7b51-8262-430a9956ea75";
    let timestamp = "2026-01-01T00:00:00.000Z";
    let history = format!(
        "{}\n{}\n",
        json!({
            "type": "session", "version": 3, "id": native_id, "timestamp": timestamp,
            "cwd": parent.join("another-machine"),
        }),
        json!({
            "type": "message", "id": "deaf1000", "parentId": null, "timestamp": timestamp,
            "message": {"role": "user", "timestamp": 1767225600000u64,
                "content": [{"type": "text", "text": "Continue this work."}]},
        })
    );
    let describe = |bytes: &[u8]| json!({ "sha256": format!("{:x}", Sha256::digest(bytes)), "size": bytes.len() });
    let mut file = describe(b"project working file");
    file["path"] = json!("README.md");
    let mut attachment = describe(b"attached bytes");
    attachment["id"] = json!("report");
    attachment["path"] = json!("report.txt");
    let checkpoint = describe(history.as_bytes());
    let manifest = serde_json::to_vec(&json!({
        "version": 1, "nativeId": native_id, "checkpoint": checkpoint, "files": [file],
        "attachments": [attachment],
    }))
    .expect("fixture manifest");
    let digest = Sha256::digest(&manifest).into();
    let offer = source
        .offer(&work, target_key.spki(), digest)
        .expect("source fenced");
    let inbox = root.join("inbox").join(offer.id.to_string());
    let objects = inbox.join("objects");
    fs::create_dir_all(&objects).expect("received objects");
    fs::write(inbox.join("manifest.json"), &manifest).expect("received manifest");
    let object = |entry: &Value| objects.join(entry["sha256"].as_str().expect("object id"));
    fs::write(object(&checkpoint), &history).expect("received native history");
    fs::write(object(&file), b"project working file").expect("received project bytes");
    fs::write(object(&attachment), b"attached bytes").expect("received attachment");
    let prepared = prepare_installed_checkpoint(
        &installed.node,
        &installed.cli,
        &root,
        &offer.id.to_string(),
        digest,
    )
    .await
    .expect("actual Nano Harness prepares checkpoint");
    assert_eq!(
        fs::read(prepared.project_path.join("README.md")).unwrap(),
        b"project working file"
    );
    assert_eq!(
        fs::read(&prepared.attachments[0].path).unwrap(),
        b"attached bytes"
    );
    let record = crate::Admission {
        handover: offer.clone(),
        account: AccountId::parse("headless-test").unwrap(),
        workspace: "test-workspace".into(),
        permission: Permission::ReadOnly,
    };
    record.write(&root).unwrap();
    assert!(crate::Admission::load(&root, offer.id).unwrap() == record);
    let changed = crate::Admission {
        workspace: "different-workspace".into(),
        ..record
    };
    assert!(matches!(changed.write(&root), Err(Error::Refused)));
    let ownership_db = root.join("ownership.sqlite3");
    assert!(!target.owns_received(&offer).unwrap());
    assert!(!owns_transferred_generation(&ownership_db, &offer));
    let ready = target
        .prepare(&offer, from_key.spki(), prepared.manifest_sha256, &[])
        .unwrap();
    assert!(!target.owns_received(&offer).unwrap());
    let released = source.release_after_stop(&offer, &ready).unwrap();
    assert_eq!(
        target.accept(&released, from_key.spki()).unwrap(),
        Activation::Accepted
    );
    assert!(target.owns_received(&offer).unwrap());
    assert!(!source.can_execute(&work).unwrap());
    assert!(owns_transferred_generation(&ownership_db, &offer));
    let foreign_generation = Handover {
        generation: offer.generation + 1,
        ..offer.clone()
    };
    assert!(!owns_transferred_generation(
        &ownership_db,
        &foreign_generation
    ));

    let agent_dir = private_directory(&root.join("agent")).unwrap();
    let mode = serde_json::from_value::<NanoModeV1>(json!({
        "id": "auto", "name": "Auto", "tier": "mixed", "available": true, "input": ["text"], "reasoning": false,
    })).expect("local entitlement fixture");
    assert_eq!(mode.id, NanoModeIdV1::Auto);
    let model = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let model_url = format!("http://{}/v1", model.local_addr().unwrap());
    let gateway = tokio::spawn(answer_model(model));
    let agent =
        prepare_pi_agent_dir(&agent_dir, &model_url, &[mode], NANO_GUARD_EXTENSION_SOURCE).unwrap();
    prepare_pi_bundled_assets(&agent_dir, NANO_BUNDLED_ASSETS).unwrap();
    let config = resume_config(
        &prepared,
        Permission::ReadOnly,
        WorkspaceModel {
            id: "auto".into(),
            provider: Some("nano".into()),
            name: "Auto".into(),
            thinking_levels: None,
        },
        NanoRuntimeLaunch {
            agent_dir,
            bundle_cache_dir: root,
            guard_extension: Some(agent.guard_path),
            relay_key: NanoRelayKey::new("synthetic-nano-credential"),
        },
    )
    .unwrap();
    let (runtime, mut events) =
        NativeRuntime::spawn_installed_nano(config, &installed.node, &installed.cli)
            .await
            .expect("actual native startup");
    assert!(
        confirmed_binding(&mut events, &prepared),
        "uses exact restored identity and file"
    );
    let prompt = "Summarize this transferred report.";
    events
        .buffer_while(runtime.prompt(prompt.to_owned(), PromptMode::Prompt))
        .await
        .unwrap();
    let mut assistant = false;
    loop {
        match events.recv().await.expect("native turn remains readable") {
            NativeEvent::Block { block }
                if block.kind == BlockKind::Assistant && block.status == BlockStatus::Complete =>
            {
                assistant |=
                    block.text.as_deref() == Some("A synthetic response from the local fixture.");
            }
            NativeEvent::TurnCompleted { outcome } => {
                assert_eq!(outcome, TurnOutcome::Succeeded);
                break;
            }
            NativeEvent::Status {
                status: SessionStatus::Failed | SessionStatus::Closed,
            } => panic!("native turn did not run"),
            _ => {}
        }
    }
    assert!(assistant);
    let input = gateway.await.unwrap().to_string();
    assert!(input.contains("Continue this work."));
    assert!(input.contains(prompt));
    runtime.terminate().await.unwrap();
}

pub(crate) async fn answer_model(server: tokio::net::TcpListener) -> Value {
    let (socket, _) = server.accept().await.unwrap();
    let mut socket = BufReader::new(socket);
    let mut request = String::new();
    socket.read_line(&mut request).await.unwrap();
    assert!(request.starts_with("POST /v1/chat/completions HTTP/"));
    let mut content_length = None;
    loop {
        let mut line = String::new();
        assert!(socket.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = size.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; content_length.expect("native request body")];
    socket.read_exact(&mut body).await.unwrap();
    let first = json!({"id":"fixture", "object":"chat.completion.chunk", "created":1, "model":"auto",
        "choices":[{"index":0,"delta":{"role":"assistant", "content":"A synthetic response from the local fixture."},"finish_reason":null}]
    });
    let finish = json!({"id":"fixture", "object":"chat.completion.chunk", "created":1, "model":"auto",
        "choices":[{"index":0,"delta":{},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":2,"completion_tokens":2,"total_tokens":4}
    });
    let reply = format!("data: {first}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    );
    socket
        .get_mut()
        .write_all(response.as_bytes())
        .await
        .unwrap();
    serde_json::from_slice(&body).unwrap()
}
