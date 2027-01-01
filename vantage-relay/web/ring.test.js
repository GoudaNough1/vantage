// vantage-core/src/ring.rs checks the same values on the Rust side.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { askToJoin, keyFor, letIn, ringId } from './ring.js';

const ring = new Uint8Array(32).fill(9);
const hex = (bytes) => Buffer.from(bytes).toString('hex');

function pair() {
	const side = () => ({ held: [], wanted: null });
	const [a, b] = [side(), side()];
	const line = (me, other) => ({
		send(bytes) {
			if (other.wanted) other.wanted(bytes);
			else other.held.push(bytes);
			other.wanted = null;
		},
		read: () => (me.held.length ? Promise.resolve(me.held.shift()) : new Promise((resolve) => (me.wanted = resolve))),
		closed: Promise.resolve(),
	});
	return [line(a, b), line(b, a)];
}

test('makes the same fingerprint and keys as Rust', () => {
	assert.equal(ringId(ring), 'eccba7fcb993db589df7ac1970c69f0a');
	assert.equal(hex(keyFor(ring, 'desk')), '6f3c2f13195e6b8e437f69ead5bd2a50744a7cbca8e0af1a73d153ffb8daa486');
});

test('both sides show the same number and the ring gets across', async () => {
	const [joiner, member] = pair();
	const numbers = [];
	const yes = async (number) => numbers.push(number) > 0;
	const [joined] = await Promise.all([askToJoin(joiner, yes), letIn(member, ring, yes)]);
	assert.deepEqual(joined, ring);
	assert.equal(numbers[0], numbers[1]);
	assert.match(numbers[0], /^\d{3} \d{3}$/);
});

test('saying no keeps the ring', async () => {
	const [joiner, member] = pair();
	const joining = askToJoin(joiner, async () => false);
	const letting = letIn(member, ring, async () => false);
	await assert.rejects(joining);
	await assert.rejects(letting);
});
