import { invoke } from "@tauri-apps/api/core";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";

export interface LatestReleaseInfo {
  currentVersion: string;
  latestVersion: string;
  updateAvailable: boolean;
  releaseUrl: string;
  releaseNotes: string;
}

export type AppUpdateStatus =
  | {
      kind: "signed";
      version: string;
      notes: string;
      install: (onProgress?: (percent: number | null) => void) => Promise<void>;
    }
  | {
      kind: "github";
      version: string;
      notes: string;
      releaseUrl: string;
    }
  | {
      kind: "upToDate";
      currentVersion: string;
    };

/**
 * Checks for a signed Tauri updater artifact (`latest.json`) first so users get
 * 1-click verified in-app updates, and gracefully falls back to GitHub Releases
 * metadata if a release does not yet carry signed updater manifests.
 */
export async function checkForAppUpdate(): Promise<AppUpdateStatus> {
  try {
    const update: Update | null = await check();
    if (update) {
      return {
        kind: "signed",
        version: update.version,
        notes: update.body ?? "",
        install: async (onProgress) => {
          let totalBytes = 0;
          let downloadedBytes = 0;
          await update.downloadAndInstall((event) => {
            if (event.event === "Started") {
              totalBytes = event.data.contentLength ?? 0;
              onProgress?.(totalBytes > 0 ? 0 : null);
            } else if (event.event === "Progress") {
              downloadedBytes += event.data.chunkLength;
              if (totalBytes > 0) {
                onProgress?.(Math.min(100, Math.round((downloadedBytes / totalBytes) * 100)));
              }
            } else if (event.event === "Finished") {
              onProgress?.(100);
            }
          });
          await relaunch();
        },
      };
    }
  } catch {
    // Signed updater endpoint unavailable (e.g. `latest.json` not yet published); fall back below.
  }

  const info = await invoke<LatestReleaseInfo>("check_github_latest_release");
  if (info.updateAvailable) {
    return {
      kind: "github",
      version: info.latestVersion,
      notes: info.releaseNotes,
      releaseUrl: info.releaseUrl,
    };
  }

  return {
    kind: "upToDate",
    currentVersion: info.currentVersion,
  };
}
