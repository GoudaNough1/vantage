use enigo::agent::Token;
use enigo::{Axis, Button, Coordinate, Direction, Key as EnigoKey};
use openh264::decoder::Decoder;
use openh264::formats::YUVSource;
use openh264::nal_units;
use softbuffer::{Context, Surface};
use std::error::Error;
use std::io::ErrorKind;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::thread;
use tokio::io::{AsyncRead, AsyncWrite, split};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use vantage_core::{Link, Message, PairingKey, SecureReader, ask, connect, data_folder, hold_window_open, join_host};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{Window, WindowId};

const PORT: u16 = 9000;
// How much of this PC's screen the window can take, which leaves room for the taskbar and title bar.
const SCREEN_SHARE: f64 = 0.85;

// === Cross-thread events ===

enum ViewerEvent {
	Connected { width: u32, height: u32 },
	Frame(DecodedFrame),
	Disconnected(String),
}

struct DecodedFrame {
	width: usize,
	height: usize,
	rgb: Vec<u8>,
}

type ViewerSurface = Surface<Arc<Window>, Arc<Window>>;

#[derive(Clone)]
enum Target {
	Nearby { address: String, key: PairingKey },
	Relay(Link),
}

// === Window application ===

struct App {
	target: Target,
	proxy: EventLoopProxy<ViewerEvent>,
	input_tx: UnboundedSender<Token>,
	input_rx: Option<UnboundedReceiver<Token>>,
	host_size: Option<(u32, u32)>,
	window: Option<Arc<Window>>,
	context: Option<Context<Arc<Window>>>,
	surface: Option<ViewerSurface>,
	frame: Option<DecodedFrame>,
	disconnected: Option<String>,
}

impl App {
	fn new(target: Target, proxy: EventLoopProxy<ViewerEvent>) -> Self {
		let (input_tx, input_rx) = tokio::sync::mpsc::unbounded_channel();
		Self {
			target,
			proxy,
			input_tx,
			input_rx: Some(input_rx),
			host_size: None,
			window: None,
			context: None,
			surface: None,
			frame: None,
			disconnected: None,
		}
	}

	fn send_input(&self, token: Token) {
		let _ = self.input_tx.send(token);
	}

	fn map_cursor(&self, position: PhysicalPosition<f64>) -> Option<Token> {
		let (host_w, host_h) = self.host_size?;
		let size = self.window.as_ref()?.inner_size();
		if size.width == 0 || size.height == 0 {
			return None;
		}
		let x = (position.x * host_w as f64 / size.width as f64).round() as i32;
		let y = (position.y * host_h as f64 / size.height as f64).round() as i32;
		Some(Token::MoveMouse(
			x.clamp(0, host_w as i32 - 1),
			y.clamp(0, host_h as i32 - 1),
			Coordinate::Abs,
		))
	}

	fn render(&mut self) -> Result<(), softbuffer::SoftBufferError> {
		let (Some(window), Some(surface), Some(frame)) = (&self.window, &mut self.surface, &self.frame) else {
			return Ok(());
		};
		let size = window.inner_size();
		let (Some(dst_w), Some(dst_h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
			return Ok(());
		};
		surface.resize(dst_w, dst_h)?;
		let mut buffer = surface.buffer_mut()?;

		let (frame_w, frame_h) = (frame.width, frame.height);
		let (dst_w, dst_h) = (size.width as usize, size.height as usize);
		for y in 0..dst_h {
			let src_row = (y * frame_h / dst_h) * frame_w;
			let dst_row = y * dst_w;
			for x in 0..dst_w {
				let src = (src_row + x * frame_w / dst_w) * 3;
				buffer[dst_row + x] =
					(frame.rgb[src] as u32) << 16 | (frame.rgb[src + 1] as u32) << 8 | frame.rgb[src + 2] as u32;
			}
		}

		window.pre_present_notify();
		buffer.present()
	}
}

impl ApplicationHandler<ViewerEvent> for App {
	fn resumed(&mut self, event_loop: &ActiveEventLoop) {
		if self.window.is_some() {
			return;
		}

		let attributes = Window::default_attributes()
			.with_title("Vantage Viewer")
			.with_inner_size(LogicalSize::new(1280.0, 720.0));
		let window = match event_loop.create_window(attributes) {
			Ok(window) => Arc::new(window),
			Err(e) => {
				eprintln!("vantage-viewer: failed to create window: {e}");
				event_loop.exit();
				return;
			}
		};

		let context = match Context::new(window.clone()) {
			Ok(context) => context,
			Err(e) => {
				eprintln!("vantage-viewer: softbuffer context failed: {e}");
				event_loop.exit();
				return;
			}
		};
		let surface = match Surface::new(&context, window.clone()) {
			Ok(surface) => surface,
			Err(e) => {
				eprintln!("vantage-viewer: softbuffer surface failed: {e}");
				event_loop.exit();
				return;
			}
		};

		self.window = Some(window);
		self.context = Some(context);
		self.surface = Some(surface);

		if let Some(input_rx) = self.input_rx.take() {
			start_network(self.target.clone(), self.proxy.clone(), input_rx);
		}
	}

	fn user_event(&mut self, event_loop: &ActiveEventLoop, event: ViewerEvent) {
		match event {
			ViewerEvent::Connected { width, height } => {
				println!("vantage-viewer: connected, host is {width}x{height}");
				self.host_size = Some((width, height));
				if let Some(window) = &self.window {
					let screen = window
						.current_monitor()
						.map_or(PhysicalSize::new(1280, 720), |monitor| monitor.size());
					let _ = window.request_inner_size(fit_window(width, height, screen));
				}
			}
			ViewerEvent::Frame(frame) => {
				self.frame = Some(frame);
				if let Some(window) = &self.window {
					window.request_redraw();
				}
			}
			ViewerEvent::Disconnected(reason) => {
				self.disconnected = Some(reason);
				event_loop.exit();
			}
		}
	}

	fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
		match event {
			WindowEvent::CloseRequested => event_loop.exit(),
			WindowEvent::Resized(_) => {
				if let Some(window) = &self.window {
					window.request_redraw();
				}
			}
			WindowEvent::RedrawRequested => {
				if let Err(e) = self.render() {
					eprintln!("vantage-viewer: render failed: {e}");
				}
			}
			WindowEvent::CursorMoved { position, .. } => {
				if let Some(token) = self.map_cursor(position) {
					self.send_input(token);
				}
			}
			WindowEvent::MouseInput { state, button, .. } if self.host_size.is_some() => {
				if let Some(token) = map_button(state, button) {
					self.send_input(token);
				}
			}
			WindowEvent::MouseWheel { delta, .. } if self.host_size.is_some() => {
				if let Some(token) = map_scroll(delta) {
					self.send_input(token);
				}
			}
			WindowEvent::KeyboardInput { event, .. } if self.host_size.is_some() => {
				if let Some(token) = map_key(&event) {
					self.send_input(token);
				}
			}
			_ => {}
		}
	}
}

// Full size if it fits, or smaller in the same shape.
fn fit_window(width: u32, height: u32, screen: PhysicalSize<u32>) -> PhysicalSize<u32> {
	let (width, height) = (width as f64, height as f64);
	let scale = (screen.width as f64 * SCREEN_SHARE / width)
		.min(screen.height as f64 * SCREEN_SHARE / height)
		.min(1.0);
	PhysicalSize::new((width * scale).round() as u32, (height * scale).round() as u32)
}

// === Input mapping (winit -> enigo tokens) ===

fn map_button(state: ElementState, button: MouseButton) -> Option<Token> {
	let button = match button {
		MouseButton::Left => Button::Left,
		MouseButton::Right => Button::Right,
		MouseButton::Middle => Button::Middle,
		MouseButton::Back => Button::Back,
		MouseButton::Forward => Button::Forward,
		_ => return None,
	};
	let direction = match state {
		ElementState::Pressed => Direction::Press,
		ElementState::Released => Direction::Release,
	};
	Some(Token::Button(button, direction))
}

fn map_scroll(delta: MouseScrollDelta) -> Option<Token> {
	let (horizontal, vertical) = match delta {
		MouseScrollDelta::LineDelta(x, y) => (x.round() as i32, y.round() as i32),
		MouseScrollDelta::PixelDelta(p) => ((p.x / 120.0).round() as i32, (p.y / 120.0).round() as i32),
	};
	if vertical != 0 {
		Some(Token::Scroll(-vertical, Axis::Vertical))
	} else if horizontal != 0 {
		Some(Token::Scroll(horizontal, Axis::Horizontal))
	} else {
		None
	}
}

// Shift, Ctrl and Alt go over as their own key events, so letters are sent unshifted. enigo gets the
// key wrong on Windows when it's handed a character that already has Shift applied.
fn map_key(event: &KeyEvent) -> Option<Token> {
	let direction = match event.state {
		ElementState::Pressed => Direction::Press,
		ElementState::Released => Direction::Release,
	};
	let key = match event.key_without_modifiers() {
		WinitKey::Named(named) => named_key(named)?,
		WinitKey::Character(text) => EnigoKey::Unicode(text.chars().next()?),
		_ => return None,
	};
	Some(Token::Key(key, direction))
}

fn named_key(named: NamedKey) -> Option<EnigoKey> {
	Some(match named {
		NamedKey::Shift => EnigoKey::Shift,
		NamedKey::Control => EnigoKey::Control,
		NamedKey::Alt => EnigoKey::Alt,
		NamedKey::Super => EnigoKey::Meta,
		NamedKey::Enter => EnigoKey::Return,
		NamedKey::Backspace => EnigoKey::Backspace,
		NamedKey::Tab => EnigoKey::Tab,
		NamedKey::Escape => EnigoKey::Escape,
		NamedKey::Space => EnigoKey::Space,
		NamedKey::Delete => EnigoKey::Delete,
		NamedKey::Insert => EnigoKey::Insert,
		NamedKey::ArrowUp => EnigoKey::UpArrow,
		NamedKey::ArrowDown => EnigoKey::DownArrow,
		NamedKey::ArrowLeft => EnigoKey::LeftArrow,
		NamedKey::ArrowRight => EnigoKey::RightArrow,
		NamedKey::Home => EnigoKey::Home,
		NamedKey::End => EnigoKey::End,
		NamedKey::PageUp => EnigoKey::PageUp,
		NamedKey::PageDown => EnigoKey::PageDown,
		NamedKey::CapsLock => EnigoKey::CapsLock,
		NamedKey::F1 => EnigoKey::F1,
		NamedKey::F2 => EnigoKey::F2,
		NamedKey::F3 => EnigoKey::F3,
		NamedKey::F4 => EnigoKey::F4,
		NamedKey::F5 => EnigoKey::F5,
		NamedKey::F6 => EnigoKey::F6,
		NamedKey::F7 => EnigoKey::F7,
		NamedKey::F8 => EnigoKey::F8,
		NamedKey::F9 => EnigoKey::F9,
		NamedKey::F10 => EnigoKey::F10,
		NamedKey::F11 => EnigoKey::F11,
		NamedKey::F12 => EnigoKey::F12,
		_ => return None,
	})
}

// === Network and decode ===

fn start_network(target: Target, proxy: EventLoopProxy<ViewerEvent>, input_rx: UnboundedReceiver<Token>) {
	thread::spawn(move || {
		let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
			Ok(runtime) => runtime,
			Err(e) => {
				let _ = proxy.send_event(ViewerEvent::Disconnected(format!("runtime init failed: {e}")));
				return;
			}
		};
		runtime.block_on(async {
			if let Err(e) = reach_host(&target, &proxy, input_rx).await {
				let _ = proxy.send_event(ViewerEvent::Disconnected(e.to_string()));
			}
		});
	});
}

async fn reach_host(
	target: &Target,
	proxy: &EventLoopProxy<ViewerEvent>,
	input_rx: UnboundedReceiver<Token>,
) -> Result<(), Box<dyn Error>> {
	match target {
		Target::Nearby { address, key } => {
			let stream = TcpStream::connect(address).await?;
			stream.set_nodelay(true)?;
			let (read, write) = stream.into_split();
			network_loop(read, write, target, key, proxy, input_rx).await
		}
		Target::Relay(link) => {
			let (read, write) = split(join_host(&link.relay, &link.key).await?);
			network_loop(read, write, target, &link.key, proxy, input_rx).await
		}
	}
}

async fn network_loop<R, W>(
	read: R,
	write: W,
	target: &Target,
	key: &PairingKey,
	proxy: &EventLoopProxy<ViewerEvent>,
	mut input_rx: UnboundedReceiver<Token>,
) -> Result<(), Box<dyn Error>>
where
	R: AsyncRead + Unpin,
	W: AsyncWrite + Unpin + Send + 'static,
{
	let (mut host_output, mut host_input) = connect(read, write, key).await.map_err(|e| match e.kind() {
		ErrorKind::TimedOut => "the host didn't answer. Is it an older version of Vantage?".to_string(),
		_ => format!("the host turned this PC away ({e}). To type the pairing code again, add --pair"),
	})?;
	let saved = match target {
		Target::Nearby { address, key } => key.save(address),
		Target::Relay(link) => save_link(link),
	};
	if let Err(e) = saved {
		eprintln!("vantage-viewer: couldn't save that PC, so you'll need to enter it again next time: {e}");
	}

	let writer = tokio::spawn(async move {
		while let Some(token) = input_rx.recv().await {
			if host_input.send(&Message::Input(token)).await.is_err() {
				break;
			}
		}
	});

	let mut decoder = Decoder::new()?;
	let result = read_frames(&mut host_output, proxy, &mut decoder).await;
	writer.abort();
	result
}

async fn read_frames<R: AsyncRead + Unpin>(
	host_output: &mut SecureReader<R>,
	proxy: &EventLoopProxy<ViewerEvent>,
	decoder: &mut Decoder,
) -> Result<(), Box<dyn Error>> {
	loop {
		match host_output.receive().await? {
			Message::Hello { width, height } => {
				if proxy.send_event(ViewerEvent::Connected { width, height }).is_err() {
					return Ok(());
				}
			}
			Message::Frame(data) => {
				for nal in nal_units(&data) {
					if let Some(yuv) = decoder.decode(nal)? {
						let (width, height) = yuv.dimensions();
						let mut rgb = vec![0u8; width * height * 3];
						yuv.write_rgb8(&mut rgb);
						if proxy
							.send_event(ViewerEvent::Frame(DecodedFrame { width, height, rgb }))
							.is_err()
						{
							return Ok(());
						}
					}
				}
			}
			Message::Input(_) | Message::Key { .. } => {}
		}
	}
}

// === Choosing a PC ===

fn saved_links() -> Vec<Link> {
	data_folder()
		.and_then(|folder| std::fs::read_to_string(folder.join("links.txt")))
		.map(|links| links.lines().filter_map(Link::parse).collect())
		.unwrap_or_default()
}

fn save_link(link: &Link) -> std::io::Result<()> {
	let mut links = saved_links();
	links.retain(|saved| saved.name != link.name);
	links.insert(0, link.clone());
	let folder = data_folder()?;
	std::fs::create_dir_all(&folder)?;
	std::fs::write(
		folder.join("links.txt"),
		links.iter().map(|link| format!("{link}\n")).collect::<String>(),
	)
}

fn choose_pc() -> Result<String, Box<dyn Error>> {
	let links = saved_links();
	for (number, link) in links.iter().enumerate() {
		println!("{}. {}", number + 1, link.name);
	}
	let question = if links.is_empty() {
		"Link or address of the other PC"
	} else {
		"Number, or the link or address of another PC"
	};
	let answer = ask(question)?;
	let saved = answer
		.parse::<usize>()
		.ok()
		.and_then(|number| links.get(number.checked_sub(1)?));
	Ok(saved.map_or(answer.clone(), Link::to_string))
}

fn with_port(address: &str) -> String {
	if address.contains(':') {
		address.to_string()
	} else {
		format!("{address}:{PORT}")
	}
}

fn ask_for_code() -> Result<PairingKey, Box<dyn Error>> {
	loop {
		let code = ask("Pairing code from the other PC")?;
		match PairingKey::from_code(&code) {
			Some(key) => return Ok(key),
			None => println!("That isn't a whole code. It's 52 letters and numbers, and the dashes don't matter."),
		}
	}
}

fn nearby(address: String, pair_again: bool) -> Result<Target, Box<dyn Error>> {
	let saved = if pair_again { None } else { PairingKey::load(&address)? };
	let key = match saved {
		Some(key) => key,
		None => ask_for_code()?,
	};
	Ok(Target::Nearby { address, key })
}

fn main() {
	if let Err(e) = run() {
		eprintln!("vantage-viewer: {e}");
		hold_window_open();
	}
}

fn run() -> Result<(), Box<dyn Error>> {
	let mut address = None;
	let mut pair_again = false;
	for arg in std::env::args().skip(1) {
		match arg.as_str() {
			"--pair" => pair_again = true,
			_ => address = Some(arg),
		}
	}
	let choice = match address {
		Some(address) => address,
		None => choose_pc()?,
	};
	let target = match Link::parse(&choice) {
		Some(link) => Target::Relay(link),
		None => nearby(with_port(&choice), pair_again)?,
	};
	match &target {
		Target::Nearby { address, .. } => println!("vantage-viewer: connecting to {address}"),
		Target::Relay(link) => println!("vantage-viewer: connecting to {} through the relay", link.name),
	}

	let event_loop = EventLoop::<ViewerEvent>::with_user_event().build()?;
	event_loop.set_control_flow(ControlFlow::Wait);
	let proxy = event_loop.create_proxy();
	let mut app = App::new(target, proxy);
	event_loop.run_app(&mut app)?;
	match app.disconnected {
		Some(reason) => Err(format!("disconnected: {reason}").into()),
		None => Ok(()),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn window_fits_a_smaller_screen() {
		let laptop = PhysicalSize::new(1920, 1200);
		assert_eq!(fit_window(2560, 1440, laptop), PhysicalSize::new(1632, 918));
		assert_eq!(fit_window(1280, 720, laptop), PhysicalSize::new(1280, 720));
	}

	#[test]
	fn adds_the_port_only_when_it_is_missing() {
		assert_eq!(with_port("192.168.1.20"), "192.168.1.20:9000");
		assert_eq!(with_port("192.168.1.20:9100"), "192.168.1.20:9100");
	}
}
