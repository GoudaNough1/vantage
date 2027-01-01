//! Which screens this PC has, and moving the mouse across all of them.

use std::ffi::c_void;
use std::mem::size_of;
use std::time::Duration;
use std::{ptr, thread};
use windows_capture::monitor::Monitor;
use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows_sys::Win32::System::Power::{
	ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
	INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_MOVE,
	MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
	GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};
use windows_sys::core::BOOL;

const FARTHEST: i64 = 65535;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
	handle: isize,
	pub x: i32,
	pub y: i32,
}

impl Screen {
	pub fn monitor(&self) -> Monitor {
		Monitor::from_raw_hmonitor(self.handle as *mut c_void)
	}
}

/// The screen gets captured in physical pixels. Without this, the mouse gets placed in scaled ones and the cursor drifts.
pub fn make_dpi_aware() {
	unsafe {
		SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
	}
}

/// The main screen first, then the rest from left to right.
pub fn list_screens() -> Vec<Screen> {
	let mut screens: Vec<Screen> = Vec::new();
	unsafe {
		let found = ptr::from_mut(&mut screens) as LPARAM;
		EnumDisplayMonitors(ptr::null_mut(), ptr::null(), Some(add_screen), found);
	}
	// Windows always puts the main screen at 0, 0.
	screens.sort_by_key(|screen| ((screen.x, screen.y) != (0, 0), screen.x, screen.y));
	screens
}

unsafe extern "system" fn add_screen(handle: HMONITOR, _: HDC, _: *mut RECT, found: LPARAM) -> BOOL {
	unsafe {
		let mut info = MONITORINFO {
			cbSize: size_of::<MONITORINFO>() as u32,
			..Default::default()
		};
		if GetMonitorInfoW(handle, &mut info) != 0 {
			(*(found as *mut Vec<Screen>)).push(Screen {
				handle: handle as isize,
				x: info.rcMonitor.left,
				y: info.rcMonitor.top,
			});
		}
	}
	1
}

/// Takes a spot on the whole desktop, which can be negative for a screen to the left of the main one.
pub fn move_mouse(x: i32, y: i32) {
	let (left, top, width, height) = unsafe {
		(
			GetSystemMetrics(SM_XVIRTUALSCREEN),
			GetSystemMetrics(SM_YVIRTUALSCREEN),
			GetSystemMetrics(SM_CXVIRTUALSCREEN),
			GetSystemMetrics(SM_CYVIRTUALSCREEN),
		)
	};
	send_mouse(
		along(x - left, width),
		along(y - top, height),
		0,
		MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
	);
}

// Windows wants it as a number from 0 to 65535 across the desktop. Rounding up keeps it on the right pixel.
fn along(position: i32, size: i32) -> i32 {
	let last = i64::from(size - 1).max(1);
	((i64::from(position) * FARTHEST + last - 1) / last) as i32
}

/// Moves it one pixel and back. That wakes the screen up and gives Windows something to draw.
pub fn nudge_mouse() {
	for step in [1, -1] {
		send_mouse(step, 0, 0, MOUSEEVENTF_MOVE);
		thread::sleep(Duration::from_millis(50));
	}
}

/// 120 is one notch. Programs that can't scroll less than that add the small ones up.
pub fn turn_wheel(x: i32, y: i32) {
	if x != 0 {
		send_mouse(0, 0, x, MOUSEEVENTF_HWHEEL);
	}
	if y != 0 {
		// Windows counts away from you as positive, which is up.
		send_mouse(0, 0, -y, MOUSEEVENTF_WHEEL);
	}
}

fn send_mouse(dx: i32, dy: i32, wheel: i32, flags: MOUSE_EVENT_FLAGS) {
	let input = INPUT {
		r#type: INPUT_MOUSE,
		Anonymous: INPUT_0 {
			mi: MOUSEINPUT {
				dx,
				dy,
				// Windows reads this one as signed for the wheel.
				mouseData: wheel as u32,
				dwFlags: flags,
				time: 0,
				dwExtraInfo: 0,
			},
		},
	};
	unsafe {
		SendInput(1, &input, size_of::<INPUT>() as i32);
	}
}

/// Keeps the PC and its screen awake until it's dropped. It has to be dropped on the same thread.
pub fn stay_on() -> StayOn {
	unsafe {
		SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
	}
	StayOn
}

pub struct StayOn;

impl Drop for StayOn {
	fn drop(&mut self) {
		unsafe {
			SetThreadExecutionState(ES_CONTINUOUS);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn mouse_reaches_both_ends_of_the_desktop() {
		assert_eq!(along(0, 3840), 0);
		assert_eq!(along(3839, 3840), 65535);
	}

	#[test]
	fn main_screen_comes_first() {
		let screens = list_screens();
		assert_eq!((screens[0].x, screens[0].y), (0, 0));
	}
}
