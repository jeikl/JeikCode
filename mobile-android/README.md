# JeikCode Android Shell

Lightweight Kotlin + Android System WebView wrapper for connecting to any self-hosted JeikCode WebUI (LAN HTTP, HTTPS domain, or private mesh IP).

## Features

- Connect by host/port/domain plus optional access token (or scan a QR code carrying a URL or `{"url":"...","token":"..."}` JSON payload).
- Saved host list stored locally (`SharedPreferences`, backup disabled). Raw tokens are never persisted to disk; session lifetime follows the backend's HttpOnly cookie TTL (`webui_token_ttl_secs`).
- Fullscreen edge-to-edge WebView with dynamic status/navigation bar color synced from `data-theme`.
- Strict TLS certificate validation (cancels untrusted certificates) and an explicit confirmation prompt before opening unencrypted `http://` connections to non-private hosts.
- File upload picker, authenticated downloads via `DownloadManager`, external link handoff, and clean offline / 401 session-expired recovery screens.
- Localized across all 11 WebUI languages (`en`, `zh-rCN`, `zh-rTW`, `vi`, `ja`, `ko`, `ru`, `fr`, `es`, `de`, `ar`).

## Build

Requires JDK 17, Android SDK 35 (`platforms;android-35`, `build-tools;35.0.0`), and Gradle 8.11.1 (or open `mobile-android/` in Android Studio):

```bash
cd mobile-android
gradle testDebugUnitTest assembleDebug
```

## CI & Optional Release Signing

`.github/workflows/android-shell.yml` runs on changes under `mobile-android/**` (or manual dispatch), executes unit tests, and uploads `jeikcode-android-debug` APK artifacts.

To also emit a signed release APK in CI, configure these repository secrets:

- `ANDROID_KEYSTORE_BASE64`
- `ANDROID_KEYSTORE_PASSWORD`
- `ANDROID_KEY_ALIAS`
- `ANDROID_KEY_PASSWORD`

Optional build environment variables: `ANDROID_VERSION_CODE`, `ANDROID_VERSION_NAME`.
