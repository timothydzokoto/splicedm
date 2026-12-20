# Contributing to SpliceDM

Thank you for your interest in contributing to **SpliceDM**!

## Development Setup

1. Install **Rust** (`rustup`), **Node.js 20+**, and **pnpm**.
2. Install frontend dependencies:
   ```bash
   pnpm install
   pnpm --dir extension install
   ```
3. Fetch sidecars (`scripts/fetch-sidecars.ps1` on Windows or `scripts/fetch-sidecars.sh` on macOS/Linux).
4. Verify your changes before opening a pull request:
   ```bash
   pnpm run build
   pnpm --dir extension run build
   cargo test --manifest-path src-tauri/Cargo.toml
   ```

## Engineering Guidelines

- **Rust:** Avoid `.unwrap()` in production code paths, handle errors with structured `DownloadError` variants, and never hold locks across `.await`.
- **Privacy:** SpliceDM is strictly zero-telemetry and local-first. Do not introduce analytics, tracking beacons, or external phone-home calls.

## Contributor License Agreement (CLA)

SpliceDM is distributed under the **GNU General Public License v3.0 (`GPL-3.0-only`)**.

By submitting a pull request, patch, or other contribution to this repository, you agree that:

1. Your contribution is your original work and you have the legal right to submit it.
2. You grant the project maintainer (**Timothy Dzokoto**) a perpetual, worldwide, non-exclusive, irrevocable, royalty-free copyright and patent license to use, reproduce, modify, distribute, and **sublicense or dual-license** your contribution under **GPLv3** and any other open-source or commercial license (for example, official signed App Store distributions or future SpliceDM Pro editions).
3. You retain copyright ownership of your own contribution.

If you do not agree to these terms, please do not submit pull requests to this repository.
