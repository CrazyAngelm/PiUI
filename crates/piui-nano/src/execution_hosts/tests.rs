use super::*;
use crate::testing::FakeNano;
use piui_remote_host::tls::PeerKeyStatus;
use serde_json::json;

#[tokio::test]
async fn streams_split_events_and_ends_authority_on_local_signout() {
    let server = FakeNano::start().await;
    let (chunks, stream) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut state = server.state();
        state.execution_hosts = true;
        state.execution_host_stream = Some(stream);
    }
    let (account, _) = server.signed_in().await;
    assert!(matches!(
        ExecutionHostRelay::new(&account, true),
        Err(HostRelayError::Account(NanoError::SafeMode))
    ));
    let relay = ExecutionHostRelay::new(&account, false).expect("opted-in");
    chunks
        .send(Bytes::from_static(b": heartbeat\r\ndata: {\"type\":\"rea"))
        .expect("part");
    let mut stream = relay.stream().await.expect("stream");
    chunks
        .send(Bytes::from_static(b"dy\",\"grants\":[]}\r\n\r\n"))
        .expect("part");
    assert!(
        matches!(stream.next().await.expect("event"), RelayEvent::Ready { grants } if grants.is_empty())
    );
    chunks.send(Bytes::from_static(b"data: {\"type\":\"channel-open\",\"channelId\":\"test-channel\",\"hostId\":\"hst_AAECAwQFBgcICQoLDA0ODw\",\"controllerDeviceId\":\"dev_EBESExQVFhcYGRobHB0eHw\",\"purpose\":\"grant\",\"grantId\":\"hgr_EBESExQVFhcYGRobHB0eHw\"}\n\n")).expect("open");
    assert!(matches!(
        stream.next().await.expect("grant event"),
        RelayEvent::ChannelOpen {
            purpose: ChannelPurpose::Grant { .. },
            ..
        }
    ));
    account.sign_out(false).await.expect("local signout");
    assert!(matches!(
        stream.next().await,
        Err(HostRelayError::Account(NanoError::SignInRequired))
    ));
    assert!(matches!(
        ExecutionHostRelay::new(&account, false),
        Err(HostRelayError::Account(NanoError::SignInRequired))
    ));
}

#[tokio::test]
async fn posts_only_opaque_tls_and_never_reuses_a_revoked_account() {
    let server = FakeNano::start().await;
    server.state().execution_hosts = true;
    let (account, _) = server.signed_in().await;
    let relay = ExecutionHostRelay::new(&account, false).expect("relay");
    let controller_key = IdentityKey::generate().expect("key");
    let target_key = IdentityKey::generate().expect("key");
    let mut controller = HostChannel::controller(
        "test-channel".into(),
        &controller_key,
        PeerKeyPolicy::Pinned(target_key.spki().clone()),
    )
    .expect("side");
    controller.flush(&relay).await.expect("send ClientHello");
    let frames = server.state().execution_host_posts[0]["frames"].clone();
    let frames: Vec<RelayFrameV1> = serde_json::from_value(frames).expect("frames");
    assert_eq!(frames[0].seq, 1);
    let mut target = HostChannel::target(
        "test-channel".into(),
        &target_key,
        PeerKeyPolicy::Pinned(controller_key.spki().clone()),
    )
    .expect("side");
    target
        .receive("test-channel", &frames)
        .expect("opaque ClientHello");
    deliver(&mut target, &mut controller);
    deliver(&mut controller, &mut target);
    assert_eq!(
        target.endpoints().expect("handshake").peer_key,
        PeerKeyStatus::Pinned
    );
    controller.send(b"user work").expect("inside TLS");
    deliver(&mut controller, &mut target);
    assert_eq!(
        target.take_message().as_deref(),
        Some(b"user work".as_slice())
    );
    assert!(target.receive("test-channel", &frames).is_err());
    assert!(target.endpoints().is_none());
    assert!(target.take_message().is_none());

    account.sign_out(false).await.expect("local signout");
    assert!(matches!(
        relay.post_frames("test-channel", &frames).await,
        Err(HostRelayError::Account(NanoError::SignInRequired))
    ));
    assert_eq!(server.state().execution_host_posts.len(), 1);
    assert_eq!(
        server.state().execution_host_posts[0],
        json!({ "frames": frames })
    );
}

fn deliver(from: &mut HostChannel, to: &mut HostChannel) {
    let tls = from.tls.transmit();
    assert!(!tls.is_empty());
    let frame = from.outbound.frame(&tls).expect("encode");
    to.receive("test-channel", &[frame]).expect("receive");
}
