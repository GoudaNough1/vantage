use crate::PairingKey;
use sha2::{Digest, Sha256};
use std::fmt;

/// Everything needed to reach one PC through the relay, as a web address. Whoever has it can control that PC.
/// The code sits after the #, and browsers never send that part to the server.
#[derive(Clone, PartialEq, Eq)]
pub struct Link {
	pub relay: String,
	pub key: PairingKey,
	pub name: String,
}

impl Link {
	pub fn parse(text: &str) -> Option<Self> {
		let (relay, secret) = text.trim().split_once('#')?;
		let (code, name) = secret.split_once('&').unwrap_or((secret, "PC"));
		Some(Self {
			relay: clean_relay(relay)?,
			key: PairingKey::from_code(code)?,
			name: clean_name(name),
		})
	}
}

impl fmt::Display for Link {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{}/#{}&{}", self.relay, self.key.code(), clean_name(&self.name))
	}
}

/// Only https, apart from a relay running on this PC for testing.
pub fn clean_relay(address: &str) -> Option<String> {
	let address = address.trim().trim_end_matches('/');
	let local = address.starts_with("http://127.0.0.1:") || address.starts_with("http://localhost:");
	(local || address.starts_with("https://")).then(|| address.to_string())
}

fn clean_name(name: &str) -> String {
	let name: String = name
		.chars()
		.filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
		.take(40)
		.collect();
	if name.is_empty() { "PC".into() } else { name }
}

/// Both sides work out the same room from the code, and the relay can't turn it back into the code.
pub(crate) fn room(key: &PairingKey) -> String {
	let digest = Sha256::new()
		.chain_update(b"vantage room")
		.chain_update(key.0)
		.finalize();
	digest[..16].iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn link_survives_being_shared() {
		let link = Link {
			relay: "https://relay.example/secret".into(),
			key: PairingKey([9; 32]),
			name: "RILEY-DT".into(),
		};
		assert!(Link::parse(&format!("  {link}\r\n")) == Some(link));
	}

	#[test]
	fn plain_http_is_refused_unless_it_is_this_pc() {
		assert_eq!(clean_relay("http://relay.example/secret"), None);
		assert_eq!(
			clean_relay("https://relay.example/s/"),
			Some("https://relay.example/s".into())
		);
		assert!(clean_relay("http://127.0.0.1:8080/s").is_some());
		assert_eq!(clean_relay("http://127.0.0.1.example/s"), None);
	}

	#[test]
	fn room_hides_the_code() {
		let key = PairingKey([9; 32]);
		assert_eq!(room(&key).len(), 32);
		assert!(!key.code().to_lowercase().contains(&room(&key)[..8]));
		assert_ne!(room(&key), room(&PairingKey([8; 32])));
	}
}
