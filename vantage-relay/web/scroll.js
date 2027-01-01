import { scrolled, wheel } from './messages.js';

const NOTCH = 120;
// Windows programs move about 100 pixels for each notch.
const PER_PIXEL = NOTCH / 100;
// How much speed is left after each millisecond once you let go, and when to call it stopped.
const GLIDE = 0.996;
const STOPPED = 0.05;
// A finger that rested before it lifted wasn't a flick.
const RESTED = 60;

// Turns distances into scrolling, sent once per picture. `smooth` is for PCs that take less than a whole notch.
export class Scroller {
	constructor(send) {
		this.send = send;
		this.smooth = false;
		this.reset();
	}

	reset() {
		cancelAnimationFrame(this.frame);
		this.frame = null;
		this.left = { x: 0, y: 0 };
		this.speed = { x: 0, y: 0 };
		this.last = 0;
	}

	// In pixels on the PC's screen, where down and right are positive.
	by(x, y) {
		const now = performance.now();
		const elapsed = Math.max(now - this.last, 1);
		const fresh = elapsed > RESTED;
		for (const [axis, moved] of [['x', x], ['y', y]]) {
			this.left[axis] += moved * PER_PIXEL;
			this.speed[axis] = fresh ? 0 : this.speed[axis] * 0.6 + (moved / elapsed) * 0.4;
		}
		this.last = now;
		this.frame ??= requestAnimationFrame(() => this.flush());
	}

	flush() {
		this.frame = null;
		const step = this.smooth ? 1 : NOTCH;
		const take = (axis) => {
			const whole = Math.trunc(this.left[axis] / step);
			this.left[axis] -= whole * step;
			return whole;
		};
		const [x, y] = [take('x'), take('y')];
		if (this.smooth) {
			if (x || y) this.send(wheel(x, y));
			return;
		}
		if (y) this.send(scrolled(y));
		if (x) this.send(scrolled(x, 'horizontal'));
	}

	// Keeps going a little after a flick, like everything else on a phone.
	release() {
		if (performance.now() - this.last > RESTED) return;
		let before = performance.now();
		const glide = (now) => {
			const elapsed = Math.max(now - before, 0);
			before = now;
			const slower = GLIDE ** elapsed;
			for (const axis of ['x', 'y']) {
				this.left[axis] += this.speed[axis] * elapsed * PER_PIXEL;
				this.speed[axis] *= slower;
			}
			this.flush();
			if (Math.hypot(this.speed.x, this.speed.y) > STOPPED) this.frame = requestAnimationFrame(glide);
		};
		cancelAnimationFrame(this.frame);
		this.frame = requestAnimationFrame(glide);
	}
}
