# Platform shell production verification

Scope: retire Video, Network, AI and Template from AT Tool after independent replacements are published and verified. This report describes evidence and its limits; unfinished release gates remain unfinished.

## Current production evidence

- Root sequence 15 delegates `attson-network-2026-01`, `attson-ai-2026-01` and `attson-template-2026-01` to `com.attson`. Publisher private material is backed up offline and configured in production environments without appearing in logs.
- Catalog sequence 38 preserves the existing ten applications and adds Network and AI at `0.1.0-alpha.2`. Baselines were `0.1.0-alpha.1`; Catalog PRs 132/135 and 133/136 passed package verification and were merged.
- Each Network and AI release has exactly five standalone installers and five signed `.atpkg` files. The Catalog publisher validates all five packages per release, exact payload layouts, signatures, SHA-256, target, permissions and service identity.
- Video already has verified production Catalog `0.1.0-alpha.2` and an independent runtime. A Host integration test follows Video RPC acceptance through the real activation coordinator, closes the source session on navigation and delivers the queued download batch exactly once after the Aria2 session handshakes. The Host Video UI, parsers, commands and runtimes have been removed from main.

## Packaged lifecycle tests

`src-tauri/src/plugin/extracted_production_tests.rs` uses only temporary PluginStores and application data. The offline Root public key verifies checked-in Root/Catalog signatures, and delegated Publisher keys verify the downloaded public packages. Before lifecycle testing, the candidate package must match the current signed Catalog version, target, immutable URL, size and SHA-256.

Network and AI macOS arm64 production baselines/candidates passed installation, actual packaged service startup, domain probes, persisted reopening, disable/re-enable, upgrade, deliberately corrupted installed executable rejection, rollback, retry, launch confirmation, uninstall with data retention and reinstall. Network probes use localhost DNS, a real temporary TCP listener and real system Ping. Controlled legacy sibling sentinels remain unchanged; real user data is not inspected.

AI's macOS packaged Ollama test covers streams, split UTF-8, token usage, cancel, provider error, retry, generation without any iframe subscriber and interrupted-state recovery. It exposed a Host wire-envelope mismatch; the new always-on transport regression test failed before the fix and passed afterward.

The Linux arm64 AI baseline and candidate passed OpenAI-compatible, Anthropic and Ollama through a controlled TLS provider server in an isolated Ubuntu 24.04 container. The only client is closed midstream; generation completes and is recovered from persistent storage after reconnecting. All three protocols also passed discovery, cancellation, HTTP error handling, retry and graceful shutdown/restart. The temporary test CA is confined to the child process and never added to system trust. Reproduction lives in `attsontools/atai/scripts/verify-production-service.py`; it requires a package hash from prior signature verification.

## Template release gate

The first public Template package failed the real PSD acceptance test. The Python color-mode check depended on the string representation of an integer enum, which changed in newer Python. A regression reproduced this and passed after direct enum comparison.

Every native Template build now generates a controlled 101x55 RGB/8 PSD and imports it with the actual packaged bridge. This stronger gate exposed a SciPy dynamic compatibility submodule missing from Linux PyInstaller output. The builder now collects that exact namespace. Candidate `v0.1.0-alpha.6` passed all five native builds and was published with exactly ten nonempty assets. Its macOS arm64 official package passed Publisher signature, all payload hashes and immutable release asset size/SHA-256 validation. Baseline `v0.1.0-alpha.5` also passed all five builds. Actual production acceptance then exposed an image-variant DTO mismatch: the UI sends `sourceId`, while the service enum expected `source_id`. Catalog PR137 was closed unmerged. The corrected intended baseline/candidate are `v0.1.0-alpha.7` / `v0.1.0-alpha.8` (runs 46915842707 / 46915842546), currently building. Failed tags are preserved and have not entered Catalog. The obsolete test using real user PSD paths was removed in favor of generated fixtures.

A separate real-package import exposed the Host's 30-second default timeout: the signed PSD bridge completed successfully in 33.56 seconds cold and 22.66 seconds on the following run. Host and standalone PSD imports now have a bounded 110-second budget, within the plugin SDK's 120-second deadline. Both regressions failed before the fixes and passed afterward. The image-variant regression renders a registered source and checks blue pixels in the actual output. The corrected local service with the official parser passed a PSD/project/assets/batch/selected-export/rename/delete preflight. This does not replace new official package acceptance.

Template production Catalog publication, full new packaged checks, lifecycle and final Host integration remain pending the corrected releases.

## Pure Host shell checks

The retirement branch contains only `app-management` in `builtinTools`. Business Vue components, domain commands, parsers/providers/renderers, business SQLite owners and PSD/Video/Image/Aria2 runtimes are absent. Generic Host API contracts, signed package/target/hash validation, activation, background service recovery, resource tokens, shortcuts, auxiliary windows and Linux layer-shell remain.

After the AI transport fix and current Catalog integration (the local macOS artifact was also rebuilt after the PSD timeout fix):

- Frontend: 328 passed, 3 skipped.
- Rust: 244 passed, 12 environment-dependent tests ignored; production package tests run explicitly and separately.
- Catalog publisher: 71 passed.
- TypeScript/Vite build: passed; no business chunks.
- Actual macOS `.app` build: passed, 25.23 MiB; strict/deep codesign verification passed.
- Dist and actual bundle retirement audit: 42 passed. The `.app` contains only the Host binary, app metadata, icon and standard signature metadata.

The Windows updater archive retains an empty `sidecar/psd-bridge.exe` solely because the v0.8.44 updater requires that path. It is not a runtime; new updater code does not copy or execute it. Linux/Windows update code and bundle staging are covered by script tests.

## Acceptance limits

The browser requires pairing, so this session has no interactive browser acceptance result. Linux packaged protocol tests and macOS packaged service tests do not establish Windows/macOS live provider UI behavior, real provider account behavior or Image capture/audio/device permissions. Existing Image-specific outstanding acceptance remains tracked separately. No assertion here treats those unavailable environments as tested.

Final completion requires a verified Template production replacement, final integration, and a signed five-platform Host release with all twelve expected assets. The latest Host release at the time of this evidence is still `v0.8.63`.

## Completion audit

| Requirement | Acceptance evidence | Current gate |
| --- | --- | --- |
| Video extraction and source-close handoff | Production Catalog alpha.2, signed runtime package, Host RPC through the activation coordinator to the Aria2 handshake with exactly-once delivery | Verified; Host retirement is on main |
| Network replacement | Five-target baseline/candidate releases, signed Catalog alpha.2, packaged localhost DNS/TCP/Ping and lifecycle tests | Verified; Host retirement awaits final integration |
| AI replacement and background processing | Five-target baseline/candidate releases, signed Catalog alpha.2, packaged provider protocol matrix, disconnected-client completion and persisted reopening, cancel/error/retry and lifecycle tests | Verified; Host retirement awaits final integration |
| Template replacement | Five-target baseline/candidate releases, signed Catalog candidate, actual packaged PSD/project/assets/batch/export and lifecycle tests | Pending alpha.7/alpha.8 official package acceptance and Catalog publication |
| No historical data access | Fresh application data directories, production tests using generated temporary fixtures and unchanged controlled legacy sentinels, no legacy owner in Host startup | Verified for completed tests; Template production tests remain pending |
| Pure platform shell | Source retirement checks, frontend/Catalog/Rust suites, built frontend and actual bundle audit, strict macOS signature verification | Verified on the implementation branch; refresh after final Catalog integration |
| Production delivery | Integrated main commit and public five-target Host release, installed-key verification of signed checksums, exact twelve assets and all five update archive inventories | Pending; latest public Host is v0.8.63 |

Green unit tests or a locally built replacement alone do not satisfy the Template or production delivery gates. The release audit must examine downloaded updater archives as well as published asset digests. Interactive and device acceptance limits above remain explicit in the final report.
