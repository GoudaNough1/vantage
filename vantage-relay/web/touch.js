import { button, moved } from './messages.js';

const HOLD = 500;
const SLOP = 8;
// How far two fingers have to spread before it's a pinch and not a scroll.
const PINCH = 24;
const MOUSE = ['left', 'middle', 'right'];
const WHEEL_LINE = 33;

// Tap to click, hold for a right click, slide one finger to scroll (or to move around when zoomed in), slide two
// to scroll any time, pinch to zoom. A real mouse just works as a mouse.
export function listenForTouch(stage, screen, send, scroller, dragging) {
	const fingers = new Map();
	let gesture = null;
	let holdTimer = null;

	const moveTo = (x, y) => send(moved(...screen.point(x, y)));
	const click = (event, name) => {
		moveTo(event.clientX, event.clientY);
		send(button(name, true));
		send(button(name, false));
	};
	const pair = () => {
		const [a, b] = [...fingers.values()];
		return { size: Math.hypot(a.x - b.x, a.y - b.y), x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
	};
	const letGo = () => {
		if (gesture?.pressed) send(button('left', false));
	};
	// The page on the PC follows your finger exactly, however small the picture is.
	const scroll = (dx, dy) => scroller.by(-dx / screen.scale, -dy / screen.scale);

	stage.addEventListener('pointerdown', (event) => {
		event.preventDefault();
		stage.setPointerCapture(event.pointerId);
		scroller.reset();
		if (event.pointerType === 'mouse') {
			moveTo(event.clientX, event.clientY);
			if (MOUSE[event.button]) send(button(MOUSE[event.button], true));
			return;
		}
		fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
		clearTimeout(holdTimer);
		if (fingers.size === 2) {
			letGo();
			const start = pair();
			gesture = { kind: 'two', start, last: start };
			return;
		}
		if (fingers.size > 2) return;
		if (dragging()) {
			moveTo(event.clientX, event.clientY);
			send(button('left', true));
			gesture = { kind: 'drag', pressed: true };
			return;
		}
		gesture = { kind: 'tap' };
		holdTimer = setTimeout(() => {
			gesture = { kind: 'held' };
			navigator.vibrate?.(15);
			click(event, 'right');
		}, HOLD);
	});

	stage.addEventListener('pointermove', (event) => {
		if (event.pointerType === 'mouse') return moveTo(event.clientX, event.clientY);
		const finger = fingers.get(event.pointerId);
		if (!finger || !gesture) return;
		const [dx, dy] = [event.clientX - finger.x, event.clientY - finger.y];
		if (gesture.kind === 'tap') {
			if (Math.hypot(dx, dy) < SLOP) return;
			clearTimeout(holdTimer);
			gesture.kind = screen.zoomed ? 'pan' : 'scroll';
			// Windows scrolls whatever is under the mouse, so it has to be where you started.
			if (gesture.kind === 'scroll') moveTo(finger.x, finger.y);
		}
		finger.x = event.clientX;
		finger.y = event.clientY;
		if (fingers.size === 2 && ['two', 'pinch', 'scroll'].includes(gesture.kind)) withTwo();
		else if (gesture.kind === 'pan') screen.pan(dx, dy);
		else if (gesture.kind === 'drag') moveTo(event.clientX, event.clientY);
		else if (gesture.kind === 'scroll') scroll(dx, dy);
	});

	function withTwo() {
		const now = pair();
		const { start, last } = gesture;
		if (gesture.kind === 'two') {
			if (Math.abs(now.size - start.size) > PINCH) gesture.kind = 'pinch';
			else if (Math.hypot(now.x - start.x, now.y - start.y) > SLOP) {
				gesture.kind = 'scroll';
				moveTo(start.x, start.y);
			} else return;
		}
		if (gesture.kind === 'scroll') {
			scroll(now.x - last.x, now.y - last.y);
		} else {
			const box = stage.getBoundingClientRect();
			screen.pan(now.x - last.x, now.y - last.y);
			screen.zoom(now.size / last.size, now.x - box.left, now.y - box.top);
		}
		gesture.last = now;
	}

	const lift = (event) => {
		clearTimeout(holdTimer);
		if (event.pointerType === 'mouse') {
			if (MOUSE[event.button]) send(button(MOUSE[event.button], false));
			return;
		}
		if (!fingers.delete(event.pointerId)) return;
		if (gesture?.kind === 'tap' && event.type === 'pointerup') click(event, 'left');
		if (gesture?.kind === 'scroll') scroller.release();
		letGo();
		// The finger that's left is on its way up too, so it doesn't start anything.
		gesture = null;
	};
	stage.addEventListener('pointerup', lift);
	stage.addEventListener('pointercancel', lift);
	stage.addEventListener('contextmenu', (event) => event.preventDefault());
	stage.addEventListener('wheel', (event) => {
		event.preventDefault();
		const size = event.deltaMode === WheelEvent.DOM_DELTA_PIXEL ? 1 : WHEEL_LINE;
		scroller.by(event.deltaX * size, event.deltaY * size);
	}, { passive: false });
}
