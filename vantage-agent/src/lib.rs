//! What the PC being controlled does: get added to the website once, then wait there for somebody to connect.
//! Anything that touches Windows comes in through `Desktop`.

mod files;
mod site;

pub use files::Files;
pub use site::site_in;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use site::{Me, Site};
use std::future::Future;
use std::io::{Error, ErrorKind, Result};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::DuplexStream;
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::{interval, sleep, timeout};
use tokio_tungstenite::tungstenite::Message;
use vantage_core::{PairingKey, Ring, ask_to_join, let_in};

const PING_EVERY: Duration = Duration::from_secs(30);
const SILENCE: Duration = Duration::from_secs(90);
const FIRST_RETRY: Duration = Duration::from_secs(3);
const SLOWEST_RETRY: Duration = Duration::from_secs(60);
const CHECK_IF_ADDED: Duration = Duration::from_secs(2);
const TIME_TO_ADD: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
	Connecting,
	/// Waiting for somebody to add this PC on the website.
	NeedsAdding,
	/// Added, but another device still has to let it in.
	NeedsLettingIn,
	Ready,
	InUse,
	Offline,
}

pub trait Desktop: Send + Sync + 'static {
	fn open(&self, address: &str);
	fn show(&self, status: Status);
	fn ask(&self, question: String) -> impl Future<Output = bool> + Send;
	fn share(&self, stream: DuplexStream, key: PairingKey) -> impl Future<Output = Result<()>> + Send;
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum News {
	Viewer {
		session: String,
	},
	Join {
		id: String,
		name: String,
	},
	Removed,
	#[serde(other)]
	Unknown,
}

/// Runs until this PC gets taken off the list, or nobody adds it in time.
pub async fn run<D: Desktop>(address: &str, name: &str, files: Files, desktop: Arc<D>) -> Result<()> {
	let site = Arc::new(Site::new(address, files.secret()?)?);
	let mut wait = FIRST_RETRY;
	loop {
		let started = Instant::now();
		desktop.show(Status::Connecting);
		match connect(&site, name, &files, &desktop).await {
			Err(e) if e.kind() == ErrorKind::PermissionDenied => return Err(e),
			Err(e) => eprintln!("vantage: {e}"),
			Ok(()) => {}
		}
		desktop.show(Status::Offline);
		if started.elapsed() > SLOWEST_RETRY {
			wait = FIRST_RETRY;
		}
		sleep(wait).await;
		wait = (wait * 2).min(SLOWEST_RETRY);
	}
}

async fn connect<D: Desktop>(site: &Arc<Site>, name: &str, files: &Files, desktop: &Arc<D>) -> Result<()> {
	let me = match site.me().await? {
		Some(me) => me,
		None if files.ring()?.is_some() => {
			files.forget()?;
			return Err(Error::new(
				ErrorKind::PermissionDenied,
				"This PC was taken off your list. Open Vantage again if you want it back.",
			));
		}
		None => get_added(site, name, desktop).await?,
	};
	let ring = match files.ring()? {
		Some(ring) if me.ring.as_deref() == Some(&ring.id()) => ring,
		_ => get_ring(site, &me, files, desktop).await?,
	};
	wait_for_news(site, me, ring, desktop).await
}

async fn get_added<D: Desktop>(site: &Site, name: &str, desktop: &Arc<D>) -> Result<Me> {
	desktop.show(Status::NeedsAdding);
	desktop.open(&site.adding_page(name));
	let added = async {
		loop {
			sleep(CHECK_IF_ADDED).await;
			if let Ok(Some(me)) = site.me().await {
				return me;
			}
		}
	};
	timeout(TIME_TO_ADD, added).await.map_err(|_| {
		Error::new(
			ErrorKind::PermissionDenied,
			"Nobody added this PC. Open Vantage again to retry.",
		)
	})
}

async fn get_ring<D: Desktop>(site: &Site, me: &Me, files: &Files, desktop: &Arc<D>) -> Result<Ring> {
	if me.ring.is_none() {
		let ring = Ring::generate()?;
		// Saved first, so there's never a ring on the website that nobody has.
		files.save_ring(&ring)?;
		if site.start_ring(&ring.id()).await? {
			return Ok(ring);
		}
	}
	desktop.show(Status::NeedsLettingIn);
	let stream = site.join().await?;
	let ring = ask_to_join(stream, |number| {
		desktop.ask(format!(
			"Does your other device show this number?\n\n{number}\n\nOnly say yes if they're the same."
		))
	})
	.await?;
	files.save_ring(&ring)?;
	Ok(ring)
}

/// Whoever is controlling this PC right now.
struct Viewer(Option<AbortHandle>);

impl Viewer {
	// The newest one wins. If you forgot to close it on your phone, your laptop still gets in.
	fn replace(&mut self, next: AbortHandle) {
		if let Some(last) = self.0.replace(next) {
			last.abort();
		}
	}
}

async fn wait_for_news<D: Desktop>(site: &Arc<Site>, me: Me, ring: Ring, desktop: &Arc<D>) -> Result<()> {
	let mut line = vantage_core::open(&me.waiting, None).await?;
	desktop.show(Status::Ready);
	let mut ping = interval(PING_EVERY);
	let mut tasks = JoinSet::new();
	let mut viewer = Viewer(None);
	loop {
		let message = tokio::select! {
			_ = ping.tick() => {
				line.send(Message::Ping(Default::default())).await.map_err(Error::other)?;
				continue;
			}
			Some(_) = tasks.join_next() => continue,
			message = timeout(SILENCE, line.next()) => message?.ok_or(ErrorKind::ConnectionAborted)?.map_err(Error::other)?,
		};
		let Message::Text(text) = message else {
			if matches!(message, Message::Close(_)) {
				return Ok(());
			}
			continue;
		};
		match serde_json::from_str(&text) {
			Ok(News::Viewer { session }) => {
				let (site, desktop, key) = (site.clone(), desktop.clone(), ring.key_for(&me.id));
				viewer.replace(tasks.spawn(async move {
					let outcome = async { desktop.share(site.answer(&session).await?, key).await };
					if let Err(e) = outcome.await {
						eprintln!("vantage: that viewer didn't get in: {e}");
					}
				}));
			}
			Ok(News::Join { id, name }) => {
				let (site, desktop, ring) = (site.clone(), desktop.clone(), ring.clone());
				tasks.spawn(async move {
					if let Err(e) = introduce(&site, &id, &name, &ring, &*desktop).await {
						eprintln!("vantage: {name} didn't get added: {e}");
					}
				});
			}
			Ok(News::Removed) => return Ok(()),
			Ok(News::Unknown) | Err(_) => {}
		}
	}
}

async fn introduce<D: Desktop>(site: &Site, id: &str, name: &str, ring: &Ring, desktop: &D) -> Result<()> {
	let question = format!("{name} just signed in and wants to use your PCs.\n\nIs that you?");
	if !desktop.ask(question).await {
		return Ok(());
	}
	let_in(site.let_in(id).await?, ring, |number| {
		desktop.ask(format!(
			"Does {name} show this number?\n\n{number}\n\nOnly say yes if they're the same."
		))
	})
	.await
}
