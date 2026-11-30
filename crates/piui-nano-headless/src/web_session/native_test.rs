use super::*;
use crate::native::tests::answer_model;
use crate::web_import::{CLOSING, OPENING};
use serde_json::json;

#[tokio::test]
#[ignore = "set PIUI_TEST_NANO_NODE and PIUI_TEST_NANO_PACKAGE to the verified installed harness"]
async fn an_imported_web_dialog_opens_and_reopens_in_the_native_harness() {
    let node =
        std::path::PathBuf::from(std::env::var_os("PIUI_TEST_NANO_NODE").expect("test Node"));
    let package = std::path::PathBuf::from(
        std::env::var_os("PIUI_TEST_NANO_PACKAGE").expect("test Nano package"),
    );
    let installed = native::Installed::open(node, package).expect("verified local installation");
    let fixture = tempfile::tempdir().expect("fixture");
    let root = fixture.path().canonicalize().expect("fixture path");
    let project = private_directory(&root.join("imported-dialog")).expect("private dialog");
    let sessions = private_directory(&root.join("history")).expect("private history directory");
    let agent_dir = private_directory(&root.join("agent")).expect("private agent config");
    let history = sessions.join(HISTORY);
    let mode = serde_json::from_value(json!({
        "id":"auto", "name":"Auto", "tier":"mixed", "available":true,
        "input":["text"], "reasoning":false
    }))
    .expect("local entitlement");
    let model = WorkspaceModel {
        id: "auto".into(),
        provider: Some("nano".into()),
        name: "Auto".into(),
        thinking_levels: None,
    };
    let first = "First local request";
    let second = "Continue the same dialog after restart";
    let context = format!("{OPENING}\nReference from the verified Web dialog\n{CLOSING}");

    for text in [first, second] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let reply = tokio::spawn(answer_model(listener));
        let agent = prepare_pi_agent_dir(
            &agent_dir,
            &url,
            std::slice::from_ref(&mode),
            NANO_GUARD_EXTENSION_SOURCE,
        )
        .unwrap();
        prepare_pi_bundled_assets(&agent_dir, NANO_BUNDLED_ASSETS).unwrap();
        let config = session_config(
            &project,
            (&sessions, &history),
            model.clone(),
            Permission::ReadOnly,
            NanoRuntimeLaunch {
                agent_dir: agent_dir.clone(),
                bundle_cache_dir: root.clone(),
                guard_extension: Some(agent.guard_path),
                relay_key: NanoRelayKey::new("synthetic-fixture-lease"),
            },
        );
        let (runtime, mut events) =
            NativeRuntime::spawn_installed_nano(config, &installed.node, &installed.cli)
                .await
                .expect("native startup");
        let snapshot = events.buffer_while(runtime.snapshot()).await.unwrap();
        assert!(bound(&snapshot, &sessions));
        let holds_reference = holds_reference_block(&snapshot.blocks);
        assert_eq!(holds_reference, text == second);
        let request = with_reference((!holds_reference).then_some(context.as_str()), text);
        events
            .buffer_while(runtime.prompt(request, PromptMode::Prompt))
            .await
            .expect("native prompt");
        loop {
            if let NativeEvent::TurnCompleted { outcome } =
                events.recv().await.expect("native turn")
            {
                assert_eq!(outcome, TurnOutcome::Succeeded);
                break;
            }
        }
        let model_request = reply.await.unwrap();
        let sent = model_request["messages"]
            .as_array()
            .expect("model messages");
        let users: Vec<_> = sent
            .iter()
            .filter(|entry| entry["role"] == "user")
            .collect();
        assert_eq!(users.len(), if text == first { 1 } else { 2 });
        let current = users.last().expect("current user message").to_string();
        assert!(current.contains(text));
        assert_eq!(current.contains(OPENING), text == first);
        runtime.terminate().await.unwrap();
    }
    assert!(history.is_file());
}
