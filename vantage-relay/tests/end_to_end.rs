use std::time::Duration;
use tokio::io::split;
use vantage_core::{Message, PairingKey, accept, connect, join_host, wait_for_viewer};
use vantage_relay::{Relay, app};

const TOKEN: &str = "abcdefghijklmnopqrstuvwxyz";

async fn start() -> String {
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let address = format!("http://{}/{TOKEN}", listener.local_addr().unwrap());
	tokio::spawn(async move { axum::serve(listener, app(Relay::new(TOKEN.into(), ".".into()))).await });
	address
}

// The host has to be waiting before anybody can ask for it.
async fn host_is_waiting() {
	tokio::time::sleep(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn screen_crosses_the_relay() {
	let relay = start().await;
	let key = PairingKey::generate().unwrap();
	let picture: Vec<u8> = (0..2_000_000u32).map(|i| (i % 253) as u8).collect();

	let host = tokio::spawn({
		let (relay, key, picture) = (relay.clone(), key.clone(), picture.clone());
		async move {
			let (read, write) = split(wait_for_viewer(&relay, &key).await.unwrap());
			let (mut input, mut output) = accept(read, write, &key).await.unwrap();
			output.send(&Message::Frame(picture)).await.unwrap();
			input.receive().await.unwrap()
		}
	});
	host_is_waiting().await;

	let (read, write) = split(join_host(&relay, &key).await.unwrap());
	let (mut output, mut input) = connect(read, write, &key).await.unwrap();
	assert!(matches!(output.receive().await.unwrap(), Message::Frame(bytes) if bytes == picture));
	let enter = Message::Key {
		name: "Enter".into(),
		down: true,
	};
	input.send(&enter).await.unwrap();
	assert!(matches!(host.await.unwrap(), Message::Key { name, down: true } if name == "Enter"));
}

#[tokio::test]
async fn asking_for_a_pc_that_is_off_says_so() {
	let relay = start().await;
	let error = join_host(&relay, &PairingKey::generate().unwrap()).await.unwrap_err();
	assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
}

#[tokio::test]
async fn wrong_relay_address_gets_nothing() {
	let relay = start().await.replace("abc", "abd");
	assert!(join_host(&relay, &PairingKey::generate().unwrap()).await.is_err());
}

#[tokio::test]
async fn pc_can_come_back_after_losing_its_connection() {
	let relay = start().await;
	let key = PairingKey::generate().unwrap();
	let lost = tokio::spawn({
		let (relay, key) = (relay.clone(), key.clone());
		async move { wait_for_viewer(&relay, &key).await }
	});
	host_is_waiting().await;
	let back = tokio::spawn({
		let (relay, key) = (relay.clone(), key.clone());
		async move { wait_for_viewer(&relay, &key).await }
	});
	host_is_waiting().await;
	lost.abort();
	host_is_waiting().await;
	assert!(join_host(&relay, &key).await.is_ok());
	assert!(back.await.unwrap().is_ok());
}
