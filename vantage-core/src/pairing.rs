use data_encoding::BASE32_NOPAD;
use std::io::{Error, ErrorKind, Result, Write};
use std::path::PathBuf;
use std::{env, fmt, fs};

const KEY_LEN: usize = 32;

#[derive(Clone, PartialEq, Eq)]
pub struct PairingKey(pub(crate) [u8; KEY_LEN]);

impl PairingKey {
	pub fn generate() -> Result<Self> {
		let mut key = [0; KEY_LEN];
		getrandom::fill(&mut key).map_err(|e| Error::other(e.to_string()))?;
		Ok(Self(key))
	}

	pub fn from_code(code: &str) -> Option<Self> {
		let letters: String = code.chars().filter(char::is_ascii_alphanumeric).collect();
		let key = BASE32_NOPAD.decode(letters.to_ascii_uppercase().as_bytes()).ok()?;
		key.try_into().ok().map(Self)
	}

	pub fn code(&self) -> String {
		let letters = BASE32_NOPAD.encode(&self.0);
		letters
			.as_bytes()
			.chunks(4)
			.map(String::from_utf8_lossy)
			.collect::<Vec<_>>()
			.join("-")
	}

	pub fn load(name: &str) -> Result<Option<Self>> {
		match fs::read_to_string(path(name)?) {
			Ok(code) => Self::from_code(&code).map(Some).ok_or_else(|| {
				Error::new(
					ErrorKind::InvalidData,
					format!("the saved pairing code for {name} is damaged"),
				)
			}),
			Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
			Err(e) => Err(e),
		}
	}

	pub fn save(&self, name: &str) -> Result<()> {
		let path = path(name)?;
		fs::create_dir_all(path.parent().expect("path() always puts the file in a folder"))?;
		let mut file = fs::File::create(path)?;
		file.write_all(self.code().as_bytes())
	}
}

// The code is as good as a password, so keep it out of logs.
impl fmt::Debug for PairingKey {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("PairingKey(..)")
	}
}

/// %LOCALAPPDATA% is private to the signed-in Windows user.
pub fn data_folder() -> Result<PathBuf> {
	let local = env::var_os("LOCALAPPDATA").ok_or_else(|| Error::new(ErrorKind::NotFound, "LOCALAPPDATA isn't set"))?;
	Ok(PathBuf::from(local).join("Vantage"))
}

fn path(name: &str) -> Result<PathBuf> {
	let file: String = name
		.chars()
		.map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '_' })
		.collect();
	Ok(data_folder()?.join(format!("{file}.key")))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn code_round_trips_however_it_is_typed() {
		let key = PairingKey::generate().unwrap();
		let code = key.code();
		assert_eq!(PairingKey::from_code(&code), Some(key.clone()));
		assert_eq!(
			PairingKey::from_code(&format!(" {} \r\n", code.to_lowercase().replace('-', " "))),
			Some(key)
		);
	}

	#[test]
	fn wrong_length_is_refused() {
		let code = PairingKey::generate().unwrap().code();
		assert_eq!(PairingKey::from_code(&code[..code.len() - 4]), None);
		assert_eq!(PairingKey::from_code(""), None);
	}

	#[test]
	fn debug_output_hides_the_key() {
		assert_eq!(format!("{:?}", PairingKey([7; KEY_LEN])), "PairingKey(..)");
	}
}
