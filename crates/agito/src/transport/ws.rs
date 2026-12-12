//! WebSocket connections, used for Chromium on Windows, for attaching to a running browser,
//! and for Firefox (BiDi).

use async_trait::async_trait;
use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::log::describe_endpoint;
use super::socket::{SocketPair, SocketReceiver, SocketSender};
use crate::error::{Error, Result};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Connects to a DevTools or BiDi WebSocket endpoint.
pub async fn connect(endpoint: &str) -> Result<SocketPair> {
    // Screenshots and large DOM snapshots arrive as single messages, so no size caps.
    let config = WebSocketConfig::default()
        .max_message_size(None)
        .max_frame_size(None);
    let (stream, _) = tokio_tungstenite::connect_async_with_config(endpoint, Some(config), true)
        .await
        .map_err(|e| {
            // tungstenite's errors do not quote the URL today; the replace keeps that true
            // if one ever does.
            let shown = describe_endpoint(endpoint);
            let reason = e.to_string().replace(endpoint, &shown);
            Error::other(format!("could not connect to {shown}: {reason}"))
        })?;
    let (sink, stream) = stream.split();
    Ok(SocketPair::new(WsSender { sink }, WsReceiver { stream }))
}

struct WsSender {
    sink: SplitSink<Ws, Message>,
}

#[async_trait]
impl SocketSender for WsSender {
    async fn send(&mut self, message: String) -> std::io::Result<()> {
        self.sink
            .send(Message::text(message))
            .await
            .map_err(std::io::Error::other)
    }

    async fn close(&mut self) {
        let _ = self.sink.close().await;
    }
}

struct WsReceiver {
    stream: SplitStream<Ws>,
}

#[async_trait]
impl SocketReceiver for WsReceiver {
    async fn recv(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        loop {
            match self.stream.next().await {
                None => return Ok(None),
                Some(Err(e)) => return Err(std::io::Error::other(e)),
                Some(Ok(Message::Text(text))) => return Ok(Some(text.as_bytes().to_vec())),
                Some(Ok(Message::Binary(bytes))) => return Ok(Some(bytes.to_vec())),
                Some(Ok(Message::Close(_))) => return Ok(None),
                Some(Ok(_)) => continue,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn connect_errors_keep_tokens_and_credentials_out() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        for endpoint in [
            format!("ws://user:pass@127.0.0.1:{port}/devtools/browser/x?token=y"),
            format!("ws://127.0.0.1:{port}?token=y"),
        ] {
            let Err(err) = connect(&endpoint).await else {
                panic!("{endpoint} connected");
            };
            let err = err.to_string();
            assert!(err.contains(&format!("ws://127.0.0.1:{port}")), "{err}");
            for secret in ["user", "pass", "token", "devtools"] {
                assert!(!err.contains(secret), "{endpoint} gave {err}");
            }
        }
    }
}
