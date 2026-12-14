<div align="center">
  <h1>QuickShare COSMIC</h1>

  <p>
    <strong>Nearby Share / Quick Share &amp; LocalSend client for Linux and macOS</strong>
  </p>
  <p>
    A fork of <a href="https://github.com/Martichou/rquickshare">Martichou/rquickshare</a> with a COSMIC-inspired UI, LocalSend support, and expanded Linux transport handlers.
  </p>
</div>

## Features

- **Quick Share / Nearby Share**: Send and receive files and text over Wi-Fi LAN with mDNS discovery and improved TCP transfer reliability.
- **Expanded Linux Transports (Experimental)**: Support for BLE advertising/scanning, GATT, L2CAP, and Wi-Fi Hotspot bandwidth upgrades on Linux.
- **LocalSend v2.1 Support**: Built-in LocalSend discovery (UDP multicast on port `53317`) and file transfer alongside Quick Share.
- **COSMIC-Inspired UI & Custom Themes**: Frameless dark UI with XML-based themes stored in `~/.config/rquickshare/themes/`:
  - `COSMIC Dark` (default)
  - `AMOLED Black`
  - `Midnight Blue`
  - `Catppuccin Mocha`
  - `COSMIC Light`
- **Clipboard Integration**: Automatically copy received files to the clipboard (with configurable size limit).

## Installation

Pre-built packages (`.deb`, `.rpm`, `.AppImage` for Linux x86\_64 / ARM64, and `.dmg` for macOS Apple Silicon / Intel) are published automatically via GitHub Actions on the [Releases](https://github.com/Loriek-cyber/quickshare-cosmic/releases) page.

## Building from Source

The repository is split into two main components:

- **`core_lib`**: Rust library implementing Quick Share discovery, encryption, and transport protocols.
- **`app/main`**: Tauri v2 + Vue 3 desktop application with LocalSend integration, theme management, and system tray support.

### Prerequisites

- Rust toolchain (`cargo`, `rustc`)
- Node.js and `pnpm` (or `npm`)
- `protobuf-compiler` (`protoc`)
- Linux desktop dependencies for Tauri (WebKitGTK, `libayatana-appindicator` or `libappindicator3`, and BlueZ/D-Bus headers for Bluetooth support)

### Build Steps

1. Build `core_lib`:
   ```bash
   cd core_lib
   cargo build --release
   ```

2. Install frontend dependencies and run or bundle the app:
   ```bash
   cd app/main
   pnpm install

   # Run in development mode
   pnpm dev

   # Build release packages (.deb, .rpm, .AppImage, or .dmg on macOS)
   pnpm build
   ```

See [BUILD.md](BUILD.md) for additional build details.

## Troubleshooting & FAQ

### My Android device doesn't see my computer

Ensure both devices are on the same Wi-Fi network and that mDNS traffic is allowed (some public or guest Wi-Fi networks block peer-to-peer mDNS).

### My computer doesn't see my Android device

Android does not continuously broadcast its mDNS service, even when visibility is set to **Everyone**. On Linux, Bluetooth advertising is used to wake up Android devices so they advertise their mDNS service.

If Bluetooth is unavailable on your machine, you can open the **Files by Google** app on Android and navigate to the **Nearby Share** tab, or create a shortcut to `com.google.android.gms.nearby.sharing.ReceiveSurfaceActivity`.

### Closing the window keeps the app running

By default, closing the window minimizes the app to the system tray so it can keep receiving transfers in the background. You can change this behavior in Settings (**Stop app on close**).

### Firewall blocking transfers

By default, Quick Share uses a random OS-assigned port, while LocalSend uses port `53317` (TCP/UDP). To configure a static Quick Share port, add `"port"` to your `.settings.json` file:

```bash
# Linux
~/.local/share/dev.mandre.rquickshare/.settings.json

# macOS
~/Library/Application Support/dev.mandre.rquickshare/.settings.json
```

```json
{
  "port": 12345
}
```

### Blank window on Linux + NVIDIA

If you encounter a blank window with WebKitGTK on NVIDIA GPUs, launch the app with compositing mode disabled:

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

Licensed under the [GPL-3.0](LICENSE) license.
