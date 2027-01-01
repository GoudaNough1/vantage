use std::error::Error;
use std::net::{IpAddr, UdpSocket};
use tokio::net::TcpListener;
use vantage_core::{PairingKey, hold_window_open};
use vantage_host::screens::make_dpi_aware;
use vantage_host::share::share_screen;

const PORT: u16 = 9000;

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
	println!("vantage-host: waiting for a viewer. Keep this window open.");

	loop {
		let (socket, peer) = listener.accept().await?;
		println!("vantage-host: viewer connected from {peer}");
		socket.set_nodelay(true)?;
		let (read, write) = socket.into_split();
		if let Err(e) = share_screen(read, write, &key).await {
			eprintln!("vantage-host: turned {peer} away: {e}");
			continue;
		}
		println!("vantage-host: viewer gone, waiting for the next one...");
	}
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
