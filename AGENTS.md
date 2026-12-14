# AGENTS.md — PhoneBridge (`BanDrop`)

## Purpose
PhoneBridge is a Windows 10/11 desktop app (Tauri 2 + Rust backend + React/TypeScript/Vite frontend) that streams files from an iPhone to the PC over either:
1. **Wi-Fi (default zero-driver path):** Local `axum` HTTP server + `mdns-sd` discovery with per-session token auth and explicit UI Accept/Reject approval.
2. **USB (AFC):** Pure-Rust `rusbmux` (`nusb`/WinUSB) with automatic fallback to `usbmuxd` TCP (`127.0.0.1:27015`) + `idevice` (`lockdownd`, `afc`, `house_arrest`, `installation_proxy`)—without iTunes or Apple's proprietary SDK.

## Architecture & Security Rules
- **Bounded streaming only:** Every USB and Wi-Fi file stream MUST copy in bounded `64 KiB` (`STREAM_CHUNK_SIZE`) chunks. Never buffer whole files in memory.
- **Atomic partial writes:** All incoming transfers write to `<filename>.part` via `storage::stream_writer::PartFileWriter` (`create_new(true)`), flush/sync, and rename on completion. Partial `.part` files must be removed on cancellation or failure.
- **AFC path scope:** USB browsing/downloads may only access `/var/mobile/Media` (`AfcScope::Media`) and app-shared `Documents` (`AfcScope::AppDocuments` via `VendDocuments`). Enforce via `security::path_guard`.
- **Path traversal & Windows filename safety:** All Wi-Fi and USB destination filenames must pass `security::path_guard::sanitize_filename` and resolve strictly inside the user-selected destination directory.
- **Session authentication:** Wi-Fi endpoints must validate `security::token::SessionToken` in constant time (`subtle::ConstantTimeEq`) and bind only to local network interfaces.
- **Distinct USB driver state:** Missing WinUSB / Apple USB driver bindings on Windows must surface `AppError::UsbDriverRequired` (`USB_DRIVER_REQUIRED` with help URL), never a generic I/O failure. Wi-Fi transfers must remain fully functional with zero USB driver setup.
- **Privacy & logging:** Never log full local filesystem paths, session tokens, or personal data by default. No telemetry. No admin privileges required.
- **Clean code:** Keep modules decoupled (`error`, `security`, `storage`, `transfer`, `usb`, `wifi`, `commands`). Document public items and explain non-obvious invariants.

## Build & Verification Commands
Run from repository root (`C:\Users\<user>\Projects\BanDrop`):

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
npm run build
```

All four commands must pass before completing any increment.
