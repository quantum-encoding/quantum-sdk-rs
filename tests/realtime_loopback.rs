//! Realtime over a real WebSocket. A loopback server speaks the xAI realtime
//! protocol, so the tokio-tungstenite handshake, frame encoding and the
//! receiver's event parsing all run end to end with no network.

// tungstenite fixes the handshake callback's signature, whose error type is a
// full HTTP response.
#![allow(clippy::result_large_err)]

use futures_util::{SinkExt, StreamExt};
use quantum_sdk::{RealtimeConfig, RealtimeEvent, realtime_connect_direct_to};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

#[tokio::test]
async fn direct_connect_sends_bearer_and_session_update_then_reads_events() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (auth_tx, auth_rx) = tokio::sync::oneshot::channel::<Option<String>>();

    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws =
            tokio_tungstenite::accept_hdr_async(tcp, move |req: &Request, resp: Response| {
                let auth = req
                    .headers()
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let _ = auth_tx.send(auth);
                Ok(resp)
            })
            .await
            .unwrap();

        // The first frame the client sends is its session.update.
        let first = ws.next().await.unwrap().unwrap();
        let text = match first {
            Message::Text(t) => t.to_string(),
            other => panic!("expected a text frame, got {other:?}"),
        };
        let update: serde_json::Value = serde_json::from_str(&text).unwrap();

        ws.send(Message::Text(
            r#"{"type":"session.updated","session":{}}"#.into(),
        ))
        .await
        .unwrap();
        ws.send(Message::Text(
            r#"{"type":"response.output_audio_transcript.delta","delta":"hi"}"#.into(),
        ))
        .await
        .unwrap();
        ws.send(Message::Text(r#"{"type":"response.done"}"#.into()))
            .await
            .unwrap();
        ws.close(None).await.ok();
        update
    });

    let url = format!("ws://{addr}/v1/realtime");
    let (sender, mut receiver) =
        realtime_connect_direct_to(&url, "tok_loopback", &RealtimeConfig::default())
            .await
            .expect("handshake with the loopback server");

    assert_eq!(
        auth_rx.await.unwrap().as_deref(),
        Some("Bearer tok_loopback")
    );
    assert!(matches!(
        receiver.recv().await,
        Some(RealtimeEvent::SessionReady)
    ));
    let mut saw_done = false;
    while let Some(event) = receiver.recv().await {
        if matches!(event, RealtimeEvent::ResponseDone) {
            saw_done = true;
            break;
        }
    }
    assert!(saw_done, "response.done reached the receiver");

    let update = server.await.unwrap();
    assert_eq!(update["type"], "session.update");
    drop(sender);
}
