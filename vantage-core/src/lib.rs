mod pairing;
mod ring;
mod secure;
mod socket;

pub use pairing::{PairingKey, data_folder};
pub use ring::{Ring, ask_to_join, let_in};
pub use secure::{SecureReader, SecureWriter, accept, connect};
pub use socket::{Socket, bridge, expect, open};

use enigo::agent::Token;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Message {
	Hello {
		width: u32,
		height: u32,
	},
	Frame(Vec<u8>),
	Input(Token),
	/// A key by name, from the website. enigo numbers its own keys differently on every system.
	Key {
		name: String,
		down: bool,
	},
	/// How many screens the PC has, and which one is being sent.
	Screens {
		count: u32,
		showing: u32,
	},
	Show(u32),
	/// Scrolling in Windows' own units, 120 to a notch. Down and right are positive.
	Wheel {
		x: i32,
		y: i32,
	},
	/// Sent first by a PC that understands Wheel. An older one would hang up on it.
	SmoothScroll,
}

/// Both programs can be started with a double-click, and Windows closes that window as soon as they end.
pub fn hold_window_open() {
	println!("Press Enter to close this window.");
	let _ = std::io::stdin().read_line(&mut String::new());
}

#[cfg(test)]
mod tests {
	use super::*;
	use enigo::{Axis, Button, Coordinate, Direction};

	// vantage-relay/web/messages.test.js checks the same bytes, so the website and this can't drift apart.
	#[test]
	fn messages_keep_the_bytes_the_website_sends() {
		let checks = [
			(Message::Input(Token::Text("hé".into())), vec![2, 0, 3, 104, 195, 169]),
			(
				Message::Input(Token::MoveMouse(1919, 5, Coordinate::Abs)),
				vec![2, 4, 251, 254, 14, 10, 0],
			),
			(
				Message::Input(Token::Button(Button::Right, Direction::Press)),
				vec![2, 3, 2, 0],
			),
			(
				Message::Input(Token::Button(Button::Left, Direction::Release)),
				vec![2, 3, 0, 1],
			),
			(Message::Input(Token::Scroll(-2, Axis::Vertical)), vec![2, 5, 3, 1]),
			(
				Message::Key {
					name: "Tab".into(),
					down: true,
				},
				vec![3, 3, 84, 97, 98, 1],
			),
			(
				Message::Hello {
					width: 2560,
					height: 200,
				},
				vec![0, 251, 0, 10, 200],
			),
			(Message::Frame(vec![7, 8]), vec![1, 2, 7, 8]),
			(Message::Screens { count: 2, showing: 1 }, vec![4, 2, 1]),
			(Message::Show(1), vec![5, 1]),
			(Message::Wheel { x: 0, y: -30 }, vec![6, 0, 59]),
			(Message::SmoothScroll, vec![7]),
		];
		for (message, bytes) in checks {
			let encoded = bincode::serde::encode_to_vec(&message, bincode::config::standard()).unwrap();
			assert_eq!(encoded, bytes, "{message:?}");
		}
	}
}
