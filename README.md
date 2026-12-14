# PhoneBridge (`BanDrop`)

PhoneBridge is a Windows 10/11 desktop application (Tauri 2 + Rust + React/TypeScript) that streams files directly from an iPhone to your PC over either:

1. **Local Wi-Fi (Default path):** Embedded `axum` HTTP server + `mdns-sd` (`_phonebridge._tcp.local.`) with a mobile-friendly Safari upload page, QR code pairing, per-session token authentication, and explicit PC Accept/Reject prompts.
2. **USB Cable (AFC):** Pure-Rust `rusbmux` + `idevice` (`lockdownd`, `com.apple.afc`, `com.apple.mobile.house_arrest`, `com.apple.mobile.installation_proxy`) with automatic fallback to `usbmuxd` TCP on `127.0.0.1:27015`.

PhoneBridge does **not** depend on iTunes, Apple's proprietary SDK, cloud relays, or paid services.

---

## Windows Prerequisites

- **OS:** Windows 10 or Windows 11 (x64) with Microsoft Edge WebView2 Runtime (pre-installed on Windows 11 and modern Windows 10).
- **No Administrator Privileges Required:** Runs as a standard user.
- **Wi-Fi Transfers:** Both PC and iPhone must be on the same local network. On first launch, allow PhoneBridge through **Windows Defender Firewall** on your **Private** network profile so your iPhone can reach the local HTTP port and mDNS (`UDP 5353`).
- **Building from source:**
  - Rust toolchain (`rustc` + `cargo`, tested on `1.100.0`)
  - Node.js & npm (tested on `v24.22.0` / `npm 11.19.1`)
  - Note: PhoneBridge configures `idevice` with `ring` instead of `aws-lc`, so `cmake` and `nasm` are **not** required to build on Windows.

---

## USB on Windows without iTunes

Because PhoneBridge does not require iTunes or Apple Mobile Device Support, Windows does not ship a built-in user-space `usbmuxd` service:

- **Primary mode (Embedded `rusbmux`):** PhoneBridge uses `rusbmux` (`nusb` / WinUSB) to communicate directly with the iPhone's USB multiplex interface (`VID 0x05AC`, interface class `0xFF`, subclass `0xFE`, protocol `0x02`).
- **Windows WinUSB driver requirement:** Windows may bind a generic or incompatible driver to that composite interface when iTunes is absent. If PhoneBridge cannot claim the USB interface, it surfaces a distinct **`USB Driver Required`** state in the Devices list with a direct link to [Zadig](https://zadig.akeo.ie/) so you can bind **WinUSB** to the Apple Mobile Device USB interface (without affecting MTP/PTP camera mode if targeted only at the multiplex interface, though replacing drivers is an advanced Windows step).
- **Automatic `usbmuxd` fallback:** If an external `usbmuxd` or standalone `rusbmux` service is already listening on `127.0.0.1:27015`, PhoneBridge automatically uses that TCP socket instead of opening raw USB bulk endpoints (avoiding exclusive-access conflicts).
- **Trade-offs & why Wi-Fi is the default:** Wi-Fi requires zero driver setup, avoids Windows USB driver conflicts, and works out-of-the-box with iPhone Safari and the Camera QR scanner.

---

## How to Run

```powershell
# 1. Install frontend dependencies
npm install

# 2. Run PhoneBridge in desktop development mode
npm run tauri dev

# 3. Build frontend + Rust binary for release verification
npm run build
cargo build --manifest-path src-tauri/Cargo.toml
```

---

## Verification Commands

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
npm run build
```

---

## Architecture Highlights

- **Bounded 64 KiB streaming:** Both USB (`AfcClient::open_owned`) and Wi-Fi (`axum` request body stream) copy strictly in 64 KiB (`STREAM_CHUNK_SIZE`) chunks. Whole files are never loaded into memory.
- **Atomic `.part` writes:** Incoming files stream to `<filename>.part` (`create_new(true)`), flush/sync, and rename atomically on completion. Cancelled or failed transfers clean up `.part` files immediately.
- **Path & auth protection:** Wi-Fi binds only to detected private/link-local LAN IPv4 addresses, validates a 256-bit `SessionToken` in constant time (`subtle`), enforces Accept/Reject before streaming body bytes, and rejects traversal/Windows-reserved filenames (`security::path_guard`).
- **Privacy-first logs:** Full local paths, session tokens, and personal filenames are omitted from `tracing` logs by default. No telemetry.

---

## Known Limitations of iPhone File Access

- **Permitted AFC paths only:** Standard `com.apple.afc` is chrooted by iOS to `/var/mobile/Media` (e.g., `DCIM`, `Downloads`, `Recordings`). System partitions and private app data are inaccessible on non-jailbroken devices.
- **App-shared `Documents`:** Browsing app files via `HouseArrest` (`VendDocuments`) only exposes apps whose `Info.plist` enables `UIFileSharingEnabled` or `LSSupportsOpeningDocumentsInPlace`.
- **iCloud "Optimize iPhone Storage":** Photos/videos offloaded to iCloud may appear over AFC only as placeholders/thumbnails until downloaded on the iPhone.
- **Trust & unlock required:** The iPhone must be unlocked and **"Trust This Computer"** accepted on-device before USB pairing/AFC works.
- **iOS Safari backgrounding:** Long Wi-Fi uploads from iPhone Safari may pause if the phone screen locks or Safari is backgrounded mid-transfer.
