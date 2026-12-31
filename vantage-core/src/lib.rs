use enigo::agent::Token;
use serde::{Deserialize, Serialize};
use std::io::{Error, ErrorKind};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

// === Protocol ===

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Message {
	Hello { width: u32, height: u32 },
	Frame(Vec<u8>),
	Input(Token),
}

// The other side picks the length, so cap it. A 4K keyframe is only a few megabytes.
const MAX_MESSAGE: usize = 32 * 1024 * 1024;

fn encode(message: &Message) -> Result<Vec<u8>, bincode::error::EncodeError> {
	bincode::serde::encode_to_vec(message, bincode::config::standard())
}

fn decode(bytes: &[u8]) -> Result<Message, bincode::error::DecodeError> {
	let (message, _) =
		bincode::serde::decode_from_slice(bytes, bincode::config::standard().with_limit::<MAX_MESSAGE>())?;
	Ok(message)
}

// === Length-prefixed framing ===

pub async fn write_message<W: AsyncWrite + Unpin>(writer: &mut W, message: &Message) -> std::io::Result<()> {
	let bytes = encode(message).map_err(invalid)?;
	writer.write_u32(bytes.len() as u32).await?;
	writer.write_all(&bytes).await?;
	Ok(())
}

pub async fn read_message<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<Message> {
	let len = reader.read_u32().await? as usize;
	if len > MAX_MESSAGE {
		return Err(invalid(format!("{len} byte message is too big")));
	}
	let mut bytes = vec![0u8; len];
	reader.read_exact(&mut bytes).await?;
	decode(&bytes).map_err(invalid)
}

fn invalid(reason: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Error {
	Error::new(ErrorKind::InvalidData, reason)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn frame_survives_the_trip() {
		let sent: Vec<u8> = (0..300_000).map(|i| i as u8).collect();
		let mut wire = Vec::new();
		write_message(&mut wire, &Message::Frame(sent.clone())).await.unwrap();
		let Message::Frame(received) = read_message(&mut wire.as_slice()).await.unwrap() else {
			panic!("expected a frame");
		};
		assert_eq!(received, sent);
	}

	#[tokio::test]
	async fn oversized_length_is_refused() {
		let wire = u32::MAX.to_be_bytes();
		let error = read_message(&mut wire.as_slice()).await.unwrap_err();
		assert_eq!(error.kind(), ErrorKind::InvalidData);
	}
}
