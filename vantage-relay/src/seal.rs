use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |since| since.as_secs())
}

pub fn encode(bytes: &[u8]) -> String {
	URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode(text: &str) -> Option<Vec<u8>> {
	URL_SAFE_NO_PAD.decode(text).ok()
}

pub fn random() -> String {
	let mut bytes = [0; 32];
	getrandom::fill(&mut bytes).expect("the system always has random numbers");
	encode(&bytes)
}

pub fn hash(text: &str) -> String {
	Sha256::digest(text).iter().fold(String::new(), |mut hex, byte| {
		let _ = write!(hex, "{byte:02x}");
		hex
	})
}

fn mac(key: &[u8], message: &str) -> Hmac<Sha256> {
	let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
	mac.update(message.as_bytes());
	mac
}

/// Something a browser can hold for us but not change. The purpose keeps one kind from passing as another.
pub fn seal(key: &[u8], purpose: &str, text: &str) -> String {
	let text = encode(text.as_bytes());
	let proof = mac(key, &format!("{purpose}.{text}")).finalize().into_bytes();
	format!("{text}.{}", encode(&proof))
}

pub fn unseal(key: &[u8], purpose: &str, sealed: &str) -> Option<String> {
	let (text, proof) = sealed.split_once('.')?;
	mac(key, &format!("{purpose}.{text}"))
		.verify_slice(&decode(proof)?)
		.ok()?;
	String::from_utf8(decode(text)?).ok()
}

/// The signed pass Web PubSub wants on every call.
pub fn pass(key: &str, claims: &serde_json::Value) -> String {
	let head = encode(br#"{"alg":"HS256","typ":"JWT"}"#);
	let body = format!("{head}.{}", encode(claims.to_string().as_bytes()));
	let proof = mac(key.as_bytes(), &body).finalize().into_bytes();
	format!("{body}.{}", encode(&proof))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn sealed_text_cannot_be_changed_or_reused_for_something_else() {
		let sealed = seal(b"key", "session", "phone|5");
		assert_eq!(unseal(b"key", "session", &sealed).as_deref(), Some("phone|5"));
		assert_eq!(unseal(b"key", "signin", &sealed), None);
		assert_eq!(unseal(b"other", "session", &sealed), None);
		let other = format!("{}.{}", encode(b"laptop|5"), sealed.split_once('.').unwrap().1);
		assert_eq!(unseal(b"key", "session", &other), None);
	}

	#[test]
	fn pass_matches_a_known_one() {
		let claims: serde_json::Value = serde_json::from_str(r#"{"a":1}"#).unwrap();
		assert_eq!(pass("secret", &claims), KNOWN);
	}

	const KNOWN: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhIjoxfQ.57TF7smP9XDhIexBqPC-F1toZReYZLWb_YRU5tv0sxM";
}
