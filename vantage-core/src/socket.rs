use futures_util::{SinkExt, Stream, StreamExt};
use std::io::{Error, ErrorKind, Result};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

// The website shuts itself off when nobody is using it, and the first connection has to wake it up.
const WAKE_TIMEOUT: Duration = Duration::from_secs(90);
// It pings every 20 seconds, so this much silence means the connection died.
const SILENCE: Duration = Duration::from_secs(70);
// Small on purpose. Anything waiting in here is delay on the screen.
const BUFFER: usize = 64 * 1024;

pub async fn open(address: &str, secret: Option<&str>) -> Result<Socket> {
	let mut request = address
		.replacen("http", "ws", 1)
		.into_client_request()
		.map_err(Error::other)?;
	if let Some(secret) = secret {
		let bearer = format!("Bearer {secret}").parse().map_err(Error::other)?;
		request.headers_mut().insert("authorization", bearer);
	}
	let (socket, _) = timeout(WAKE_TIMEOUT, connect_async_with_config(request, None, true))
		.await
		.map_err(|_| Error::new(ErrorKind::TimedOut, "no answer"))?
		.map_err(Error::other)?;
	Ok(socket)
}

/// Waits for the website to say the other side is there.
pub async fn expect(socket: &mut Socket, word: &str) -> Result<()> {
	loop {
		match next(socket).await? {
			Message::Text(text) if text == word => return Ok(()),
			Message::Text(_) => return Err(Error::new(ErrorKind::NotFound, "nobody was there")),
			Message::Close(_) => return Err(ErrorKind::ConnectionAborted.into()),
			_ => {}
		}
	}
}

async fn next<S>(socket: &mut S) -> Result<Message>
where
	S: Stream<Item = std::result::Result<Message, tungstenite::Error>> + Unpin,
{
	match timeout(SILENCE, socket.next()).await? {
		Some(message) => message.map_err(Error::other),
		None => Err(ErrorKind::ConnectionAborted.into()),
	}
}

/// The pairing code only knows how to read and write bytes, so this turns the WebSocket into a plain stream.
pub fn bridge(socket: Socket) -> DuplexStream {
	let (near, far) = duplex(BUFFER);
	let (mut from_app, mut to_app) = tokio::io::split(far);
	let (mut to_site, mut from_site) = socket.split();

	tokio::spawn(async move {
		let incoming = async {
			loop {
				match next(&mut from_site).await {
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
					|| to_site
						.send(Message::Binary(bytes[..len].to_vec().into()))
						.await
						.is_err()
				{
					break;
				}
			}
			let _ = to_site.close().await;
		};
		tokio::select! {
			() = incoming => {}
			() = outgoing => {}
		}
	});
	near
}
