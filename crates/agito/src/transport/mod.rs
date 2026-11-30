//! Protocol transports: sockets, the CDP connection, sessions and capabilities.

pub mod capabilities;
pub mod cdp;
pub mod events;
pub mod log;
pub mod pipe;
pub mod session;
pub mod socket;
pub mod ws;

pub use capabilities::Capabilities;
pub use cdp::{CdpConnection, ConnectionOptions, ConnectionState, TransportError};
pub use events::{EventStream, RawEvent, TypedEventStream, event_key};
pub use log::ProtocolLogOptions;
pub use session::{CdpSession, CdpSessionRegistry, Session, SessionRegistry};
pub use socket::{SocketPair, SocketReceiver, SocketSender};

/// Reads a browser-side stream to its end and closes it.
pub(crate) async fn read_stream(
    session: &std::sync::Arc<dyn Session>,
    handle: String,
) -> crate::error::Result<Vec<u8>> {
    let mut data = Vec::new();
    let read = async {
        loop {
            let chunk = session
                .send(&agito_protocol::cdp::io::ReadParams {
                    handle: handle.clone(),
                    ..Default::default()
                })
                .await?;
            if chunk.base64_encoded == Some(true) {
                let bytes =
                    base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &chunk.data)
                        .map_err(|e| {
                            crate::error::Error::other(format!(
                                "the browser sent invalid base64: {e}"
                            ))
                        })?;
                data.extend(bytes);
            } else {
                data.extend(chunk.data.as_bytes());
            }
            if chunk.eof {
                return Ok::<(), crate::error::Error>(());
            }
        }
    };
    let outcome = read.await;
    let _ = session
        .send(&agito_protocol::cdp::io::CloseParams { handle })
        .await;
    outcome.map(|()| data)
}
