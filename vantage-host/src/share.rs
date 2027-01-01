//! Shares this PC's screen with one viewer, and plays their mouse and keyboard.

use crate::encoder::{BgraFrame, create_encoder};
use crate::screens::{Screen, list_screens, move_mouse, nudge_mouse, stay_on, turn_wheel};
use enigo::agent::{Agent, Token};
use enigo::{Button, Coordinate, Direction, Enigo, Key, Mouse, Settings};
use std::error::Error;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc::{Receiver, channel};
use vantage_core::{Message, PairingKey, accept};
use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::settings::{ColorFormat, CursorCaptureSettings, DrawBorderSettings, Settings as CaptureSettings};

const TARGET_FPS: u32 = 30;

// === Capture to encode handoff ===

struct CapturedFrame {
	width: u32,
	height: u32,
	data: Vec<u8>,
}

// Holds only the newest frame. When encoding falls behind, older frames get dropped instead of queued.
struct Handoff {
	slot: Mutex<Option<CapturedFrame>>,
	ready: Condvar,
	running: AtomicBool,
	started: AtomicBool,
}

impl Handoff {
	fn new() -> Self {
		Self {
			slot: Mutex::new(None),
			ready: Condvar::new(),
			running: AtomicBool::new(true),
			started: AtomicBool::new(false),
		}
	}

	fn running(&self) -> bool {
		self.running.load(Ordering::Relaxed)
	}

	fn shutdown(&self) {
		// Held so a thread that's about to wait can't miss it.
		let _slot = self.slot.lock().unwrap();
		self.running.store(false, Ordering::Relaxed);
		self.ready.notify_all();
	}

	fn put(&self, frame: CapturedFrame) {
		self.started.store(true, Ordering::Relaxed);
		*self.slot.lock().unwrap() = Some(frame);
		self.ready.notify_all();
	}

	fn wait_for_shutdown(&self) {
		let mut slot = self.slot.lock().unwrap();
		while self.running() {
			slot = self.ready.wait(slot).unwrap();
		}
	}

	fn take(&self) -> Option<CapturedFrame> {
		let mut slot = self.slot.lock().unwrap();
		loop {
			if let Some(frame) = slot.take() {
				return Some(frame);
			}
			if !self.running() {
				return None;
			}
			slot = self.ready.wait(slot).unwrap();
		}
	}
}

/// Returns once the viewer leaves, or right away if they don't have the right key.
pub async fn share_screen<R, W>(read: R, write: W, key: &PairingKey) -> std::io::Result<()>
where
	R: AsyncRead + Unpin + Send + 'static,
	W: AsyncWrite + Unpin,
{
	let (mut viewer_input, mut viewer_output) = accept(read, write, key).await?;
	viewer_output.send(&Message::SmoothScroll).await?;
	let screens = list_screens();
	let first = *screens
		.first()
		.ok_or_else(|| std::io::Error::other("this PC has no screen"))?;

	let showing = Arc::new(Mutex::new(first));
	let (input_tx, input_rx) = std::sync::mpsc::channel::<Play>();
	let injected = showing.clone();
	thread::spawn(move || inject_loop(&input_rx, &injected));

	// Reading can't be stopped halfway through a message, so it gets a task of its own.
	let (wanted_tx, mut wanted) = channel(4);
	let reader = tokio::spawn(async move {
		while let Ok(message) = viewer_input.receive().await {
			let play = match message {
				Message::Input(token) => Some(Play::Token(token)),
				Message::Wheel { x, y } => Some(Play::Wheel(x, y)),
				Message::Key { name, down } => key_named(&name).map(|key| {
					let direction = if down { Direction::Press } else { Direction::Release };
					Play::Token(Token::Key(key, direction))
				}),
				Message::Show(screen) => {
					let _ = wanted_tx.send(screen as usize).await;
					None
				}
				_ => None,
			};
			if let Some(play) = play
				&& input_tx.send(play).is_err()
			{
				break;
			}
		}
	});
	let _reader = StopOnDrop(reader);

	let mut stream = Stream::start(0, first, screens.len());
	loop {
		tokio::select! {
			message = stream.frames.recv() => {
				let Some(message) = message else {
					return Err(std::io::Error::other("the screen couldn't be captured"));
				};
				if viewer_output.send(&message).await.is_err() {
					return Ok(());
				}
			}
			screen = wanted.recv() => {
				let Some(number) = screen else { return Ok(()) };
				if let Some(screen) = screens.get(number) {
					*showing.lock().unwrap() = *screen;
					stream = Stream::start(number, *screen, screens.len());
				}
			}
		}
	}
}

struct StopOnDrop(tokio::task::JoinHandle<()>);

impl Drop for StopOnDrop {
	fn drop(&mut self) {
		self.0.abort();
	}
}

/// One screen being captured and encoded, until it's dropped.
struct Stream {
	frames: Receiver<Message>,
	handoff: Arc<Handoff>,
}

impl Drop for Stream {
	fn drop(&mut self) {
		self.handoff.shutdown();
	}
}

impl Stream {
	fn start(number: usize, screen: Screen, count: usize) -> Self {
		let (frame_tx, frames) = channel(2);
		let handoff = Arc::new(Handoff::new());

		let capture = handoff.clone();
		thread::spawn(move || {
			if let Err(e) = capture_loop(&capture, screen) {
				eprintln!("vantage: capture stopped: {e}");
			}
			capture.shutdown();
		});

		let encode = handoff.clone();
		thread::spawn(move || {
			let screens = Message::Screens {
				count: count as u32,
				showing: number as u32,
			};
			if frame_tx.blocking_send(screens).is_ok()
				&& let Err(e) = encode_loop(&encode, &frame_tx)
			{
				eprintln!("vantage: encode stopped: {e}");
			}
			encode.shutdown();
		});

		// Windows only sends a picture when something changes, and nothing might be moving.
		let waiting = handoff.clone();
		thread::spawn(move || {
			while waiting.running() && !waiting.started.load(Ordering::Relaxed) {
				nudge_mouse();
			}
		});
		Self { frames, handoff }
	}
}

// The names browsers use for keys.
fn key_named(name: &str) -> Option<Key> {
	let mut letters = name.chars();
	if let (Some(letter), None) = (letters.next(), letters.next()) {
		return Some(Key::Unicode(letter));
	}
	Some(match name {
		"Shift" => Key::Shift,
		"Control" => Key::Control,
		"Alt" => Key::Alt,
		"Meta" => Key::Meta,
		"Enter" => Key::Return,
		"Backspace" => Key::Backspace,
		"Tab" => Key::Tab,
		"Escape" => Key::Escape,
		"Delete" => Key::Delete,
		"Insert" => Key::Insert,
		"ArrowUp" => Key::UpArrow,
		"ArrowDown" => Key::DownArrow,
		"ArrowLeft" => Key::LeftArrow,
		"ArrowRight" => Key::RightArrow,
		"Home" => Key::Home,
		"End" => Key::End,
		"PageUp" => Key::PageUp,
		"PageDown" => Key::PageDown,
		"CapsLock" => Key::CapsLock,
		"F1" => Key::F1,
		"F2" => Key::F2,
		"F3" => Key::F3,
		"F4" => Key::F4,
		"F5" => Key::F5,
		"F6" => Key::F6,
		"F7" => Key::F7,
		"F8" => Key::F8,
		"F9" => Key::F9,
		"F10" => Key::F10,
		"F11" => Key::F11,
		"F12" => Key::F12,
		_ => return None,
	})
}

enum Play {
	Token(Token),
	Wheel(i32, i32),
}

fn inject_loop(input_rx: &std::sync::mpsc::Receiver<Play>, showing: &Mutex<Screen>) {
	let mut enigo = match Enigo::new(&Settings::default()) {
		Ok(enigo) => enigo,
		Err(e) => {
			eprintln!("vantage: enigo init failed: {e}");
			return;
		}
	};
	let mut pressed: Option<Button> = None;
	while let Ok(play) = input_rx.recv() {
		match play {
			Play::Wheel(x, y) => turn_wheel(x, y),
			// enigo only knows about the main screen.
			Play::Token(Token::MoveMouse(x, y, Coordinate::Abs)) => {
				let screen = *showing.lock().unwrap();
				move_mouse(screen.x + x, screen.y + y);
			}
			Play::Token(token) => {
				match token {
					Token::Button(button, Direction::Press) => pressed = Some(button),
					Token::Button(_, Direction::Release) => pressed = None,
					_ => {}
				}
				if let Err(e) = enigo.execute(&token) {
					eprintln!("vantage: input injection failed: {e}");
				}
			}
		}
	}
	// If the connection dropped in the middle of a drag, nobody else is going to let go. enigo does this for keys.
	if let Some(button) = pressed {
		let _ = enigo.button(button, Direction::Release);
	}
}

/// Hands over every picture Windows sends. Windows calls this on a thread of its own.
struct Capture(Arc<Handoff>);

impl GraphicsCaptureApiHandler for Capture {
	type Flags = Arc<Handoff>;
	type Error = Box<dyn Error + Send + Sync>;

	fn new(context: Context<Self::Flags>) -> Result<Self, Self::Error> {
		Ok(Self(context.flags))
	}

	fn on_frame_arrived(&mut self, frame: &mut Frame, _: InternalCaptureControl) -> Result<(), Self::Error> {
		let (width, height) = (frame.width(), frame.height());
		let data = frame.buffer()?.as_nopadding_buffer()?.to_vec();
		self.0.put(CapturedFrame { width, height, data });
		Ok(())
	}

	// The screen got unplugged or turned off.
	fn on_closed(&mut self) -> Result<(), Self::Error> {
		self.0.shutdown();
		Ok(())
	}
}

fn capture_loop(handoff: &Arc<Handoff>, screen: Screen) -> Result<(), Box<dyn Error>> {
	let _on = stay_on();
	let capture = Capture::start_free_threaded(CaptureSettings::new(
		screen.monitor(),
		CursorCaptureSettings::WithCursor,
		DrawBorderSettings::Default,
		ColorFormat::Bgra8,
		handoff.clone(),
	))?;
	handoff.wait_for_shutdown();
	capture.stop()?;
	Ok(())
}

fn encode_loop(handoff: &Handoff, tx: &tokio::sync::mpsc::Sender<Message>) -> Result<(), Box<dyn Error>> {
	let start = Instant::now();

	// Changes if somebody turns the screen or picks another resolution.
	let mut size = (0, 0);
	let mut encoder = None;
	let mut last_hash: Option<u64> = None;
	while let Some(frame) = handoff.take() {
		let (width, height) = (frame.width, frame.height);
		if size != (width, height) {
			if tx.blocking_send(Message::Hello { width, height }).is_err() {
				break;
			}
			size = (width, height);
			encoder = None;
			last_hash = None;
		}
		let encoder = encoder.get_or_insert_with(|| create_encoder(width, height, TARGET_FPS));

		let hash = frame_hash(&frame.data);
		if Some(hash) == last_hash {
			continue;
		}
		last_hash = Some(hash);

		let bgra = BgraFrame {
			width,
			height,
			data: &frame.data,
		};
		let encoded = encoder.encode(bgra, start.elapsed().as_millis() as u64)?;
		if !encoded.is_empty() && tx.blocking_send(Message::Frame(encoded)).is_err() {
			break;
		}
	}

	Ok(())
}

// FNV-1a over every eighth pixel. A change smaller than that can wait for the next one.
fn frame_hash(bgra: &[u8]) -> u64 {
	bgra.iter().step_by(32).fold(0xcbf29ce484222325, |hash, &byte| {
		(hash ^ byte as u64).wrapping_mul(0x100000001b3)
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::Duration;
	use tokio::time::timeout;

	async fn first_picture(stream: &mut Stream) {
		let picture = async {
			loop {
				match stream.frames.recv().await {
					Some(Message::Frame(_)) => break,
					Some(_) => {}
					None => panic!("the screen couldn't be captured"),
				}
			}
		};
		timeout(Duration::from_secs(20), picture)
			.await
			.expect("nothing came within 20 seconds");
	}

	// Needs a desktop to look at, so it won't pass over a plain remote shell.
	#[tokio::test]
	async fn an_idle_screen_sends_a_picture_every_time() {
		let screens = list_screens();
		for _ in 0..3 {
			let mut stream = Stream::start(0, screens[0], screens.len());
			first_picture(&mut stream).await;
		}
	}
}
