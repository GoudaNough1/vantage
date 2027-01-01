import { Handshake, Records, record } from './noise.js';
import { readMessage } from './messages.js';

const WAKE_TIMEOUT = 60_000;

export const socketTo = (path) => {
	const socket = new WebSocket(`${location.origin.replace(/^http/, 'ws')}${path}`);
	socket.binaryType = 'arraybuffer';
	return socket;
};

export function openConnection(pc, key, { onMessage, onReady, onClosed }) {
	const socket = socketTo(`/live/pc/${pc}`);
	const handshake = new Handshake(key);
	const records = new Records();
	let secure = null;
	let finished = false;

	const finish = (reason) => {
		if (finished) return;
		finished = true;
		clearTimeout(giveUp);
		socket.close();
		onClosed(reason);
	};
	const giveUp = setTimeout(() => finish("That PC didn't answer. Check your connection and try again."), WAKE_TIMEOUT);

	socket.onmessage = ({ data }) => {
		if (finished) return;
		if (data === 'nobody') return finish("That PC isn't answering. It might be off or asleep.");
		if (data === 'ready') return socket.send(record(handshake.hello()));
		if (typeof data === 'string') return;
		try {
			for (const sealed of records.add(new Uint8Array(data))) {
				if (!secure) {
					secure = handshake.finish(sealed);
					clearTimeout(giveUp);
					onReady();
					continue;
				}
				const message = secure.receiver.open(sealed);
				if (message) onMessage(readMessage(message));
			}
		} catch {
			finish('The data from that PC was damaged on the way, so Vantage hung up.');
		}
	};
	socket.onclose = () => finish(secure ? 'The connection dropped.' : "Couldn't connect to that PC.");

	return {
		send(message) {
			if (secure && socket.readyState === WebSocket.OPEN) socket.send(secure.sender.seal(message));
		},
		close: () => finish(null),
	};
}
