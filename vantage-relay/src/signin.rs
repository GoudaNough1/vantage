//! Signing in with Microsoft, for one account only.

use crate::seal::{decode, encode, now, random, seal, unseal};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const MINUTES_TO_SIGN_IN: u64 = 15;

pub struct SignIn {
	pub address: String,
	/// https://login.microsoftonline.com/ and then the tenant.
	pub authority: String,
	pub client: String,
	pub secret: String,
	/// The object id of the one account that gets in.
	pub owner: String,
	pub key: Vec<u8>,
}

#[derive(Deserialize)]
struct Tokens {
	id_token: String,
}

#[derive(Deserialize)]
struct Claims {
	aud: String,
	iss: String,
	exp: u64,
	nonce: String,
	oid: String,
}

impl SignIn {
	/// Where to send the browser, and a cookie it has to bring back.
	pub fn begin(&self) -> (String, String) {
		let (state, nonce, verifier) = (random(), random(), random());
		let expires = now() + MINUTES_TO_SIGN_IN * 60;
		let cookie = seal(&self.key, "signin", &format!("{state}|{nonce}|{verifier}|{expires}"));
		let query = [
			("client_id", self.client.as_str()),
			("response_type", "code"),
			("response_mode", "query"),
			("redirect_uri", &format!("{}/signed-in", self.address)),
			("scope", "openid profile"),
			("state", &state),
			("nonce", &nonce),
			("code_challenge", &encode(&Sha256::digest(&verifier))),
			("code_challenge_method", "S256"),
		];
		let address = format!("{}/oauth2/v2.0/authorize", self.authority);
		let address =
			reqwest::Url::parse_with_params(&address, query).expect("the sign-in address is checked at start");
		(address.into(), cookie)
	}

	pub async fn finish(&self, web: &reqwest::Client, code: &str, state: &str, cookie: &str) -> Result<(), String> {
		let started = unseal(&self.key, "signin", cookie).ok_or("That sign-in wasn't started here.")?;
		let parts: Vec<&str> = started.split('|').collect();
		let &[expected_state, nonce, verifier, expires] = parts.as_slice() else {
			return Err("That sign-in wasn't started here.".into());
		};
		if state != expected_state || expires.parse().is_ok_and(|expires: u64| expires < now()) {
			return Err("That sign-in took too long.".into());
		}

		let answer = web
			.post(format!("{}/oauth2/v2.0/token", self.authority))
			.form(&[
				("client_id", self.client.as_str()),
				("client_secret", &self.secret),
				("grant_type", "authorization_code"),
				("code", code),
				("redirect_uri", &format!("{}/signed-in", self.address)),
				("code_verifier", verifier),
			])
			.send()
			.await
			.map_err(|_| "Microsoft didn't answer.")?;
		if !answer.status().is_success() {
			// The body says why, like a secret that ran out, and it never has the token in it.
			eprintln!(
				"vantage-relay: sign-in failed: {}",
				answer.text().await.unwrap_or_default()
			);
			return Err("Microsoft turned the sign-in down. If it keeps happening, run the Azure setup again.".into());
		}
		let tokens: Tokens = answer
			.json()
			.await
			.map_err(|_| "Microsoft's answer didn't make sense.")?;
		self.check(&tokens.id_token, nonce)
	}

	// The token came straight from Microsoft over https, so the connection already proves who signed it.
	fn check(&self, token: &str, nonce: &str) -> Result<(), String> {
		let claims: Claims = token
			.split('.')
			.nth(1)
			.and_then(decode)
			.and_then(|claims| serde_json::from_slice(&claims).ok())
			.ok_or("Microsoft's answer didn't make sense.")?;
		if claims.aud != self.client
			|| claims.iss != format!("{}/v2.0", self.authority)
			|| claims.exp < now()
			|| claims.nonce != nonce
		{
			return Err("That sign-in was for something else.".into());
		}
		if claims.oid != self.owner {
			return Err("This Vantage belongs to a different account.".into());
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	fn signin() -> SignIn {
		SignIn {
			address: "https://site".into(),
			authority: "https://login/tenant".into(),
			client: "app".into(),
			secret: "secret".into(),
			owner: "me".into(),
			key: b"key".to_vec(),
		}
	}

	fn token(changed: &str, value: serde_json::Value) -> String {
		let mut claims =
			json!({"aud": "app", "iss": "https://login/tenant/v2.0", "exp": now() + 60, "nonce": "n", "oid": "me"});
		claims[changed] = value;
		format!("e30.{}.sig", encode(claims.to_string().as_bytes()))
	}

	#[test]
	fn only_the_owner_gets_in() {
		assert!(signin().check(&token("oid", json!("me")), "n").is_ok());
		assert!(signin().check(&token("oid", json!("somebody")), "n").is_err());
	}

	#[test]
	fn a_token_for_anything_else_is_refused() {
		for (claim, value) in [
			("aud", json!("other app")),
			("iss", json!("https://login/other/v2.0")),
			("exp", json!(1)),
			("nonce", json!("old")),
		] {
			assert!(signin().check(&token(claim, value), "n").is_err(), "{claim}");
		}
		assert!(signin().check("nonsense", "n").is_err());
	}
}
