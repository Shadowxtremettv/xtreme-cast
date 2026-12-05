# Xtreme Cast

Streaming studio for Windows and Android: scenes, sources, browser sources and Atlas widgets, live to Twitch,
YouTube, Kick and custom RTMP, with a vertical canvas, audio mixer, voice effects and Stream Deck control.

Built with Rust and [Dioxus](https://dioxuslabs.com) (desktop: WebView2). Video is encoded by FFmpeg, which the
app downloads on first use; pages and widgets are drawn by a hidden Microsoft Edge.

## Building (Windows)

Needs Rust (stable), Visual Studio Build Tools 2022 or later with the C++ workload, and Microsoft Edge/WebView2.

- `check.cmd`: type-check
- `test-one.cmd <name>` / `test.cmd`: tests (run one at a time: some point APPDATA at temp folders)
- `build.cmd`: release build, `target\release\xtreme-cast.exe`

Android: `build-android.cmd`, then `android-patch.ps1` (needs the Android SDK and NDK).

## License

Xtreme Cast is free software under the [GNU General Public License v3.0](LICENSE) (GPL-3.0-only).

Other people's work it uses:

- `vendor/dioxus-desktop`: Dioxus's desktop crate with a small patch, under MIT or Apache-2.0
  ([LICENSE-MIT](vendor/dioxus-desktop/LICENSE-MIT), [LICENSE-APACHE](vendor/dioxus-desktop/LICENSE-APACHE)).
- Barlow Condensed (the heading font, built in): SIL Open Font License 1.1 ([assets/fonts/OFL.txt](assets/fonts/OFL.txt)).
- FFmpeg (a gyan.dev build, GPL-3.0) and Vosk speech recognition (Apache-2.0) are downloaded
  when first needed, not included.
- The Live2D avatar loads Live2D Cubism Core from Live2D's site when used. Cubism Core isn't open source and isn't
  included; it's under the Live2D Proprietary Software License.

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org)

Windows releases are to be signed once SignPath Foundation accepts the project. The full policy, the team and the
privacy policy: [Code signing policy](CODE_SIGNING.md).
