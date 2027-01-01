import { Handshake, Records, readCode, record, roomFor } from './noise.js';
import { readMessage } from './messages.js';

const WAKE_TIMEOUT = 90_000;

export function openConnection(relay, code, { onMessage, onReady, onClosed }) {
	const pairingKey = readCode(code);
	const socket = new WebSocket(`${relay.replace(/^http/, 'ws')}/viewer/${roomFor(pairingKey)}`);
	socket.binaryType = 'arraybuffer';
	const handshake = new Handshake(pairingKey);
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
	const giveUp = setTimeout(() => finish("The relay didn't answer. Check your connection and try again."), WAKE_TIMEOUT);

	socket.onmessage = ({ data }) => {
		if (finished) return;
		if (data === 'nobody') return finish("That PC isn't connected. Is Vantage open on it?");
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
			finish(secure ? 'Something changed the data on the way, so Vantage hung up.' : "The pairing code doesn't match that PC anymore.");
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
