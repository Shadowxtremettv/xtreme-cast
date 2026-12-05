//! The heading font, Barlow Condensed (SIL Open Font License 1.1: assets/fonts/OFL.txt), built into the app so it's
//! never fetched from Google Fonts. Latin letters only (the files Google serves as "latin"); anything else falls back
//! to the system font through styles.css's --head font list.
use base64::Engine;
use std::sync::OnceLock;

/// (font-style, font-weight, woff2 file)
const FACES: [(&str, u16, &[u8]); 7] = [
    ("normal", 400, include_bytes!("../assets/fonts/BarlowCondensed-400.woff2")),
    ("normal", 500, include_bytes!("../assets/fonts/BarlowCondensed-500.woff2")),
    ("normal", 600, include_bytes!("../assets/fonts/BarlowCondensed-600.woff2")),
    ("normal", 700, include_bytes!("../assets/fonts/BarlowCondensed-700.woff2")),
    ("normal", 800, include_bytes!("../assets/fonts/BarlowCondensed-800.woff2")),
    ("italic", 700, include_bytes!("../assets/fonts/BarlowCondensed-700i.woff2")),
    ("italic", 800, include_bytes!("../assets/fonts/BarlowCondensed-800i.woff2")),
];

/// The letters the latin files cover (from Google's stylesheet), so the system font draws everything else.
const LATIN: &str = "U+0000-00FF, U+0131, U+0152-0153, U+02BB-02BC, U+02C6, U+02DA, U+02DC, U+0304, U+0308, U+0329, U+2000-206F, U+20AC, U+2122, U+2191, U+2193, U+2212, U+2215, U+FEFF, U+FFFD";

/// @font-face rules with the fonts inline (data: URLs), built once.
pub fn css() -> &'static str {
    static CSS: OnceLock<String> = OnceLock::new();
    CSS.get_or_init(|| {
        FACES
            .iter()
            .map(|(style, weight, data)| {
                let b64 = base64::engine::general_purpose::STANDARD.encode(data);
                format!("@font-face{{font-family:'Barlow Condensed';font-style:{style};font-weight:{weight};font-display:swap;src:url(data:font/woff2;base64,{b64}) format('woff2');unicode-range:{LATIN};}}\n")
            })
            .collect()
    })
}
