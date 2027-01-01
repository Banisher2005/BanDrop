# BanDrop

BanDrop is a Windows 10/11 desktop application (Tauri 2 + Rust + React/TypeScript) for fast, local, privacy-first file transfers between an iPhone and a Windows PC—no cloud relays, accounts, or browser extensions required.

## Download & Install (All-in-One Windows Setup)

Download the latest **`BanDrop_1.1.0_x64-setup.exe`** from the **[GitHub Releases](https://github.com/Banisher2005/BanDrop/releases)** page and run it.

The single Setup `.exe` handles everything automatically so you don't need to search for separate downloads:

- **BanDrop Desktop App** (statically linked CRT—no separate Visual C++ Redistributable required) + Desktop & Start Menu shortcuts + clean Windows Uninstaller.
- **Microsoft Edge WebView2 Runtime** (official bootstrapper embedded right inside Setup; skips instantly if already installed on Windows 11 / updated Windows 10).
- **Automatic Windows Firewall Setup:** Automatically configures inbound Windows Defender Firewall rules (Private, Public, and Domain Wi-Fi profiles) during installation so your iPhone can reach Wi-Fi Drop immediately—plus an in-app **Allow in Firewall** button if needed later.
- **Apple USB Driver Check:** Automatically detects if Apple's USB service (`Apple Mobile Device Service`) is present on your PC; if missing, offers one-click automatic installation of Apple's official free **Apple Devices** app via Windows Package Manager / Microsoft Store so USB transfers work without manual searching.

---

## Transfer Modes

1. **USB Cable (Direct & Fastest):**
   - **Photos & Videos (`iPhone → PC`):** Live lazy-loaded photo gallery grid, instant HD lightbox previews, and free automatic **HEIC / HEIF / AVIF → JPG** conversion using a built-in open-source decoder (so Windows opens your iPhone photos right away without paid Microsoft Store extensions), while `.MOV` / `.MP4` videos copy losslessly in bounded 64 KiB chunks.
   - **Documents & App Files (`iPhone ↔ PC`):** Bidirectional transfer with installed iOS apps that enable File Sharing (such as Chrome, VLC, Pages, Keynote, Documents). Files sent from PC appear immediately in your iPhone's **Files app → On My iPhone → `<App>`**.
   - **All Media Folders:** Optional power-user view of `/var/mobile/Media` with folder-recursive downloads.
   - Automatically uses `usbmuxd` (`127.0.0.1:27015`) when Apple Devices / iTunes USB service is installed, or pure-Rust embedded `rusbmux` (`nusb`/WinUSB) otherwise.
2. **Wi-Fi Drop (No Cable):**
   - Local `axum` HTTP server + `mdns-sd` (`_bandrop._tcp.local.`) with a scannable QR code and light/dark adaptive gzip-compressed Safari upload page.
   - Works for *any* file on iPhone (Photos, iCloud Drive, Files app, Downloads, Voice Memos) with per-session 256-bit token authentication and explicit PC **Save to PC / Decline** approval.

## UI Overview

- **Transfer:** Unified workspace combining USB iPhone browsing (with live model, iOS version, battery, and storage summary), a lazy-loaded **Photos & Videos** gallery grid & HD lightbox with one-click **HEIC → JPG** toggle, bidirectional **Documents & App Files**, and instant-ready **Wi-Fi Drop** QR receiver.
- **Activity:** Live transfer queue with speeds, Pause/Resume/Cancel controls, direction & `HEIC → JPG` conversion badges, and one-click **Show in folder** for received files.
- **How It Works:** Built-in guide explaining USB vs. Wi-Fi setup, free HEIC → JPG conversion & previews, honest iOS sandbox boundaries, privacy defaults, and troubleshooting.
- **Settings:** Destination folder, automatic **HEIC / HEIF / AVIF → JPG** photo compatibility toggle, Light / Dark / System theme, Wi-Fi auto-start, port (auto-restarts server on save), and mDNS toggle.

## Building from Source

```powershell
# 1. Install frontend dependencies
npm install

# 2. Run in desktop development mode
npm run tauri dev

# 3. Build the production all-in-one Windows NSIS Setup installer
npx tauri build --bundles nsis
```

## Verification Commands

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
npm run build
```

## Architecture & Security

- **Bounded 64 KiB streaming:** All USB downloads, USB uploads, and Wi-Fi uploads stream in fixed 64 KiB chunks (`STREAM_CHUNK_SIZE`)—whole files are never loaded into memory.
- **Atomic `.part` writes:** Incoming files stream to `<filename>.part` (`create_new(true)`), flush/sync, and rename atomically on completion; cancelled or failed transfers delete `.part` immediately.
- **Strict path & auth guards:** Wi-Fi binds strictly to private/link-local LAN IPv4 addresses, validates session tokens in constant time (`subtle`), enforces Accept/Reject before accepting upload bytes, and sanitizes filenames via `security::path_guard`.
- **No telemetry:** Zero cloud calls, zero analytics, privacy-safe logging, and no administrator privileges required.
