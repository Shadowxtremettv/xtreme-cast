# Code signing policy

> Xtreme Cast releases aren't code-signed, so Windows SmartScreen may warn about them and Smart App Control may
> block them.

Each release is listed with its SHA-256 on the [download page](https://app.innovativeatlas.pro/download), so you can check that a download arrived intact.

## How releases are built

`.github/workflows/build.yml` runs on GitHub's Windows machines for every change: the tests, then
`XtremeCast-Studio-X.Y.Z.exe` (also what the in-app updater downloads) and `XtremeCast-Setup-X.Y.Z.exe` (Inno
Setup). A release is a tag like `v0.2.21` that matches the version in `Cargo.toml`. The workflow
also has code-signing steps, but they're switched off (they need signing-service settings the repository doesn't
have), so it only builds. The Android app isn't built there.

FFmpeg and the other helpers Xtreme Cast downloads on first use are other projects' files and keep their own
publishers' signatures (or none).

## Team

- Maintainer (writes, reviews and releases): [Shadowxtremettv](https://github.com/Shadowxtremettv)

Everyone on the team uses multi-factor authentication on GitHub.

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
