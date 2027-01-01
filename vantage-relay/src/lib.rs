//! Joins a PC and whoever is controlling it. Everything that goes through is already encrypted with
//! their pairing code, so this only ever sees scrambled bytes.

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::{interval, timeout};

const PING_EVERY: Duration = Duration::from_secs(20);
const SILENCE: Duration = Duration::from_secs(70);
const MAX_MESSAGE: usize = 256 * 1024;
const MAX_CONNECTIONS: usize = 60;

pub struct Relay {
	token: String,
	page: PathBuf,
	waiting: Mutex<HashMap<String, (usize, oneshot::Sender<WebSocket>)>>,
	next_id: AtomicUsize,
	connections: AtomicUsize,
}

impl Relay {
	pub fn new(token: String, page: PathBuf) -> Arc<Self> {
		Arc::new(Self {
			token,
			page,
			waiting: Mutex::default(),
			next_id: AtomicUsize::new(0),
			connections: AtomicUsize::new(0),
		})
	}

	pub fn in_use(&self) -> bool {
		self.connections.load(Ordering::Relaxed) > 0
	}

	// Takes the same time whether the first letter is wrong or the last one is.
	fn allows(&self, token: &str) -> bool {
		token.len() == self.token.len()
			&& token
				.bytes()
				.zip(self.token.bytes())
				.fold(0, |diff, (a, b)| diff | (a ^ b))
				== 0
	}

	fn stop_waiting(&self, room: &str, id: usize) {
		let mut waiting = self.waiting.lock().unwrap();
		if waiting.get(room).is_some_and(|(current, _)| *current == id) {
			waiting.remove(room);
		}
	}
}

struct Connected(Arc<Relay>);

impl Connected {
	fn new(relay: &Arc<Relay>) -> Option<Self> {
		if relay.connections.fetch_add(1, Ordering::Relaxed) >= MAX_CONNECTIONS {
			relay.connections.fetch_sub(1, Ordering::Relaxed);
			return None;
		}
		Some(Self(relay.clone()))
	}
}

impl Drop for Connected {
	fn drop(&mut self) {
		self.0.connections.fetch_sub(1, Ordering::Relaxed);
	}
}

pub fn app(relay: Arc<Relay>) -> Router {
	Router::new()
		.route("/health", get(|| async { "ok" }))
		.route("/{token}", get(add_slash))
		.route("/{token}/", get(home))
		.route("/{token}/{file}", get(page_file))
		.route("/{token}/{side}/{room}", get(connect))
		.with_state(relay)
}

async fn add_slash(State(relay): State<Arc<Relay>>, Path(token): Path<String>) -> Response {
	if !relay.allows(&token) {
		return StatusCode::NOT_FOUND.into_response();
	}
	Redirect::permanent(&format!("/{token}/")).into_response()
}

async fn home(state: State<Arc<Relay>>, Path(token): Path<String>) -> Response {
	page_file(state, Path((token, "index.html".into()))).await
}

async fn page_file(State(relay): State<Arc<Relay>>, Path((token, file)): Path<(String, String)>) -> Response {
	let kind = match file.as_str() {
		"index.html" => "text/html; charset=utf-8",
		"app.js" => "text/javascript; charset=utf-8",
		"manifest.json" => "application/manifest+json",
		"icon.svg" => "image/svg+xml",
		_ => return StatusCode::NOT_FOUND.into_response(),
	};
	if !relay.allows(&token) {
		return StatusCode::NOT_FOUND.into_response();
	}
	let Ok(bytes) = tokio::fs::read(relay.page.join(&file)).await else {
		return StatusCode::NOT_FOUND.into_response();
	};
	let headers = [
		(header::CONTENT_TYPE, kind),
		(header::CACHE_CONTROL, "no-cache"),
		(header::REFERRER_POLICY, "no-referrer"),
		(header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
		(
			header::CONTENT_SECURITY_POLICY,
			"default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src 'self'; manifest-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
		),
	];
	(headers, bytes).into_response()
}

async fn connect(
	State(relay): State<Arc<Relay>>,
	Path((token, side, room)): Path<(String, String, String)>,
	upgrade: WebSocketUpgrade,
) -> Response {
	let real_room = room.len() == 32 && room.bytes().all(|b| b.is_ascii_hexdigit());
	if !relay.allows(&token) || !real_room || !matches!(side.as_str(), "host" | "viewer") {
		return StatusCode::NOT_FOUND.into_response();
	}
	let Some(connected) = Connected::new(&relay) else {
		return StatusCode::SERVICE_UNAVAILABLE.into_response();
	};
	upgrade.max_message_size(MAX_MESSAGE).on_upgrade(async move |socket| {
		if side == "host" {
			serve_host(&connected.0, &room, socket).await;
		} else {
			serve_viewer(connected, &room, socket).await;
		}
	})
}

async fn serve_host(relay: &Arc<Relay>, room: &str, mut host: WebSocket) {
	let id = relay.next_id.fetch_add(1, Ordering::Relaxed);
	let (found, mut viewer) = oneshot::channel();
	// The newest one wins, so a PC that lost its connection can come straight back.
	relay.waiting.lock().unwrap().insert(room.to_string(), (id, found));

	let mut ping = interval(PING_EVERY);
	let viewer = loop {
		tokio::select! {
			found = &mut viewer => break found.ok(),
			message = timeout(SILENCE, host.recv()) => {
				if !matches!(message, Ok(Some(Ok(Message::Ping(_) | Message::Pong(_))))) {
					break None;
				}
			}
			_ = ping.tick() => {
				if host.send(Message::Ping(Default::default())).await.is_err() {
					break None;
				}
			}
		}
	};
	relay.stop_waiting(room, id);

	let Some(mut viewer) = viewer else { return };
	if host.send(Message::Text("viewer".into())).await.is_err() {
		let _ = viewer.send(Message::Text("nobody".into())).await;
		return;
	}
	if viewer.send(Message::Text("ready".into())).await.is_err() {
		return;
	}
	let (to_host, from_host) = host.split();
	let (to_viewer, from_viewer) = viewer.split();
	tokio::select! {
		() = forward(from_host, to_viewer) => {}
		() = forward(from_viewer, to_host) => {}
	}
}

async fn serve_viewer(connected: Connected, room: &str, mut viewer: WebSocket) {
	let host = connected.0.waiting.lock().unwrap().remove(room);
	let Some((_, host)) = host else {
		let _ = viewer.send(Message::Text("nobody".into())).await;
		return;
	};
	if let Err(mut viewer) = host.send(viewer) {
		let _ = viewer.send(Message::Text("nobody".into())).await;
	}
}

async fn forward(mut from: SplitStream<WebSocket>, mut to: SplitSink<WebSocket, Message>) {
	let mut ping = interval(PING_EVERY);
	loop {
		let message = tokio::select! {
			message = timeout(SILENCE, from.next()) => match message {
				Ok(Some(Ok(message @ Message::Binary(_)))) => message,
				Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
				_ => break,
			},
			_ = ping.tick() => Message::Ping(Default::default()),
		};
		if to.send(message).await.is_err() {
			break;
		}
	}
	let _ = to.close().await;
}
