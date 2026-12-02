# Image production package verification

The opt-in Unix tests in `src-tauri/src/plugin/image_production_tests.rs` run public production-signed packages through the actual Host package store and Native Service supervisor. They use new temporary directories and do not open the user's AT Tool or Image data.

Download the package matching the test machine from both immutable Releases:

- `https://github.com/attsontools/atimage/releases/tag/v0.1.0-alpha.2`
- `https://github.com/attsontools/atimage/releases/tag/v0.1.0-alpha.3`

Set `ATIMAGE_TEST_PACKAGE` to the `.2` package, `ATIMAGE_TEST_UPGRADE_PACKAGE` to the `.3` package and `ATIMAGE_TEST_PUBLIC_KEY` to the base64 raw public key delegated as `attson-image-2026-01`. The test independently pins its public-key SHA-256 to `734a7c6d7f3e4b03753890359c2247f8c77a2f3a7237cf92305372e98c981031`; private key material is never required. Verify downloaded sizes/digests and the production Root/Catalog/Publisher chain before using these packages as release evidence.

Run:

```sh
cargo test --manifest-path src-tauri/Cargo.toml --locked --lib production_image -- --ignored --nocapture
```

If only `.2` is available, append `--skip production_image_recovers_from_failed_upgrade_and_confirms_retry`. On macOS, set `SDKROOT` to a compatible installed SDK if the default SDK cannot be linked by the installed command-line tools.

The tests cover:

- Signed identity and background activation; repeated startup retains one service connection. Revoking a frame preserves that service and its application-owned settings.
- Disable/re-enable and uninstall/reinstall with retained settings; process termination and stale generation rejection.
- Real compression, WebP conversion, tracked preview, single-use/frame-scoped file grants and path-free results. A blank image exercises the packaged Tesseract runtime with the five UI-supported language combinations; this verifies execution, not recognition accuracy.
- Pending/current/previous version transitions from `.2` to `.3`, old process termination and generation invalidation. Corrupting only the temporary installed `.3` service forces the actual hash gate; supported pending-launch rollback restores `.2`, retains settings, removes the failed version and records operation/correlation history. A fresh `.3` retry starts and is confirmed; pending-launch rollback is then unavailable.

These are backend integration tests. The quiet event sink does not register system shortcuts or create native windows. They do not exercise the Catalog consent/download UI, automatic UI launch-failure orchestration, Host process exit/restart, installer interaction, actual keypresses, screen/audio permissions, screen capture, pinning, recording, OCR accuracy, standalone/plugin coexistence or other platforms. Record those acceptance gates separately. A Unix run only proves behavior on its actual target/session.
