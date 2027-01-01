mod pairing;
mod secure;

pub use pairing::PairingKey;
pub use secure::{SecureReader, SecureWriter, accept, connect};

use enigo::agent::Token;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Message {
	Hello { width: u32, height: u32 },
	Frame(Vec<u8>),
	Input(Token),
}

/// Both programs can be started with a double-click, and Windows closes that window as soon as they end.
pub fn hold_window_open() {
	println!("Press Enter to close this window.");
	let _ = std::io::stdin().read_line(&mut String::new());
}
