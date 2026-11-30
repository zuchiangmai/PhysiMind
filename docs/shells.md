# Shells and the runtime

How the one Tauri project runs the core on each platform. The core itself (op table, data rules, formats) is in
`architecture.md`.

```
crates/health-runtime   what the mobile shell embeds around health_api::call: owner, agent, unlock, lifecycle, status
crates/health           desktop CLI and `health serve` (the sidecar the desktop shell supervises)
gui/src-tauri           lib.rs (the contract), desktop.rs + clients.rs (sidecar host), mobile.rs (in-process host)
plugins/tauri-plugin-health-platform   native services for mobile (now: root keys in Keychain / Keystore), Rust API only
```

## The contract (`gui/src-tauri/src/lib.rs`, used by `gui/src/api.ts`)

- Commands: `op`, `unlock`, `init_profile`, `clear_data`, `core_path`, `agent_clients`, `connect_agent`, `ocr_status`,
  `ocr_install`, `set_language`, `open_link`, `shell_info`; for files on phones: `stage_file` (bytes the system
  picker or the camera gave, written to the app's cache, returned as a path the import ops take; `unstage_file` removes it once imported or put aside), `export_path`
  (where an export is written) and `share_file` (the system share sheet).
- Events: `health:status` (`{ up, locked?, need_init?, error? }`), `health:changed`, `health:locked`,
  `health:unlocked`, `health:sync`, `health:whoop`, `menu`.
- Desktop: the old desktop shell's behaviour: it supervises `health serve --exit-with-parent`, relays calls over
  loopback HTTP with the owner token and serve's SSE events, runs `health wipe` for Clear data.
- Mobile: the same commands over `health-runtime` in the app process (one runtime per process: Android can rebuild
  the activity), emitting the same event names. Agent connect (desktop agent apps' MCP configs) and the menu
  language do nothing; links open through the opener plugin, checked against the same allowlist in Rust.
- Native gates (biometrics before `unlock`, confirmation before ops that hand data over) belong in these Rust
  commands, never in web code.

## The runtime (`health-runtime`)

- `owner(name, req, opts)` alone reaches `runtime.status|init|wipe`, `sync.live`, `sync.answer` and `bike.live`; `agent(token, ..)`
  resolves the grant itself (`access.resolve`); network ops are refused to agents (audited). Both return
  `Outcome { value, withheld }`.
- It owns what `health serve`'s State used to (plan P1a): the single writer, network ops (the profile is locked only
  for their short steps), `import.ocr` recognition outside the lock, LAN sync (`lan.rs`), the passphrase unlock with a
  one-off key store, idle (desktop) and background (mobile) locking, events. `health serve` is the HTTP layer.
- `Platform { data_dir, profile, keys: Box<dyn RootKeys>, now_ms, tz_min, lock_after_ms, offline, device_name,
  recognize }`. `RootKeys` = health-core's `KeyStore` plus `delete`. `recognize`: desktop runs the `ocr-worker`
  process (a crash can't touch the writer), mobile recognises in-process (iOS allows no child processes).
- The OCR component (models) installs through the runtime on both (`ocr::install`, downloads via health-connect).

## Phones (what the web app has and the desktop didn't)

- Lab self-service (`gui/src/lab.tsx`, `health-api` lab.rs): scan the device's QR (`…/health/s/<device>` or
  `…/health/d/<device>`, official barcode-scanner plugin) or type its id; `lab.device` says what it is:
  - seca mBCA Pro: register the anonymous patient once (birth month, sex, ethnicity), check nobody is on the
    device, start, follow the on-device steps, the sealed report arrives within 10 minutes (poll every 5 s);
  - VALD ForceDecks: a profile per device (the device's screen shows `<timestamp> <label>`, the person picks that
    name), start a lease, test on the device, results read from the feed (every 3 s while something moves);
  - other lab devices: the 6-digit code (`self.code`), the result through the inbox.
  - power bike (KICKR BIKE SHIFT, `gui/src/bike-self.tsx`, as the web's bike-self): the bike's live readings
    (power, cadence, heart rate, speed) and whether the bike and the heart rate strap are ready; start a test
    (`bike.start`; the backend refuses with `not_ready`), a clock while it runs (a warning after 15 s without a heart
    rate), end it (`bike.stop`, or the backend ends it: no pedalling or no heart rate for 60 s, offline, 2 hours),
    then the ride is read from the test's feed (`bike.check`, every 3 s) and stored. The live readings are public
    (`GET /h/1/bike/<id>/live`, server-sent events): the runtime holds one stream per bike while the page asks
    (`bike.live`, every second) and closes it 10 s after the asking stops; events wouldn't do, since the desktop
    shell forwards them without their data. The rides then show on the dashboard's card and `#/report/bike`.
    Not here: the web's testing-room screen (a computer beside the bike) and its get-the-app page.
  Results are sealed to the account's inbox key and stored as lab results; the state kept between visits is in the
  vault (`LabSelf`), per device, never synced. On opening, ForceDecks results and power bike tests of the last 7
  days and a waiting seca measurement are fetched. Device photos are bundled (`gui/src/devices`).
- Link a new device by scanning its `ZUHL1:` code (pasting still works, decision 65).
- Import (decision 106): the same choices everywhere: a lab report from the camera (touch screens), the photos or
  the files; an export or a backup from the files. Phones use the system's picker (the bytes are staged in the app's
  cache); the desktop uses the open dialog (the file is imported where it is) and takes a file dropped on the window.
  OCR runs on the device.
- Export (CSV, backup, decision 106): asked for first (password, choices), then saved where the person chooses: the
  desktop's save dialog; on a phone, written in the app's cache, then the system share sheet (save to Files, send).
- Plain copies in the cache (a staged file, an export) don't outlive their use: one staged file at a time, removed
  once imported; exports kept an hour (the receiving app reads later); both folders emptied at start and with the data.
- Look: Konsta UI on Tailwind (decision 103): iOS's on iPhone, iPad and desktop, Material's on Android.
- Layout (any narrow window, decisions 88, 97): under 760 px wide, a floating tab bar at the bottom (Dashboard, Add,
  More) instead of the side panel; every screen has an address and one way back at the top (decisions 105, 106). Wider (desktop, iPad) keeps the
  side panel. Safe areas for the notch and the home indicator; 16 px fields.
- Agent access on a phone (`health-runtime/src/agent.rs`, `health-connect/src/agent.rs`, `gui/src/screens/agents.tsx`):
  the person opens the interface for 15 minutes or an hour, after a native question the runtime words
  (`agent_open`); the page can't open, word or widen it. The opening is a read-only grant (`GrantSpec.opening`);
  MCP over HTTPS on port 47651 of the phone's private Wi-Fi addresses only (never cellular, VPN or loopback), only
  `POST /mcp`, only the opening's token, no `Origin`, a `Host` naming the address; the certificate comes from the
  app's own CA, name-constrained to 10/8, 172.16/12 and 192.168/16 with every DNS and email name excluded, valid two
  years and replaced 30 days before, its key in the vault (never synced, backed up or handed over). Each connection has one
  deadline for the handshake and head (5 s) and one for the body (10 s), however slowly bytes arrive; stopping cuts
  off open connections. It ends when the time is up, when closed, when the data locks or is wiped; one a crash left is revoked
  when the data opens. The app answers only in the foreground: the screen stays on, the background pauses it and the
  foreground resumes it. Nothing is configured in the agent (a phone's address changes): opening shows, once, a
  prompt the runtime writes (`agent::prompt`, English) for an agent that runs commands (Claude Code, Codex and the
  like). It holds the endpoints, the token, the CA certificate to save and pass to `curl --cacert` for these calls
  only, `tools/list` / `tools/call` examples, and the rules (read only, `withheld` isn't none, keep nothing, what 403
  or no connection means); it is copied with `copy_secret`. A test runs its commands with curl against the listener.
  Listening doesn't trigger iOS's local network prompt; guest and office networks that isolate clients block it.
  While access is open an indicator shows outside the app, like a hotspot's, and opens the page (`physimind://agents`)
  when tapped: on iOS a Live Activity (the `AgentActivity` widget extension in `gen/apple`, Dynamic Island and lock
  screen; the plugin starts, updates and ends it), on Android an ongoing, silent notification with a status bar mark
  (the notification permission is asked before access opens). Both count down to the end and say when access is
  paused; `mobile.rs` `show_agent_state` drives them and the screen's keep-awake from the runtime's `agent` events,
  in words from `agent::indicator_text`.
- The camera permission text is in `Info.ios.plist` (merged by Tauri) and `gen/apple/project.yml`.
- Apple Health / Health Connect (plan in the owner's notes; `health-runtime/src/syshealth.rs`): one device of the
  person's reads the phone's store into the data and writes the lab's body composition back; the platform plugin only
  reads and writes (`AppleHealth.swift`, `HealthConnect.kt`), the rules are the core's. The HealthKit entitlement and
  usage texts are in `project.yml`, `Info.ios.plist` and the iOS `InfoPlist.strings`; Health Connect's permissions in
  the plugin's manifest, with its rationale entries (`SHOW_PERMISSIONS_RATIONALE`, `VIEW_PERMISSION_USAGE`), which open
  the privacy policy (`PrivacyPolicyActivity`), as Play requires. Deletions in the store are mirrored only within the recent
  window (36 hours) and the days the store reports as changed; older ones need a full re-read.

## Locking (mobile)

`lock_after_ms: Some(5 min)` on mobile, `None` on desktop. A cold start with a profile starts locked; `Suspended`
records the time (one atomic store); `Resumed` / `Focused(true)` clear it on a worker thread and close the profile
first if the grace period has passed; every call and LAN sync's use of the data check too. Past the grace period the
mark stays until `Resumed`: `unlock` is refused meanwhile, and the UI doesn't unlock while it's hidden. This gives "no access after expiry", not "key wiped at
expiry". Reopening runs the core's writer-open recovery, which sweeps `tmp/`: plan P1c changes that in the core.
The UI unlocks as soon as it sees the lock, behind a "Decrypting your data" wait (decision 90): nothing to tap.

## Data and keys

- Desktop: the `health` binary's defaults, i.e. `<OS data dir>/health` and the OS keychain: the same profile as the
  old desktop app. Use `HEALTH_DATA_DIR` and `HEALTH_ROOT_KEY_FILE` for anything that must not touch it.
- Mobile: the app's own data directory, keys through the platform plugin.

## Building from Xcode / Android Studio

Both IDEs build through the Tauri CLI, which must be running while they build. Start them from it:

```sh
cd gui && npx tauri ios dev --open
. scripts/mobile-env.sh && cd gui && npx tauri android dev --open
```

iOS doesn't use `tauri::mobile_entry_point` (decision 89: its stdout pipe deadlocks under Xcode). The Xcode "Build Rust Code" phase (`gen/apple/project.yml`) adds `~/.cargo/bin`, Homebrew and nvm to PATH itself;
after regenerating `gen/apple`, put those lines back and run `xcodegen generate` with an empty `Externals/`.
`tauri ios|android init` writes Tauri's default app icon into `gen/`: after regenerating, run
`python3 scripts/gen-icons.py`, which makes every icon from `icons/app-icon.svg` and writes them into `icons/` and
`gen/` (decision 92). `gen/android/gradle.properties` limits Android Studio builds to arm64 and x86_64. `buildSrc/.../RustPlugin.kt` makes ABI flavors for those only (Tauri's template makes all four, and Android Studio then picks `armDebug`, which has no library); put that back after regenerating. Deep links (a lab device's address `https://zuchiangmai.com/health/s|d/<id>` opened from the system camera): the deep-link plugin writes the associated domain into the iOS entitlements and an `autoVerify` intent filter between its `DEEP LINK PLUGIN` markers in `AndroidManifest.xml` at build time; `project.yml` carries the same associated domain so `xcodegen generate` keeps it; keep both. The site serves `/.well-known/apple-app-site-association` and `assetlinks.json` (the web repo). `AndroidManifest.xml` declares `<queries>` for `IMAGE_CAPTURE`: without it Android 11+ hides the camera app from the web view, and "Take a photo" opens the file picker; keep it too. An Android emulator on software graphics (logcat: `MESA Failed to open rendernode`) draws translucent cards over the backdrop with garbled glyph fragments; set the AVD's Graphics acceleration to Hardware and cold-boot it. `scripts/mobile-env.sh` points
`RANLIB_<target>` at the NDK's `llvm-ranlib` (vendored OpenSSL for SQLCipher).

## Verified (2026-11-27)

- Imported crates and UI equal the archive of health@6ba4ab1 apart from `tests/` (not ported, by the owner's choice).
- `clippy --workspace` (desktop) and `clippy` for the iOS target, `check-no-net.sh` (runtime, shell, plugin code) and
  `cargo deny check licenses` pass.
- `health serve` on the runtime, against scratch data: no-profile exit, CLI forwarding, SSE `changed`, a grant token
  refused on network ops, passphrase lock / wrong passphrase / unlock / lock.
- Against the dev backend (read-only): `lab.device` for seca-mbca-01 (seca), forcedecks-01 (forcedecks, available)
  and an unknown id (no_device); `seca.state`.
- UI in a browser through serve: desktop, and the phone layout (top bar, content from the top).
- iOS simulator build (Swift share sheet, barcode scanner) and the first-run page; Android: the Rust library for
  arm64 and the platform plugin's Kotlin compile. The Android emulator flows ran before the runtime move
  (first run, Keystore, SQLCipher, cold-start lock, unlock).

## Verified (2026-11-28)

- Against scratch profiles through `health serve`: background-marked calls don't put off a passphrase serve's idle
  lock (they did before), foreground ones do; lock and unlock again with the passphrase proof; `--offline` refuses a
  network op named with `health op`.
- The UI in a browser through serve (dev build, StrictMode): every address opens and going back retraces them; a
  choice sheet takes one history step; files chosen on Data sources and Restore don't come back.
- Recognition: the worker's output is byte-identical before and after drawing PDF pages one at a time (the old
  repo's cbc.pdf, cbc.png, chem-1.png).
- The shared merge cases (from the web version, plus the power bike's) and the shared result files run in this repo
  (`merge_fixtures.rs`, `ingest_fixtures.rs`).
- `clippy` for the desktop and the iOS target.

## Verified (2026-11-30)

- The power bike flow against the backend's own code on loopback (in-memory store, a simulated bike PC reporting each
  second; synthetic data), through `health serve` on a scratch profile: `lab.device` says `bike`, `bike.live` gets
  the state and seconds, `bike.start` / `bike.stop`, `bike.check` takes the sealed ride (a second check takes
  nothing), `labs.bike` reads it back with normalized power, `bike.start` without a heart rate is `not_ready`.
- The page in a browser through that serve (phone size, Chinese and English): ready, riding with the clock, ended and
  stored, the strap hint with start disabled.
- Not run against the real bike: starting a test there acts on a real device.

Never exercised yet: on a phone after the runtime move (Android blocked by a running `tauri android dev`); seca
register / start / result and every ForceDecks step after the lookup (they act on real lab devices); scanning, camera
capture and the share sheet; LAN sync after the move; the power bike (page, live stream, card and report) on a phone or a real bike; OCR on a phone; Android network ops with the bundled roots.

WHOOP on a phone (D14): the shell's `whoop_sign_in` opens WHOOP's page; the sign-in returns to
`https://zuchiangmai.com/health/whoop/app` (register it in the WHOOP developer app; not `/health/whoop`, which is the
web app's own callback and must not open the app), which opens the app as an App Link /
Universal Link, or, until the site's association files are up, through its page handing the query on to
`physimind://whoop` (the deep-link plugin's custom scheme); the UI finishes with `whoop.complete`.
Scanning uses the scanner's windowed mode: the camera behind the web view and the app's own screen over it
(`scanner.tsx`), with a close button, Android's back and the swipe back. The swipe back from the left edge is the
page stack's (`swipeback.ts`, as Framework7 has it; Konsta has no navigation).

Not done on phones: HEIC photos,
biometrics before unlock, CI workflows (not brought over yet). The web code's licence is the owner's to confirm.
Built but not yet run on a device: deep links from the system camera (they also need the site's association files),
Apple Health / Health Connect.

Backups (D15): the data's key never leaves the device (keychain ThisDeviceOnly, Android Keystore), so the data must
not either. iOS marks the data directory excluded from backup at every start (`excludeFromBackup`); Android turns
backup and device transfer off (`allowBackup="false"`, `res/xml/data_extraction_rules.xml`). Keep both after
regenerating `gen/`. A profile whose key is gone shows Clear data on the start screen, on phones too.
