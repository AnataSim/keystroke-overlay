# Keystroke Overlay

| Metadata | Value |
|---|---|
| **Platform** | Windows 10 / 11 (64-bit `x86_64-pc-windows-msvc`) |
| **Language / Runtime** | Native Rust (Static CRT, Zero External DLLs, No Electron/WebView) |
| **Version** | `1.2.2` |
| **License** | [MIT](LICENSE) |
| **Network Access** | None (100% offline — zero network DLL imports) |
| **Download** | [`keystroke-overlay.exe`](keystroke-overlay.exe) (repository root) |

A lightweight, transparent, click-through keyboard and mouse HUD overlay for Windows 10/11 built directly on the Win32 API (`UpdateLayeredWindow` + Raw Input) with ~1.1 MB standalone binary size, near-0% idle CPU, and minimal RAM footprint.

**Visual-only guarantee:** Keystroke Overlay only reads hardware input through Windows Raw Input (`RIDEV_INPUTSINK`) to render visual feedback. It never sends, modifies, or blocks game input, never injects DLLs into other processes, never reads another process's memory, never logs keystroke history, and has zero networking code.

---

## Quick Start

1. Download **`keystroke-overlay.exe`** directly from the root of this repository (or verify its SHA-256 hash against [`SHA256SUMS.txt`](SHA256SUMS.txt)).
2. Double-click `keystroke-overlay.exe` — no installer or Visual C++ Redistributable required.
3. Shortcuts:
   - **`Shift + \`** — Enter / exit **Edit Mode** (drag keys, resize, right-click menu).
   - **`Shift + ]`** — **Enable / Disable** (hide or show the overlay instantly with 0% CPU while hidden).
   - **System Tray Icon** — Backup menu if a hotkey is already claimed by another app (auto-recovers if Explorer restarts).

---

## Features

- **Borderless Click-Through HUD**: Transparent layered window (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`), hidden from Taskbar and `Alt+Tab`, never steals focus.
- **WASD Group**: Fixed inverted-triangle layout moved and scaled together; cannot be split or deleted.
- **Custom Keyboard & Mouse Buttons**: Add any physical keyboard key (`Space`, `LShift`, `RShift`, `1`, `Num1`, `R`, arrows, etc.) plus **Left Mouse (`LMB`)**, **Right Mouse (`RMB`)**, `MMB`, `MB4`, and `MB5`. Each button supports custom position, width/height, opacity, and normal/pressed PNG images with automatic fallback to a labeled keycap if an image is missing or damaged.
- **Multi-Config Profiles (`Config 1`, `Config 2`, ...)**: Switch game layouts instantly from the Edit Mode menu or System Tray (`Config` submenu). Every profile is stored locally in `%AppData%\KeystrokeOverlay\` with AES-256-GCM + HMAC-SHA256 encryption. Newly created profiles start cleanly with **WASD only**, and you can duplicate or delete profiles anytime.
- **Visual Scroll Wheel Connect (VSWC)**: Right-click any custom key in Edit Mode → **`Set Visual Wheel`** → assign **`Connect 1`** through **`Connect 9`** (displayed with `W1`–`W9` badges while editing). Scrolling **down** steps forward infinitely (`1 → 2 → 3 … → N → 1`), scrolling **up** steps backward infinitely (`1 → N → … → 2 → 1`), pressing a connected key directly auto-syncs the active slot, and **`Sens Scroll`** (`0.2x`–`4.0x`), **`Delay Scroll`** (`Off`, `50 ms`–`500 ms`, `1 s`–`5 s` with **smart gesture-pause auto-reset** so one continuous long spin counts as 1 step while distinct flicks or direction reversals reset the delay immediately), and **Invert direction** let you match any game's weapon-scroll behavior.
- **1:1 Mouse Movement Sensor & Cursor Trail**: Draggable, resizable 1:1 square sensor pad that reads raw relative hardware deltas (works in FPS games even when the OS cursor is locked to center). Displays a glowing circular sensor dot and smooth fading cursor trail with adjustable sensitivity (`0.1x`–`4.0x`). Automatically suspends its render timer when idle.
- **Smart Position & Smart Resize**:
  - While dragging in Edit Mode, items snap to other items' edges/centers (**cyan guides**) and automatically match spacing/gaps between neighboring keys (**green guides**). Hold **`Alt`** to move freely without snapping.
  - Drag the corner handle on the selected item to resize with live width/height matching, or use right-click **`Size` -> Match nearest / Match WASD / Match all keys**.
- **Per-Monitor DPI V2 & Multi-Monitor**: Embedded application manifest, handles `WM_DPICHANGED` and `WM_DISPLAYCHANGE`, and restores off-screen items to the primary monitor automatically.
- **Stuck-Key Protection**: Reconciles pressed keys every 100 ms with `GetAsyncKeyState` only while keys are held, and resets all inputs on lock screen (`WTS_SESSION_LOCK`), sleep/resume (`WM_POWERBROADCAST`), and desktop switch (`EVENT_SYSTEM_DESKTOPSWITCH`).

---

## Security & Hardening Architecture

Keystroke Overlay is hardened against local tampering, privilege-escalation abuse, and DLL hijacking:

- **AES-256-GCM Payload Encryption + HMAC-SHA256 Authentication (Encrypt-then-MAC)**:
  - `%AppData%\KeystrokeOverlay\config.json` is encrypted with **AES-256-GCM** using a fresh 96-bit CSPRNG nonce (`BCryptGenRandom`) and context-bound AAD, then authenticated with an outer **HMAC-SHA256** tag verified in constant time (`subtle`) before decryption.
  - Any single-bit modification, truncation, algorithm downgrade, or cross-machine copy is rejected and safely falls back to the authenticated backup (`config.json.bak`) or defaults.
- **Windows DPAPI Master Key & Memory Zeroization**:
  - A 256-bit random master key is sealed to the current Windows user & machine via Windows DPAPI (`CryptProtectData` + application entropy) and split into domain-separated subkeys (`enc_key`, `mac_key`, `req_key`). All key material is wiped from RAM on `Drop` (`zeroize`).
- **HMAC-SHA256 Request Authentication (Anti-Replay)**:
  - Internal elevated-restart requests (`--after-restart=<token>`) are signed with HMAC-SHA256 over action, Unix timestamp, and 128-bit random nonce, enforced with a 30-second freshness window and replay-guard cache so external scripts cannot spoof internal commands.
- **Image Integrity & Decompression-Bomb Protection**:
  - Imported PNGs are validated by header/size (max 8 MB, max `2048x2048`), copied into `%AppData%\KeystrokeOverlay\images\`, and verified against their recorded **SHA-256** digest on load.
- **OS-Level Process & Filesystem Hardening**:
  - `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` + `SetDllDirectoryW("")` at process startup blocks DLL hijacking/sideloading.
  - NTFS symbolic links / reparse points (`FILE_ATTRIBUTE_REPARSE_POINT`) are rejected for config, DPAPI key, image files, and elevation targets.
  - Optional elevation refuses UNC/network paths and only executes the verified local binary.
  - Zero network APIs (`ws2_32.dll`, `winhttp.dll`, `wininet.dll` are not imported).

### Windows SmartScreen & Antivirus Transparency

- The release binary embeds standard Windows `VERSIONINFO` metadata, an application icon, and a `PerMonitorV2` / `asInvoker` manifest, uses no packers/obfuscators, imports zero networking DLLs, and passes local **Windows Defender (`MpCmdRun.exe`)** scans with zero threats detected.
- **Note on Windows SmartScreen**: Unsigned open-source Windows executables downloaded from the internet may still trigger Microsoft's *"Windows protected your PC"* SmartScreen prompt until signed with a commercial Authenticode certificate or until download reputation is established. You can verify the executable against [`SHA256SUMS.txt`](SHA256SUMS.txt) or compile it directly from source in under a minute using the instructions below.

---

## Limitations & Anti-Cheat Notice

> **Display Mode:** Only supported in **Windowed** or **Borderless Fullscreen** mode. Exclusive Fullscreen bypasses Windows DWM layered composition.

> **Anti-Cheat Notice:** Although this tool performs no DLL injection, memory reading, or input modification, certain anti-cheat systems may restrict topmost overlays or third-party visual tools. Always check your game's terms of service before using overlays.

> **Elevated Games (UIPI):** If a game runs as Administrator, Windows UIPI restricts input delivery to non-elevated overlays. Use **"Restart as administrator"** from the context or tray menu only when needed (the app runs as `asInvoker` by default).

---

## Dependencies (Pinned Versions)

| Crate | Version | Purpose |
|---|---|---|
| `windows` | `=0.58.0` | Win32 API bindings (layered window, Raw Input, hotkeys, tray, DPAPI, CNG, DPI) |
| `tiny-skia` | `=0.11.4` | 2D vector rendering, cursor trail, and PNG decoding |
| `fontdue` | `=0.9.5` | Label glyph rasterization with cache |
| `serde` / `serde_json` | `=1.0.230` / `=1.0.157` | Configuration & envelope serialization |
| `aes-gcm` | `=0.10.3` | AES-256-GCM authenticated payload encryption |
| `hmac` / `sha2` | `=0.12.1` / `=0.10.8` | HMAC-SHA256 authentication & SHA-256 asset integrity |
| `subtle` / `zeroize` | `=2.6.1` / `=1.8.2` | Constant-time comparisons & secret memory wiping |

---

## Building from Source

### Prerequisites
- Windows 10/11 64-bit
- Rust stable (`x86_64-pc-windows-msvc`)
- Visual Studio 2022 Build Tools (*Desktop development with C++* + Windows 10/11 SDK)

### Commands

```powershell
# Run all unit tests and adversarial security/bug simulations
cargo test

# Lint strictly with Clippy
cargo clippy --all-targets -- -D warnings

# Build standalone static-CRT executable (LTO + strip + embedded manifest/icon/VERSIONINFO)
cargo build --release

# Copy release executable to repository root
Copy-Item target\x86_64-pc-windows-msvc\release\keystroke-overlay.exe .\keystroke-overlay.exe -Force
```

---

## Measuring Idle CPU, RAM, and GDI Handles

```powershell
$exe = ".\keystroke-overlay.exe"
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class GdiCheck {
    [DllImport("user32.dll")] public static extern uint GetGuiResources(IntPtr hProcess, uint uiFlags);
}
"@
$p = Start-Process -FilePath $exe -PassThru
Start-Sleep -Seconds 2
$p.Refresh()
Write-Host ("Private={0:N2} MB  WorkingSet={1:N2} MB  GDI={2}" -f `
    ($p.PrivateMemorySize64/1MB), ($p.WorkingSet64/1MB), [GdiCheck]::GetGuiResources($p.Handle, 0))
```

---

## Manual Verification Checklist

- [ ] **Simultaneous WASD**: Hold `W + A + S + D` simultaneously; release one at a time and verify accurate independent state updates.
- [ ] **Auto-repeat**: Hold `W` for 10 seconds; verify no flicker/re-animation and low CPU.
- [ ] **Alt+Tab while holding a key**: Hold `W`, `Alt+Tab` away, release `W`; verify it clears within 100 ms.
- [ ] **Scan-code physical mapping**: Hold `Shift` or switch layout to AZERTY and press physical `W`; verify `W` still lights up and `LShift`/`RShift` and `1`/`Num1` stay distinct.
- [ ] **Edit Mode (`Shift + \`) & Enable/Disable (`Shift + ]`)**: Toggle repeatedly; verify focus returns to previous window and overlay resumes click-through.
- [ ] **Smart Position & Resize**: Drag keys near each other to verify cyan alignment guides and green equal-gap guides; drag corner resize handle and test *Match size* menu items.
- [ ] **Mouse Buttons & 1:1 Sensor Pad**: Add `LMB`/`RMB`, enable `Mouse Sensor (1:1)`, test clicks and fast/circular mouse movement with sensitivity `0.1x`–`4.0x`.
- [ ] **Resolution / DPI / Multi-Monitor change**: Verify off-screen keys automatically recover to the primary monitor.
- [ ] **Deleted / Tampered Image**: Delete or modify a PNG in `%AppData%\KeystrokeOverlay\images\`; verify safe fallback to labeled keycap without crash.
- [ ] **Tampered / Corrupted Config**: Edit a byte in `%AppData%\KeystrokeOverlay\config.json`; verify HMAC/GCM rejection and clean fallback to backup or defaults.
- [ ] **Single Instance**: Launch a second copy; verify notification and clean exit.
- [ ] **Explorer Restart & Lock Screen**: Restart Explorer (tray icon recovers) and lock/sleep (`Win + L`) while holding keys (no stuck keys).
