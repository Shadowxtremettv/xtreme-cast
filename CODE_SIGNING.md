# Code signing policy

> Xtreme Cast releases aren't signed yet. Signing starts once SignPath Foundation accepts the project.

Windows releases of Xtreme Cast are to be signed so Windows Smart App Control and SmartScreen accept them.

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org)

## What gets signed

Only files built from this repository by its public build workflow (GitHub Actions). Nothing built on a personal
PC is signed, and nothing from other projects (FFmpeg, Vosk) is signed as ours.

## How releases are built and signed

`.github/workflows/build.yml` runs on GitHub's Windows machines for every change: the tests, then
`XtremeCast-Studio-X.Y.Z.exe` (also what the in-app updater downloads) and `XtremeCast-Setup-X.Y.Z.exe` (Inno
Setup). A release is a tag like `v0.2.21` that matches the version in `Cargo.toml`. For a release tag the workflow
sends two signing requests to SignPath, each approved by hand: the app first (so the installer carries the signed
app), then the installer. The Android app isn't built or signed there.

The signing steps only run once the repository has the SignPath settings (variables `SIGNPATH_ORGANIZATION_ID`,
`SIGNPATH_PROJECT_SLUG`, `SIGNPATH_POLICY_SLUG`, secret `SIGNPATH_API_TOKEN`). Until then it only builds.

Not covered: FFmpeg and the other helpers Xtreme Cast downloads on first use are other projects' files and keep
their own publishers' signatures (or none). Open question for SignPath: Inno Setup's uninstaller (`unins000.exe`),
which the installer writes at install time, isn't signed yet.

## Team

- Committers and reviewers: [Shadowxtremettv](https://github.com/Shadowxtremettv)
- Approvers (each release is approved by hand before it's signed): [Shadowxtremettv](https://github.com/Shadowxtremettv)

Everyone on the team uses multi-factor authentication on GitHub and SignPath.

## Privacy

Xtreme Cast contacts other computers only for what you set up or ask for:

- **Streaming**: the platforms you go live to (Twitch, YouTube, Kick, or your own RTMP server), and their chat and
  alerts when you link an account.
- **Your sources**: web pages and widgets you add, opened in a hidden Edge like any browser would.
- **Atlas**: `app.innovativeatlas.pro` for Atlas widgets you add, and the update check: when the app opens and every
  6 hours it asks for the newest version (nothing about you is sent). Turn it off under Settings → Updates → "Check
  automatically".
- **Helpers, downloaded the first time you use what needs them**: the streaming engine (FFmpeg, a gyan.dev build)
  from app.innovativeatlas.pro, speech recognition for the word filter (Vosk, from GitHub and alphacephei.com),
  background removal and avatar face tracking models (Google's MediaPipe, from storage.googleapis.com and
  cdn.jsdelivr.net), and for Live2D avatars Live2D Cubism Core (cubism.live2d.com) with its viewer (cdn.jsdelivr.net).
  Cubism Core is Live2D's own closed-source library under their license: it isn't part of Xtreme Cast or its
  installer, and it's only loaded when you add a Live2D avatar.

It doesn't send usage data, crash reports or anything else. The installer shows this list before it installs
([installer/privacy.txt](installer/privacy.txt)). The heading font (Barlow Condensed, SIL Open Font License) is
built into the app.
