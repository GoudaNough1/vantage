# Vantage

A remote desktop tool for Windows, written from scratch in Rust. You open a website on your phone or laptop, sign in, pick one of your PCs, and use it. I'm building it because I want to get to my own machines from anywhere without going through somebody else's service, and because I wanted to know how remote desktop works underneath.

Everything between the two sides is encrypted, and the website in the middle can't read it. It's a hobby project and nobody else has checked the security, so don't use it on anything you couldn't stand to lose.

## Your own website

It runs in your own Azure, and only your Microsoft account can sign in. Open [Cloud Shell](https://shell.azure.com), pick Bash and run:

```sh
bash <(curl -fsSL https://raw.githubusercontent.com/GoudaNough1/vantage/main/deploy/azure.sh)
```

It gives you an address. From there:

1. Open it on the PC you want to control, sign in, and download Vantage.
2. Open the download. It installs itself, starts with Windows from then on, and brings you back to the website to add the PC.
3. Open the same address on your phone or another PC, sign in, and tap the PC you want.

The first time on a new device, one of your PCs asks if it's you, and both show a number. Say yes if the numbers match. After that you just sign in. Somebody who gets into your Microsoft account still can't get into your PCs without that step.

On a phone, tap to click, hold for a right click, slide one finger to scroll and pinch to zoom. Once you're zoomed in, one finger moves around and two fingers scroll. Turn on Drag to move a window or select text.

Some things to know:

- The program isn't signed, so Windows warns you about it, and Smart App Control blocks it if that's on.
- It can't see the sign-in screen or the "do you want to allow this app" prompts, so somebody has to be signed in to Windows. A locked or sleeping PC can't be used either.
- The PC shows an orange icon by the clock while somebody is connected.
- PCs wait on the free tier of Azure Web PubSub, and the website shuts off when nobody is using it. Azure's free amount covers about 200 hours of use a month.

To try the website without Azure, run `npm ci && npm run build` in `vantage-relay/web`, then `cargo run -p vantage-relay --example pretend_azure`.

## On your own network

There's also a pair of programs that skip the website. They use an address and a pairing code.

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

## How it works

1. The PC captures its screen with [windows-capture](https://crates.io/crates/windows-capture). If encoding can't keep up, old frames get dropped so you always see the newest one.
2. Frames that haven't changed are skipped. The rest go to the graphics card's H.264 encoder through Media Foundation, or to [openh264](https://crates.io/crates/openh264) if there isn't one.
3. Everything travels through the website over a WebSocket, or over one TCP connection on your own network, encrypted with the [Noise protocol](https://noiseprotocol.org) through [snow](https://crates.io/crates/snow). The key is random and 256 bits long, and every connection also makes a fresh one of its own. Your devices pass it to each other once, and the website only ever sees a fingerprint of it.
4. The viewer decodes with openh264 and draws with winit and softbuffer. The website uses the browser's own decoder.
5. Mouse and keyboard events go back the other way, and the PC plays them with [enigo](https://crates.io/crates/enigo).

| Folder | What's in it |
|---|---|
| `vantage-core` | Encryption, sharing the key between devices, and the messages both sides speak |
| `vantage-agent` | How a PC gets added to the website and waits for you |
| `vantage-host` | The program for the PC being controlled: capture, encoding and input |
| `vantage-viewer` | A window for controlling a PC on your own network |
| `vantage-relay` | The website |
| `deploy` | Setting it up in Azure |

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
- [x] A website with Microsoft sign-in, for phones and anywhere else
- [ ] Switch between screens (built, not tried on a PC with two yet)
- [ ] Copy and paste between the two
- [ ] Update itself

Encoding 300 frames at 1080p on my laptop with Intel graphics:

| Encoder | Frames per second | Typical frame |
|---|---|---|
| Graphics card | 68 | 11 ms |
| Software | 9 | 114 ms |

To try it on yours, run `cargo run --release -p vantage-host --bin encode_bench`.
