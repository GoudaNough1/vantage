use std::io::{ErrorKind, Result};
use std::path::PathBuf;
use std::{fmt::Write, fs};
use vantage_core::{PairingKey, Ring};

/// The two things a PC keeps: a secret of its own that proves who it is to the website, and the ring.
pub struct Files(PathBuf);

impl Files {
	pub fn new(folder: PathBuf) -> Result<Self> {
		fs::create_dir_all(&folder)?;
		Ok(Self(folder))
	}

	pub fn secret(&self) -> Result<String> {
		let file = self.0.join("this-pc.key");
		match fs::read_to_string(&file) {
			Ok(secret) if secret.len() == 64 => return Ok(secret),
			Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
			_ => {}
		}
		let mut bytes = [0; 32];
		getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
		let secret = bytes.iter().fold(String::new(), |mut text, byte| {
			let _ = write!(text, "{byte:02x}");
			text
		});
		fs::write(file, &secret)?;
		Ok(secret)
	}

	pub fn ring(&self) -> Result<Option<Ring>> {
		match fs::read_to_string(self.0.join("ring.key")) {
			Ok(code) => Ok(PairingKey::from_code(&code).map(Ring::from_key)),
			Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
			Err(e) => Err(e),
		}
	}

	pub fn save_ring(&self, ring: &Ring) -> Result<()> {
		fs::write(self.0.join("ring.key"), ring.to_key().code())
	}

	pub fn forget(&self) -> Result<()> {
		fs::remove_file(self.0.join("ring.key"))?;
		fs::remove_file(self.0.join("this-pc.key"))
	}
}
