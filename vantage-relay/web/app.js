import { openConnection } from './connection.js';
import { key, typed } from './messages.js';
import { readCode } from './noise.js';
import { Screen } from './screen.js';
import { listenForTouch } from './touch.js';

const $ = (id) => document.getElementById(id);
const RELAY = location.origin + location.pathname.replace(/\/(index\.html)?$/, '');
const STORE = 'vantage-pcs';
const NAMED = /^(Enter|Backspace|Tab|Escape|Delete|Insert|Home|End|PageUp|PageDown|CapsLock|Shift|Control|Alt|Meta|Arrow\w+|F\d+)$/;

let connection = null;
let wakeLock = null;
let dragging = false;
const held = new Set();
const shortcut = new Set();

const send = (message) => connection?.send(message);
const screen = new Screen($('stage'), $('screen'), (problem) => leave(problem));

// === Saved PCs ===

function savedPcs() {
	try {
		return JSON.parse(localStorage.getItem(STORE)) ?? [];
	} catch {
		return [];
	}
}

function savePcs(pcs) {
	try {
		localStorage.setItem(STORE, JSON.stringify(pcs));
	} catch {
		showProblem("This browser won't save PCs, so you'll need the link each time.");
	}
}

function pcFromLink(link) {
	const [relay, secret = ''] = link.trim().split('#');
	const [code, name = 'PC'] = secret.split('&');
	if (!readCode(code) || relay.replace(/\/$/, '') !== RELAY) return null;
	return { code, name: name.slice(0, 40) };
}

function remember(pc) {
	savePcs([pc, ...savedPcs().filter((saved) => saved.name !== pc.name)]);
}

function showPcs() {
	const pcs = savedPcs();
	$('empty').hidden = pcs.length > 0;
	$('pcs').replaceChildren(
		...pcs.map((pc) => {
			const row = document.createElement('li');
			const open = document.createElement('button');
			open.className = 'open';
			open.textContent = pc.name;
			open.onclick = () => start(pc);
			const forget = document.createElement('button');
			forget.className = 'forget';
			forget.textContent = 'Forget';
			forget.setAttribute('aria-label', `Forget ${pc.name}`);
			forget.onclick = () => {
				savePcs(savedPcs().filter((saved) => saved.code !== pc.code));
				showPcs();
			};
			row.append(open, forget);
			return row;
		}),
	);
}

function showProblem(problem) {
	$('problem').textContent = problem ?? '';
	$('problem').hidden = !problem;
}

// === Session ===

function start(pc) {
	if (!('VideoDecoder' in window)) {
		return showProblem("This browser can't play the picture. Try Chrome, or update the one you're using.");
	}
	showProblem(null);
	$('home').hidden = true;
	$('session').hidden = false;
	$('status').hidden = false;
	$('status').textContent = `Connecting to ${pc.name}. The first time in a while takes about 20 seconds.`;
	connection = openConnection(RELAY, pc.code, {
		onReady: () => ($('status').textContent = `Waiting for ${pc.name}'s screen.`),
		onMessage: (message) => {
			if (message.kind === 'hello') screen.resize(message.width, message.height);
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
	showPcs();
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
	drag: () => setDragging(!dragging),
	fit: () => screen.fit(),
};

// Tapping a button would close the phone's keyboard, so they never take the focus.
$('keys').addEventListener('pointerdown', (event) => event.preventDefault());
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
	if (event.isComposing) return;
	sendTyped();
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

listenForTouch($('stage'), screen, send, () => dragging);
new ResizeObserver(() => (screen.zoomed ? screen.place() : screen.fit())).observe($('stage'));
window.addEventListener('pagehide', () => leave(null));
document.addEventListener('visibilitychange', () => {
	if (connection && !document.hidden && wakeLock?.released) {
		navigator.wakeLock.request('screen').then((lock) => (wakeLock = lock), () => {});
	}
});

$('add').addEventListener('submit', (event) => {
	event.preventDefault();
	const pc = pcFromLink($('link').value);
	if (!pc) return showProblem("That isn't a link for this relay. Copy the whole thing from the PC's Vantage window.");
	showProblem(null);
	$('link').value = '';
	remember(pc);
	showPcs();
});

if (location.hash) {
	const scanned = pcFromLink(location.href);
	// The code shouldn't stay in the address bar or the history.
	history.replaceState(null, '', location.pathname);
	if (scanned) remember(scanned);
	else showProblem("That link isn't complete. Scan the code on the PC again.");
}
showPcs();
