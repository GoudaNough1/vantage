import { openConnection, socketTo } from './connection.js';
import { key, show, typed } from './messages.js';
import { askToJoin, keyFor, letIn, openLine, ringId, saveRing, savedRing } from './ring.js';
import { Screen } from './screen.js';
import { Scroller } from './scroll.js';
import { listenForTouch } from './touch.js';

const $ = (id) => document.getElementById(id);
const NEW_PC = 'vantage-new-pc';
const REFRESH = 5000;
// Looking keeps the website running in Azure, so it stops after a while if nobody touches anything.
const STOP_LOOKING = 5 * 60_000;
const NAMED = /^(Enter|Backspace|Tab|Escape|Delete|Insert|Home|End|PageUp|PageDown|CapsLock|Shift|Control|Alt|Meta|Arrow\w+|F\d+)$/;

let me = null;
let connection = null;
let wakeLock = null;
let dragging = false;
let screens = { count: 1, showing: 0 };
let lastTouched = Date.now();
let checking = false;
let addingPc = false;
const held = new Set();
const shortcut = new Set();

const send = (message) => connection?.send(message);
const scroller = new Scroller(send);
const screen = new Screen($('stage'), $('screen'), (problem) => leave(problem));

// === The website ===

async function call(path, method = 'GET', body) {
	const answer = await fetch(path, {
		method,
		headers: { 'x-vantage': '1', ...(body && { 'content-type': 'application/json' }) },
		body: body && JSON.stringify(body),
	});
	if (answer.status === 401) throw new SignedOut();
	if (!answer.ok) throw new Error((await answer.text()) || "That didn't work. Try again.");
	return answer;
}

class SignedOut extends Error {}

async function refresh() {
	const before = JSON.stringify(me);
	try {
		me = await (await call('/api/me')).json();
	} catch (error) {
		if (error instanceof SignedOut) me = null;
		else return showProblem("Can't reach Vantage right now. Check your connection.");
	}
	// Drawing again when nothing changed would take the focus off whatever you're about to press.
	if ($('loading').hidden && JSON.stringify(me) === before) return;
	$('loading').hidden = true;
	draw();
}

function make(tag, text, details = {}) {
	return Object.assign(document.createElement(tag), { textContent: text, ...details });
}

const hasRing = () => {
	const ring = savedRing();
	return Boolean(ring && me.ring === ringId(ring));
};

function draw() {
	$('signed-out').hidden = Boolean(me);
	$('list').hidden = !me;
	const newPc = readNewPc();
	$('setup').hidden = !me || !newPc;
	if (newPc) {
		$('setup-title').textContent = `Add ${newPc.name}?`;
		$('welcome').textContent = `Sign in to add ${newPc.name}.`;
	}
	if (!me) return $('joining').replaceChildren();

	$('pcs').replaceChildren(
		...me.pcs.map((pc) => {
			const open = make('button', pc.name, { className: 'open', onclick: () => start(pc) });
			open.append(make('span', pc.ready ? 'Ready' : 'Off or asleep', { className: pc.ready ? 'ready' : '' }));
			const row = document.createElement('li');
			row.append(open);
			return row;
		}),
	);
	$('add').hidden = (me.pcs.length > 0 && !addingPc) || Boolean(newPc);
	$('add-another').hidden = me.pcs.length === 0;

	const known = [
		...me.pcs.map((pc) => ({ ...pc, path: `/api/pcs/${pc.id}` })),
		...me.devices.map((device) => ({ ...device, path: `/api/devices/${device.id}` })),
	];
	$('known').replaceChildren(
		...known.map(({ id, name, path }) => {
			const row = make('li', id === me.device ? `${name} (this one)` : name);
			if (id !== me.device) row.append(make('button', 'Remove', { className: 'plain', onclick: () => remove(name, path) }));
			return row;
		}),
	);

	$('joining').replaceChildren(
		...(checking || !hasRing() ? [] : me.joining).map((joining) => {
			const row = make('li', '', { className: 'card' });
			const buttons = make('div', '', { className: 'row' });
			buttons.append(make('button', "Yes, it's me", { className: 'main', onclick: () => introduce(joining) }));
			row.append(make('h2', `${joining.name} wants to use your PCs`), make('p', 'Is that you?'), buttons);
			return row;
		}),
	);
}

async function change(path, method, body) {
	try {
		showProblem(null);
		await call(path, method, body);
	} catch (error) {
		if (!(error instanceof SignedOut)) showProblem(error.message);
	}
	await refresh();
}

function remove(name, path) {
	if (confirm(`Remove ${name}? You can add it again later.`)) change(path, 'DELETE');
}

function showProblem(problem) {
	$('problem').textContent = problem ?? '';
	$('problem').hidden = !problem;
}

// === Adding a PC ===

// The PC opens this page with its details after the #. Signing in leaves the page, so they wait here meanwhile.
function keepNewPc() {
	const details = new URLSearchParams(location.hash.slice(1));
	const [claim, name] = [details.get('add'), details.get('name')];
	if (location.hash) history.replaceState(null, '', '/');
	if (/^[0-9a-f]{64}$/.test(claim)) sessionStorage.setItem(NEW_PC, JSON.stringify({ claim, name: name || 'this PC' }));
}

const readNewPc = () => JSON.parse(sessionStorage.getItem(NEW_PC));

$('setup-yes').onclick = async () => {
	const newPc = readNewPc();
	sessionStorage.removeItem(NEW_PC);
	addingPc = false;
	await change('/api/pcs', 'POST', newPc);
};
$('setup-no').onclick = () => {
	sessionStorage.removeItem(NEW_PC);
	draw();
};

// === Letting a new device in ===

function showCheck(title, text, number) {
	$('check').hidden = false;
	$('check-title').textContent = title;
	$('check-text').textContent = text;
	$('number').hidden = $('check-yes').hidden = !number;
	$('number').textContent = number ?? '';
}

const answer = () =>
	new Promise((resolve) => {
		$('check-yes').onclick = () => {
			$('check-yes').hidden = true;
			resolve(true);
		};
		$('check-no').onclick = () => resolve(false);
	});

async function check(path, talk, failed) {
	checking = true;
	showProblem(null);
	const socket = socketTo(path);
	$('check-no').onclick = () => socket.close();
	draw();
	try {
		await talk(await openLine(socket));
		return true;
	} catch {
		showProblem(failed);
		return false;
	} finally {
		socket.close();
		checking = false;
		$('check').hidden = true;
		await refresh();
		draw();
	}
}

function joinRing() {
	showCheck(
		'First time on this device',
		"Your PC is asking if this is you. Say yes there and it'll show a number. Another device you already use works too.",
	);
	return check(
		'/live/join',
		async (line) => {
			const ring = await askToJoin(line, (number) => {
				showCheck('Is this the number you see?', 'Check it against the other screen.', number);
				return answer();
			});
			saveRing(ring);
		},
		"This device didn't get added. Try again with your PC in front of you.",
	);
}

function introduce(joining) {
	showCheck(`Adding ${joining.name}`, 'One moment.');
	return check(
		`/live/join/${joining.id}`,
		(line) =>
			letIn(line, savedRing(), (number) => {
				showCheck(`Does ${joining.name} show this number?`, "Only say yes if they're the same.", number);
				return answer();
			}),
		`${joining.name} didn't get added. Try again from there.`,
	);
}

// === Session ===

async function start(pc) {
	if (!('VideoDecoder' in window)) {
		return showProblem("This browser can't play the picture. Try Chrome, or update the one you're using.");
	}
	showProblem(null);
	if (!hasRing() && !(await joinRing())) return;
	$('home').hidden = true;
	$('session').hidden = false;
	$('status').hidden = false;
	$('status').textContent = `Connecting to ${pc.name}.`;
	showScreens({ count: 1, showing: 0 });
	scroller.smooth = false;
	connection = openConnection(pc.id, keyFor(savedRing(), pc.id), {
		onReady: () => ($('status').textContent = `Waiting for ${pc.name}'s screen.`),
		onMessage: (message) => {
			if (message.kind === 'hello') screen.resize(message.width, message.height);
			if (message.kind === 'screens') showScreens(message);
			if (message.kind === 'smoothScroll') scroller.smooth = true;
			if (message.kind === 'frame') {
				$('status').hidden = true;
				screen.play(message.data);
			}
		},
		onClosed: leave,
	});
	navigator.wakeLock?.request('screen').then((lock) => (wakeLock = lock), () => {});
}

function leave(problem) {
	const closing = connection;
	connection = null;
	closing?.close();
	if ($('session').hidden) return;
	screen.stop();
	scroller.reset();
	wakeLock?.release();
	wakeLock = null;
	held.clear();
	shortcut.clear();
	setDragging(false);
	$('typing').blur();
	$('session').hidden = true;
	$('home').hidden = false;
	document.querySelectorAll('[data-hold]').forEach((control) => control.setAttribute('aria-pressed', 'false'));
	showProblem(problem);
	refresh();
}

function showScreens(next) {
	screens = next;
	const control = document.querySelector('[data-do="screen"]');
	control.hidden = screens.count < 2;
	control.textContent = `Screen ${screens.showing + 1} of ${screens.count}`;
}

// === Keys ===

function press(name) {
	send(key(name, true));
	send(key(name, false));
	letGoOfHeld();
}

function letGoOfHeld() {
	for (const name of held) hold(name, false);
}

function hold(name, down) {
	if (down) held.add(name);
	else held.delete(name);
	send(key(name, down));
	document.querySelector(`[data-hold="${name}"]`).setAttribute('aria-pressed', String(down));
}

function setDragging(on) {
	dragging = on;
	document.querySelector('[data-do="drag"]').setAttribute('aria-pressed', String(on));
}

const ACTIONS = {
	leave: () => leave(null),
	keyboard: () => (document.activeElement === $('typing') ? $('typing').blur() : $('typing').focus()),
	screen: () => send(show((screens.showing + 1) % screens.count)),
	drag: () => setDragging(!dragging),
	fit: () => screen.fit(),
};

// Tapping a button would close the phone's keyboard, so they never take the focus.
$('keys').addEventListener('mousedown', (event) => event.preventDefault());
$('keys').addEventListener('click', ({ target }) => {
	const control = target.closest('button');
	if (!control) return;
	if (control.dataset.key) press(control.dataset.key);
	else if (control.dataset.hold) hold(control.dataset.hold, !held.has(control.dataset.hold));
	else ACTIONS[control.dataset.do]();
});

// Phone keyboards don't say which key was pressed, only what changed in the box. The box always keeps one
// space in it, so Backspace has something to delete.
const typing = $('typing');
const resetTyping = () => {
	typing.value = ' ';
	typing.setSelectionRange(1, 1);
};
resetTyping();

typing.addEventListener('input', (event) => {
	if (!event.isComposing) sendTyped();
});
typing.addEventListener('compositionend', sendTyped);

function sendTyped() {
	const { value } = typing;
	if (!value) press('Backspace');
	const fresh = value.slice(1);
	if (fresh === '\n') press('Enter');
	else if (held.size && fresh.length === 1) press(fresh.toLowerCase());
	else if (fresh) send(typed(fresh));
	resetTyping();
}

window.addEventListener('keydown', (event) => onKey(event, true));
window.addEventListener('keyup', (event) => onKey(event, false));

function onKey(event, down) {
	if (!connection || event.isComposing || event.key === 'Unidentified' || event.key === 'Process') return;
	const onPhone = document.activeElement === typing;
	const plain = event.key.length === 1 && !(event.ctrlKey || event.altKey || event.metaKey);
	if (onPhone && plain) return;
	if (event.key.length === 1) {
		event.preventDefault();
		const letter = event.key.toLowerCase();
		if (!down) {
			if (shortcut.delete(letter)) send(key(letter, false));
		} else if (plain) {
			send(typed(event.key));
		} else {
			shortcut.add(letter);
			send(key(letter, true));
		}
	} else if (NAMED.test(event.key)) {
		event.preventDefault();
		send(key(event.key, down));
	}
}

// === Start ===

$('add-another').onclick = () => {
	addingPc = !addingPc;
	draw();
};
$('signout').onclick = async () => {
	saveRing(null);
	await change('/api/signout', 'POST');
};
$('reset').onclick = async () => {
	if (!confirm('Start over? This takes every PC and device off your list, and you add them again.')) return;
	saveRing(null);
	await change('/api/reset', 'POST');
};

listenForTouch($('stage'), screen, send, scroller, () => dragging);
new ResizeObserver(() => (screen.zoomed ? screen.place() : screen.fit())).observe($('stage'));
window.addEventListener('pagehide', () => leave(null));
window.addEventListener('pointerdown', () => (lastTouched = Date.now()));
document.addEventListener('visibilitychange', () => {
	if (document.hidden) return;
	lastTouched = Date.now();
	if (connection && wakeLock?.released) {
		navigator.wakeLock.request('screen').then((lock) => (wakeLock = lock), () => {});
	}
});
window.addEventListener('hashchange', () => (keepNewPc(), draw()));
setInterval(() => {
	const looking = me && !connection && !checking && !document.hidden && Date.now() - lastTouched < STOP_LOOKING;
	if (looking) refresh();
}, REFRESH);

keepNewPc();
refresh();
