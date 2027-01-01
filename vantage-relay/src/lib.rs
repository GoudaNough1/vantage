//! The website: sign in with Microsoft, pick a PC, and control it. It introduces the two sides and passes
//! bytes between them, but it never gets the secret they share, so it can't see or control anything itself.

mod memory;
mod rooms;
mod seal;
mod signin;
mod waiting;

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{FromRequestParts, Json, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post};
use axum::{Router, body::Body};
use memory::{Device, Known, Memory, Pc};
use rooms::Rooms;
use seal::{hash, now, random, seal, unseal};
use serde::{Deserialize, Serialize};
use serde_json::json;
use signin::SignIn;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use waiting::Waiting;

const SESSION: &str = "__Host-vantage";
const SIGNING_IN: &str = "__Host-vantage-signin";
const STAY_SIGNED_IN: u64 = 30 * 24 * 60 * 60;
const MOST_DEVICES: usize = 20;
const MAX_MESSAGE: usize = 256 * 1024;
// A PC that's awake answers in a second or two.
const PC_ANSWERS: Duration = Duration::from_secs(30);
const CHECK_STILL_ALLOWED: Duration = Duration::from_secs(5);
// Long enough to walk over to the PC and say yes.
const JOIN_WAITS: Duration = Duration::from_secs(10 * 60);

type Refusal = (StatusCode, String);

pub struct Config {
	/// This site's own address, without a slash at the end.
	pub address: String,
	pub authority: String,
	pub client: String,
	pub secret: String,
	pub owner: String,
	pub key: String,
	pub waiting: String,
	pub memory: String,
	pub page: PathBuf,
	pub program: PathBuf,
}

impl Config {
	pub fn from_env() -> Result<Self, String> {
		let setting = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
		let need = |name: &str| setting(name).ok_or(format!("{name} isn't set"));
		let azure = || {
			let (name, domain) = (setting("CONTAINER_APP_NAME")?, setting("CONTAINER_APP_ENV_DNS_SUFFIX")?);
			Some(format!("https://{name}.{domain}"))
		};
		let key = need("SESSION_KEY")?;
		if key.len() < 32 {
			return Err("SESSION_KEY needs at least 32 letters and numbers".into());
		}
		Ok(Self {
			address: setting("ADDRESS").or_else(azure).ok_or("ADDRESS isn't set")?,
			authority: need("AUTHORITY")?,
			client: need("CLIENT_ID")?,
			secret: need("CLIENT_SECRET")?,
			owner: need("OWNER_ID")?,
			key,
			waiting: need("WAITING")?,
			memory: need("MEMORY")?,
			page: setting("PAGE_DIR").unwrap_or("page".into()).into(),
			program: setting("PROGRAM").unwrap_or("Vantage.exe".into()).into(),
		})
	}
}

pub struct Site {
	pub web: reqwest::Client,
	address: String,
	page: PathBuf,
	program: PathBuf,
	signin: SignIn,
	waiting: Waiting,
	memory: Memory,
	rooms: Rooms,
	joining: Mutex<BTreeMap<String, Joining>>,
}

#[derive(Clone, Serialize)]
struct Joining {
	id: String,
	name: String,
}

impl Site {
	pub async fn open(config: Config) -> Result<Arc<Self>, String> {
		let web = reqwest::Client::builder()
			.timeout(Duration::from_secs(20))
			.build()
			.map_err(|e| e.to_string())?;
		reqwest::Url::parse(&config.authority).map_err(|_| "AUTHORITY isn't an address")?;
		Ok(Arc::new(Self {
			memory: Memory::open(&web, config.memory).await?,
			waiting: Waiting::parse(&config.waiting).ok_or("WAITING isn't a connection string")?,
			signin: SignIn {
				address: config.address.clone(),
				authority: config.authority,
				client: config.client,
				secret: config.secret,
				owner: config.owner,
				key: config.key.into_bytes(),
			},
			web,
			address: config.address,
			page: config.page,
			program: config.program,
			rooms: Rooms::default(),
			joining: Mutex::default(),
		}))
	}

	pub fn in_use(&self) -> bool {
		self.rooms.in_use()
	}

	async fn change<T>(&self, change: impl FnOnce(&mut Known) -> T) -> Result<T, Refusal> {
		self.memory.change(&self.web, change).await.map_err(|e| {
			eprintln!("vantage-relay: {e}");
			(StatusCode::BAD_GATEWAY, "That didn't save. Try again.".into())
		})
	}

	fn session_cookie(&self, device: &str) -> String {
		let session = format!("{device}|{}", now() + STAY_SIGNED_IN);
		cookie(SESSION, &seal(&self.signin.key, "session", &session), STAY_SIGNED_IN)
	}

	/// Returns once either one is taken off the list, like when a phone gets lost while it's connected.
	async fn until_removed(&self, device: &str, pc: &str) {
		loop {
			tokio::time::sleep(CHECK_STILL_ALLOWED).await;
			let known = self.memory.read().await;
			if !known.devices.iter().any(|known| known.id == device) || !known.pcs.iter().any(|known| known.id == pc) {
				return;
			}
		}
	}

	/// The device a session belongs to and when it runs out, even if it already did.
	fn session(&self, headers: &HeaderMap) -> Option<(String, u64)> {
		let session = unseal(&self.signin.key, "session", read_cookie(headers, SESSION)?)?;
		let (device, expires) = session.split_once('|')?;
		Some((device.to_string(), expires.parse().ok()?))
	}
}

pub fn app(site: Arc<Site>) -> Router {
	Router::new()
		.route("/health", get(|| async { "ok" }))
		.route("/", get(|site| page_file(site, Path("index.html".into()))))
		.route("/{file}", get(page_file))
		.route("/signin", get(sign_in))
		.route("/signed-in", get(signed_in))
		.route("/Vantage.exe", get(program))
		.route("/api/me", get(me))
		.route("/api/signout", post(sign_out))
		.route("/api/pcs", post(add_pc))
		.route("/api/pcs/{id}", delete(remove_pc))
		.route("/api/devices/{id}", delete(remove_device))
		.route("/api/reset", post(start_over))
		.route("/live/pc/{id}", get(view_pc))
		.route("/live/join", get(join_as_device))
		.route("/live/join/{id}", get(let_in_from_device))
		.route("/pc/me", get(pc_me))
		.route("/pc/ring", post(pc_ring))
		.route("/pc/live/{session}", get(pc_live))
		.route("/pc/join", get(join_as_pc))
		.route("/pc/join/{id}", get(let_in_from_pc))
		.with_state(site)
}

// === Who's asking ===

/// A browser signed in with the owner's account.
struct Owner {
	device: String,
	expires: u64,
}

impl FromRequestParts<Arc<Site>> for Owner {
	type Rejection = Refusal;

	async fn from_request_parts(parts: &mut Parts, site: &Arc<Site>) -> Result<Self, Refusal> {
		let signed_out = || (StatusCode::UNAUTHORIZED, "Sign in first.".to_string());
		let (device, expires) = site.session(&parts.headers).ok_or_else(signed_out)?;
		if expires < now() || !site.memory.read().await.devices.iter().any(|known| known.id == device) {
			return Err(signed_out());
		}
		// Other websites can make a browser send the cookie, but not with these.
		let header = |name: &str| parts.headers.get(name).and_then(|value| value.to_str().ok());
		let ours = match header("upgrade") {
			Some(_) => header("origin") == Some(&site.address),
			None => parts.method == Method::GET || header("x-vantage").is_some(),
		};
		if !ours {
			return Err((StatusCode::FORBIDDEN, "That didn't come from this site.".into()));
		}
		Ok(Self { device, expires })
	}
}

/// A PC that was added, proving it with the secret it made for itself.
struct Member(Pc);

impl FromRequestParts<Arc<Site>> for Member {
	type Rejection = StatusCode;

	async fn from_request_parts(parts: &mut Parts, site: &Arc<Site>) -> Result<Self, StatusCode> {
		let secret = parts
			.headers
			.get(header::AUTHORIZATION)
			.and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "))
			.map(hash)
			.ok_or(StatusCode::UNAUTHORIZED)?;
		let known = site.memory.read().await;
		let pc = known.pcs.into_iter().find(|pc| pc.secret == secret);
		pc.map(Self).ok_or(StatusCode::UNAUTHORIZED)
	}
}

fn cookie(name: &str, value: &str, seconds: u64) -> String {
	format!("{name}={value}; Path=/; Max-Age={seconds}; HttpOnly; Secure; SameSite=Lax")
}

fn read_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
	headers
		.get_all(header::COOKIE)
		.iter()
		.filter_map(|value| value.to_str().ok())
		.flat_map(|cookies| cookies.split(';'))
		.find_map(|cookie| cookie.trim().strip_prefix(name)?.strip_prefix('='))
}

fn clean_name(name: &str) -> String {
	let name: String = name
		.chars()
		.filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.'))
		.take(40)
		.collect();
	match name.trim() {
		"" => "PC".into(),
		name => name.into(),
	}
}

fn browser_name(headers: &HeaderMap) -> String {
	let agent = headers
		.get(header::USER_AGENT)
		.and_then(|value| value.to_str().ok())
		.unwrap_or_default();
	let first = |choices: &[(&str, &'static str)], other: &'static str| {
		choices
			.iter()
			.find(|(sign, _)| agent.contains(sign))
			.map_or(other, |(_, name)| name)
	};
	let browser = first(
		&[
			("Edg", "Edge"),
			("Firefox", "Firefox"),
			("Chrome", "Chrome"),
			("Safari", "Safari"),
		],
		"A browser",
	);
	let system = first(
		&[
			("Android", "Android"),
			("iPhone", "iPhone"),
			("iPad", "iPad"),
			("Windows", "Windows"),
			("Mac OS", "Mac"),
			("Linux", "Linux"),
		],
		"something",
	);
	format!("{browser} on {system}")
}

// === Pages and signing in ===

async fn page_file(State(site): State<Arc<Site>>, Path(file): Path<String>) -> Response {
	let kind = match file.as_str() {
		"index.html" => "text/html; charset=utf-8",
		"app.js" => "text/javascript; charset=utf-8",
		"manifest.json" => "application/manifest+json",
		"icon.svg" => "image/svg+xml",
		_ => return StatusCode::NOT_FOUND.into_response(),
	};
	let Ok(bytes) = tokio::fs::read(site.page.join(&file)).await else {
		return StatusCode::NOT_FOUND.into_response();
	};
	let headers = [
		(header::CONTENT_TYPE, kind),
		(header::CACHE_CONTROL, "no-cache"),
		(header::REFERRER_POLICY, "no-referrer"),
		(header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
		(header::STRICT_TRANSPORT_SECURITY, "max-age=31536000"),
		(
			header::CONTENT_SECURITY_POLICY,
			"default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src 'self'; manifest-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
		),
	];
	(headers, bytes).into_response()
}

async fn sign_in(State(site): State<Arc<Site>>) -> Response {
	let (address, started) = site.signin.begin();
	let started = cookie(SIGNING_IN, &started, 15 * 60);
	([(header::SET_COOKIE, started)], Redirect::to(&address)).into_response()
}

#[derive(Deserialize)]
struct Returned {
	code: Option<String>,
	state: Option<String>,
}

async fn signed_in(State(site): State<Arc<Site>>, Query(returned): Query<Returned>, headers: HeaderMap) -> Response {
	let outcome = async {
		let (Some(code), Some(state)) = (returned.code, returned.state) else {
			return Err("Microsoft didn't finish the sign-in.".to_string());
		};
		let started = read_cookie(&headers, SIGNING_IN).ok_or("That sign-in wasn't started here.")?;
		site.signin.finish(&site.web, &code, &state, started).await?;

		// Signing in again on the same browser keeps its place in the list.
		let device = site.session(&headers).map_or_else(random, |(device, _)| device);
		let entry = Device {
			id: device.clone(),
			name: browser_name(&headers),
		};
		let saved = site.change(|known| {
			known.devices.retain(|known| known.id != entry.id);
			known.devices.insert(0, entry);
			known.devices.truncate(MOST_DEVICES);
		});
		saved.await.map_err(|(_, problem)| problem)?;
		Ok(device)
	};
	let done = cookie(SIGNING_IN, "", 0);
	match outcome.await {
		Ok(device) => {
			let mut response = Redirect::to("/").into_response();
			for cookie in [done, site.session_cookie(&device)] {
				let value = cookie.parse().expect("cookies are made of plain letters");
				response.headers_mut().append(header::SET_COOKIE, value);
			}
			response
		}
		Err(problem) => {
			let page = format!(
				"<!DOCTYPE html><html lang=\"en\"><meta name=\"viewport\" content=\"width=device-width\"><title>Vantage</title><body style=\"font:1.1rem/1.5 system-ui;max-width:32rem;margin:3rem auto;padding:0 1.25rem\"><h1>You're not signed in</h1><p>{problem}</p><p><a href=\"/signin\">Try again</a></p>"
			);
			(StatusCode::FORBIDDEN, [(header::SET_COOKIE, done)], Html(page)).into_response()
		}
	}
}

async fn sign_out(State(site): State<Arc<Site>>, owner: Owner) -> Result<Response, Refusal> {
	site.change(|known| known.devices.retain(|device| device.id != owner.device))
		.await?;
	Ok(([(header::SET_COOKIE, cookie(SESSION, "", 0))], "ok").into_response())
}

/// The program, with this site's address added to the end so nobody has to type it in.
async fn program(State(site): State<Arc<Site>>, _: Owner) -> Response {
	let Ok(mut bytes) = tokio::fs::read(&site.program).await else {
		return (
			StatusCode::NOT_FOUND,
			"This copy of the site doesn't have the program in it.",
		)
			.into_response();
	};
	bytes.extend_from_slice(format!("\nVANTAGE-SITE:{}\n", site.address).as_bytes());
	let headers = [
		(header::CONTENT_TYPE, "application/vnd.microsoft.portable-executable"),
		(header::CONTENT_DISPOSITION, "attachment; filename=\"Vantage.exe\""),
		(header::CACHE_CONTROL, "no-store"),
	];
	(headers, Body::from(bytes)).into_response()
}

// === The website's own calls ===

async fn me(State(site): State<Arc<Site>>, owner: Owner) -> Response {
	let known = site.memory.read().await;
	let there = futures_util::future::join_all(known.pcs.iter().map(|pc| site.waiting.is_there(&site.web, &pc.id)));
	let pcs: Vec<_> = known
		.pcs
		.iter()
		.zip(there.await)
		.map(|(pc, ready)| json!({"id": pc.id, "name": pc.name, "ready": ready}))
		.collect();
	let joining: Vec<Joining> = site.joining.lock().unwrap().values().cloned().collect();
	let answer = Json(json!({
		"device": owner.device,
		"ring": known.ring,
		"pcs": pcs,
		"devices": known.devices,
		"joining": joining,
	}));
	// Every day it gets used pushes the end back, so a device in use never has to sign in again.
	if owner.expires < now() + STAY_SIGNED_IN - 24 * 60 * 60 {
		return ([(header::SET_COOKIE, site.session_cookie(&owner.device))], answer).into_response();
	}
	answer.into_response()
}

#[derive(Deserialize)]
struct NewPc {
	name: String,
	/// The hash of a secret only that PC has.
	claim: String,
}

async fn add_pc(State(site): State<Arc<Site>>, _: Owner, Json(new): Json<NewPc>) -> Result<Response, Refusal> {
	if new.claim.len() != 64 || !new.claim.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
		return Err((
			StatusCode::BAD_REQUEST,
			"That link isn't complete. Open Vantage on the PC again.".into(),
		));
	}
	site.change(|known| {
		if !known.pcs.iter().any(|pc| pc.secret == new.claim) {
			known.pcs.push(Pc {
				id: random()[..16].to_string(),
				name: clean_name(&new.name),
				secret: new.claim,
			});
		}
	})
	.await?;
	Ok("ok".into_response())
}

async fn remove_pc(State(site): State<Arc<Site>>, _: Owner, Path(id): Path<String>) -> Result<&'static str, Refusal> {
	site.change(|known| {
		known.pcs.retain(|pc| pc.id != id);
		if known.pcs.is_empty() {
			known.ring = None;
		}
	})
	.await?;
	site.waiting.tell(&site.web, &id, &json!({"kind": "removed"})).await;
	Ok("ok")
}

async fn remove_device(
	State(site): State<Arc<Site>>,
	_: Owner,
	Path(id): Path<String>,
) -> Result<&'static str, Refusal> {
	site.change(|known| known.devices.retain(|device| device.id != id))
		.await?;
	Ok("ok")
}

async fn start_over(State(site): State<Arc<Site>>, owner: Owner) -> Result<&'static str, Refusal> {
	let pcs = site
		.change(|known| {
			known.ring = None;
			known.devices.retain(|device| device.id == owner.device);
			std::mem::take(&mut known.pcs)
		})
		.await?;
	for pc in pcs {
		site.waiting.tell(&site.web, &pc.id, &json!({"kind": "removed"})).await;
	}
	Ok("ok")
}

// === Connections ===

fn upgrade<F, Fut>(upgrade: WebSocketUpgrade, serve: F) -> Response
where
	F: FnOnce(axum::extract::ws::WebSocket) -> Fut + Send + 'static,
	Fut: Future<Output = ()> + Send + 'static,
{
	upgrade.max_message_size(MAX_MESSAGE).on_upgrade(serve)
}

async fn view_pc(
	State(site): State<Arc<Site>>,
	owner: Owner,
	Path(id): Path<String>,
	socket: WebSocketUpgrade,
) -> Result<Response, Refusal> {
	if !site.memory.read().await.pcs.iter().any(|pc| pc.id == id) {
		return Err((StatusCode::NOT_FOUND, "That PC isn't on the list anymore.".into()));
	}
	Ok(upgrade(socket, async move |mut socket| {
		if !site.waiting.is_there(&site.web, &id).await {
			let _ = socket.send("nobody".into()).await;
			return;
		}
		let session = random();
		let mut room = site.rooms.reserve(&session);
		let news = json!({"kind": "viewer", "session": session});
		site.waiting.tell(&site.web, &id, &news).await;
		tokio::select! {
			() = room.serve(socket, PC_ANSWERS, || {}) => {}
			() = site.until_removed(&owner.device, &id) => {}
		}
	}))
}

async fn join_as_device(
	State(site): State<Arc<Site>>,
	_: Owner,
	headers: HeaderMap,
	socket: WebSocketUpgrade,
) -> Response {
	let name = browser_name(&headers);
	upgrade(socket, async move |socket| {
		wait_to_join(&site, socket, name, None).await
	})
}

async fn join_as_pc(State(site): State<Arc<Site>>, pc: Member, socket: WebSocketUpgrade) -> Response {
	upgrade(socket, async move |socket| {
		wait_to_join(&site, socket, pc.0.name, Some(pc.0.id)).await;
	})
}

async fn wait_to_join(site: &Site, socket: axum::extract::ws::WebSocket, name: String, pc: Option<String>) {
	let id = random();
	let mut room = site.rooms.reserve(&id);
	let joining = Joining {
		id: id.clone(),
		name: name.clone(),
	};
	site.joining.lock().unwrap().insert(id.clone(), joining);
	let news = json!({"kind": "join", "id": id, "name": name});
	for other in site.memory.read().await.pcs {
		if Some(&other.id) != pc.as_ref() {
			site.waiting.tell(&site.web, &other.id, &news).await;
		}
	}
	let taken = || {
		site.joining.lock().unwrap().remove(&id);
	};
	room.serve(socket, JOIN_WAITS, taken).await;
	site.joining.lock().unwrap().remove(&id);
}

async fn let_in_from_device(
	State(site): State<Arc<Site>>,
	_: Owner,
	Path(id): Path<String>,
	socket: WebSocketUpgrade,
) -> Response {
	upgrade(socket, async move |socket| site.rooms.arrive(&id, socket).await)
}

async fn let_in_from_pc(
	State(site): State<Arc<Site>>,
	_: Member,
	Path(id): Path<String>,
	socket: WebSocketUpgrade,
) -> Response {
	upgrade(socket, async move |socket| site.rooms.arrive(&id, socket).await)
}

async fn pc_live(
	State(site): State<Arc<Site>>,
	_: Member,
	Path(session): Path<String>,
	socket: WebSocketUpgrade,
) -> Response {
	upgrade(socket, async move |socket| site.rooms.arrive(&session, socket).await)
}

// === What a PC asks for ===

async fn pc_me(State(site): State<Arc<Site>>, pc: Member) -> Response {
	let ring = site.memory.read().await.ring;
	let waiting = site.waiting.address_for(&pc.0.id);
	Json(json!({"id": pc.0.id, "ring": ring, "waiting": waiting})).into_response()
}

#[derive(Deserialize)]
struct NewRing {
	ring: String,
}

/// The first PC makes the shared secret. Every one after that has to be let in.
async fn pc_ring(State(site): State<Arc<Site>>, _: Member, Json(new): Json<NewRing>) -> Result<StatusCode, Refusal> {
	if new.ring.len() != 32 || !new.ring.bytes().all(|b| b.is_ascii_hexdigit()) {
		return Err((StatusCode::BAD_REQUEST, "That isn't a fingerprint.".into()));
	}
	let first = site
		.change(|known| {
			let first = known.ring.is_none();
			known.ring.get_or_insert(new.ring);
			first
		})
		.await?;
	Ok(if first { StatusCode::OK } else { StatusCode::CONFLICT })
}
