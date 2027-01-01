// The browser's half of vantage-core/src/ring.rs: one secret that all your PCs and devices share.
import { chacha20poly1305 } from '@noble/ciphers/chacha.js';
import { x25519 } from '@noble/curves/ed25519.js';
import { sha256 } from '@noble/hashes/sha2.js';
import { joinBytes } from './noise.js';

const NO_NONCE = new Uint8Array(12);
const STORE = 'vantage-ring';

const hash = (label, ...parts) => sha256(joinBytes(new TextEncoder().encode(label), ...parts));
const hex = (bytes) => Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');

export const ringId = (ring) => hex(hash('vantage ring', ring).slice(0, 16));
export const keyFor = (ring, pc) => hash('vantage pc', ring, new TextEncoder().encode(pc));

export function savedRing() {
	try {
		const saved = localStorage.getItem(STORE);
		return /^[0-9a-f]{64}$/.test(saved) ? Uint8Array.from(saved.match(/../g), (pair) => parseInt(pair, 16)) : null;
	} catch {
		return null;
	}
}

export function saveRing(ring) {
	if (ring) localStorage.setItem(STORE, hex(ring));
	else localStorage.removeItem(STORE);
}

function agree(secret, theirs, promise, member, joiner) {
	const shared = x25519.getSharedSecret(secret, theirs);
	const digits = new DataView(hash('vantage number', promise, member, joiner).buffer).getUint32(0) % 1_000_000;
	const padded = String(digits).padStart(6, '0');
	return {
		number: `${padded.slice(0, 3)} ${padded.slice(3)}`,
		cipher: () => chacha20poly1305(hash('vantage ring key', shared, promise, member, joiner), NO_NONCE),
	};
}

// The side that wants the ring. It promises its key before it sees the other one, so nobody in the middle
// can keep trying keys until the two numbers happen to match.
export async function askToJoin(line, sameNumber, secret = x25519.utils.randomSecretKey()) {
	const mine = x25519.getPublicKey(secret);
	const promise = hash('vantage promise', mine);
	line.send(promise);
	const theirs = await line.read(32);
	line.send(mine);
	const { number, cipher } = agree(secret, theirs, promise, theirs, mine);
	const same = sameNumber(number).then((same) => {
		if (!same) throw new Error('said no');
	});
	const [sealed] = await Promise.all([line.read(48), same]);
	return cipher().decrypt(sealed);
}

// The side that already has it.
export async function letIn(line, ring, sameNumber, secret = x25519.utils.randomSecretKey()) {
	const mine = x25519.getPublicKey(secret);
	const promised = await line.read(32);
	line.send(mine);
	const theirs = await line.read(32);
	if (hex(hash('vantage promise', theirs)) !== hex(promised)) throw new Error('not what it promised');
	const { number, cipher } = agree(secret, theirs, promised, mine, theirs);
	if (!(await sameNumber(number))) throw new Error('said no');
	line.send(cipher().encrypt(ring));
	await line.closed;
}

// A WebSocket to read from a few bytes at a time, once the other side is there.
export function openLine(socket) {
	let held = new Uint8Array();
	let wanted = null;
	let fail;
	const broken = new Promise((_, reject) => (fail = reject));
	broken.catch(() => {});

	const give = () => {
		if (!wanted || held.length < wanted.size) return;
		const { size, resolve } = wanted;
		wanted = null;
		const bytes = held.slice(0, size);
		held = held.slice(size);
		resolve(bytes);
	};
	const line = {
		send: (bytes) => socket.send(bytes),
		read: (size) => Promise.race([new Promise((resolve) => ((wanted = { size, resolve }), give())), broken]),
		close: () => socket.close(),
		closed: new Promise((resolve) => socket.addEventListener('close', resolve)),
	};
	const ready = new Promise((resolve) => {
		socket.addEventListener('message', ({ data }) => {
			if (data === 'ready') return resolve(line);
			if (typeof data === 'string') return fail(new Error('nobody was there'));
			held = joinBytes(held, new Uint8Array(data));
			give();
		});
	});
	socket.addEventListener('close', () => fail(new Error('the other side left')));
	return Promise.race([ready, broken]);
}
