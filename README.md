# Vantage

A remote desktop tool for Windows, written from scratch in Rust. One PC shares its screen, and another one shows it in a window and controls its mouse and keyboard. I'm building it because I want to get to my own machines from anywhere without going through somebody else's service, and because I wanted to know how remote desktop works underneath.

Everything between the two PCs is encrypted, and the viewer needs the host's pairing code to get in. It's a hobby project and nobody else has checked the security, so don't open its port to the internet. To reach a PC from somewhere else, use the relay below.

## Running it

If you don't want to build it, sign in to GitHub, open the newest run under [Actions](https://github.com/GoudaNough1/vantage/actions) and download **vantage** at the bottom. Unzip it and double-click `vantage-host.exe` on the PC you want to control and `vantage-viewer.exe` on the one you're sitting at. They aren't signed, so Smart App Control blocks them if it's on.

To build it yourself, you need [Rust](https://rustup.rs) and the Visual Studio C++ build tools, because OpenH264 gets compiled from source. Always use `--release`. The debug build is too slow to use.

On the PC you want to control:

```sh
cargo run --release -p vantage-host --bin vantage-host
```

It shows this PC's address and a pairing code. The code stays the same each time you start it. To get a new one, which locks out every PC you've paired, add `-- --new-code`. Windows may ask about the firewall the first time. Allow private networks only.

On the PC you're sitting at:

```sh
cargo run --release -p vantage-viewer
```

It asks for the other PC's address, or you can put it on the end of the command like `-- 192.168.1.20`. It also asks for the pairing code the first time and remembers it after that. If the code changes, add `--pair` to type it again. Closing the window disconnects, and the host goes back to waiting. It takes one viewer at a time.

## From anywhere, or from a phone

Both PCs can call out to a small relay, which passes the bytes between them. It never gets the pairing code, so all it sees is scrambled data, and no ports have to be opened at home.

`deploy/azure.sh` puts one in your own Azure. Open [Cloud Shell](https://shell.azure.com), pick Bash and run:

```sh
bash <(curl -fsSL https://raw.githubusercontent.com/GoudaNough1/vantage/main/deploy/azure.sh)
```

It shuts itself off when nothing is connected to it. A PC that's sitting there waiting counts as connected, so close the host when you don't need it. Azure's free amount covers about 200 hours a month, and leaving a PC on it all month is roughly $14.

Paste the address it gives you into `vantage-host.exe` when it asks, or start it with `--relay` to change it later. The host then shows a code to scan with your phone's camera and a link for your other PC. The link works in a browser too. **Anybody who has that link can control the PC**, so treat it like a password. Starting the host with `--new-code` makes the old one useless.

On the phone, tap to click, hold for a right click, slide one finger to scroll and pinch to zoom. Turn on Drag to move a window or select text.

Try it with two PCs. If both halves run on the same one, moving the mouse moves the cursor onto the viewer window, which moves the mouse again.

## How it works

1. The host captures the screen with [scap](https://crates.io/crates/scap). If encoding can't keep up, old frames get dropped so you always see the newest one.
2. Frames that haven't changed are skipped. The rest go to the graphics card's H.264 encoder through Media Foundation, or to [openh264](https://crates.io/crates/openh264) if there isn't one.
3. Everything travels over one TCP connection, or through the relay over a WebSocket, encrypted with the [Noise protocol](https://noiseprotocol.org) through [snow](https://crates.io/crates/snow). The pairing code is a random 256-bit key, and every connection also makes a fresh one of its own.
4. The viewer decodes with openh264 and draws with winit and softbuffer. The phone page uses the browser's own decoder.
5. Mouse and keyboard events go back the other way, and the host plays them with [enigo](https://crates.io/crates/enigo).

| Folder | What's in it |
|---|---|
| `vantage-core` | Pairing, encryption and the messages both sides speak |
| `vantage-host` | Capture, encoding and input on the PC being controlled |
| `vantage-viewer` | The window on the PC you're using |
| `vantage-relay` | The relay, and the page for phones |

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
- [x] Pairing code and encryption
- [ ] Connect from anywhere through a relay (built, not tried on real PCs yet)
- [ ] Use it from a phone (same)
- [ ] Switch between screens when the PC has more than one

Encoding 300 frames at 1080p on my laptop with Intel graphics:

| Encoder | Frames per second | Typical frame |
|---|---|---|
| Graphics card | 68 | 11 ms |
| Software | 9 | 114 ms |

To try it on yours, run `cargo run --release -p vantage-host --bin encode_bench`.
