//! PCs wait on Azure Web PubSub, which is free for this, so the website only runs while somebody is using it.

use crate::seal::{now, pass};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

const HUB: &str = "vantage";
const VERSION: &str = "2024-12-01";
const DAYS: u64 = 7 * 24 * 60 * 60;

pub struct Waiting {
	endpoint: String,
	key: String,
}

impl Waiting {
	/// Reads the connection string Azure gives you: Endpoint=https://...;AccessKey=...;Version=1.0;
	pub fn parse(connection: &str) -> Option<Self> {
		let part = |name: &str| {
			connection
				.split(';')
				.find_map(|part| part.trim().strip_prefix(name)?.strip_prefix('='))
		};
		Some(Self {
			endpoint: part("Endpoint")?.trim_end_matches('/').to_string(),
			key: part("AccessKey")?.to_string(),
		})
	}

	/// The address one PC listens on. All it can do there is hear that somebody wants it.
	pub fn address_for(&self, pc: &str) -> String {
		let path = format!("/client/hubs/{HUB}");
		let claims = json!({"aud": format!("{}{path}", self.endpoint), "sub": pc, "exp": now() + DAYS});
		let socket = self.endpoint.replacen("http", "ws", 1);
		format!("{socket}{path}?access_token={}", pass(&self.key, &claims))
	}

	pub async fn is_there(&self, web: &Client, pc: &str) -> bool {
		let address = self.user(pc, "");
		let answer = web.head(&address).bearer_auth(self.pass_for(&address)).send().await;
		answer.is_ok_and(|answer| answer.status() == StatusCode::OK)
	}

	pub async fn tell(&self, web: &Client, pc: &str, news: &Value) {
		let address = self.user(pc, "/:send");
		let sent = web
			.post(&address)
			.bearer_auth(self.pass_for(&address))
			.json(news)
			.send()
			.await
			.and_then(reqwest::Response::error_for_status);
		if let Err(e) = sent {
			eprintln!("vantage-relay: couldn't reach a waiting PC: {}", e.without_url());
		}
	}

	fn user(&self, pc: &str, action: &str) -> String {
		format!(
			"{}/api/hubs/{HUB}/users/{pc}{action}?api-version={VERSION}",
			self.endpoint
		)
	}

	fn pass_for(&self, address: &str) -> String {
		pass(&self.key, &json!({"aud": address, "exp": now() + 300}))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn reads_the_string_azure_gives_out() {
		let waiting = Waiting::parse("Endpoint=https://a.webpubsub.azure.com;AccessKey=ab+/c=;Version=1.0;").unwrap();
		assert_eq!(waiting.key, "ab+/c=");
		assert!(
			waiting
				.address_for("desk")
				.starts_with("wss://a.webpubsub.azure.com/client/hubs/vantage?access_token=ey")
		);
		assert!(Waiting::parse("nonsense").is_none());
	}
}
