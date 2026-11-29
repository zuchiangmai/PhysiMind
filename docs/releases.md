# Releases

The Android app checks for updates when the person taps More › Check for updates. It reads the latest release of
`https://github.com/zuchiangmai/PhysiMind` and offers its APK if that is newer than the app. iOS updates through
the App Store, so the button is hidden there. A computer will update through Tauri's updater, with its own format
(not yet set up).

Code: `crates/health-runtime/src/update.rs` (the rules, with tests), `crates/health-connect` (`latest_release`, the
only network call), and `gui/src-tauri/src/mobile.rs` (`check_update` and `open_update`, which opens the download
in the browser; Android then offers to install it).

## Version and build number

Every build carries two (owner, 2026-11-29):

- **Version** (`version` in `gui/src-tauri/tauri.conf.json`, `CFBundleShortVersionString` in
  `gen/apple/project.yml`): `major.minor.patch` for people, for example `0.1.0`. The app compares versions by their
  numbers part by part (`health-runtime/src/update.rs`), so no other number is needed for that.
- **Build number**: one integer for both platforms, starting at 1 and increased by 1 for **every** build uploaded to
  App Store Connect or published as an APK, including a rebuild of the same version (a TestFlight build sent again
  after review, say). It is Android's `versionCode` (`bundle.android.versionCode`) and iOS's `CFBundleVersion`
  (`bundle.iOS.bundleVersion`, `CFBundleVersion` in `gen/apple/project.yml` and
  `gen/apple/health-app_iOS/Info.plist`). The Live Activity extension carries the same version and build number
  (the `AgentActivity` target in `gen/apple/project.yml` and `gen/apple/AgentActivity/Info.plist`): App Store Connect
  refuses an extension whose numbers differ from the app's. It never goes down: Android refuses to install a lower `versionCode` over a
  higher one, and App Store Connect refuses a build number it has had. Note each release's pair in its GitHub
  release notes, for example `0.1.0 (1)`.

The first release is `0.1.0`, build `1`. Debug builds installed earlier by `tauri android dev` carried
`versionCode` 1000 and a debug key: uninstall them before installing a release.

## Format

A release is found only if all of these hold:

- **Published**: not a draft and not a pre-release. GitHub's "latest release" skips both, and so does the check.
- **Tag** `v<version>`, for example `v0.2.0`. `<version>` is `major.minor.patch`, the same as `version` in
  `gui/src-tauri/tauri.conf.json` of the build. The check compares the numbers part by part (`0.10.0` is newer than
  `0.9.0`); a suffix after `-` or `+` is ignored.
- **Asset** named exactly `PhysiMind-<version>-android.apk`: one APK for arm64 (every phone the app runs on:
  Android 12 or newer), for example `PhysiMind-0.2.0-android.apk`. The release build packs arm64 only
  (`abiFilters` in `gen/android/app/build.gradle.kts`); x86 is for emulators, in debug builds. Other assets (an `.aab` for Play, checksums) may sit beside it.
- **Signed with the same release key every time.** Android installs an update only over an app signed with the same
  key, so a debug-signed APK can't update a release one, and losing the key means a fresh install (and the data's
  key with it: see docs/shells.md, Backups). Keep the keystore out of the repo.
- **Body**: the release notes. The first 600 characters are shown in the update dialog.

The download is opened only if its URL starts with `https://github.com/zuchiangmai/PhysiMind/releases/download/`.

## Making one

1. Set `version` in `gui/src-tauri/tauri.conf.json` (and `CFBundleShortVersionString` in `gen/apple/project.yml`),
   and raise the build number by 1 in the places above (the extension's included).
2. Build the signed APK: `(cd gui && npx tauri android build --apk --target aarch64)`, with `HEALTH_ANDROID_KEYSTORE`,
   `HEALTH_ANDROID_KEY_ALIAS` and `HEALTH_ANDROID_KEYSTORE_PASSWORD` (and `HEALTH_ANDROID_KEY_PASSWORD` if the key has
   its own) set in the environment: `gen/android/app/build.gradle.kts` signs the release with them. The commands are
   in the README; the keystore stays outside the repo.
3. Rename it to `PhysiMind-<version>-android.apk`.
4. Create the release on GitHub: tag `v<version>`, the APK attached, notes in the body, published (not draft, not
   pre-release). `gh release create v0.2.0 PhysiMind-0.2.0-android.apk --title "PhysiMind 0.2.0" --notes "…"`
