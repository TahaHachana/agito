//! WebSocket connections, used for Chromium on Windows, for attaching to a running browser,
//! and for Firefox (BiDi).

use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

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
    let connector = if endpoint.starts_with("wss://") {
        Some(tls_connector()?)
    } else {
        None
    };
    let (stream, _) =
        tokio_tungstenite::connect_async_tls_with_config(endpoint, Some(config), true, connector)
            .await
            .map_err(|e| {
                Error::other(format!(
                    "could not connect to {}: {e}",
                    describe_endpoint(endpoint)
                ))
            })?;
    let (sink, stream) = stream.split();
    Ok(SocketPair::new(WsSender { sink }, WsReceiver { stream }))
}

// Pick a provider on this connection instead of installing a process-wide default;
// callers may use another rustls provider in the same process.
fn tls_connector() -> Result<Connector> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    if roots.is_empty() {
        return Err(Error::other("no usable system TLS certificate roots"));
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| Error::other(format!("could not configure TLS: {e}")))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(Connector::Rustls(Arc::new(config)))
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
