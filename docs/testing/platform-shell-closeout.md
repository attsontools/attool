# Platform shell production verification

Scope: retire Video, Network, AI and Template from AT Tool after independent replacements are published and verified. This report describes the completed production verification and its limits.

## Current production evidence

- Root sequence 15 delegates `attson-network-2026-01`, `attson-ai-2026-01` and `attson-template-2026-01` to `com.attson`. Publisher private material is backed up offline and configured in production environments without appearing in logs.
- Catalog sequence 40 preserves the existing ten applications and adds Network and AI at `0.1.0-alpha.2` and Template at `0.1.0-alpha.8`. Network/AI baselines were `0.1.0-alpha.1`; their Catalog PRs 132/135 and 133/136 passed package verification and were merged. Template baseline/candidate PRs 138/139 published sequences 39/40 after signature, exact artifact and unrelated-application preservation checks.
- Each Network and AI release has exactly five standalone installers and five signed `.atpkg` files. The Catalog publisher validates all five packages per release, exact payload layouts, signatures, SHA-256, target, permissions and service identity.
- Video already has verified production Catalog `0.1.0-alpha.2` and an independent runtime. A Host integration test follows Video RPC acceptance through the real activation coordinator, closes the source session on navigation and delivers the queued download batch exactly once after the Aria2 session handshakes. The Host Video UI, parsers, commands and runtimes have been removed from main.

## Packaged lifecycle tests

`src-tauri/src/plugin/extracted_production_tests.rs` uses only temporary PluginStores and application data. The offline Root public key verifies checked-in Root/Catalog signatures, and delegated Publisher keys verify the downloaded public packages. Before lifecycle testing, the candidate package must match the current signed Catalog version, target, immutable URL, size and SHA-256.

Network and AI macOS arm64 production baselines/candidates passed installation, actual packaged service startup, domain probes, persisted reopening, disable/re-enable, upgrade, deliberately corrupted installed executable rejection, rollback, retry, launch confirmation, uninstall with data retention and reinstall. Network probes use localhost DNS, a real temporary TCP listener and real system Ping. Controlled legacy sibling sentinels remain unchanged; real user data is not inspected.

AI's macOS packaged Ollama test covers streams, split UTF-8, token usage, cancel, provider error, retry, generation without any iframe subscriber and interrupted-state recovery. It exposed a Host wire-envelope mismatch; the new always-on transport regression test failed before the fix and passed afterward.

The Linux arm64 AI baseline and candidate passed OpenAI-compatible, Anthropic and Ollama through a controlled TLS provider server in an isolated Ubuntu 24.04 container. The only client is closed midstream; generation completes and is recovered from persistent storage after reconnecting. All three protocols also passed discovery, cancellation, HTTP error handling, retry and graceful shutdown/restart. The temporary test CA is confined to the child process and never added to system trust. Reproduction lives in `attsontools/atai/scripts/verify-production-service.py`; it requires a package hash from prior signature verification.

## Template production acceptance

Template baseline `v0.1.0-alpha.7` and candidate `v0.1.0-alpha.8` passed all five native builds and were published with exactly ten nonempty assets each. Both identify source `2b6aaa4`. The candidate's initial macOS arm64 job could not acquire a hosted runner; retrying that job succeeded without rebuilding successful targets or changing the tag. Catalog publication verified all five packages for each version. The downloaded macOS arm64 packages additionally passed release size/SHA-256, delegated Publisher signature and all payload hashes.

The official baseline passed real generated PSD import, project edit/save/load/rename/delete, explicit asset import/save/list/delete, source registration, two rendered image variants, selected export, a second client and restart persistence. Export dimensions were 101x55 and the selected image's center pixel was `[0,0,255,255]`. Public DTOs did not expose the fixture's local paths. The signed-Catalog candidate then passed install/start/disable/re-enable/upgrade/corrupt-executable rejection/rollback/retry/launch confirmation/uninstall/reinstall. Project/settings data and an asset's actual dimensions and pixels persisted across each transition. Controlled legacy sentinels remained unchanged, and no takeover marker was created.

Every native Template build imports a generated RGB/8 PSD with the actual packaged bridge. Regressions cover Python enum comparison, the precise SciPy dynamic module namespace, and frontend `sourceId` image-variant mapping with output pixel checks. Packaged PSD startup measured 33.56 seconds cold; Host and standalone therefore use a bounded 110-second PSD budget within the SDK's 120-second deadline. Other Template methods retain their normal request budget. Earlier rejected tags remain preserved and never entered Catalog.

Template's independent production replacement is accepted and integrated into the released pure-shell Host.

## Pure Host shell checks

The released Host contains only `app-management` in `builtinTools`. Business Vue components, domain commands, parsers/providers/renderers, business SQLite owners and PSD/Video/Image/Aria2 runtimes are absent. Generic Host API contracts, signed package/target/hash validation, activation, background service recovery, resource tokens, shortcuts, auxiliary windows and Linux layer-shell remain.

After final Catalog sequence 40 integration and the PSD timeout fix:

- Frontend: 328 passed, 3 skipped.
- Rust: 244 passed, 12 environment-dependent tests ignored; production package tests run explicitly and separately.
- Catalog publisher: 71 passed.
- TypeScript/Vite build: passed; no business chunks.
- Actual macOS `.app` build: passed, 25.23 MiB; strict/deep codesign verification passed.
- Dist and actual bundle retirement audit: 42 passed. The `.app` contains only the Host binary, app metadata, icon and standard signature metadata.

The Windows updater archive retains an empty `sidecar/psd-bridge.exe` solely because the v0.8.44 updater requires that path. It is not a runtime; new updater code does not copy or execute it. Linux/Windows update code and bundle staging are covered by script tests.

## Acceptance limits

The browser requires pairing, so this session has no interactive browser acceptance result. Linux packaged protocol tests and macOS packaged service tests do not establish Windows/macOS live provider UI behavior, real provider account behavior or Image capture/audio/device permissions. Existing Image-specific outstanding acceptance remains tracked separately. No assertion here treats those unavailable environments as tested.

Host `v0.8.64` is a public stable release from commit `ff9687a83eef262d817e290015121bbe0e10a56c`. All five build jobs and the publish job passed in [run 46926570510](https://github.com/attsontools/attool/actions/runs/46926570510). The [release](https://github.com/attsontools/attool/releases/tag/v0.8.64) has exactly twelve assets and published release notes.

The installed updater public key verified the Ed25519 signature over SHA256SUMS. All ten downloaded installers/update archives match the signed checksums and GitHub uploaded-asset digests. All five actual updater archive inventories passed: each Host binary embeds the production Catalog root and trusted updater key, preserves generic plugin gateways, and contains no retired command or embedded parser signatures. macOS bundle versions are 0.8.64; Linux retains only the generic layer-shell library; Windows retains only the empty old-updater compatibility entry. Machine-readable evidence is in [releases/v0.8.64.json](releases/v0.8.64.json).

## Completion audit

| Requirement | Acceptance evidence | Current gate |
| --- | --- | --- |
| Video extraction and source-close handoff | Production Catalog alpha.2, signed runtime package, Host RPC through the activation coordinator to the Aria2 handshake with exactly-once delivery | Verified; Host retirement is included in released v0.8.64 |
| Network replacement | Five-target baseline/candidate releases, signed Catalog alpha.2, packaged localhost DNS/TCP/Ping and lifecycle tests | Verified; Host retirement is released in v0.8.64 |
| AI replacement and background processing | Five-target baseline/candidate releases, signed Catalog alpha.2, packaged provider protocol matrix, disconnected-client completion and persisted reopening, cancel/error/retry and lifecycle tests | Verified; Host retirement is released in v0.8.64 |
| Template replacement | Five-target baseline/candidate releases, signed Catalog candidate, actual packaged PSD/project/assets/batch/export and lifecycle tests | Verified: official alpha.7 functionality and alpha.7 to alpha.8 lifecycle, signed Catalog sequence 40 |
| No historical data access | Fresh application data directories, production tests using generated temporary fixtures and unchanged controlled legacy sentinels, no legacy owner in Host startup | Verified for all production application tests using controlled temporary data |
| Pure platform shell | Source retirement checks, frontend/Catalog/Rust suites, built frontend and actual bundle audit, strict macOS signature verification | Verified on integrated main and released in v0.8.64 with Catalog sequence 40 |
| Production delivery | Integrated main commit and public five-target Host release, installed-key verification of signed checksums, exact twelve assets and all five update archive inventories | Verified: public stable v0.8.64, all five targets, twelve assets, ten downloaded hashes and five archive audits |

Application acceptance, pure-shell integration and production delivery are complete within the verification scope above. Interactive and device acceptance limits remain explicit; none are represented as executed.
