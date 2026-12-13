# SpliceDM — Guide & Considerations to Reach 9.5 / 10 (`v1.0` Production Standard)

SpliceDM's core download engine, UI, and browser integration are already production-grade (**8.6 / 10**). Reaching **9.5 / 10** is primarily about **zero-friction installation, OS-level trust (code signing & notarization), automatic updates, and effortless discovery**.

This guide documents every concrete step, cost, architectural gotcha, and security consideration.

---

## 1. Publish the Browser Extension & Enable Zero-Config Linking *(Highest Impact · \$5 Total)*

### Why It Matters
Right now users must enable Chrome Developer Mode, unzip `splicedm-extension-*.zip`, copy a 32-character Extension ID, and paste it into **Settings → Integrations → Register Host**. Publishing eliminates all of those steps.

### Steps
1. **Enable GitHub Pages** (`Settings → Pages → Branch: main → Folder: /docs`) so these live HTTPS URLs resolve:
   - Homepage: `https://timothydzokoto.github.io/splicedm/`
   - Privacy Policy (required by Chrome Web Store): `https://timothydzokoto.github.io/splicedm/privacy.html`
2. **Submit to Chrome Web Store** (\$5 one-time developer fee) and **Firefox Add-ons (AMO)** (free) using `docs/STORE_SUBMISSION_KIT.md` and `dist-release/splicedm-extension-*.zip`.
3. **Lock in Zero-Config Auto-Registration:**
   - Once Chrome Web Store publishes the extension, copy its permanent 32-character ID into `src-tauri/src/lib.rs`:
     ```rust
     const OFFICIAL_CHROME_EXTENSION_ID: Option<&str> = Some("your_32_char_published_id");
     ```
   - SpliceDM will automatically register `com.splicedm.host` on first launch for Chrome, Edge, Brave, Vivaldi, and Firefox with zero user action.

### Review Gotchas & Considerations
- **Sensitive permissions (`cookies`, `webRequest`, `<all_urls>`):** Expect a manual human review (3–7 business days). Never weaken or omit the per-permission justifications in `docs/STORE_SUBMISSION_KIT.md`.
- **Single-purpose compliance:** Keep the extension strictly focused on download handoff & stream detection — avoid adding unrelated utilities.
- **Unpacked testing after setting `OFFICIAL_CHROME_EXTENSION_ID`:** The manual **Register Host** box in Settings still works for local developer IDs, and you can also include both the official ID and a dev ID in `allowed_origins` if needed.

---

## 2. Code Signing & Notarization *(Eliminates SmartScreen & Gatekeeper Warnings)*

Nothing improves user trust and conversion more than removing OS "untrusted / damaged" warnings.

### A. Windows Code Signing (Removes SmartScreen)
| Option | Cost | Notes |
| :--- | :--- | :--- |
| **SignPath Foundation** | **Free** *(open-source)* | Free Authenticode signing for qualifying OSS projects with public CI/CD and reproducible GitHub Actions builds. **Best starting point.** |
| **Azure Trusted Signing** | ~\$9.99 / month | Cloud HSM-backed signing by Microsoft; works cleanly in GitHub Actions with instant SmartScreen reputation ramp-up. |
| **Traditional EV / OV Cert** | \$200–\$450 / year | Requires hardware USB token or cloud HSM (harder in CI than Azure Trusted Signing / SignPath). |

**Key Windows Considerations:**
- Sign **all three** binaries inside the bundle — not just the `.msi`/`.exe` installer:
  1. `splicedm.exe`
  2. `splicedm-native-host.exe`
  3. The final NSIS `.exe` and WiX `.msi` installers
- Configure `bundle.windows.signCommand` (or `certificateThumbprint` + `timestampUrl`) in `src-tauri/tauri.conf.json`.

### B. macOS Signing & Notarization (Removes Gatekeeper & `xattr`)
- **Cost:** **\$99 / year** (Apple Developer Program).
- **CI Secrets Required in GitHub Actions (`release.yml`):**
  - `APPLE_CERTIFICATE` (base64-encoded Developer ID Application `.p12`)
  - `APPLE_CERTIFICATE_PASSWORD`
  - `APPLE_SIGNING_IDENTITY` (`Developer ID Application: Timothy Dzokoto (...)`)
  - App Store Connect API Key (`APPLE_API_KEY`, `APPLE_API_ISSUER`, `APPLE_API_KEY_PATH`) — preferred over app-specific passwords because it doesn't break on 2FA rotation.

> **CRITICAL macOS Notarization Gotcha (`yt-dlp_macos` & `Python.framework`):**
> Apple's notary service (`notarytool`) inspects **every** Mach-O binary and nested archive inside `SpliceDM.app`. Because `yt-dlp_macos` is a PyInstaller single-file archive containing an unsigned/ad-hoc-signed `Python.framework`, **Apple notarization will reject `SpliceDM.app` if `yt-dlp_macos` is bundled inside `Contents/MacOS/`**.
>
> **The Clean Production Architecture for Notarized macOS Builds:**
> 1. Remove `binaries/yt-dlp` from macOS `externalBin` (keep `ffmpeg` and `splicedm-native-host`, which are clean Mach-O binaries that sign & notarize cleanly with `--options runtime`).
> 2. On first media inspection/download (or silently in the background on first launch), have `media.rs` download `yt-dlp_macos` directly from GitHub Releases into `~/Library/Application Support/com.splicedm.app/bin/yt-dlp` via `reqwest` (verifying its SHA-256 against `SHA2-256SUMS` from `yt-dlp/yt-dlp` releases!).
> 3. Bonus: Cuts the macOS `.dmg` installer size by ~25 MB, avoids `com.apple.quarantine` completely, and guarantees notarization passes every time.

---

## 3. In-App Auto-Updater (`tauri-plugin-updater`) *(Retention & Instant Bug Fixes)*

### Why It Matters
Desktop users rarely check GitHub Releases manually. When YouTube changes its extraction format or you ship a bug fix, an in-app 1-click updater keeps 90%+ of users on the latest release.

### Architecture & Implementation Steps
1. **Generate an offline Ed25519 signing keypair** (once, keep the private key backed up safely):
   ```bash
   pnpm tauri signer generate -w ~/.tauri/splicedm.key
   ```
2. **Add GitHub Repository Secrets:**
   - `TAURI_SIGNING_PRIVATE_KEY` (contents of `~/.tauri/splicedm.key`)
   - `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
3. **Install `tauri-plugin-updater`** (Rust crate + `@tauri-apps/plugin-updater` JS package) and configure `plugins.updater` in `src-tauri/tauri.conf.json`:
   - `pubkey`: your generated public key string
   - `endpoints`: `["https://github.com/timothydzokoto/splicedm/releases/latest/download/latest.json"]`
   - `bundle.createUpdaterArtifacts: true`
4. **Update `.github/workflows/release.yml`:**
   - Pass `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` to `tauri-apps/tauri-action@v0` (`tauri-action` automatically generates and uploads `latest.json` + `.sig` files!).
5. **UX Best Practices:**
   - Check silently once on startup (throttled to once per 24h) and expose a **"Check for Updates"** button in **About / Settings**.
   - Never force-restart while downloads are active — show a non-intrusive banner (*"SpliceDM v0.7.0 is ready — Install & Restart"*) and warn if active transfers are in progress.

---

## 4. Package Managers & Zero-Friction Distribution *(Free Growth Channels)*

Once `v0.7+` / `v1.0` releases are stable, publish manifests to the standard OS package managers:

1. **Windows — `winget`** (Free):
   - Submit a manifest PR to [`microsoft/winget-pkgs`](https://github.com/microsoft/winget-pkgs) (or automate via `winget-releaser` GitHub Action on every release tag).
   - Gives Windows users `winget install TimothyDzokoto.SpliceDM`.
2. **macOS — Homebrew Cask** (Free):
   - Create a tap repo `github.com/timothydzokoto/homebrew-tap` with `Casks/splicedm.rb` (and auto-bump SHA-256 on release tags).
   - Gives macOS users `brew install --cask timothydzokoto/tap/splicedm` (and Homebrew can handle `--no-quarantine` cleanly until notarized).
3. **Linux — AUR & Flathub** (Free):
   - Publish `splicedm-bin` on Arch AUR (pointing at the `.deb`/`.AppImage` release asset) for fast Linux community adoption.

---

## 5. Final UX & Reliability Polish for `v1.0`

Small, high-trust details that separate a good tool from a beloved daily driver:
- **Optional Pre-Download "Save As / Rename" Dialog:** Off by default (keeps 1-click instant start), toggleable in Settings for users who want to rename files or override the destination folder before a transfer begins.
- **Queue Drag-to-Reorder / Move to Top:** Let users reorder queued transfers without having to Force Start them immediately.
- **Export Diagnostics / Log Bundle (Privacy-Safe):** A button in **About → Copy Diagnostics** that copies app version, OS/arch, `yt-dlp` version, and bridge status (redacting URLs/cookies) so GitHub bug reports are immediately actionable.
- **Real Demo GIF / Short Video in `README.md` & `docs/index.html`:** Record a 15-second screen capture showing Chrome video click → compact floating mini-window → 16-segment progress → completion banner auto-hiding. Visual proof multiplies GitHub stars and installs.

---

## Recommended Execution Order

| Phase | Milestone | Cost | Impact |
| :---: | :--- | :---: | :--- |
| **Phase 1** | Enable GitHub Pages + publish Chrome Web Store & Firefox AMO + set `OFFICIAL_CHROME_EXTENSION_ID` | \$5 | Removes 90% of browser setup friction |
| **Phase 2** | Add `tauri-plugin-updater` + `latest.json` in `release.yml` | Free | Automatic updates for all existing users |
| **Phase 3** | Apply for **SignPath Foundation** (Windows) + add `winget` & Homebrew tap | Free | Removes Windows SmartScreen + 1-line CLI installs |
| **Phase 4** | Switch macOS `yt-dlp` to verified first-run fetch + Apple Developer notarization | \$99/yr | Zero Gatekeeper warnings on macOS (`v1.0` gold standard) |
