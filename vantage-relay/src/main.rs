use std::env;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;
use vantage_relay::{Relay, app};

const STAY_AWAKE_EVERY: Duration = Duration::from_secs(10);

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
	let token = env::var("RELAY_TOKEN").unwrap_or_default();
	if token.len() < 24 || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
		return Err("RELAY_TOKEN needs at least 24 letters and numbers".into());
	}
	let page = env::var("PAGE_DIR").unwrap_or_else(|_| "page".into());
	let port = env::var("PORT").unwrap_or_else(|_| "8080".into());

	let relay = Relay::new(token, page.into());
	if let (Ok(name), Ok(domain)) = (env::var("CONTAINER_APP_NAME"), env::var("CONTAINER_APP_ENV_DNS_SUFFIX")) {
		tokio::spawn(stay_awake(relay.clone(), format!("https://{name}.{domain}/health")));
	}
	let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await?;
	println!("vantage-relay: listening on {port}");
	axum::serve(listener, app(relay)).await?;
	Ok(())
}

// Azure counts new requests, not open connections, so five minutes into a session it would shut this off.
// Asking for its own address keeps it up while somebody is connected, and it stops once they leave.
async fn stay_awake(relay: Arc<Relay>, address: String) {
	loop {
		tokio::time::sleep(STAY_AWAKE_EVERY).await;
		if relay.in_use() {
			let address = address.clone();
			let _ = tokio::task::spawn_blocking(move || ureq::get(&address).call().map(|_| ())).await;
		}
	}
}
