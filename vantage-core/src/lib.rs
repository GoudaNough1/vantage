mod link;
mod pairing;
mod relay;
mod secure;

pub use link::{Link, clean_relay};
pub use pairing::{PairingKey, data_folder};
pub use relay::{join_host, wait_for_viewer};
pub use secure::{SecureReader, SecureWriter, accept, connect};

use enigo::agent::Token;
use serde::{Deserialize, Serialize};
use std::io::Write;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Message {
	Hello {
		width: u32,
		height: u32,
	},
	Frame(Vec<u8>),
	Input(Token),
	/// A key by name, from the phone page. enigo numbers its own keys differently on every system.
	Key {
		name: String,
		down: bool,
	},
}

pub fn ask(question: &str) -> std::io::Result<String> {
	print!("{question}: ");
	std::io::stdout().flush()?;
	let mut answer = String::new();
	if std::io::stdin().read_line(&mut answer)? == 0 {
		return Err(std::io::Error::other("nothing was typed in"));
	}
	Ok(answer.trim().to_string())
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

	// vantage-relay/web/messages.test.js checks the same bytes, so the phone page and this can't drift apart.
	#[test]
	fn messages_keep_the_bytes_the_phone_page_sends() {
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
		];
		for (message, bytes) in checks {
			let encoded = bincode::serde::encode_to_vec(&message, bincode::config::standard()).unwrap();
			assert_eq!(encoded, bytes, "{message:?}");
		}
	}
}
