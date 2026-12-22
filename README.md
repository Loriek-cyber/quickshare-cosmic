<div align="center">
  <h1>QuickShare COSMIC</h1>

  <p>
    <strong>Quick Share / Nearby Share &amp; LocalSend desktop client for Linux and macOS</strong>
  </p>

  <p>
    A fork of <a href="https://github.com/Martichou/rquickshare">Martichou/rquickshare</a> featuring a redesigned UI, XML themes &amp; localization, a 3-stage encrypted transfer pipeline, LocalSend v2.1 support, and the first Linux BLE / L2CAP / Hotspot transport integration.
  </p>

  <p>
    <a href="https://github.com/Loriek-cyber/quickshare-cosmic/releases">Releases</a> •
    <a href="#features">Features</a> •
    <a href="#ble--transport-status">BLE &amp; Transports</a> •
    <a href="#building-from-source">Build from Source</a> •
    <a href="#troubleshooting--faq">FAQ</a>
  </p>
</div>

<p align="center">
  <img src="main.png" alt="QuickShare COSMIC main interface" width="850" />
</p>

## Why this fork?

This repository builds on top of `rquickshare` (`v0.11.5`) with a focus on faster transfers, better Linux connectivity, and a cleaner desktop experience:

- **First BLE Integration (Linux)**: Adds BlueZ-backed BLE advertising, scanning, GATT (`0xFEF3`), L2CAP CoC dialing, and Classic Bluetooth SDP/RFCOMM fallback so devices can be discovered and woken up without relying exclusively on mDNS.
- **Faster Transfers**: Decouples outbound disk reads, encryption/framing, and TCP writes into a 3-stage pipeline, caches live BLE targets, removes unconditional dial/RFCOMM sleeps, and targets exact Wi-Fi frequencies/channels during bandwidth upgrades.
- **Redesigned Interface**: Frameless Tauri v2 + Vue 3 interface with custom themes, localization, and in-app device renaming.
- **LocalSend Built In**: Supports LocalSend alongside Quick Share from the same window.

> **Note:** Google account sync (present briefly in an earlier commit) has been removed; this fork focuses on local/peer-to-peer sharing without cloud account dependencies.

## Features

### Sharing & Protocols
- **Quick Share / Nearby Share**: Send and receive files, URLs, and text over Wi-Fi LAN with mDNS discovery and improved Nearby TCP transfer reliability.
- **LocalSend v2.1**: Built-in LocalSend discovery (UDP multicast on port `53317`) and transfers alongside Quick Share.
- **3-Stage Outbound Pipeline**: Separates disk I/O, crypto/framing, and TCP writes in `core_lib`, backed by end-to-end TCP + UKEY2 handshake tests and pipeline benchmarks.
- **File Previews & Clipboard Integration**: Preview received content and optionally copy received files to the clipboard (with configurable size limit).

### UI, Themes & Localization
- **Frameless Modern UI**: Redesigned desktop interface built with Tauri v2, Vue 3, Pinia, and Tailwind CSS.
- **Custom XML Themes**: Stored in `~/.config/rquickshare/themes/`, each providing both light and dark palettes:
  - `Default`
  - `COSMIC`
  - `AMOLED`
  - `Ocean`
  - `Catppuccin`
- **XML Localization (i18n)**: Built-in support for **English** (`en`) and **Italiano** (`it`), extensible via XML language definitions.
- **Device Rename**: Change your visible device name directly from the app settings.
- **System Tray & Autostart**: Minimizes to the system tray by default to keep receiving transfers in the background.

## BLE & Transport Status

> **Experimental (enabled by default via `core_lib`'s `experimental` feature):** The Bluetooth Low Energy and Wi-Fi upgrade stack is the **first integration** and is currently Linux-only (requires BlueZ and D-Bus; hotspot upgrades require NetworkManager/`nmcli`).

What is currently implemented in `core_lib/src/hdl/`:

| Module | Role |
| :--- | :--- |
| `ble.rs` | Fast-Initiation BLE scanning (`0xFE2C`) via `btleplug`, with scan suppression during active advertising/transfers. |
| `blea.rs` | BLE advertising via `bluer`. |
| `gatt.rs` | Local GATT server (`0xFEF3`) with Weave framing. |
| `ble_client.rs` | BLE initiator/discovery (`0xFEF3`), live BLE target caching, L2CAP CoC dialing, and Classic Bluetooth SDP/RFCOMM fallback. |
| `l2cap.rs` | L2CAP server handling advertisement requests and data connection setup. |
| `migratable.rs` | Stream framing/migration helpers shared across transports. |
| `hotspot.rs` | Wi-Fi Direct / Hotspot hosting and joining via `nmcli`, probing hardware capabilities with `iw list`, targeting exact frequencies/channels, and tightened BWU/IPv4 polling. |
| `mdns.rs` / `mdns_discovery.rs` | mDNS advertising and LAN discovery. |
| `inbound.rs` / `outbound.rs` | UKEY2/crypto session handling, Nearby framing, and the 3-stage outbound pipeline. |

## Architecture

The repository is organized into two main components:

- **`core_lib` (`rqs_lib`)**: Rust library implementing Quick Share discovery, UKEY2 encryption, protobuf wire formats, BLE/GATT/L2CAP/RFCOMM/Hotspot transports, mDNS, and transfer pipelines.
- **`app/main`**: Tauri v2 + Vue 3 desktop application handling the UI, LocalSend integration, themes, localization, clipboard, previews, notifications, and system tray.

## Installation

Pre-built artifacts are produced by GitHub Actions on push/release. Check the [Releases](https://github.com/Loriek-cyber/quickshare-cosmic/releases) page for available packages (`.deb`, `.rpm`, `.AppImage` on Linux, and `.dmg` on macOS).

## Building from Source

### Prerequisites

- **Rust** toolchain (`cargo`, `rustc`)
- **Node.js** 20+ and **pnpm** 9
- **protobuf-compiler** (`protoc`)
- **Linux system libraries** (Ubuntu/Debian example matching CI):
  ```bash
  sudo apt-get update
  sudo apt-get install -y \
    libdbus-1-dev \
    libgtk-3-dev \
    libayatana-appindicator3-dev \
    librsvg2-dev \
    libsoup-3.0-dev \
    libjavascriptcoregtk-4.1-dev \
    libwebkit2gtk-4.1-dev \
    protobuf-compiler
  ```
- **Runtime (optional, for BLE & Hotspot on Linux)**: BlueZ (`bluetoothd`), NetworkManager (`nmcli`), and `iw`.

### Build Steps

1. **Test and build `core_lib`**:
   ```bash
   cd core_lib
   cargo test
   cargo build --release
   ```

2. **Install frontend dependencies and run or bundle the app**:
   ```bash
   cd ../app/main
   pnpm install

   # Run in development mode
   pnpm dev

   # Build debug bundle
   pnpm build:debug

   # Build release bundle
   pnpm build
   ```

3. **Type-checking & linting**:
   ```bash
   cd app/main
   pnpm ts-check
   pnpm lint
   ```

## Troubleshooting & FAQ

### My Android device doesn't see my computer
Ensure both devices are on the same Wi-Fi network and that peer-to-peer mDNS traffic isn't blocked (guest/public Wi-Fi networks often isolate clients). On Linux, verify that Bluetooth is enabled and BlueZ (`bluetoothd`) is running so BLE advertising can wake up nearby Android devices.

### My computer doesn't see my Android device
Android doesn't continuously broadcast its mDNS service even when visibility is set to **Everyone**. BLE advertising/scanning helps trigger discovery on Linux; if Bluetooth isn't available on your machine, open **Files by Google → Nearby Share** (or `com.google.android.gms.nearby.sharing.ReceiveSurfaceActivity`) on Android to keep it broadcasting.

### Firewall blocking transfers
By default, Quick Share binds to a random OS-assigned port, while LocalSend uses port **`53317` (TCP/UDP)**. You can pin a static Quick Share port by adding `"port"` to `.settings.json`:

- **Linux**: `~/.local/share/dev.mandre.rquickshare/.settings.json`
- **macOS**: `~/Library/Application Support/dev.mandre.rquickshare/.settings.json`

```json
{
  "port": 12345
}
```

### Closing the window keeps the app running
By default, closing the window minimizes QuickShare COSMIC to the system tray so it can keep receiving files in the background. You can change this behavior in Settings.

### Blank window on Linux with NVIDIA GPUs
If WebKitGTK renders a blank window, launch with compositing disabled:

```bash
WEBKIT_DISABLE_COMPOSITING_MODE=1 rquickshare
```

## Credits

This project is forked from and builds upon the work of:

- [Martichou/rquickshare](https://github.com/Martichou/rquickshare)
- [grishka/NearDrop](https://github.com/grishka/NearDrop)
- [vicr123/QNearbyShare](https://github.com/vicr123/QNearbyShare)
- [LocalSend](https://github.com/localsend/localsend)

## License

Licensed under the [GNU GPL-3.0](LICENSE) license.
