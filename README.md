# PhysiMind

PhysiMind keeps your health data on your own devices, encrypted: lab results, Apple Health and Health Connect,
WHOOP, lab self-service (seca mBCA Pro, VALD ForceDecks), and entries by hand. It runs on macOS, Windows, Linux,
iPhone, iPad and Android: a Rust core inside one Tauri 2 project. The layout and the seams are described in
[docs/architecture.md](docs/architecture.md); code identifiers keep the `health-*` names.

## Develop

```sh
cargo test --lib                                      # unit tests (the integration tests and fixtures aren't ported yet)
(cd gui && npm ci && npx tauri dev)                   # desktop (stages the `health` sidecar first)

. scripts/mobile-env.sh                               # Android SDK/NDK/JDK paths
(cd gui && npx tauri android build --debug --apk --target aarch64 --target x86_64)
(cd gui && npx tauri android dev --open)              # Android Studio: keep this running while it builds
(cd gui && npx tauri ios build --debug --target aarch64-sim)
(cd gui && npx tauri ios dev --open)                  # Xcode: same
```

## A signed Android APK

The release APK is signed with your `.jks` keystore. Its path and passwords come from the environment, so they
never land in the repo, a file or your shell history. Set the version and the build number first
([docs/releases.md](docs/releases.md)).

```sh
. scripts/mobile-env.sh
export HEALTH_ANDROID_KEYSTORE="$HOME/keys/physimind-release.jks"   # your .jks, kept outside the repo
export HEALTH_ANDROID_KEY_ALIAS=release_key                               # the key's alias in it
printf 'Keystore password: '; read -rs HEALTH_ANDROID_KEYSTORE_PASSWORD; echo; export HEALTH_ANDROID_KEYSTORE_PASSWORD
# only if the key has a password of its own: HEALTH_ANDROID_KEY_PASSWORD, read the same way

(cd gui && npx tauri android build --apk --target aarch64)   # arm64 (every Android 12+ phone), signed
cp gui/src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk PhysiMind-0.1.0-android.apk
"$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)/apksigner" verify --print-certs PhysiMind-0.1.0-android.apk
```

No keystore yet? Make one once (keytool asks for the passwords), keep it out of the repo and back it up: Android
installs an update only over an app signed with the same key, so losing it means a fresh install for everyone.

```sh
"$JAVA_HOME/bin/keytool" -genkeypair -v -keystore "$HOME/keys/physimind-release.jks" -alias upload \
  -keyalg RSA -keysize 4096 -validity 10000
```

Without `HEALTH_ANDROID_KEYSTORE` the release build is left unsigned. Publishing the APK on GitHub so the app's
update check finds it: [docs/releases.md](docs/releases.md).

## An iOS build for TestFlight and the App Store

`npx tauri ios build` makes a signed `.ipa`; it doesn't upload it. Before the first build:

- `xcode-select -p` prints `/Applications/Xcode.app/Contents/Developer` (if not:
  `sudo xcode-select -s /Applications/Xcode.app`; the Tauri CLI ignores `DEVELOPER_DIR`).
- Your Apple developer team is set: `DEVELOPMENT_TEAM` in the Xcode project (Signing & Capabilities), or
  `export APPLE_DEVELOPMENT_TEAM=<your team ID>`. Keep the team ID and profile names out of commits.
- Xcode › Settings › Accounts is signed in to that team, with an Apple Distribution certificate (automatic signing
  makes one).
- App Store Connect has an app with the bundle ID `com.zuchiangmai.health`.
- `rustup component add llvm-tools` has been run once. Xcode 27 hides the Swift plugins' entry points in an
  optimised build, and swift-rs needs `llvm-objcopy` to expose them again; without it a device build fails to link
  with `Undefined symbols … _init_plugin_health_platform` (simulator debug builds don't show it).

Then, with the version and the build number set ([docs/releases.md](docs/releases.md); every upload needs a new
build number, a rebuild of the same version included):

```sh
(cd gui && npx tauri ios build --export-method app-store-connect)
```

- `app-store-connect` is the export for both TestFlight and the App Store. `release-testing` is Ad Hoc (registered
  devices only) and can't be uploaded.
- Don't pass `--build-number`: it appends to the version and replaces the build number in `tauri.conf.json`.
- The command prints where the `.ipa` is. Upload it with Apple's Transporter app (drag it in), or with an App Store
  Connect API key:

```sh
xcrun altool --upload-app -t ios -f <path>.ipa --apiKey <KEY_ID> --apiIssuer <ISSUER_ID>
```

Once App Store Connect has processed the build, send it to TestFlight testers or submit it for review. Before
external testing or review, the privacy policy page the app links to must be online.

MIT licensed.
