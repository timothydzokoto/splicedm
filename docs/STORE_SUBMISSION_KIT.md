# SpliceDM Browser Companion — Store Submission Kit (Chrome Web Store & Firefox AMO)

Use this ready-to-paste kit to publish **SpliceDM Browser Companion** to the **Chrome Web Store** (\$5 one-time developer registration) and **Firefox Add-ons (AMO)** (free).

---

## Step 1: Enable GitHub Pages (Gives You a Live Landing Page & Privacy Policy URL)

1. Go to **GitHub → `timothydzokoto/splicedm` → Settings → Pages**.
2. Under **Build and deployment → Source**, choose **Deploy from a branch**.
3. Select Branch **`main`** and Folder **`/docs`**, then click **Save**.
4. Within ~60 seconds, your live URLs will be active:
   - **Landing Page / Homepage:** `https://timothydzokoto.github.io/splicedm/`
   - **Privacy Policy URL (required by Chrome Web Store):** `https://timothydzokoto.github.io/splicedm/privacy.html`

---

## Step 2: Build the Uploadable Extension `.zip`

From the repository root:

- **Windows (PowerShell):**
  ```powershell
  pnpm --dir extension install --frozen-lockfile
  powershell -ExecutionPolicy Bypass -File .\scripts\package-extension.ps1
  ```
- **macOS / Linux:**
  ```bash
  pnpm --dir extension install --frozen-lockfile
  ./scripts/package-extension.sh
  ```

Upload the generated `dist-release/splicedm-extension-*.zip` (or grab it straight from your latest GitHub Release).

---

## Step 3: Copy-Paste Store Listing Copy

- **Name:** `SpliceDM Browser Companion`
- **Category:** `Productivity` / `Tools`
- **Short Summary (131 chars — fits Chrome Web Store 132-char limit):**
  > Accelerate downloads and capture HLS, DASH & web videos with the free, open-source SpliceDM desktop download manager.
- **Website / Homepage:** `https://timothydzokoto.github.io/splicedm/`
- **Support URL:** `https://github.com/timothydzokoto/splicedm/issues`
- **Privacy Policy URL:** `https://timothydzokoto.github.io/splicedm/privacy.html`

### Detailed Description
```text
SpliceDM Browser Companion connects Chrome, Edge, Brave, Vivaldi, and Firefox to the open-source SpliceDM desktop download manager (Windows, macOS, and Linux).

KEY FEATURES
• Multi-Segment Acceleration: Automatically hands off direct file downloads (with your session cookies and Referer headers) to SpliceDM's 16-segment parallel Rust engine.
• Floating Video Download Button: Adds an unobtrusive IDM-style "Download with SpliceDM" button over web video players and embedded streams.
• HLS (.m3u8) & DASH (.mpd) Stream Sniffer: Detects streaming video manifests on the active tab so you can pick your preferred quality (including lossless audio merge and subtitles).
• Right-Click Context Menus: Right-click any link, video, audio, image, or page to send it straight to SpliceDM.
• Smart Skip Filters: Exclude specific domains or file extensions (e.g., pdf, svg, txt) from automatic interception right inside the popup.
• Smart 403 CDN Auto-Recovery: Refreshes expired download tokens/cookies mid-transfer so large downloads never restart from zero.
• 100% Open Source & Private: Zero telemetry, zero ads, strictly local Native Messaging communication on your own device.

REQUIREMENTS
Requires the free SpliceDM desktop app: https://timothydzokoto.github.io/splicedm/
```

---

## Step 4: Chrome Web Store — Single Purpose & Permission Justifications

Paste these directly into the **Privacy practices** tab in the Chrome Web Store Developer Dashboard:

- **Single Purpose Statement:**
  > Connects the browser to the locally installed SpliceDM desktop download manager to accelerate file downloads and send detected web video streams for local download.

- **Permission Justifications:**
  - **`downloads`**: Detects newly started browser file downloads so the extension can hand them off to the local SpliceDM desktop app and cancel the duplicate browser download when interception is enabled.
  - **`contextMenus`**: Adds right-click *"Download with SpliceDM"* and *"Send Page Video to SpliceDM"* menu items for links, media elements, and pages.
  - **`webRequest`**: Observes network response headers to detect HLS (`.m3u8`) and DASH (`.mpd`) video manifests on the active tab and captures the required `Referer` and `User-Agent` headers for local download handoff.
  - **`cookies`**: Reads cookies solely for the URL being downloaded (or refreshed after an HTTP 403 token expiration) so authenticated file/media downloads succeed in the local SpliceDM desktop app. No cookies are ever sent to any third-party server.
  - **`tabs`**: Tracks sniffed media streams per tab, displays the stream count badge on the active tab, and clears temporary stream entries when a tab navigates or closes.
  - **`storage`**: Stores user preferences locally (auto-intercept toggle, floating video button toggle, and domain/extension skip filters) and ephemeral per-tab stream lists in `chrome.storage.session`.
  - **`alarms`**: Schedules a lightweight 1-minute keepalive check so the Manifest V3 service worker reconnects to the local SpliceDM Native Messaging bridge if the desktop app is launched later.
  - **`nativeMessaging`**: Communicates locally via stdio with the installed `com.splicedm.host` Native Messaging executable to hand off download URLs and receive credential-refresh requests.
  - **`host_permissions` (`<all_urls>`)**: Required because users download files and play HTML5/HLS/DASH videos across arbitrary websites, and `webRequest` + `cookies` + the optional floating video button must work on whatever site the user visits.

- **Data Usage Disclosures:**
  - Check **"I certify that my data usage complies with the Chrome Web Store Developer Program Policies"** and declare that **no user data is collected or transmitted to remote servers** (all URLs/cookies stay strictly local on the user's machine).

---

## Step 5: Enable Zero-Config Auto-Registration Once Approved

As soon as Chrome Web Store publishes your extension and gives you its permanent 32-character Extension ID (e.g. `abcdefghijklmnopabcdefghijklmnop`):

1. Open `src-tauri/src/lib.rs` and set:
   ```rust
   const OFFICIAL_CHROME_EXTENSION_ID: Option<&str> = Some("your_32_char_published_id");
   ```
2. Release the next SpliceDM update — from then on, SpliceDM will **automatically register `com.splicedm.host`** on first launch with zero manual copy-pasting!
