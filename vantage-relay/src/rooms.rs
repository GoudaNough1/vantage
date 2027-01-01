//! Joins two sockets and passes bytes between them. Everything that goes through is already encrypted.

use axum::extract::ws::{Message, WebSocket};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::{interval, sleep, timeout};

const PING_EVERY: Duration = Duration::from_secs(20);
const SILENCE: Duration = Duration::from_secs(70);

#[derive(Default)]
pub struct Rooms {
	waiting: Mutex<HashMap<String, oneshot::Sender<WebSocket>>>,
	open: AtomicUsize,
}

impl Rooms {
	pub fn in_use(&self) -> bool {
		self.open.load(Ordering::Relaxed) > 0
	}

	/// Holds the room open. It has to happen before the other side hears about it.
	pub fn reserve(&self, room: &str) -> Reserved<'_> {
		let (sender, arrival) = oneshot::channel();
		self.waiting.lock().unwrap().insert(room.to_string(), sender);
		self.open.fetch_add(1, Ordering::Relaxed);
		Reserved {
			rooms: self,
			room: room.to_string(),
			arrival,
		}
	}

	pub async fn arrive(&self, room: &str, mut socket: WebSocket) {
		let waiting = self.waiting.lock().unwrap().remove(room);
		let socket = match waiting {
			Some(waiting) => waiting.send(socket).err(),
			None => {
				let _ = socket.send(Message::Text("nobody".into())).await;
				None
			}
		};
		if let Some(mut socket) = socket {
			let _ = socket.send(Message::Text("nobody".into())).await;
		}
	}
}

pub struct Reserved<'a> {
	rooms: &'a Rooms,
	room: String,
	arrival: oneshot::Receiver<WebSocket>,
}

impl Drop for Reserved<'_> {
	fn drop(&mut self) {
		self.rooms.waiting.lock().unwrap().remove(&self.room);
		self.rooms.open.fetch_sub(1, Ordering::Relaxed);
	}
}

impl Reserved<'_> {
	/// Waits for the other side, then stays until either one leaves.
	pub async fn serve(&mut self, mut socket: WebSocket, patience: Duration, met: impl FnOnce()) {
		let Some(mut other) = self.wait(&mut socket, patience).await else {
			let _ = socket.send(Message::Text("nobody".into())).await;
			return;
		};
		met();
		for side in [&mut socket, &mut other] {
			if side.send(Message::Text("ready".into())).await.is_err() {
				return;
			}
		}
		let (to_one, from_one) = socket.split();
		let (to_other, from_other) = other.split();
		tokio::select! {
			() = forward(from_one, to_other) => {}
			() = forward(from_other, to_one) => {}
		}
	}

	async fn wait(&mut self, socket: &mut WebSocket, patience: Duration) -> Option<WebSocket> {
		let mut ping = interval(PING_EVERY);
		let give_up = sleep(patience);
		tokio::pin!(give_up);
		loop {
			tokio::select! {
				other = &mut self.arrival => return other.ok(),
				() = &mut give_up => return None,
				message = timeout(SILENCE, socket.recv()) => {
					if !matches!(message, Ok(Some(Ok(Message::Ping(_) | Message::Pong(_))))) {
						return None;
					}
				}
				_ = ping.tick() => socket.send(Message::Ping(Default::default())).await.ok()?,
			}
		}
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
