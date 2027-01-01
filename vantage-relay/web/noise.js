// The phone's half of vantage-core/src/secure.rs: Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s.
import { chacha20poly1305 } from '@noble/ciphers/chacha.js';
import { x25519 } from '@noble/curves/ed25519.js';
import { blake2s } from '@noble/hashes/blake2.js';
import { hmac } from '@noble/hashes/hmac.js';
import { sha256 } from '@noble/hashes/sha2.js';

const NAME = new TextEncoder().encode('Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s');
const PROLOGUE = new TextEncoder().encode('vantage 1');
const EMPTY = new Uint8Array();
const ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
const TAG = 16;
const MAX_CHUNK = 65535 - TAG;

export function joinBytes(...parts) {
	const joined = new Uint8Array(parts.reduce((total, part) => total + part.length, 0));
	let offset = 0;
	for (const part of parts) {
		joined.set(part, offset);
		offset += part.length;
	}
	return joined;
}

export function readCode(code) {
	const letters = code.toUpperCase().replace(/[^A-Z0-9]/g, '');
	if (letters.length !== 52) return null;
	const key = new Uint8Array(32);
	let bits = 0;
	let held = 0;
	let filled = 0;
	for (const letter of letters) {
		const value = ALPHABET.indexOf(letter);
		if (value < 0) return null;
		held = ((held << 5) | value) & 0xfff;
		bits += 5;
		if (bits >= 8) {
			bits -= 8;
			key[filled++] = held >> bits;
		}
	}
	return key;
}

export function roomFor(key) {
	const digest = sha256(joinBytes(new TextEncoder().encode('vantage room'), key));
	return Array.from(digest.slice(0, 16), (byte) => byte.toString(16).padStart(2, '0')).join('');
}

function cipher(key, counter, extra) {
	const nonce = new Uint8Array(12);
	new DataView(nonce.buffer).setBigUint64(4, BigInt(counter), true);
	return chacha20poly1305(key, nonce, extra);
}

function expand(chainingKey, input, count) {
	const secret = hmac(blake2s, chainingKey, input);
	const outputs = [];
	let last = EMPTY;
	for (let i = 1; i <= count; i++) {
		last = hmac(blake2s, secret, joinBytes(last, Uint8Array.of(i)));
		outputs.push(last);
	}
	return outputs;
}

export class Handshake {
	constructor(pairingKey, privateKey = x25519.utils.randomSecretKey()) {
		this.pairingKey = pairingKey;
		this.privateKey = privateKey;
		this.hash = blake2s(NAME);
		this.chainingKey = this.hash;
		this.mixHash(PROLOGUE);
	}

	mixHash(bytes) {
		this.hash = blake2s(joinBytes(this.hash, bytes));
	}

	mixKey(input) {
		[this.chainingKey, this.key] = expand(this.chainingKey, input, 2);
		this.counter = 0;
	}

	// -> psk, e
	hello() {
		let mixed;
		[this.chainingKey, mixed, this.key] = expand(this.chainingKey, this.pairingKey, 3);
		this.mixHash(mixed);
		this.counter = 0;
		const publicKey = x25519.getPublicKey(this.privateKey);
		this.mixHash(publicKey);
		this.mixKey(publicKey);
		const sealed = cipher(this.key, this.counter++, this.hash).encrypt(EMPTY);
		this.mixHash(sealed);
		return joinBytes(publicKey, sealed);
	}

	// <- e, ee. Throws if the other side doesn't have the same pairing code.
	finish(reply) {
		const theirKey = reply.slice(0, 32);
		this.mixHash(theirKey);
		this.mixKey(theirKey);
		this.mixKey(x25519.getSharedSecret(this.privateKey, theirKey));
		cipher(this.key, this.counter++, this.hash).decrypt(reply.slice(32));
		const [sending, receiving] = expand(this.chainingKey, EMPTY, 2);
		return { sender: new Sender(sending), receiver: new Receiver(receiving) };
	}
}

export function record(bytes) {
	return joinBytes(Uint8Array.of(bytes.length >> 8, bytes.length & 0xff), bytes);
}

class Sender {
	constructor(key) {
		this.key = key;
		this.counter = 0;
	}

	seal(message) {
		const length = new Uint8Array(4);
		new DataView(length.buffer).setUint32(0, message.length);
		const records = [this.sealRecord(length)];
		for (let at = 0; at < message.length; at += MAX_CHUNK) {
			records.push(this.sealRecord(message.subarray(at, at + MAX_CHUNK)));
		}
		return joinBytes(...records);
	}

	sealRecord(plain) {
		return record(cipher(this.key, this.counter++).encrypt(plain));
	}
}

class Receiver {
	constructor(key) {
		this.key = key;
		this.counter = 0;
		this.expected = null;
		this.parts = [];
		this.received = 0;
	}

	// Takes one record, and hands back the message once the last piece of it is in.
	open(sealed) {
		const plain = cipher(this.key, this.counter++).decrypt(sealed);
		if (this.expected === null) {
			if (plain.length !== 4) throw new Error('bad message header');
			this.expected = new DataView(plain.buffer, plain.byteOffset).getUint32(0);
			this.parts = [];
			this.received = 0;
			return null;
		}
		this.parts.push(plain);
		this.received += plain.length;
		if (this.received > this.expected) throw new Error("message doesn't match its length");
		if (this.received < this.expected) return null;
		this.expected = null;
		return joinBytes(...this.parts);
	}
}

// The relay can cut the stream anywhere, so this puts the records back together.
export class Records {
	constructor() {
		this.chunks = [];
		this.size = 0;
	}

	add(bytes) {
		this.chunks.push(bytes);
		this.size += bytes.length;
		const records = [];
		for (;;) {
			if (this.size < 2) return records;
			if (this.chunks[0].length < 2) this.flatten();
			const length = (this.chunks[0][0] << 8) | this.chunks[0][1];
			if (this.size < length + 2) return records;
			if (this.chunks[0].length < length + 2) this.flatten();
			const first = this.chunks[0];
			records.push(first.subarray(2, length + 2));
			this.size -= length + 2;
			if (first.length === length + 2) this.chunks.shift();
			else this.chunks[0] = first.subarray(length + 2);
		}
	}

	flatten() {
		this.chunks = [joinBytes(...this.chunks)];
	}
}
