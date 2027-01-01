import { button, moved, scrolled } from './messages.js';

const HOLD = 500;
const SLOP = 10;
const SCROLL_STEP = 40;
const MOUSE = ['left', 'middle', 'right'];

// Tap to click, hold for a right click, slide one finger to scroll (or move around when zoomed in), pinch to zoom.
// A real mouse just works as a mouse.
export function listenForTouch(stage, screen, send, dragging) {
	const fingers = new Map();
	let gesture = null;
	let holdTimer = null;

	const moveTo = (event) => send(moved(...screen.point(event.clientX, event.clientY)));
	const click = (event, name) => {
		moveTo(event);
		send(button(name, true));
		send(button(name, false));
	};
	const spread = () => {
		const [a, b] = [...fingers.values()];
		return { size: Math.hypot(a.x - b.x, a.y - b.y), x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
	};
	const letGo = () => {
		if (gesture?.pressed) send(button('left', false));
	};

	stage.addEventListener('pointerdown', (event) => {
		event.preventDefault();
		stage.setPointerCapture(event.pointerId);
		if (event.pointerType === 'mouse') {
			moveTo(event);
			if (MOUSE[event.button]) send(button(MOUSE[event.button], true));
			return;
		}
		fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
		clearTimeout(holdTimer);
		if (fingers.size === 2) {
			letGo();
			gesture = { kind: 'pinch', last: spread() };
			return;
		}
		if (fingers.size > 2) return;
		gesture = { kind: 'tap', x: event.clientX, y: event.clientY, scroll: 0 };
		if (dragging()) {
			moveTo(event);
			send(button('left', true));
			gesture = { kind: 'drag', pressed: true };
			return;
		}
		holdTimer = setTimeout(() => {
			gesture = { kind: 'held' };
			navigator.vibrate?.(15);
			click(event, 'right');
		}, HOLD);
	});

	stage.addEventListener('pointermove', (event) => {
		if (event.pointerType === 'mouse') return moveTo(event);
		const finger = fingers.get(event.pointerId);
		if (!finger || !gesture) return;
		const [dx, dy] = [event.clientX - finger.x, event.clientY - finger.y];
		if (gesture.kind === 'tap') {
			if (Math.hypot(dx, dy) < SLOP) return;
			clearTimeout(holdTimer);
			gesture.kind = screen.zoomed ? 'pan' : 'scroll';
			if (gesture.kind === 'scroll') moveTo(event);
		}
		finger.x = event.clientX;
		finger.y = event.clientY;
		if (gesture.kind === 'pinch' && fingers.size === 2) {
			const now = spread();
			const box = stage.getBoundingClientRect();
			screen.pan(now.x - gesture.last.x, now.y - gesture.last.y);
			screen.zoom(now.size / gesture.last.size, now.x - box.left, now.y - box.top);
			gesture.last = now;
		} else if (gesture.kind === 'pan') {
			screen.pan(dx, dy);
		} else if (gesture.kind === 'drag') {
			moveTo(event);
		} else if (gesture.kind === 'scroll') {
			gesture.scroll -= dy;
			const steps = Math.trunc(gesture.scroll / SCROLL_STEP);
			if (steps) {
				gesture.scroll -= steps * SCROLL_STEP;
				send(scrolled(steps));
			}
		}
	});

	const lift = (event) => {
		clearTimeout(holdTimer);
		if (event.pointerType === 'mouse') {
			if (MOUSE[event.button]) send(button(MOUSE[event.button], false));
			return;
		}
		if (!fingers.delete(event.pointerId)) return;
		if (gesture?.kind === 'tap' && event.type === 'pointerup') click(event, 'left');
		letGo();
		gesture = null;
	};
	stage.addEventListener('pointerup', lift);
	stage.addEventListener('pointercancel', lift);
	stage.addEventListener('contextmenu', (event) => event.preventDefault());
	stage.addEventListener('wheel', (event) => {
		event.preventDefault();
		if (event.deltaY) send(scrolled(Math.sign(event.deltaY)));
		else if (event.deltaX) send(scrolled(Math.sign(event.deltaX), 'horizontal'));
	}, { passive: false });
}
