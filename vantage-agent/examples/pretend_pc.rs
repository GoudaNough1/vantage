//! A PC with a test picture for a screen, for trying the website on something other than Windows.
//!
//! cargo run --release -p vantage-agent --example pretend_pc -- http://localhost:8080 DESK /tmp/desk

use openh264::encoder::Encoder;
use openh264::formats::{RgbSliceU8, YUVBuffer};
use std::io::Result;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::io::{DuplexStream, split};
use vantage_agent::{Desktop, Files, Status, run};
use vantage_core::{Message, PairingKey, accept};

const SCREENS: [(usize, usize, [u8; 3]); 2] = [(1920, 1080, [90, 120, 160]), (1280, 1024, [70, 130, 90])];

struct Pretend;

impl Desktop for Pretend {
	fn open(&self, address: &str) {
		println!("OPEN {address}");
	}

	fn show(&self, status: Status) {
		println!("STATUS {status:?}");
	}

	async fn ask(&self, question: String) -> bool {
		println!("ASK {}", question.replace('\n', " "));
		true
	}

	async fn share(&self, stream: DuplexStream, key: PairingKey) -> Result<()> {
		let (read, write) = split(stream);
		let (mut input, mut output) = accept(read, write, &key).await?;
		println!("SHARING");
		if !std::env::args().any(|arg| arg == "old") {
			output.send(&Message::SmoothScroll).await?;
		}
		let showing = Arc::new(AtomicU32::new(0));
		let wanted = showing.clone();
		let listen = async move {
			while let Ok(message) = input.receive().await {
				println!("GOT {message:?}");
				if let Message::Show(screen) = message {
					wanted.store(screen, Ordering::Relaxed);
				}
			}
			Ok(())
		};
		let send = async {
			loop {
				let screen = showing.load(Ordering::Relaxed);
				let (width, height, color) = SCREENS[screen as usize];
				output
					.send(&Message::Screens {
						count: 2,
						showing: screen,
					})
					.await?;
				let (w, h) = (width as u32, height as u32);
				output.send(&Message::Hello { width: w, height: h }).await?;
				let mut encoder = Encoder::new().map_err(std::io::Error::other)?;
				let mut frame = 0;
				while showing.load(Ordering::Relaxed) == screen {
					let picture = draw(width, height, color, frame);
					let picture = YUVBuffer::from_rgb_source(RgbSliceU8::new(&picture, (width, height)));
					let encoded = encoder.encode(&picture).map_err(std::io::Error::other)?.to_vec();
					output.send(&Message::Frame(encoded)).await?;
					frame += 1;
					tokio::time::sleep(Duration::from_millis(30)).await;
				}
			}
		};
		tokio::select! {
			outcome = listen => outcome,
			outcome = send => outcome,
		}
	}
}

// A checkerboard with a bar going across it, so you can tell it's moving.
fn draw(width: usize, height: usize, color: [u8; 3], frame: usize) -> Vec<u8> {
	let bar = frame * 20 % width;
	(0..height)
		.flat_map(|y| (0..width).map(move |x| (x, y)))
		.flat_map(|(x, y)| match (x / 120 + y / 120) % 2 {
			_ if (bar..bar + 80).contains(&x) => [240, 60, 40],
			0 => color,
			_ => [40; 3],
		})
		.collect()
}

#[tokio::main]
async fn main() {
	let args: Vec<String> = std::env::args().skip(1).collect();
	let [site, name, folder, ..] = args.as_slice() else {
		panic!("needs the website, a name and a folder");
	};
	let files = Files::new(folder.into()).unwrap();
	println!("DONE {:?}", run(site, name, files, Arc::new(Pretend)).await);
}
