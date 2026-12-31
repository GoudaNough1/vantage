# Vantage

A remote desktop tool for Windows, written from scratch in Rust. One PC shares its screen, and another one shows it in a window and controls its mouse and keyboard. I'm building it because I want to get to my own machines from anywhere without going through somebody else's service, and because I wanted to know how remote desktop works underneath.

> **There's no password and no encryption yet.** While the host is running, anybody who can reach port 9000 can see and control that PC. Only run it on a network you trust, close it when you're done, and never forward that port to the internet. Pairing and encryption are what I'm working on next.

## Running it

You need [Rust](https://rustup.rs) and the Visual Studio C++ build tools, because OpenH264 gets compiled from source. Always use `--release`. The debug build is too slow to use.

On the PC you want to control:

```sh
cargo run --release -p vantage-host --bin vantage-host
```

Windows may ask about the firewall the first time. Allow private networks only.

On the PC you're sitting at:

```sh
cargo run --release -p vantage-viewer -- 192.168.1.20:9000
```

Use the other PC's address there. Closing the window disconnects, and the host goes back to waiting. It takes one viewer at a time.

Try it with two PCs. If both halves run on the same one, moving the mouse moves the cursor onto the viewer window, which moves the mouse again.

## How it works

1. The host captures the screen with [scap](https://crates.io/crates/scap). If encoding can't keep up, old frames get dropped so you always see the newest one.
2. Frames that haven't changed are skipped. The rest go to the graphics card's H.264 encoder through Media Foundation, or to [openh264](https://crates.io/crates/openh264) if there isn't one.
3. Everything travels over one TCP connection as length-prefixed messages.
4. The viewer decodes with openh264 and draws with winit and softbuffer.
5. Mouse and keyboard events go back the other way, and the host plays them with [enigo](https://crates.io/crates/enigo).

| Folder | What's in it |
|---|---|
| `vantage-core` | The messages both sides speak |
| `vantage-host` | Capture, encoding and input on the PC being controlled |
| `vantage-viewer` | The window on the PC you're using |

## Where it's at

I build this one step at a time and try each step on real PCs before starting the next.

- [x] Capture the screen
- [x] Encode it as H.264
- [x] Stream it to another PC
- [x] Send mouse and keyboard back
- [x] Line the cursor up on scaled displays, and support Ctrl, Alt and Shift combos
- [x] Cut the delay on the host from about 2 seconds to about 20 ms
- [x] Speed up the color conversion
- [x] Encode on the graphics card
- [ ] Pairing code and encryption
- [ ] Connect over the internet with WebRTC
- [ ] Use it from a phone

Encoding 300 frames at 1080p on my laptop with Intel graphics:

| Encoder | Frames per second | Typical frame |
|---|---|---|
| Graphics card | 68 | 11 ms |
| Software | 9 | 114 ms |

To try it on yours, run `cargo run --release -p vantage-host --bin encode_bench`.
