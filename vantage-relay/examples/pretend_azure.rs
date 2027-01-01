//! The website with everything from Azure faked, so it can be tried without an account.
//! Never put this online. It signs anybody in.
//!
//! cargo run -p vantage-relay --example pretend_azure

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Redirect, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use vantage_relay::{Config, Site, app};

const SITE: &str = "http://localhost:8080";
const AZURE: &str = "http://localhost:8081";

#[derive(Default)]
struct Azure {
	blob: Mutex<Option<Bytes>>,
	nonces: Mutex<HashMap<String, String>>,
	waiting: Mutex<HashMap<String, UnboundedSender<String>>>,
}

type Fields = HashMap<String, String>;

#[tokio::main]
async fn main() {
	let azure = Router::new()
		.route("/tenant/oauth2/v2.0/authorize", get(authorize))
		.route("/tenant/oauth2/v2.0/token", post(token))
		.route("/blob", get(read_blob).put(write_blob))
		.route("/client/hubs/vantage", get(wait))
		.route("/api/hubs/vantage/users/{pc}", get(is_there))
		.route("/api/hubs/vantage/users/{pc}/{action}", post(tell))
		.with_state(Arc::new(Azure::default()));
	let listener = tokio::net::TcpListener::bind("127.0.0.1:8081").await.unwrap();
	tokio::spawn(async move { axum::serve(listener, azure).await });

	let config = Config {
		address: SITE.into(),
		authority: format!("{AZURE}/tenant"),
		client: "app".into(),
		secret: "secret".into(),
		owner: "me".into(),
		key: "not a real key, only for trying it".into(),
		waiting: format!("Endpoint={AZURE};AccessKey=key;Version=1.0;"),
		memory: format!("{AZURE}/blob"),
		page: std::env::var("PAGE_DIR").unwrap_or("vantage-relay/page".into()).into(),
		program: std::env::var("PROGRAM").unwrap_or("Vantage.exe".into()).into(),
	};
	let site = Site::open(config).await.unwrap();
	let listener = tokio::net::TcpListener::bind("127.0.0.1:8080").await.unwrap();
	println!("open {SITE}");
	axum::serve(listener, app(site)).await.unwrap();
}

async fn authorize(State(azure): State<Arc<Azure>>, Query(asked): Query<Fields>) -> Redirect {
	let code = format!("code{}", azure.nonces.lock().unwrap().len());
	azure
		.nonces
		.lock()
		.unwrap()
		.insert(code.clone(), asked["nonce"].clone());
	Redirect::to(&format!(
		"{}?code={code}&state={}",
		asked["redirect_uri"], asked["state"]
	))
}

async fn token(State(azure): State<Arc<Azure>>, Form(asked): Form<Fields>) -> Json<Value> {
	let nonce = azure.nonces.lock().unwrap().remove(&asked["code"]).unwrap();
	let claims = json!({"aud": "app", "iss": format!("{AZURE}/tenant/v2.0"), "exp": 99999999999u64, "nonce": nonce, "oid": "me"});
	Json(json!({"id_token": format!("e30.{}.sig", URL_SAFE_NO_PAD.encode(claims.to_string()))}))
}

async fn read_blob(State(azure): State<Arc<Azure>>) -> Response {
	match azure.blob.lock().unwrap().clone() {
		Some(blob) => blob.into_response(),
		None => StatusCode::NOT_FOUND.into_response(),
	}
}

async fn write_blob(State(azure): State<Arc<Azure>>, blob: Bytes) -> StatusCode {
	*azure.blob.lock().unwrap() = Some(blob);
	StatusCode::CREATED
}

async fn wait(State(azure): State<Arc<Azure>>, Query(asked): Query<Fields>, socket: WebSocketUpgrade) -> Response {
	let claims = asked["access_token"].split('.').nth(1).unwrap();
	let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).unwrap()).unwrap();
	let pc = claims["sub"].as_str().unwrap().to_string();
	socket.on_upgrade(async move |socket| hold(&azure, pc, socket).await)
}

async fn hold(azure: &Azure, pc: String, mut socket: WebSocket) {
	let (sender, mut news) = unbounded_channel();
	azure.waiting.lock().unwrap().insert(pc.clone(), sender.clone());
	loop {
		tokio::select! {
			Some(news) = news.recv() => {
				if socket.send(Message::Text(news.into())).await.is_err() {
					break;
				}
			}
			message = socket.recv() => {
				if !matches!(message, Some(Ok(_))) {
					break;
				}
			}
		}
	}
	let mut waiting = azure.waiting.lock().unwrap();
	if waiting.get(&pc).is_some_and(|current| current.same_channel(&sender)) {
		waiting.remove(&pc);
	}
}

async fn is_there(State(azure): State<Arc<Azure>>, Path(pc): Path<String>) -> StatusCode {
	match azure.waiting.lock().unwrap().contains_key(&pc) {
		true => StatusCode::OK,
		false => StatusCode::NOT_FOUND,
	}
}

async fn tell(State(azure): State<Arc<Azure>>, Path((pc, _)): Path<(String, String)>, news: String) -> StatusCode {
	if let Some(waiting) = azure.waiting.lock().unwrap().get(&pc) {
		let _ = waiting.send(news);
	}
	StatusCode::ACCEPTED
}
