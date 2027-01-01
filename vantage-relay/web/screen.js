import { readFrame } from './messages.js';

// Plays the H.264 coming from the PC onto the canvas, and keeps track of zoom.
export class Screen {
	constructor(stage, canvas, onProblem) {
		this.stage = stage;
		this.canvas = canvas;
		this.onProblem = onProblem;
		this.context = canvas.getContext('2d', { alpha: false });
		this.decoder = null;
		this.time = 0;
		this.fit();
	}

	// A new size means a new stream, like after switching screens.
	resize(width, height) {
		this.stop();
		this.canvas.width = width;
		this.canvas.height = height;
		this.fit();
	}

	play(data) {
		const { codec, whole } = readFrame(data);
		if (!this.decoder) {
			if (!codec || !whole) return;
			this.decoder = new VideoDecoder({
				output: (picture) => {
					this.context.drawImage(picture, 0, 0);
					picture.close();
					this.drawn = true;
				},
				error: (e) => this.onProblem(`This browser couldn't play the picture (${e.message}).`),
			});
			this.decoder.configure({ codec, optimizeForLatency: true });
		}
		if (this.decoder.state !== 'configured') return;
		this.time += 33_333;
		this.decoder.decode(new EncodedVideoChunk({ type: whole ? 'key' : 'delta', timestamp: this.time, data }));
	}

	stop() {
		if (this.decoder && this.decoder.state !== 'closed') this.decoder.close();
		this.decoder = null;
		this.drawn = false;
	}

	get smallest() {
		return Math.min(this.stage.clientWidth / this.canvas.width, this.stage.clientHeight / this.canvas.height);
	}

	get zoomed() {
		return this.scale > this.smallest * 1.02;
	}

	fit() {
		this.scale = this.smallest;
		this.x = this.y = 0;
		this.place();
	}

	zoom(factor, centerX, centerY) {
		const scale = Math.min(Math.max(this.scale * factor, this.smallest), Math.max(3, this.smallest));
		this.x = centerX - ((centerX - this.x) * scale) / this.scale;
		this.y = centerY - ((centerY - this.y) * scale) / this.scale;
		this.scale = scale;
		this.place();
	}

	pan(dx, dy) {
		this.x += dx;
		this.y += dy;
		this.place();
	}

	// Centers the picture when it's smaller than the space, and stops it being dragged off the edge when it's bigger.
	place() {
		const keepIn = (offset, picture, space) =>
			picture <= space ? (space - picture) / 2 : Math.min(0, Math.max(space - picture, offset));
		this.x = keepIn(this.x, this.canvas.width * this.scale, this.stage.clientWidth);
		this.y = keepIn(this.y, this.canvas.height * this.scale, this.stage.clientHeight);
		this.canvas.style.transform = `translate(${this.x}px, ${this.y}px) scale(${this.scale})`;
	}

	// Where a touch lands on the PC's own screen.
	point(clientX, clientY) {
		const box = this.stage.getBoundingClientRect();
		const clamp = (value, size) => Math.min(Math.max(Math.round(value), 0), size - 1);
		return [
			clamp((clientX - box.left - this.x) / this.scale, this.canvas.width),
			clamp((clientY - box.top - this.y) / this.scale, this.canvas.height),
		];
	}
}
