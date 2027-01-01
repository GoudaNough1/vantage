//! The list of PCs and devices. It's one small file in Azure storage, because this shuts off between uses.

use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
	/// Which shared secret everything is using. Only a fingerprint of it, never the secret.
	pub ring: Option<String>,
	pub pcs: Vec<Pc>,
	pub devices: Vec<Device>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Pc {
	pub id: String,
	pub name: String,
	/// A hash, so nobody can pretend to be the PC by reading this file.
	pub secret: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Device {
	pub id: String,
	pub name: String,
}

pub struct Memory {
	address: String,
	known: Mutex<Known>,
}

impl Memory {
	pub async fn open(web: &Client, address: String) -> Result<Self, String> {
		let broken = |e: reqwest::Error| format!("couldn't read the list of PCs: {}", e.without_url());
		let answer = web.get(&address).send().await.map_err(broken)?;
		let known = match answer.status() {
			StatusCode::NOT_FOUND => Known::default(),
			_ => answer
				.error_for_status()
				.map_err(broken)?
				.json()
				.await
				.map_err(broken)?,
		};
		Ok(Self {
			address,
			known: Mutex::new(known),
		})
	}

	pub async fn read(&self) -> Known {
		self.known.lock().await.clone()
	}

	/// Nothing counts as changed until it's saved.
	pub async fn change<T>(&self, web: &Client, change: impl FnOnce(&mut Known) -> T) -> Result<T, String> {
		let mut known = self.known.lock().await;
		let mut next = known.clone();
		let outcome = change(&mut next);
		web.put(&self.address)
			.header("x-ms-blob-type", "BlockBlob")
			.json(&next)
			.send()
			.await
			.and_then(reqwest::Response::error_for_status)
			.map_err(|e| format!("couldn't save the list of PCs: {}", e.without_url()))?;
		*known = next;
		Ok(outcome)
	}
}
