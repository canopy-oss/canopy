# Canopy Homebrew Packaging

Canopy ships two Homebrew formulae and a macOS desktop Cask:

- [`canopy.rb`](./canopy.rb) — installs the `canopy` CLI (TUI, OAuth login, plugin `new`/`dev`/`build`/`add`).
- [`canopy-server.rb`](./canopy-server.rb) — depends on `canopy`, installs `canopy-server` (with embedded web UI + WASM), bundles the first-party `.tgz` plugins under `share/canopy/plugins`, and provides a `brew services` unit.
- [`Casks/canopy.rb`](./Casks/canopy.rb) — installs the native macOS `Canopy.app` desktop client.

Installing `canopy-server` automatically installs `canopy` as well.

## Packaging release archives

```bash
# CLI + server tarballs (optional APPLE_SIGNING_IDENTITY + APPLE_NOTARY_PROFILE on macOS)
just package-release

# Native macOS Canopy.app + .dmg (pass universal="true" for arm64 + x86_64)
just package-macos-app
```

When `APPLE_SIGNING_IDENTITY` (e.g. `"Developer ID Application: Your Name (TEAMID)"`) is set on macOS:
- `canopy` (`dev.canopy.cli`), `canopy-server` (`dev.canopy.server`), and `Canopy.app` (`dev.canopy.app`) are signed with Hardened Runtime (`--options runtime --timestamp`) and [`deploy/macos/entitlements.plist`](../macos/entitlements.plist) (`com.apple.security.cs.allow-jit` for QuickJS JIT).
- Setting `APPLE_NOTARY_PROFILE` (configured via `xcrun notarytool store-credentials`) automatically submits and staples/notarizes the release artifacts.

Update the `url` / `sha256` entries in `canopy.rb`, `canopy-server.rb`, and `Casks/canopy.rb` and publish them to your Homebrew tap (`Formula/` and `Casks/`).
