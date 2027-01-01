use crate::PairingKey;
use crate::link::room;
use futures_util::{SinkExt, StreamExt};
use std::io::{Error, ErrorKind, Result};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

// The relay shuts itself off when nobody is using it, and the first connection has to wake it up.
const WAKE_TIMEOUT: Duration = Duration::from_secs(90);
// It pings every 20 seconds, so this much silence means the connection died.
const SILENCE: Duration = Duration::from_secs(70);
// Small on purpose. Anything waiting in here is delay on the screen.
const BUFFER: usize = 64 * 1024;

/// Waits at the relay until somebody asks for this PC.
pub async fn wait_for_viewer(relay: &str, key: &PairingKey) -> Result<DuplexStream> {
	let mut socket = open(relay, "host", key).await?;
	expect(&mut socket, "viewer").await?;
	Ok(bridge(socket))
}

pub async fn join_host(relay: &str, key: &PairingKey) -> Result<DuplexStream> {
	let mut socket = open(relay, "viewer", key).await?;
	expect(&mut socket, "ready").await?;
	Ok(bridge(socket))
}

async fn open(relay: &str, side: &str, key: &PairingKey) -> Result<Socket> {
	let address = format!("{}/{side}/{}", relay.replacen("http", "ws", 1), room(key));
	let connecting = connect_async_with_config(address, None, true);
	let (socket, _) = timeout(WAKE_TIMEOUT, connecting)
		.await
		.map_err(|_| Error::new(ErrorKind::TimedOut, "the relay didn't answer"))?
		.map_err(|e| Error::other(format!("couldn't reach the relay: {e}")))?;
	Ok(socket)
}

async fn expect(socket: &mut Socket, word: &str) -> Result<()> {
	loop {
		match next(socket).await? {
			Message::Text(text) if text == word => return Ok(()),
			Message::Text(text) if text == "nobody" => {
				return Err(Error::new(
					ErrorKind::NotFound,
					"that PC isn't connected. Is Vantage open on it?",
				));
			}
			Message::Close(_) => return Err(ErrorKind::ConnectionAborted.into()),
			_ => {}
		}
	}
}

async fn next<S>(socket: &mut S) -> Result<Message>
where
	S: StreamExt<Item = std::result::Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
	match timeout(SILENCE, socket.next()).await? {
		Some(message) => message.map_err(Error::other),
		None => Err(ErrorKind::ConnectionAborted.into()),
	}
}

// The pairing code only knows how to read and write bytes, so this turns the WebSocket into a plain stream.
fn bridge(socket: Socket) -> DuplexStream {
	let (near, far) = duplex(BUFFER);
	let (mut from_app, mut to_app) = tokio::io::split(far);
	let (mut to_relay, mut from_relay) = socket.split();

	tokio::spawn(async move {
		let incoming = async {
			loop {
				match next(&mut from_relay).await {
					Ok(Message::Binary(bytes)) => {
						if to_app.write_all(&bytes).await.is_err() {
							break;
						}
					}
					Ok(Message::Close(_)) | Err(_) => break,
					Ok(_) => {}
				}
			}
		};
		let outgoing = async {
			let mut bytes = vec![0; BUFFER];
			while let Ok(len) = from_app.read(&mut bytes).await {
				if len == 0
					|| to_relay
						.send(Message::Binary(bytes[..len].to_vec().into()))
						.await
						.is_err()
				{
					break;
				}
			}
			let _ = to_relay.close().await;
		};
		tokio::select! {
			() = incoming => {}
			() = outgoing => {}
		}
	});
	near
}
