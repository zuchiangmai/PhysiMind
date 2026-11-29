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
export HEALTH_ANDROID_KEY_ALIAS=upload                               # the key's alias in it
printf 'Keystore password: '; read -rs HEALTH_ANDROID_KEYSTORE_PASSWORD; echo; export HEALTH_ANDROID_KEYSTORE_PASSWORD
# only if the key has a password of its own: HEALTH_ANDROID_KEY_PASSWORD, read the same way

(cd gui && npx tauri android build --apk)            # one universal APK, all ABIs, signed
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

MIT licensed.
