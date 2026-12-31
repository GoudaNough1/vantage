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
