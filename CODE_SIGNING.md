# Code signing policy

> Draft. Xtreme Cast isn't signed yet. This page is ready for the SignPath Foundation application and must be
> finished (the names below) before it's sent.

Windows releases of Xtreme Cast are to be signed so Windows Smart App Control and SmartScreen accept them.

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

## What gets signed

Only files built from this repository by its public build workflow (GitHub Actions). Nothing built on a personal
PC is signed, and nothing from other projects (FFmpeg, Vosk) is signed as ours.

## Team

- Committers and reviewers: _to fill in (GitHub accounts)_
- Approvers (each release is approved by hand before it's signed): _to fill in_

Everyone on the team uses multi-factor authentication on GitHub and SignPath.

## Privacy

Xtreme Cast contacts other computers only for what you set up or ask for:

- **Streaming**: the platforms you go live to (Twitch, YouTube, Kick, or your own RTMP server), and their chat and
  alerts when you link an account.
- **Your sources**: web pages and widgets you add, opened in a hidden Edge like any browser would.
- **Atlas**: `app.innovativeatlas.pro` for update checks and downloads, and for Atlas widgets you add.
- **Helpers, downloaded on first use**: FFmpeg (gyan.dev), speech recognition for the word filter (Vosk, from
  GitHub and alphacephei.com), background removal and avatar face tracking models (Google's MediaPipe, from
  storage.googleapis.com and cdn.jsdelivr.net), Live2D Cubism Core (cubism.live2d.com).
- **Fonts**: the app's look loads its font from Google Fonts.

It doesn't send usage data, crash reports or anything else.
