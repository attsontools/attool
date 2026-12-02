# Image Host retirement verification

Verified on 2026-12-02, macOS ARM64, branch `refactor/remove-builtin-image`. This describes the source change and local verification; it does not imply an updated published Host release.

The Host no longer includes the Image/Recording Vue pages, fixed capture/pin windows, domain commands, startup shortcuts, capture/recording configuration readers, or recording/cache owners. Tesseract, language models, GStreamer, xcap and their direct dependencies are removed from the Host build. Shared Template image libraries and Video QuickJS/PSD runtime remain.

Catalog `com.attson.image` still uses the existing Image Host API, scoped resources, generic auxiliary windows, shortcut runtime and background Native Service supervisor. Generic file saving and Linux system shortcut settings commands moved to `plugin::commands`. Generic webview display-capture permission handling remains for application-owned Web recording. Old `image`/`recording` navigation resolves only to an installed, enabled Image application; otherwise it falls back to the dashboard without installation.

No historical Image/Recording configuration, captures, pins or recordings were opened, migrated or deleted. Runtime preparation removes stale files only inside the target's build output directory.

## Automated verification

```sh
pnpm build
ATTOOL_IMAGE_DIST_ROOT=dist ATIMAGE_CONTRACT_ROOT=/path/to/atimage pnpm test
pnpm test:catalog
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml
```

- Frontend build passed; its output contains no retired Image/Capture/Recording entry points or command signatures.
- Vitest: 348 passed, none skipped. Includes installed/enabled/disabled/uninstalled navigation, source/build retirement contracts and the actual AT.Image frontend adapter contract. `ATIMAGE_CONTRACT_ROOT` points to the sibling Image repository.
- Catalog: 65 passed.
- Rust: 318 passed, 6 ignored across all targets in the default test run. Three ignored Image production-package tests were then run explicitly and passed, using fresh temporary data and production-signed macOS ARM64 `.2`/`.3` packages. See [production package verification](image-production-packages.md) for invocation, public-key pinning and exact coverage.
- Rust formatting for changed files and `git diff --check` passed.

The macOS runs used the installed `MacOSX15.4.sdk` through `SDKROOT`; the default macOS 27 SDK cannot be linked by the installed command-line tools.

## Runtime and bundle verification

```sh
node .github/scripts/prepare-runtime.mjs aarch64-apple-darwin
node .github/scripts/smoke-runtime.mjs aarch64-apple-darwin
pnpm exec tauri build --debug --bundles app \
  --config '{"build":{"beforeBuildCommand":""}}'
```

Runtime preparation was exercised with a checksum-verified pinned QuickJS binary supplied via `ATTOOL_QUICKJS_PATH`. Dummy stale Image runtime files in the build output were removed; the resulting directory contains only `manifest.json`, `notices` and `quickjs`. QuickJS version and execution smoke checks passed.

The macOS ARM64 debug `.app` built and passed `codesign --verify --deep --strict`. Its file tree has no Tesseract, traineddata, GStreamer or libvpx payloads. Its executable has none of the 25 checked legacy image/recording command, event, configuration and cache signatures, while `plugin_image_request`, `plugin_image_select`, `plugin_connect_native_service` and `write_binary_file` remain. Runtime-policy strings used to validate signed Image packages intentionally remain in the executable.

This debug bundle used the separately built frontend and skipped the PSD sidecar build. It is not evidence for release installer completeness or compressed release size budgets.

## Remaining acceptance

Real Catalog consent/download UI, actual shortcut presses, screen/audio permissions, capture/pinning/recording, Host restart/exit, standalone/plugin coexistence and the other four release targets still require interactive or CI acceptance. Removal of the built-in implementation does not mark those gates complete. No release tag or Catalog/package metadata changed as part of retirement.
