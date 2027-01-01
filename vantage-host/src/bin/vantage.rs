//! The program for the PCs you control. Open it once and it installs itself, gets added on the website,
//! and waits next to the clock from then on.

#![windows_subsystem = "windows"]

use std::io::{Error, ErrorKind, Result};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;
use std::{env, fs, process, ptr, thread};
use tokio::io::{DuplexStream, split};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use vantage_agent::{Desktop, Files, Status, run, site_in};
use vantage_core::{PairingKey, data_folder};
use vantage_host::screens::make_dpi_aware;
use vantage_host::share::share_screen;
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
	DispatchMessageW, GetMessageW, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST,
	MB_YESNO, MESSAGEBOX_STYLE, MSG, MessageBoxW, PostThreadMessageW, SW_SHOWNORMAL, TranslateMessage, WM_APP,
};

const NAME: &str = "Vantage";
const STARTUP: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const ICON: u32 = 32;
// CREATE_NO_WINDOW, so a black box doesn't flash up.
const NO_WINDOW: u32 = 0x0800_0000;

fn main() {
	make_dpi_aware();
	if let Err(e) = start() {
		say(&e.to_string(), MB_OK | MB_ICONINFORMATION);
	}
}

fn start() -> Result<()> {
	let here = env::current_exe()?;
	let site = site_in(&fs::read(&here)?)
		.or_else(|| env::var("VANTAGE_SITE").ok())
		.ok_or_else(|| Error::other("Download Vantage from your own Vantage website, so it knows where to connect."))?;

	let home = data_folder()?;
	let installed = home.join("Vantage.exe");
	if !same_file(&here, &installed) {
		return install(&here, &home, &installed);
	}
	if already_running() {
		open(&site);
		return Ok(());
	}
	start_with_windows(Some(&installed))?;
	wait_by_the_clock(&site, Files::new(home)?)
}

// === Installing ===

fn same_file(one: &Path, other: &Path) -> bool {
	match (one.canonicalize(), other.canonicalize()) {
		(Ok(one), Ok(other)) => one == other,
		_ => false,
	}
}

/// Copies itself to where it stays and starts that one. Opening a newer download updates it the same way.
fn install(here: &Path, home: &Path, installed: &Path) -> Result<()> {
	fs::create_dir_all(home)?;
	let own = format!("PID ne {}", process::id());
	Command::new("taskkill")
		.args(["/F", "/FI", "IMAGENAME eq Vantage.exe", "/FI", &own])
		.creation_flags(NO_WINDOW)
		.output()?;
	// Windows can take a moment to let go of a program that just stopped.
	let mut copied = fs::copy(here, installed);
	for _ in 0..20 {
		if copied.is_ok() {
			break;
		}
		thread::sleep(Duration::from_millis(250));
		copied = fs::copy(here, installed);
	}
	copied?;
	// Windows marks downloads and asks about them every time. This copy is the one you just said yes to.
	let _ = fs::remove_file(format!("{}:Zone.Identifier", installed.display()));
	Command::new(installed).spawn()?;
	Ok(())
}

fn start_with_windows(program: Option<&Path>) -> Result<()> {
	let (key, name) = (wide(STARTUP), wide(NAME));
	let outcome = unsafe {
		match program {
			Some(program) => {
				let value = wide(&format!("\"{}\"", program.display()));
				let size = size_of_val(value.as_slice()) as u32;
				RegSetKeyValueW(
					HKEY_CURRENT_USER,
					key.as_ptr(),
					name.as_ptr(),
					REG_SZ,
					value.as_ptr().cast(),
					size,
				)
			}
			None => RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()),
		}
	};
	match outcome {
		0 => Ok(()),
		problem => Err(Error::from_raw_os_error(problem as i32)),
	}
}

fn already_running() -> bool {
	unsafe {
		CreateMutexW(ptr::null(), 0, wide("Vantage is running").as_ptr());
		GetLastError() == ERROR_ALREADY_EXISTS
	}
}

// === Windows ===

fn wide(text: &str) -> Vec<u16> {
	text.encode_utf16().chain([0]).collect()
}

fn open(address: &str) {
	unsafe {
		ShellExecuteW(
			ptr::null_mut(),
			wide("open").as_ptr(),
			wide(address).as_ptr(),
			ptr::null(),
			ptr::null(),
			SW_SHOWNORMAL,
		);
	}
}

fn say(text: &str, style: MESSAGEBOX_STYLE) -> i32 {
	let style = style | MB_TOPMOST | MB_SETFOREGROUND;
	unsafe { MessageBoxW(ptr::null_mut(), wide(text).as_ptr(), wide(NAME).as_ptr(), style) }
}

/// What the part that talks to the website can do on this PC.
struct ThisPc {
	status: Sender<Status>,
	window: u32,
}

impl ThisPc {
	// The icon belongs to the main thread, which sleeps until Windows sends it something.
	fn wake(&self) {
		unsafe {
			PostThreadMessageW(self.window, WM_APP, 0, 0);
		}
	}
}

impl Desktop for ThisPc {
	fn open(&self, address: &str) {
		open(address);
	}

	fn show(&self, status: Status) {
		let _ = self.status.send(status);
		self.wake();
	}

	async fn ask(&self, question: String) -> bool {
		tokio::task::spawn_blocking(move || say(&question, MB_YESNO | MB_ICONQUESTION) == IDYES)
			.await
			.unwrap_or(false)
	}

	async fn share(&self, stream: DuplexStream, key: PairingKey) -> Result<()> {
		self.show(Status::InUse);
		let _done = WhenDone(self);
		let (read, write) = split(stream);
		share_screen(read, write, &key).await
	}
}

// A newer viewer cuts this one off without letting it finish, and the icon still has to change back.
struct WhenDone<'a>(&'a ThisPc);

impl Drop for WhenDone<'_> {
	fn drop(&mut self) {
		self.0.show(Status::Ready);
	}
}

// === The icon by the clock ===

fn wait_by_the_clock(site: &str, files: Files) -> Result<()> {
	let (status, statuses) = channel();
	let window = unsafe { GetCurrentThreadId() };
	let this_pc = Arc::new(ThisPc { status, window });
	let (address, name) = (site.to_string(), env::var("COMPUTERNAME").unwrap_or("PC".into()));
	thread::spawn(move || {
		let runtime = tokio::runtime::Runtime::new().expect("Windows can start a few threads");
		if let Err(e) = runtime.block_on(run(&address, &name, files, this_pc)) {
			if e.kind() == ErrorKind::PermissionDenied {
				let _ = start_with_windows(None);
			}
			say(&e.to_string(), MB_OK | MB_ICONINFORMATION);
		}
		process::exit(0);
	});

	let menu = Menu::new();
	let (open_site, quit) = (
		MenuItem::new("Open Vantage", true, None),
		MenuItem::new("Turn off until Windows restarts", true, None),
	);
	menu.append_items(&[&open_site, &quit]).map_err(Error::other)?;
	let icon = TrayIconBuilder::new()
		.with_menu(Box::new(menu))
		.with_icon(draw_icon(false))
		.with_tooltip(NAME)
		.build()
		.map_err(Error::other)?;

	let mut message = MSG::default();
	while unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) } > 0 {
		unsafe {
			TranslateMessage(&message);
			DispatchMessageW(&message);
		}
		show_status(&icon, &statuses);
		while let Ok(event) = MenuEvent::receiver().try_recv() {
			if event.id == *open_site.id() {
				open(site);
			} else if event.id == *quit.id() {
				return Ok(());
			}
		}
	}
	Ok(())
}

fn show_status(icon: &TrayIcon, statuses: &Receiver<Status>) {
	let Some(status) = statuses.try_iter().last() else {
		return;
	};
	let text = match status {
		Status::Connecting => "Vantage - connecting",
		Status::NeedsAdding => "Vantage - add this PC in your browser",
		Status::NeedsLettingIn => "Vantage - open Vantage on a device you already use, and let this PC in",
		Status::Ready => "Vantage - ready",
		Status::InUse => "Vantage - somebody is controlling this PC",
		Status::Offline => "Vantage - offline, trying again",
	};
	let _ = icon.set_tooltip(Some(text));
	let _ = icon.set_icon(Some(draw_icon(status == Status::InUse)));
}

/// A hill against the sky. The sky turns orange while somebody is connected.
fn draw_icon(in_use: bool) -> Icon {
	let sky = if in_use {
		[240, 120, 40, 255]
	} else {
		[44, 110, 127, 255]
	};
	let half = ICON / 2;
	let pixels = (0..ICON)
		.flat_map(|y| (0..ICON).map(move |x| (x, y)))
		.flat_map(|(x, y)| {
			let hill = y > half && x.abs_diff(half) < y - half / 2;
			if hill { [232, 178, 92, 255] } else { sky }
		})
		.collect();
	Icon::from_rgba(pixels, ICON, ICON).expect("the picture is the size it says")
}
