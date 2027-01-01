use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::io::{Error, ErrorKind, Result};
use std::time::Duration;
use tokio::io::DuplexStream;
use vantage_core::{bridge, expect, open};

const MARK: &[u8] = b"\nVANTAGE-SITE:";

/// The website adds its own address to the end of the program when you download it.
pub fn site_in(program: &[u8]) -> Option<String> {
	let end = &program[program.len().saturating_sub(300)..];
	let at = end.windows(MARK.len()).rposition(|window| window == MARK)?;
	let address = std::str::from_utf8(&end[at + MARK.len()..]).ok()?.trim();
	is_allowed(address).then(|| address.to_string())
}

// Only https, apart from a copy running on this PC for testing.
fn is_allowed(address: &str) -> bool {
	address.starts_with("https://") || address.starts_with("http://localhost:")
}

#[derive(Deserialize)]
pub struct Me {
	pub id: String,
	pub ring: Option<String>,
	pub waiting: String,
}

pub struct Site {
	web: Client,
	address: String,
	secret: String,
}

impl Site {
	pub fn new(address: &str, secret: String) -> Result<Self> {
		if !is_allowed(address) {
			return Err(Error::new(
				ErrorKind::PermissionDenied,
				"The website's address has to start with https.",
			));
		}
		// The website might be asleep, and it takes a moment to start.
		let web = Client::builder()
			.timeout(Duration::from_secs(60))
			.build()
			.map_err(Error::other)?;
		Ok(Self {
			web,
			address: address.trim_end_matches('/').to_string(),
			secret,
		})
	}

	/// The part after the # never gets sent to the website, and the secret itself isn't in there.
	pub fn adding_page(&self, name: &str) -> String {
		let claim = Sha256::digest(&self.secret)
			.iter()
			.fold(String::new(), |mut hex, byte| {
				let _ = write!(hex, "{byte:02x}");
				hex
			});
		let name: String = name
			.chars()
			.filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
			.collect();
		format!("{}/#add={claim}&name={name}", self.address)
	}

	/// None means this PC isn't on the list.
	pub async fn me(&self) -> Result<Option<Me>> {
		let answer = self
			.web
			.get(format!("{}/pc/me", self.address))
			.bearer_auth(&self.secret)
			.send()
			.await
			.map_err(Error::other)?;
		if answer.status() == StatusCode::UNAUTHORIZED {
			return Ok(None);
		}
		let answer = answer.error_for_status().map_err(Error::other)?;
		answer.json().await.map(Some).map_err(Error::other)
	}

	/// False means another PC got there first.
	pub async fn start_ring(&self, id: &str) -> Result<bool> {
		let answer = self
			.web
			.post(format!("{}/pc/ring", self.address))
			.bearer_auth(&self.secret)
			.json(&json!({"ring": id}))
			.send()
			.await
			.map_err(Error::other)?;
		if answer.status() == StatusCode::CONFLICT {
			return Ok(false);
		}
		answer.error_for_status().map_err(Error::other)?;
		Ok(true)
	}

	pub async fn answer(&self, session: &str) -> Result<DuplexStream> {
		self.meet(&format!("live/{session}")).await
	}

	pub async fn join(&self) -> Result<DuplexStream> {
		self.meet("join").await
	}

	pub async fn let_in(&self, id: &str) -> Result<DuplexStream> {
		self.meet(&format!("join/{id}")).await
	}

	async fn meet(&self, path: &str) -> Result<DuplexStream> {
		let mut socket = open(&format!("{}/pc/{path}", self.address), Some(&self.secret)).await?;
		expect(&mut socket, "ready").await?;
		Ok(bridge(socket))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn finds_the_address_the_website_added() {
		let program = [vec![7; 5000], b"\nVANTAGE-SITE:https://my.site\n".to_vec()].concat();
		assert_eq!(site_in(&program).as_deref(), Some("https://my.site"));
		assert_eq!(site_in(&[7; 5000]), None);
		assert_eq!(site_in(b"short"), None);
		assert_eq!(site_in(b"\nVANTAGE-SITE:http://my.site\n"), None);
	}

	#[test]
	fn the_link_has_a_hash_and_never_the_secret() {
		let site = Site::new("https://my.site/", "ab".repeat(32)).unwrap();
		let link = site.adding_page("RILEY DT&x");
		assert!(link.starts_with("https://my.site/#add="));
		assert!(link.ends_with("&name=RILEYDTx"));
		assert!(!link.contains(&site.secret));
	}
}
