use std::error::Error;

pub fn to_annex_b(stream: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
	if stream.is_empty() {
		return Ok(Vec::new());
	}
	if stream.windows(3).any(|prefix| prefix == [0, 0, 1]) {
		return Ok(stream.to_vec());
	}
	if stream[0] == 1 && stream.len() >= 7 {
		return avcc_header_to_annex_b(stream);
	}

	let mut annex_b = Vec::with_capacity(stream.len() + 16);
	let mut offset = 0;
	while offset + 4 <= stream.len() {
		let length = u32::from_be_bytes(stream[offset..offset + 4].try_into()?) as usize;
		offset += 4;
		if length == 0 || offset + length > stream.len() {
			return Err("invalid length-prefixed H.264 output".into());
		}
		annex_b.extend_from_slice(&[0, 0, 0, 1]);
		annex_b.extend_from_slice(&stream[offset..offset + length]);
		offset += length;
	}
	if offset != stream.len() || annex_b.is_empty() {
		return Err("H.264 output is neither Annex-B nor length-prefixed AVC".into());
	}
	Ok(annex_b)
}

pub fn contains_parameter_sets(stream: &[u8]) -> bool {
	let mut sps = false;
	let mut pps = false;
	for unit in openh264::nal_units(stream) {
		let prefix = if unit.starts_with(&[0, 0, 0, 1]) { 4 } else { 3 };
		if unit.len() > prefix {
			match unit[prefix] & 0x1f {
				7 => sps = true,
				8 => pps = true,
				_ => {}
			}
		}
	}
	sps && pps
}

fn avcc_header_to_annex_b(header: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
	let mut annex_b = Vec::new();
	let mut offset = 6;
	let sps_count = (header[5] & 0x1f) as usize;
	for _ in 0..sps_count {
		append_avcc_unit(header, &mut offset, &mut annex_b)?;
	}
	if offset >= header.len() {
		return Err("AVC configuration record is missing PPS data".into());
	}
	let pps_count = header[offset] as usize;
	offset += 1;
	for _ in 0..pps_count {
		append_avcc_unit(header, &mut offset, &mut annex_b)?;
	}
	Ok(annex_b)
}

fn append_avcc_unit(header: &[u8], offset: &mut usize, annex_b: &mut Vec<u8>) -> Result<(), Box<dyn Error>> {
	if *offset + 2 > header.len() {
		return Err("truncated AVC configuration record".into());
	}
	let length = u16::from_be_bytes(header[*offset..*offset + 2].try_into()?) as usize;
	*offset += 2;
	if *offset + length > header.len() {
		return Err("truncated AVC parameter set".into());
	}
	annex_b.extend_from_slice(&[0, 0, 0, 1]);
	annex_b.extend_from_slice(&header[*offset..*offset + length]);
	*offset += length;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	const SPS: [u8; 3] = [0x67, 1, 2];
	const PPS: [u8; 2] = [0x68, 3];

	#[test]
	fn annex_b_passes_through() {
		let stream = [0, 0, 0, 1, 0x65, 9];
		assert_eq!(to_annex_b(&stream).unwrap(), stream);
	}

	#[test]
	fn length_prefixes_become_start_codes() {
		assert_eq!(to_annex_b(&[0, 0, 0, 2, 0x65, 9]).unwrap(), [0, 0, 0, 1, 0x65, 9]);
		assert!(to_annex_b(&[0, 0, 0, 9, 0x65]).is_err());
	}

	#[test]
	fn avcc_header_gives_up_both_parameter_sets() {
		let mut header = vec![1, 77, 0, 31, 0xff, 0xe1, 0, SPS.len() as u8];
		header.extend(SPS);
		header.extend([1, 0, PPS.len() as u8]);
		header.extend(PPS);
		let stream = to_annex_b(&header).unwrap();
		assert_eq!(stream, [&[0, 0, 0, 1][..], &SPS, &[0, 0, 0, 1], &PPS].concat());
		assert!(contains_parameter_sets(&stream));
		assert!(to_annex_b(&header[..header.len() - 1]).is_err());
	}
}
