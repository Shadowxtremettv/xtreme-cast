//! Line icons in the Lucide style (24×24, 2px stroke, round caps), drawn as inline SVG.
use dioxus::prelude::*;
use crate::state::Kind;

fn paths(name: &str) -> &'static str {
    match name {
        "eye" => "M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12Z|M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6Z",
        "eye-off" => "M3 3l18 18|M10.6 5.1A10.8 10.8 0 0 1 12 5c6.4 0 10 7 10 7a17.6 17.6 0 0 1-3.2 4.2|M6.6 6.6C3.9 8.4 2 12 2 12s3.6 7 10 7c1.6 0 3-.4 4.3-1|M9.9 9.9a3 3 0 0 0 4.2 4.2",
        "lock" => "M5 11h14v10H5z|M8 11V7a4 4 0 0 1 8 0v4",
        "unlock" => "M5 11h14v10H5z|M8 11V7a4 4 0 0 1 7.8-1.2",
        "chev-r" => "M9 6l6 6-6 6",
        "chev-d" => "M6 9l6 6 6-6",
        "folder" => "M3 6.5A1.5 1.5 0 0 1 4.5 5H9l2 2.5h8.5A1.5 1.5 0 0 1 21 9v9.5a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 18.5Z",
        "clapper" => "M3 8h18v12H3z|M3 8l3-4h4l-3 4|M10 8l3-4h4l-3 4|M17 8l3-4",
        "video" => "M3 7h12v10H3z|M15 10.5l6-3.5v10l-6-3.5",
        "gamepad" => "M6 12h4|M8 10v4|M15 13h.01|M18 11h.01|M17.3 5H6.7a4 4 0 0 0-4 3.6l-.6 6.2A3 3 0 0 0 5 18c1 0 1.9-.5 2.4-1.3L8.5 15h7l1.1 1.7c.5.8 1.4 1.3 2.4 1.3a3 3 0 0 0 2.9-3.2l-.6-6.2A4 4 0 0 0 17.3 5Z",
        "type" => "M4 7V5h16v2|M9 19h6|M12 5v14",
        "image" => "M3 5h18v14H3z|M8.5 10.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3Z|M21 15l-5-5L5 19",
        "globe" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18Z|M3 12h18|M12 3a14 14 0 0 1 0 18|M12 3a14 14 0 0 0 0 18",
        "square" => "M4 4h16v16H4z",
        "bell" => "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9|M10.3 21a1.9 1.9 0 0 0 3.4 0",
        "banner" => "M3 14h18v6H3z|M3 14V9h9v5",
        "sliders" => "M4 21v-7|M4 10V3|M12 21v-9|M12 8V3|M20 21v-5|M20 12V3|M1 14h6|M9 8h6|M17 16h6",
        "mic" => "M12 3a3 3 0 0 0-3 3v6a3 3 0 0 0 6 0V6a3 3 0 0 0-3-3Z|M19 11a7 7 0 0 1-14 0|M12 18v3",
        "vol" => "M11 5L6 9H2v6h4l5 4Z|M15.5 8.5a5 5 0 0 1 0 7|M19 5a10 10 0 0 1 0 14",
        "vol-x" => "M11 5L6 9H2v6h4l5 4Z|M22 9l-6 6|M16 9l6 6",
        "plus" => "M12 5v14|M5 12h14",
        "trash" => "M3 6h18|M8 6V4h8v2|M6 6l1 14h10l1-14",
        "up" => "M12 19V5|M5 12l7-7 7 7",
        "down" => "M12 5v14|M19 12l-7 7-7-7",
        "maximize" => "M8 3H3v5|M21 8V3h-5|M3 16v5h5|M16 21h5v-5",
        "x" => "M18 6L6 18|M6 6l12 12",
        "check" => "M5 12.5l4.5 4.5L19 7",
        "search" => "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14Z|M21 21l-4.6-4.6",
        "phone" => "M7 2h10v20H7z|M11 18h2",
        "monitor" => "M3 4h18v12H3z|M8 20h8|M12 16v4",
        "window" => "M3 4h18v16H3z|M3 8h18",
        "capture" => "M4 7h16v10H4z|M8 21h8|M7 3l5 4 5-4",
        "swap" => "M7 4L3 8l4 4|M3 8h14|M17 20l4-4-4-4|M21 16H7",
        "minus" => "M5 12h14",
        "pencil" => "M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z",
        "columns" => "M3 5h18v14H3z|M12 5v14",
        "zap" => "M13 2L4 14h7l-1 8 9-12h-7Z",
        "chat" => "M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12Z",
        "heart" => "M12 20s-7-4.4-9.3-9A5 5 0 0 1 12 5.6 5 5 0 0 1 21.3 11c-2.3 4.6-9.3 9-9.3 9Z",
        "star" => "M12 3l2.8 5.7 6.2.9-4.5 4.4 1 6.2L12 17.3 6.5 20.2l1-6.2L3 9.6l6.2-.9Z",
        "gem" => "M6 3h12l3 6-9 12L3 9Z|M3 9h18|M12 21L9 9l3-6 3 6Z",
        "dollar" => "M12 2v20|M17 6H9.5a3.5 3.5 0 0 0 0 7h5a3.5 3.5 0 0 1 0 7H6",
        "users" => "M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8Z|M2 21v-1a6 6 0 0 1 12 0v1|M16 3.1a4 4 0 0 1 0 7.8|M22 21v-1a6 6 0 0 0-4-5.7",
        "replay" => "M3 12a9 9 0 1 0 3-6.7L3 8|M3 3v5h5|M10 9l5 3-5 3Z",
        "layout" => "M3 3h18v18H3z|M3 15h18|M15 3v12",
        "chart" => "M3 3v18h18|M7 15l4-5 3 3 5-7",
        "list" => "M8 6h13|M8 12h13|M8 18h13|M3 6h.01|M3 12h.01|M3 18h.01",
        "goal" => "M4 21V4|M4 4h11l-2 4 2 4H4",
        "target" => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18Z|M12 16a4 4 0 1 0 0-8 4 4 0 0 0 0 8Z|M12 12h.01",
        "clock" => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18Z|M12 7v5l3 2",
        "gear" => "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6Z|M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 0 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 0 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 0 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 0 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z",
        "reset" => "M3 12a9 9 0 1 0 3-6.7L3 8|M3 3v5h5",
        "refresh" => "M21 12a9 9 0 0 0-15.5-6.2L3 8|M3 3v5h5|M3 12a9 9 0 0 0 15.5 6.2L21 16|M16 16h5v5",
        _ => "M12 12h.01",
    }
}

#[component]
pub fn Icon(name: String) -> Element {
    let ds: Vec<&'static str> = paths(&name).split('|').collect();
    rsx! {
        svg { view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2", stroke_linecap: "round", stroke_linejoin: "round", "aria-hidden": "true",
            for d in ds { path { d: "{d}" } }
        }
    }
}

pub fn kind_icon(k: Kind) -> &'static str {
    match k {
        Kind::Webcam => "video", Kind::Game => "gamepad", Kind::LowerThird => "banner", Kind::Alert => "bell",
        Kind::Text => "type", Kind::Image => "image", Kind::Browser => "globe", Kind::Color => "square", Kind::Folder => "folder",
        Kind::ChatBox => "chat", Kind::EventList => "list", Kind::Goal => "goal", Kind::Stats => "chart", Kind::Counter => "target",
        Kind::Capture => "capture", Kind::Display => "monitor", Kind::Window => "window",
        Kind::Media => "video", Kind::Slideshow => "image", Kind::Scene => "layout",
        Kind::Spout => "capture", Kind::Ndi => "globe",
    }
}
