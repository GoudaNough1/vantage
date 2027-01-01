use std::env;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;
use vantage_relay::{Config, Site, app};

const STAY_AWAKE_EVERY: Duration = Duration::from_secs(10);

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
	let config = Config::from_env()?;
	let health = format!("{}/health", config.address);
	let site = Site::open(config).await?;
	tokio::spawn(stay_awake(site.clone(), health));

	let port = env::var("PORT").unwrap_or_else(|_| "8080".into());
	let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await?;
	println!("vantage-relay: listening on {port}");
	axum::serve(listener, app(site)).await?;
	Ok(())
}

// Azure counts new requests, not open connections, so five minutes into a session it would shut this off.
// Asking for its own address keeps it up while somebody is connected, and it stops once they leave.
async fn stay_awake(site: Arc<Site>, health: String) {
	loop {
		tokio::time::sleep(STAY_AWAKE_EVERY).await;
		if site.in_use() {
			let _ = site.web.get(&health).send().await;
		}
	}
}
