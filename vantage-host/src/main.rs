use enigo::agent::{Agent, Token};
use enigo::{Direction, Enigo, Key, Settings};
use qrcode::render::unicode::Dense1x2;
use qrcode::{EcLevel, QrCode};
use scap::capturer::{Capturer, Options, Resolution};
use scap::frame::{Frame, FrameType};
use std::error::Error;
use std::net::{IpAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, split};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use vantage_core::{
	Link, Message, PairingKey, accept, ask, clean_relay, data_folder, hold_window_open, wait_for_viewer,
};
use vantage_host::encoder::{BgraFrame, create_encoder};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};

const PORT: u16 = 9000;
const WARMUP_FRAMES: usize = 5;
const TARGET_FPS: u32 = 30;
const RETRY: Duration = Duration::from_secs(5);
const SLOWEST_RETRY: Duration = Duration::from_secs(60);

#[tokio::main]
async fn main() {
	make_dpi_aware();
	if let Err(e) = run().await {
		eprintln!("vantage-host: {e}");
		hold_window_open();
	}
}

async fn run() -> Result<(), Box<dyn Error>> {
	let key = pairing_key(std::env::args().any(|arg| arg == "--new-code"))?;
	let listener = TcpListener::bind(("0.0.0.0", PORT)).await?;
	match local_address() {
		Ok(address) => println!("vantage-host: address {address}"),
		Err(_) => println!("vantage-host: couldn't find this PC's address, so look for IPv4 in ipconfig"),
	}
	println!("vantage-host: pairing code {}", key.code());
	let relay = saved_relay(std::env::args().any(|arg| arg == "--relay"))?;
	if let Some(relay) = &relay {
		let link = Link {
			relay: relay.clone(),
			key: key.clone(),
			name: std::env::var("COMPUTERNAME").unwrap_or_default(),
		};
		show_link(&link)?;
	}
	println!("vantage-host: waiting for a viewer. Keep this window open.");

	loop {
		let served = tokio::select! {
			nearby = listener.accept() => {
				let (socket, peer) = nearby?;
				println!("vantage-host: viewer connected from {peer}");
				socket.set_nodelay(true)?;
				let (read, write) = socket.into_split();
				serve_viewer(read, write, &key).await
			}
			stream = viewer_from_relay(relay.as_deref(), &key) => {
				println!("vantage-host: viewer connected through the relay");
				let (read, write) = split(stream);
				serve_viewer(read, write, &key).await
			}
		};
		match served {
			Ok(()) => println!("vantage-host: viewer gone, waiting for the next one..."),
			Err(e) => eprintln!("vantage-host: turned that viewer away: {e}"),
		}
	}
}

async fn viewer_from_relay(relay: Option<&str>, key: &PairingKey) -> DuplexStream {
	let Some(relay) = relay else {
		return std::future::pending().await;
	};
	let mut wait = RETRY;
	loop {
		let started = Instant::now();
		match wait_for_viewer(relay, key).await {
			Ok(stream) => return stream,
			// A connection that lasted a while and then dropped is normal. One that never opened is worth saying.
			Err(_) if started.elapsed() > SLOWEST_RETRY => wait = RETRY,
			Err(e) => {
				if wait == RETRY {
					eprintln!("vantage-host: lost the relay, trying again: {e}");
				}
				wait = (wait * 2).min(SLOWEST_RETRY);
			}
		}
		tokio::time::sleep(wait).await;
	}
}

// Asks once, the first time it runs. An empty answer is saved too, so it doesn't ask again.
fn saved_relay(ask_again: bool) -> Result<Option<String>, Box<dyn Error>> {
	let file = data_folder()?.join("relay.txt");
	if !ask_again && let Ok(saved) = std::fs::read_to_string(&file) {
		return Ok(clean_relay(&saved));
	}
	let relay = loop {
		let answer = ask("Relay address, or just Enter to only use your own network")?;
		if answer.is_empty() {
			break None;
		}
		match clean_relay(&answer) {
			Some(relay) => break Some(relay),
			None => println!("That doesn't look right. It starts with https://"),
		}
	};
	std::fs::write(file, relay.as_deref().unwrap_or_default())?;
	Ok(relay)
}

fn show_link(link: &Link) -> Result<(), Box<dyn Error>> {
	let link = link.to_string();
	let picture = QrCode::with_error_correction_level(&link, EcLevel::L)?
		.render::<Dense1x2>()
		.dark_color(Dense1x2::Light)
		.light_color(Dense1x2::Dark)
		.build();
	println!("\nScan this with your phone's camera, or open the link under it on your other PC.");
	println!("Anybody who has it can control this PC, so don't share it.\n");
	println!("{picture}\n\n{link}\n");
	Ok(())
}

// Connecting a UDP socket sends nothing. It only makes Windows pick the address it would use.
fn local_address() -> std::io::Result<IpAddr> {
	let socket = UdpSocket::bind("0.0.0.0:0")?;
	socket.connect("1.1.1.1:80")?;
	Ok(socket.local_addr()?.ip())
}

fn pairing_key(replace: bool) -> std::io::Result<PairingKey> {
	if !replace && let Some(key) = PairingKey::load("host")? {
		return Ok(key);
	}
	let key = PairingKey::generate()?;
	key.save("host")?;
	Ok(key)
}

fn make_dpi_aware() {
	// scap captures physical pixels. Without this, enigo places the mouse in scaled ones and the cursor drifts.
	unsafe {
		SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
	}
}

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
}

impl Handoff {
	fn new() -> Self {
		Self {
			slot: Mutex::new(None),
			ready: Condvar::new(),
			running: AtomicBool::new(true),
		}
	}

	fn running(&self) -> bool {
		self.running.load(Ordering::Relaxed)
	}

	fn shutdown(&self) {
		self.running.store(false, Ordering::Relaxed);
		self.ready.notify_all();
	}

	fn put(&self, frame: CapturedFrame) {
		*self.slot.lock().unwrap() = Some(frame);
		self.ready.notify_one();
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

async fn serve_viewer<R, W>(read: R, write: W, key: &PairingKey) -> std::io::Result<()>
where
	R: AsyncRead + Unpin + Send + 'static,
	W: AsyncWrite + Unpin,
{
	let (mut viewer_input, mut viewer_output) = accept(read, write, key).await?;
	println!("vantage-host: pairing code matched, sharing the screen");

	let (frame_tx, mut frame_rx) = mpsc::channel::<Message>(2);
	let handoff = Arc::new(Handoff::new());

	let capture_handoff = handoff.clone();
	let capture = thread::spawn(move || {
		if let Err(e) = capture_loop(&capture_handoff) {
			eprintln!("vantage-host: capture stopped: {e}");
		}
		capture_handoff.shutdown();
	});

	let encode_handoff = handoff.clone();
	let encode = thread::spawn(move || {
		if let Err(e) = encode_loop(&encode_handoff, &frame_tx) {
			eprintln!("vantage-host: encode stopped: {e}");
		}
		encode_handoff.shutdown();
	});

	let (input_tx, input_rx) = std::sync::mpsc::channel::<Token>();
	let injector = thread::spawn(move || inject_loop(&input_rx));

	let reader = tokio::spawn(async move {
		loop {
			match viewer_input.receive().await {
				Ok(Message::Input(token)) => {
					if input_tx.send(token).is_err() {
						break;
					}
				}
				Ok(Message::Key { name, down }) => {
					let direction = if down { Direction::Press } else { Direction::Release };
					if let Some(key) = key_named(&name)
						&& input_tx.send(Token::Key(key, direction)).is_err()
					{
						break;
					}
				}
				Ok(_) => {}
				Err(_) => break,
			}
		}
	});

	while let Some(message) = frame_rx.recv().await {
		if viewer_output.send(&message).await.is_err() {
			break;
		}
	}

	drop(frame_rx);
	handoff.shutdown();
	reader.abort();
	let _ = reader.await;
	let _ = capture.join();
	let _ = encode.join();
	let _ = injector.join();
	Ok(())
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

fn inject_loop(input_rx: &std::sync::mpsc::Receiver<Token>) {
	let mut enigo = match Enigo::new(&Settings::default()) {
		Ok(enigo) => enigo,
		Err(e) => {
			eprintln!("vantage-host: enigo init failed: {e}");
			return;
		}
	};
	while let Ok(token) = input_rx.recv() {
		if let Err(e) = enigo.execute(&token) {
			eprintln!("vantage-host: input injection failed: {e}");
		}
	}
}

fn capture_loop(handoff: &Handoff) -> Result<(), Box<dyn Error>> {
	if !scap::is_supported() {
		return Err("screen capture unsupported on this system (needs Windows 10 1903+ for Graphics Capture)".into());
	}

	let options = Options {
		fps: TARGET_FPS,
		show_cursor: true,
		show_highlight: false,
		output_type: FrameType::BGRAFrame,
		output_resolution: Resolution::Captured,
		..Default::default()
	};
	let mut capturer = Capturer::build(options)?;
	capturer.start_capture();

	for _ in 0..WARMUP_FRAMES {
		capturer.get_next_frame()?;
	}

	while handoff.running() {
		let Frame::BGRA(captured) = capturer.get_next_frame()? else {
			return Err("expected a BGRA frame from the Windows capture engine".into());
		};
		handoff.put(CapturedFrame {
			width: captured.width as u32,
			height: captured.height as u32,
			data: captured.data,
		});
	}

	capturer.stop_capture();
	Ok(())
}

fn encode_loop(handoff: &Handoff, tx: &mpsc::Sender<Message>) -> Result<(), Box<dyn Error>> {
	let start = Instant::now();

	let mut encoder = None;
	let mut last_hash: Option<u64> = None;
	while let Some(frame) = handoff.take() {
		let (width, height) = (frame.width, frame.height);
		if encoder.is_none() && tx.blocking_send(Message::Hello { width, height }).is_err() {
			break;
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
