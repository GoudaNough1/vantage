// vantage-core/src/lib.rs checks the same bytes on the Rust side.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { button, key, moved, readFrame, readMessage, scrolled, show, typed, wheel } from './messages.js';
import { Records } from './noise.js';

const bytes = (...values) => Uint8Array.from(values);

test('input is the same bytes Rust makes', () => {
	assert.deepEqual(typed('hé'), bytes(2, 0, 3, 104, 195, 169));
	assert.deepEqual(moved(1919, 5), bytes(2, 4, 251, 254, 14, 10, 0));
	assert.deepEqual(button('right', true), bytes(2, 3, 2, 0));
	assert.deepEqual(button('left', false), bytes(2, 3, 0, 1));
	assert.deepEqual(scrolled(-2), bytes(2, 5, 3, 1));
	assert.deepEqual(key('Tab', true), bytes(3, 3, 84, 97, 98, 1));
	assert.deepEqual(show(1), bytes(5, 1));
	assert.deepEqual(wheel(0, -30), bytes(6, 0, 59));
});

test('reads what the PC sends', () => {
	assert.deepEqual(readMessage(bytes(0, 251, 0, 10, 200)), { kind: 'hello', width: 2560, height: 200 });
	assert.deepEqual(readMessage(bytes(1, 2, 7, 8)).data, bytes(7, 8));
	assert.deepEqual(readMessage(bytes(4, 2, 1)), { kind: 'screens', count: 2, showing: 1 });
	assert.deepEqual(readMessage(bytes(7)), { kind: 'smoothScroll' });
});

test('finds the codec and the first whole picture', () => {
	const frame = bytes(0, 0, 0, 1, 0x67, 0x4d, 0x40, 0x28, 9, 0, 0, 0, 1, 0x68, 1, 2, 0, 0, 1, 0x65, 1, 2, 3);
	assert.deepEqual(readFrame(frame), { codec: 'avc1.4d4028', whole: true });
	assert.deepEqual(readFrame(bytes(0, 0, 0, 1, 0x41, 1, 2, 3)), { codec: null, whole: false });
});

test('puts records back together wherever they were cut', () => {
	const stream = bytes(0, 3, 1, 2, 3, 0, 0, 0, 2, 4, 5);
	for (let size = 1; size <= stream.length; size++) {
		const records = new Records();
		const found = [];
		for (let at = 0; at < stream.length; at += size) found.push(...records.add(stream.slice(at, at + size)));
		assert.deepEqual(found, [bytes(1, 2, 3), bytes(), bytes(4, 5)]);
	}
});
