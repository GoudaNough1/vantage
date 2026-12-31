use crate::{Message, PairingKey};
use snow::{Builder, HandshakeState, StatelessTransportState};
use std::io::{Error, ErrorKind, Result};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;

// Both sides mix in the pairing key and a fresh key made for this connection. Without the right code
// the handshake fails, and a code that leaks later can't unlock a session somebody recorded.
const NOISE: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"vantage 1";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

const MAX_RECORD: usize = 65535;
const TAG: usize = 16;
const MAX_CHUNK: usize = MAX_RECORD - TAG;

// The other side picks the length, so cap it. A 4K keyframe is only a few megabytes.
const MAX_MESSAGE: usize = 32 * 1024 * 1024;

pub struct SecureReader<R> {
	stream: R,
	cipher: Arc<StatelessTransportState>,
	nonce: u64,
	record: Vec<u8>,
}

pub struct SecureWriter<W> {
	stream: W,
	cipher: Arc<StatelessTransportState>,
	nonce: u64,
	record: Vec<u8>,
}

pub async fn accept<R, W>(reader: R, writer: W, key: &PairingKey) -> Result<(SecureReader<R>, SecureWriter<W>)>
where
	R: AsyncRead + Unpin,
	W: AsyncWrite + Unpin,
{
	let noise = builder(key)?.build_responder().map_err(invalid)?;
	handshake(reader, writer, noise).await
}

pub async fn connect<R, W>(reader: R, writer: W, key: &PairingKey) -> Result<(SecureReader<R>, SecureWriter<W>)>
where
	R: AsyncRead + Unpin,
	W: AsyncWrite + Unpin,
{
	let noise = builder(key)?.build_initiator().map_err(invalid)?;
	handshake(reader, writer, noise).await
}

fn builder(key: &PairingKey) -> Result<Builder<'_>> {
	Builder::new(NOISE.parse().map_err(invalid)?)
		.prologue(PROLOGUE)
		.and_then(|builder| builder.psk(0, &key.0))
		.map_err(invalid)
}

async fn handshake<R, W>(
	mut reader: R,
	mut writer: W,
	mut noise: HandshakeState,
) -> Result<(SecureReader<R>, SecureWriter<W>)>
where
	R: AsyncRead + Unpin,
	W: AsyncWrite + Unpin,
{
	let exchange = async {
		let mut record = vec![0; MAX_RECORD];
		let mut payload = vec![0; MAX_RECORD];
		while !noise.is_handshake_finished() {
			if noise.is_my_turn() {
				let len = noise.write_message(&[], &mut record).map_err(invalid)?;
				write_record(&mut writer, &record[..len]).await?;
			} else {
				let len = read_record(&mut reader, &mut record).await?;
				noise
					.read_message(&record[..len], &mut payload)
					.map_err(|_| Error::new(ErrorKind::PermissionDenied, "the pairing code doesn't match"))?;
			}
		}
		Ok::<_, Error>(())
	};
	timeout(HANDSHAKE_TIMEOUT, exchange).await??;

	let cipher = Arc::new(noise.into_stateless_transport_mode().map_err(invalid)?);
	let reader = SecureReader {
		stream: reader,
		cipher: cipher.clone(),
		nonce: 0,
		record: vec![0; MAX_RECORD],
	};
	let writer = SecureWriter {
		stream: writer,
		cipher,
		nonce: 0,
		record: vec![0; MAX_RECORD],
	};
	Ok((reader, writer))
}

impl<W: AsyncWrite + Unpin> SecureWriter<W> {
	pub async fn send(&mut self, message: &Message) -> Result<()> {
		let bytes = bincode::serde::encode_to_vec(message, bincode::config::standard()).map_err(invalid)?;
		let mut wire = Vec::with_capacity(bytes.len() + 64);
		self.seal(&(bytes.len() as u32).to_be_bytes(), &mut wire)?;
		for chunk in bytes.chunks(MAX_CHUNK) {
			self.seal(chunk, &mut wire)?;
		}
		self.stream.write_all(&wire).await
	}

	fn seal(&mut self, plain: &[u8], wire: &mut Vec<u8>) -> Result<()> {
		let len = self
			.cipher
			.write_message(self.nonce, plain, &mut self.record)
			.map_err(invalid)?;
		self.nonce += 1;
		wire.extend_from_slice(&(len as u16).to_be_bytes());
		wire.extend_from_slice(&self.record[..len]);
		Ok(())
	}
}

impl<R: AsyncRead + Unpin> SecureReader<R> {
	pub async fn receive(&mut self) -> Result<Message> {
		let mut header = [0; 4 + TAG];
		if self.receive_record(&mut header).await? != 4 {
			return Err(invalid("bad message header"));
		}
		let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
		if len > MAX_MESSAGE {
			return Err(invalid(format!("{len} byte message is too big")));
		}

		let mut bytes = Vec::new();
		let mut chunk = vec![0; MAX_RECORD];
		while bytes.len() < len {
			let received = self.receive_record(&mut chunk).await?;
			if received == 0 || bytes.len() + received > len {
				return Err(invalid("message doesn't match its length"));
			}
			bytes.extend_from_slice(&chunk[..received]);
		}
		let config = bincode::config::standard().with_limit::<MAX_MESSAGE>();
		let (message, _) = bincode::serde::decode_from_slice(&bytes, config).map_err(invalid)?;
		Ok(message)
	}

	async fn receive_record(&mut self, plain: &mut [u8]) -> Result<usize> {
		let len = read_record(&mut self.stream, &mut self.record).await?;
		let received = self
			.cipher
			.read_message(self.nonce, &self.record[..len], plain)
			.map_err(invalid)?;
		self.nonce += 1;
		Ok(received)
	}
}

async fn write_record<W: AsyncWrite + Unpin>(writer: &mut W, record: &[u8]) -> Result<()> {
	writer.write_u16(record.len() as u16).await?;
	writer.write_all(record).await
}

async fn read_record<R: AsyncRead + Unpin>(reader: &mut R, record: &mut [u8]) -> Result<usize> {
	let len = reader.read_u16().await? as usize;
	reader.read_exact(&mut record[..len]).await?;
	Ok(len)
}

fn invalid(reason: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Error {
	Error::new(ErrorKind::InvalidData, reason)
}

#[cfg(test)]
mod tests {
	use super::*;
	use enigo::agent::Token;
	use tokio::io::{DuplexStream, ReadHalf, WriteHalf, duplex, split};

	type Side = (
		SecureReader<ReadHalf<DuplexStream>>,
		SecureWriter<WriteHalf<DuplexStream>>,
	);

	async fn pair(host_key: &PairingKey, viewer_key: &PairingKey) -> (Result<Side>, Result<Side>) {
		let (host, viewer) = duplex(1 << 20);
		let (host_read, host_write) = split(host);
		let (viewer_read, viewer_write) = split(viewer);
		tokio::join!(
			accept(host_read, host_write, host_key),
			connect(viewer_read, viewer_write, viewer_key)
		)
	}

	// Seals a message with one side's cipher and hands back the bytes that would cross the network.
	async fn sealed(cipher: &Arc<StatelessTransportState>, message: &Message) -> Vec<u8> {
		let mut writer = SecureWriter {
			stream: Vec::new(),
			cipher: cipher.clone(),
			nonce: 0,
			record: vec![0; MAX_RECORD],
		};
		writer.send(message).await.unwrap();
		writer.stream
	}

	fn opener(cipher: &Arc<StatelessTransportState>, wire: Vec<u8>) -> SecureReader<std::io::Cursor<Vec<u8>>> {
		SecureReader {
			stream: std::io::Cursor::new(wire),
			cipher: cipher.clone(),
			nonce: 0,
			record: vec![0; MAX_RECORD],
		}
	}

	#[tokio::test]
	async fn big_frame_and_input_cross_both_ways() {
		let key = PairingKey::generate().unwrap();
		let (host, viewer) = pair(&key, &key).await;
		let ((mut host_read, mut host_write), (mut viewer_read, mut viewer_write)) = (host.unwrap(), viewer.unwrap());

		let sent: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
		let frame = Message::Frame(sent.clone());
		let (outcome, received) = tokio::join!(host_write.send(&frame), viewer_read.receive());
		outcome.unwrap();
		assert!(matches!(received.unwrap(), Message::Frame(bytes) if bytes == sent));

		viewer_write
			.send(&Message::Input(Token::Text("hi".into())))
			.await
			.unwrap();
		assert!(matches!(host_read.receive().await.unwrap(), Message::Input(Token::Text(text)) if text == "hi"));
	}

	#[tokio::test]
	async fn wrong_code_is_refused() {
		let (host, _) = pair(&PairingKey::generate().unwrap(), &PairingKey::generate().unwrap()).await;
		assert_eq!(host.err().unwrap().kind(), ErrorKind::PermissionDenied);
	}

	#[tokio::test]
	async fn old_unencrypted_viewer_is_refused() {
		let (host, mut old_viewer) = duplex(1024);
		let (host_read, host_write) = split(host);
		old_viewer.write_all(&[0, 32]).await.unwrap();
		old_viewer.write_all(&[1; 32]).await.unwrap();
		assert!(
			accept(host_read, host_write, &PairingKey::generate().unwrap())
				.await
				.is_err()
		);
	}

	#[tokio::test(start_paused = true)]
	async fn silent_connection_is_dropped() {
		let (host, _silent) = duplex(1024);
		let (host_read, host_write) = split(host);
		let error = accept(host_read, host_write, &PairingKey::generate().unwrap())
			.await
			.err()
			.unwrap();
		assert_eq!(error.kind(), ErrorKind::TimedOut);
	}

	#[tokio::test]
	async fn screen_contents_never_cross_in_the_clear() {
		let key = PairingKey::generate().unwrap();
		let (host, viewer) = pair(&key, &key).await;
		let secret = b"payroll.xlsx".repeat(20);
		let wire = sealed(&host.unwrap().1.cipher, &Message::Frame(secret.clone())).await;
		assert!(!wire.windows(12).any(|window| window == &secret[..12]));
		assert!(matches!(
			opener(&viewer.unwrap().0.cipher, wire).receive().await.unwrap(),
			Message::Frame(bytes) if bytes == secret
		));
	}

	#[tokio::test]
	async fn changed_or_replayed_bytes_are_refused() {
		let key = PairingKey::generate().unwrap();
		let (host, viewer) = pair(&key, &key).await;
		let (host, viewer) = (host.unwrap().1.cipher, viewer.unwrap().0.cipher);
		let wire = sealed(&host, &Message::Frame(vec![5; 100])).await;

		let mut changed = wire.clone();
		*changed.last_mut().unwrap() ^= 1;
		assert!(opener(&viewer, changed).receive().await.is_err());

		let mut replayed = opener(&viewer, [wire.clone(), wire].concat());
		assert!(replayed.receive().await.is_ok());
		assert!(replayed.receive().await.is_err());
	}
}
