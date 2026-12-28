# Canopy Homebrew Packaging

Canopy publishes formulae and a macOS desktop Cask to the official tap [`canopy-oss/homebrew-tap`](https://github.com/canopy-oss/homebrew-tap):

- [`canopy.rb`](./canopy.rb) — standalone `canopy` CLI (TUI, OAuth login, tenant admin, plugin `new`/`dev`/`build`/`add`). Install independently without the server: `brew install canopy-oss/tap/canopy`.
- [`canopy-server.rb`](./canopy-server.rb) — depends on `canopy-oss/tap/canopy`, installs `canopy-server` (with embedded web UI + WASM), bundles the first-party `.tgz` plugins under `share/canopy/plugins`, and provides a `brew services` unit (`brew install canopy-oss/tap/canopy-server`).
- [`Casks/canopy.rb`](./Casks/canopy.rb) — installs the native macOS `Canopy.app` desktop client (`brew install --cask canopy-oss/tap/canopy`).

Stable release tags (`vX.Y.Z`, excluding prerelease tags like `vX.Y.Z-rc.1`) automatically publish tarballs to GitHub Releases and render/push updated formulae to `canopy-oss/homebrew-tap` via [`scripts/render-homebrew-tap.sh`](../../scripts/render-homebrew-tap.sh). Prerelease tags publish to GitHub Releases (marked prerelease), GHCR (without moving `latest`), and npm under the `next` dist-tag without overwriting the stable Homebrew tap formulae.

## Packaging release archives

```bash
# CLI + server tarballs (optional APPLE_SIGNING_IDENTITY + APPLE_NOTARY_PROFILE on macOS)
just package-release

# Native macOS Canopy.app + .dmg (e.g. `just package-macos-app 0.1.0 release true` for universal)
just package-macos-app
```

When `APPLE_SIGNING_IDENTITY` (e.g. `"Developer ID Application: Your Name (TEAMID)"`) is set on macOS:
- `canopy` (`io.github.canopy-oss.cli`), `canopy-server` (`io.github.canopy-oss.server`), and `Canopy.app` (`io.github.canopy-oss.app`) are signed with Hardened Runtime (`--options runtime --timestamp`) and [`deploy/macos/entitlements.plist`](../macos/entitlements.plist) (`com.apple.security.cs.allow-jit` for QuickJS JIT).
- Setting `APPLE_NOTARY_PROFILE` (configured via `xcrun notarytool store-credentials`) automatically submits and staples/notarizes the release artifacts.

Update the `url` / `sha256` entries in `canopy.rb`, `canopy-server.rb`, and `Casks/canopy.rb` and publish them to your Homebrew tap (`Formula/` and `Casks/`).
