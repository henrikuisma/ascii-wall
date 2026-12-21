# ASCIIWALL

A local, 100% offline, Wallpaper Engine–style animated ASCII art studio and lightweight desktop wallpaper app written in pure **Rust** (`egui` / `eframe` + native macOS AppKit / CoreAnimation `IOSurface` background engine + local SQLite library).

<table align="center">
  <tr>
    <td align="center">
      <img src="assets/demo-ginkgo.gif" alt="ASCIIWALL default animated ASCII art tree" width="440" /><br />
      <sub><b>Default Ginkgo Preset</b> · Duotone Matrix + Glimmer &amp; Breeze</sub>
    </td>
    <td align="center">
      <img src="assets/demo-bg-removal.gif" alt="ASCIIWALL local AI background removal demo" width="440" /><br />
      <sub><b>Local AI Background Removal</b> · Subject isolated offline</sub>
    </td>
  </tr>
</table>

## Features

- **Image to Animated ASCII Art**: Import any PNG, JPEG, or WebP (including transparent PNG logos) and turn it into luminous animated ASCII art (`Glimmer & Breeze`, `Soft Glimmer`, `Breeze Sway`, `Drifting Embers`, `Scanline Pulse`, or `Static`).
- **Local AI Background Removal (100% Offline)**:
  - **macOS**: Native Apple Vision Neural Engine (`VNGenerateForegroundInstanceMaskRequest`) — 0 MB extra model size, ~100 ms.
  - **Windows & Linux**: Pure-Rust `tract-onnx` running lightweight `u2netp.onnx` (~4.7 MB embedded in release builds) + zero-dependency border flood-fill fallback.
- **Desktop Box Framing**: Keep the rest of your screen pure black (`#000000` default) and size/position your ASCII art inside a centered box (`20%`–`100%` scale, quick presets `45% / 62% / 80% / 100%`, X/Y offset, optional outline).
- **Retina Sharp & Battery Friendly**: Hardware-composited zero-copy GPU `IOSurface` live wallpaper on macOS (`6–30 FPS`), completely hidden from the Dock (`LSUIElement` helper controlled via the `[#]` Menu Bar icon), with automatic per-screen Battery Saver that sleeps (`0% CPU`) whenever windows cover your wallpaper.
- **Local SQLite Library & Share Codes**: Stored locally (`library.db`), 100% offline. Share via self-contained **`AW1:...`** Full Wallpaper Codes or compact **`AWP1:...`** Style Preset Codes, or export seamless looping `.gif` files and static 4K PNGs.

## Platform Support

| Feature | macOS (Apple Silicon) | Windows (x64) | Linux (x64) |
| --- | :---: | :---: | :---: |
| ASCII Studio, Live Preview & Framing | Yes | Yes | Yes |
| Local SQLite Library & Share Codes (`AW1:` / `AWP1:`) | Yes | Yes | Yes |
| Seamless Looping GIF & 4K PNG Export | Yes | Yes | Yes |
| Offline AI Background Removal | Apple Vision (0 MB) | U2-NetP ONNX (embedded) | U2-NetP ONNX (embedded) |
| Static Desktop Wallpaper | Yes | Yes | Yes (`gsettings` / `feh`) |
| Live Animated Desktop Daemon (No Dock Icon) | Yes (Menu Bar `[#]`, 0% CPU when covered) | Planned | Planned |

## Build Native macOS App (`.app` & `.dmg`, No Terminal Window)

```bash
chmod +x scripts/bundle_macos.sh
./scripts/bundle_macos.sh           # Creates dist/ASCIIWALL.app and dist/ASCIIWALL-macos.dmg
./scripts/bundle_macos.sh --install # Also installs to /Applications/ASCIIWALL.app
```

## Automated 3-OS GitHub Releases

Pushing a version tag (e.g. `git tag v0.1.0 && git push origin v0.1.0`) triggers [.github/workflows/release.yml](.github/workflows/release.yml) to build and publish ready-to-download apps for **macOS**, **Windows**, and **Linux** on GitHub Releases.

## License

[MIT](LICENSE)
