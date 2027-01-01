// Messages in the same bytes bincode makes from vantage_core::Message and enigo's Token.
// The numbers are positions in those Rust enums, so they have to change together.
import { joinBytes } from './noise.js';

const MESSAGE = { hello: 0, frame: 1, input: 2, key: 3, screens: 4, show: 5, wheel: 6, smoothScroll: 7 };
const TOKEN = { text: 0, button: 3, move: 4, scroll: 5 };
const BUTTON = { left: 0, middle: 1, right: 2 };
const AXIS = { horizontal: 0, vertical: 1 };

function number(value) {
	if (value < 251) return Uint8Array.of(value);
	if (value < 65536) return Uint8Array.of(251, value & 0xff, value >> 8);
	const bytes = new Uint8Array(5);
	bytes[0] = 252;
	new DataView(bytes.buffer).setUint32(1, value, true);
	return bytes;
}

const signed = (value) => number(value < 0 ? -value * 2 - 1 : value * 2);

function text(value) {
	const bytes = new TextEncoder().encode(value);
	return joinBytes(number(bytes.length), bytes);
}

const input = (token, ...fields) => joinBytes(number(MESSAGE.input), number(TOKEN[token]), ...fields);

export const typed = (value) => input('text', text(value));
export const moved = (x, y) => input('move', signed(x), signed(y), number(0));
export const button = (name, down) => input('button', number(BUTTON[name]), number(down ? 0 : 1));
export const scrolled = (amount, axis = 'vertical') => input('scroll', signed(amount), number(AXIS[axis]));
export const key = (name, down) => joinBytes(number(MESSAGE.key), text(name), Uint8Array.of(down ? 1 : 0));

export const show = (screen) => joinBytes(number(MESSAGE.show), number(screen));

export const wheel = (x, y) => joinBytes(number(MESSAGE.wheel), signed(x), signed(y));

export function readMessage(bytes) {
	const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
	let at = 0;
	const next = () => {
		const first = bytes[at++];
		if (first < 251) return first;
		if (first === 251) {
			at += 2;
			return view.getUint16(at - 2, true);
		}
		if (first === 252) {
			at += 4;
			return view.getUint32(at - 4, true);
		}
		throw new Error('number too big');
	};
	const kind = next();
	if (kind === MESSAGE.hello) return { kind: 'hello', width: next(), height: next() };
	if (kind === MESSAGE.frame) {
		const length = next();
		return { kind: 'frame', data: bytes.subarray(at, at + length) };
	}
	if (kind === MESSAGE.screens) return { kind: 'screens', count: next(), showing: next() };
	if (kind === MESSAGE.smoothScroll) return { kind: 'smoothScroll' };
	return { kind: 'other' };
}

// What the browser needs to know before it can play H.264. Null until a whole picture comes through.
export function readFrame(data) {
	let codec = null;
	let whole = false;
	for (let i = 0; i + 6 < data.length; i++) {
		if (data[i] !== 0 || data[i + 1] !== 0 || data[i + 2] !== 1) continue;
		const type = data[i + 3] & 0x1f;
		if (type === 7) {
			codec = 'avc1.' + Array.from(data.slice(i + 4, i + 7), (byte) => byte.toString(16).padStart(2, '0')).join('');
		}
		if (type === 5) whole = true;
		if (type === 5 || type === 1) break;
		i += 3;
	}
	return { codec, whole };
}
