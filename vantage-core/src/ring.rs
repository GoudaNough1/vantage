//! One secret that all of your own PCs and devices share, like a key ring. The website never gets it.
//! A new one gets it from one that already has it, once you've checked that both show the same number.

use crate::PairingKey;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::future::Future;
use std::io::{Error, ErrorKind, Result};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;
use x25519_dalek::{EphemeralSecret, PublicKey};

// Long enough to walk over to the other one and read a number.
const PATIENCE: Duration = Duration::from_secs(5 * 60);
const SEALED: usize = 32 + 16;

#[derive(Clone, PartialEq, Eq)]
pub struct Ring([u8; 32]);

impl Ring {
	pub fn generate() -> Result<Self> {
		PairingKey::generate().map(|key| Self(key.0))
	}

	pub fn from_key(key: PairingKey) -> Self {
		Self(key.0)
	}

	pub fn to_key(&self) -> PairingKey {
		PairingKey(self.0)
	}

	/// Lets the website tell whether two devices have the same ring without knowing what it is.
	pub fn id(&self) -> String {
		hex(&hash(&[b"vantage ring", &self.0])[..16])
	}

	pub fn key_for(&self, pc: &str) -> PairingKey {
		PairingKey(hash(&[b"vantage pc", &self.0, pc.as_bytes()]))
	}
}

/// The side that wants the ring. It promises its key before it sees the other one, so nobody in the
/// middle can keep trying keys until the two numbers happen to match.
pub async fn ask_to_join<S, C, F>(mut stream: S, same_number: C) -> Result<Ring>
where
	S: AsyncRead + AsyncWrite + Unpin,
	C: FnOnce(String) -> F,
	F: Future<Output = bool>,
{
	let secret = EphemeralSecret::random();
	let mine = PublicKey::from(&secret);
	let promise = promise(&mine);
	stream.write_all(&promise).await?;
	let theirs = PublicKey::from(read(&mut stream).await?);
	stream.write_all(mine.as_bytes()).await?;

	let agreed = Agreed::new(secret, &theirs, &promise, &theirs, &mine)?;
	// Either side can say yes first, and a no from either one ends it right away.
	let same = async {
		match same_number(agreed.number.clone()).await {
			true => Ok(()),
			false => Err(refused()),
		}
	};
	let ((), sealed) = tokio::try_join!(same, read::<_, SEALED>(&mut stream))?;
	let ring = agreed
		.cipher
		.decrypt(&Nonce::default(), sealed.as_slice())
		.map_err(|_| refused())?;
	Ok(Ring(ring.try_into().map_err(|_| refused())?))
}

/// The side that already has the ring.
pub async fn let_in<S, C, F>(mut stream: S, ring: &Ring, same_number: C) -> Result<()>
where
	S: AsyncRead + AsyncWrite + Unpin,
	C: FnOnce(String) -> F,
	F: Future<Output = bool>,
{
	let secret = EphemeralSecret::random();
	let mine = PublicKey::from(&secret);
	let promised: [u8; 32] = read(&mut stream).await?;
	stream.write_all(mine.as_bytes()).await?;
	let theirs = PublicKey::from(read(&mut stream).await?);
	if promise(&theirs) != promised {
		return Err(refused());
	}

	let agreed = Agreed::new(secret, &theirs, &promised, &mine, &theirs)?;
	if !same_number(agreed.number.clone()).await {
		return Err(refused());
	}
	let sealed = agreed
		.cipher
		.encrypt(&Nonce::default(), ring.0.as_slice())
		.map_err(|_| refused())?;
	stream.write_all(&sealed).await?;
	stream.flush().await?;
	// Hanging up early could cut it off, so wait for the other side to go first.
	let _ = timeout(PATIENCE, stream.read(&mut [0])).await;
	Ok(())
}

struct Agreed {
	number: String,
	cipher: ChaCha20Poly1305,
}

impl Agreed {
	fn new(
		secret: EphemeralSecret,
		theirs: &PublicKey,
		promise: &[u8],
		member: &PublicKey,
		joiner: &PublicKey,
	) -> Result<Self> {
		let shared = secret.diffie_hellman(theirs);
		if !shared.was_contributory() {
			return Err(refused());
		}
		let (member, joiner) = (member.as_bytes(), joiner.as_bytes());
		let digits = hash(&[b"vantage number", promise, member, joiner]);
		let digits = u32::from_be_bytes([digits[0], digits[1], digits[2], digits[3]]) % 1_000_000;
		let key = hash(&[b"vantage ring key", shared.as_bytes(), promise, member, joiner]);
		Ok(Self {
			number: format!("{:03} {:03}", digits / 1000, digits % 1000),
			// Used for one message and thrown away, which is why the nonce can stay at zero.
			cipher: ChaCha20Poly1305::new(Key::from_slice(&key)),
		})
	}
}

fn promise(key: &PublicKey) -> [u8; 32] {
	hash(&[b"vantage promise", key.as_bytes()])
}

fn hash(parts: &[&[u8]]) -> [u8; 32] {
	let mut digest = Sha256::new();
	for part in parts {
		digest.update(part);
	}
	digest.finalize().into()
}

async fn read<S: AsyncRead + Unpin, const N: usize>(stream: &mut S) -> Result<[u8; N]> {
	let mut bytes = [0; N];
	timeout(PATIENCE, stream.read_exact(&mut bytes)).await??;
	Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
	bytes.iter().fold(String::new(), |mut text, byte| {
		let _ = write!(text, "{byte:02x}");
		text
	})
}

fn refused() -> Error {
	Error::new(ErrorKind::PermissionDenied, "the two didn't match")
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::Mutex;
	use tokio::io::duplex;

	#[tokio::test]
	async fn both_show_the_same_number_and_the_ring_gets_across() {
		let ring = Ring::generate().unwrap();
		let (joiner, member) = duplex(1024);
		let seen = Mutex::new(Vec::new());
		let yes = |number: String| {
			seen.lock().unwrap().push(number);
			async { true }
		};
		let (joined, let_in) = tokio::join!(ask_to_join(joiner, yes), let_in(member, &ring, yes));
		let_in.unwrap();
		assert!(joined.unwrap() == ring);
		let seen = seen.into_inner().unwrap();
		assert_eq!(seen[0], seen[1]);
		assert_eq!(seen[0].len(), 7);
	}

	#[tokio::test]
	async fn no_on_either_side_means_no_ring() {
		for (joiner_says, member_says) in [(true, false), (false, true)] {
			let ring = Ring::generate().unwrap();
			let (joiner, member) = duplex(1024);
			let (joined, _) = tokio::join!(
				ask_to_join(joiner, |_| async move { joiner_says }),
				let_in(member, &ring, |_| async move { member_says })
			);
			assert!(joined.is_err());
		}
	}

	#[tokio::test]
	async fn somebody_in_the_middle_makes_the_numbers_differ() {
		let ring = Ring::generate().unwrap();
		let (joiner, middle_a) = duplex(1024);
		let (middle_b, member) = duplex(1024);
		let numbers = Mutex::new(Vec::new());
		let look = |number: String| {
			numbers.lock().unwrap().push(number);
			async { false }
		};
		let fake = Ring::generate().unwrap();
		let _ = tokio::join!(
			ask_to_join(joiner, look),
			let_in(middle_a, &fake, |_| async { false }),
			ask_to_join(middle_b, |_| async { false }),
			let_in(member, &ring, look)
		);
		let numbers = numbers.into_inner().unwrap();
		assert_ne!(numbers[0], numbers[1]);
	}

	#[tokio::test]
	async fn a_key_that_was_not_promised_is_refused() {
		let (mut joiner, member) = duplex(1024);
		let ring = Ring::generate().unwrap();
		let cheat = async {
			joiner.write_all(&[7; 32]).await.unwrap();
			read::<_, 32>(&mut joiner).await.unwrap();
			joiner.write_all(&[9; 32]).await.unwrap();
		};
		let (_, result) = tokio::join!(cheat, let_in(member, &ring, |_| async { true }));
		assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
	}

	// vantage-relay/web/join.test.js checks the same values.
	#[test]
	fn every_pc_gets_its_own_key() {
		let ring = Ring([9; 32]);
		assert_eq!(ring.id(), RING_ID);
		assert_eq!(hex(&ring.key_for("desk").0), DESK_KEY);
		assert!(ring.key_for("desk") != ring.key_for("laptop"));
	}

	const RING_ID: &str = "eccba7fcb993db589df7ac1970c69f0a";
	const DESK_KEY: &str = "6f3c2f13195e6b8e437f69ead5bd2a50744a7cbca8e0af1a73d153ffb8daa486";
}
