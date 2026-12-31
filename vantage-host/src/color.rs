pub fn bgra_to_rgb(bgra: &[u8], rgb: &mut [u8]) {
	for (src, dst) in bgra.as_chunks::<4>().0.iter().zip(rgb.as_chunks_mut::<3>().0) {
		dst[0] = src[2];
		dst[1] = src[1];
		dst[2] = src[0];
	}
}

pub fn bgra_to_nv12(bgra: &[u8], width: usize, height: usize, nv12: &mut [u8]) {
	let (y_plane, uv_plane) = nv12.split_at_mut(width * height);
	for y in 0..height {
		for x in 0..width {
			let pixel = (y * width + x) * 4;
			let b = bgra[pixel] as i32;
			let g = bgra[pixel + 1] as i32;
			let r = bgra[pixel + 2] as i32;
			y_plane[y * width + x] = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16).clamp(0, 255) as u8;
		}
	}
	for y in (0..height).step_by(2) {
		for x in (0..width).step_by(2) {
			let mut r = 0;
			let mut g = 0;
			let mut b = 0;
			for row in 0..2 {
				for column in 0..2 {
					let pixel = ((y + row) * width + x + column) * 4;
					b += bgra[pixel] as i32;
					g += bgra[pixel + 1] as i32;
					r += bgra[pixel + 2] as i32;
				}
			}
			// r, g and b are sums of four pixels, so this shifts by 10 instead of 8.
			let uv = y / 2 * width + x;
			uv_plane[uv] = (((-38 * r - 74 * g + 112 * b + 512) >> 10) + 128).clamp(0, 255) as u8;
			uv_plane[uv + 1] = (((112 * r - 94 * g - 18 * b + 512) >> 10) + 128).clamp(0, 255) as u8;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn rgb_drops_alpha_and_swaps_channels() {
		let mut rgb = [0; 6];
		bgra_to_rgb(&[1, 2, 3, 255, 4, 5, 6, 255], &mut rgb);
		assert_eq!(rgb, [3, 2, 1, 6, 5, 4]);
	}

	#[test]
	fn nv12_black_and_white_land_on_limited_range() {
		for (level, luma) in [(0, 16), (255, 235)] {
			let bgra: Vec<u8> = [level, level, level, 255].repeat(4);
			let mut nv12 = [0; 6];
			bgra_to_nv12(&bgra, 2, 2, &mut nv12);
			assert_eq!(nv12, [luma, luma, luma, luma, 128, 128]);
		}
	}
}
