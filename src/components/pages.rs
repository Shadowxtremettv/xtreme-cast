//! Streamlabs-style pages from the left rail: Widgets (add overlays to a scene) and Stats (this stream).
use dioxus::prelude::*;
use crate::{components::icons::{kind_icon, Icon}, state::{Feed, Kind, Live, Page, Telemetry}, telemetry::clock, use_studio};

#[component]
pub fn StatsPage() -> Element {
    let st = use_studio();
    let tel = use_context::<Signal<Telemetry>>();
    let feed = use_context::<Signal<Feed>>();
    let t = tel.read().clone();
    let f = feed.read();
    let (followers, subs, bits, tips, peak, events) = (f.followers, f.subs, f.bits, f.tips, f.peak_viewers, f.events.len());
    drop(f);
    let obs = st.read().obs.clone();
    let on = matches!(st.read().live, Live::On | Live::Stopping);
    let drop_pct = if t.frames > 0 { t.dropped as f64 / t.frames as f64 * 100.0 } else { 0.0 };
    let health = if !on { ("Offline", "") } else if drop_pct > 1.0 { ("Unstable", "bad") } else if drop_pct > 0.2 { ("Fair", "warn") } else { ("Excellent", "ok") };
    rsx! {
        main { class: "page glass", "aria-label": "Stream stats",
            div { class: "page-head", div { h1 { "Stats" } p { class: "muted", if on { "This stream so far: the stream's own numbers, and follows, subs, bits and raids from Atlas." } else { "Go live to start a session." } } } }
            div { class: "kpis",
                Kpi { label: "Uptime", value: clock(t.live_secs), sub: if on { "live now".to_string() } else { "offline".to_string() } }
                if st.read().demo_feed { Kpi { label: "Viewers", value: format!("{}", t.viewers), sub: format!("peak {peak} (demo)") } }
                else { Kpi { label: "Viewers", value: "—".to_string(), sub: "see your platform's dashboard".to_string() } }
                Kpi { label: "New followers", value: format!("{followers}"), sub: "this stream".to_string() }
                Kpi { label: "New subs", value: format!("{subs}"), sub: "this stream".to_string() }
                Kpi { label: "Bits", value: format!("{bits}"), sub: "cheered".to_string() }
                Kpi { label: "Tips", value: format!("${tips:.2}"), sub: format!("{events} events total") }
            }
            div { class: "kpis two",
                div { class: "glass card-in",
                    h3 { "Stream health" }
                    p { class: "health {health.1}", "{health.0}" }
                    div { class: "kv", span { "Bitrate" } b { class: "mono", "{t.kbps:.0} kb/s" } }
                    div { class: "kv", span { "Frame rate" } b { class: "mono", "{t.fps:.2} FPS" } }
                    div { class: "kv", span { "Dropped frames" } b { class: "mono", "{t.dropped} ({drop_pct:.2}%)" } }
                    div { class: "kv", span { "CPU" } b { class: "mono", "{t.cpu:.1}%" } }
                }
                div { class: "glass card-in",
                    h3 { "Platforms" }
                    for d in st.read().dests.clone() {
                        div { class: "kv", span { style: "color:{d.platform.color()}", "● {d.platform.label()}" }
                            b { class: "mono", if !d.enabled { "off" } else if on { "live" } else { "ready" } } }
                    }
                    p { class: "muted small", style: "margin-top:8px", "Turn platforms on or off and add stream keys in the Go Live panel." }
                }
                div { class: "glass card-in",
                    h3 { "Output" }
                    div { class: "kv", span { "Resolution" } b { class: "mono", "{obs.out_w}×{obs.out_h} @ {obs.fps}" } }
                    div { class: "kv", span { "Encoder" } b { class: "mono", "{crate::state::encoder_label(&obs.encoder)} · {obs.rate_control} {obs.bitrate}" } }
                    div { class: "kv", span { "Audio" } b { class: "mono", "AAC {obs.audio_bitrate} kb/s · {obs.sample_rate / 1000} kHz" } }
                    div { class: "kv", span { "Recording" } b { class: "mono", if t.rec_secs > 0 { "{clock(t.rec_secs)} · {t.rec_mb:.0} MB" } else { "off" } } }
                }
            }
        }
    }
}

#[component]
fn Kpi(label: &'static str, value: String, sub: String) -> Element {
    rsx! { div { class: "kpi glass", span { class: "lbl", "{label}" } b { "{value}" } small { class: "muted", "{sub}" } } }
}

/// Widgets: the six Atlas OBS overlays. Connect once with any overlay link from the Atlas dashboard
/// (OBS overlays page); then each widget shows your live Atlas overlay, in previews and on the canvas.
#[component]
pub fn WidgetsPage() -> Element {
    let mut st = use_studio();
    let s = st.read();
    let scene = s.edit_scene().name.clone();
    let scenes: Vec<(u32, String)> = s.scenes.iter().map(|x| (x.id, x.name.clone())).collect();
    let edit = s.edit_id();
    let link = s.atlas.clone();
    let lite = s.lite || !s.live_previews;
    drop(s);
    let mut added = use_signal(|| None::<&'static str>);
    rsx! {
        main { class: "page glass", "aria-label": "Widgets",
            div { class: "page-head",
                div { h1 { "Widgets" } p { class: "muted", "The same widgets as on the Atlas site, synced to your Atlas account. Added widgets go to the top of the scene you pick; move and size them in the Editor." } }
                div { class: "row",
                    label { class: "lbl", r#for: "wScene", "Add to" }
                    select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "wScene", class: "sel", value: "{edit}", onchange: move |e| { if let Ok(id) = e.value().parse::<u32>() { st.write().pick_scene(id) } },
                        for (id, n) in scenes { option { value: "{id}", selected: id == edit, "{n}" } } }
                }
            }
            AtlasSignIn { why: "Widgets sync to your Atlas account, so sign in to use them." }
            div { class: "wgrid",
                for k in Kind::WIDGETS {
                    div { class: "wcard glass",
                        div { class: "wprev",
                            if let (Some(l), false, false) = (link.clone(), lite, k == Kind::Alert) {
                                WidgetLive { url: l.url(k.atlas_overlay().unwrap_or("chat"), ""), kind: k }
                            } else {
                                div { class: "ov-card small", b { "Atlas {k.label()}" } span { if link.is_none() { "Sign in with Atlas to preview" } else if k == Kind::Alert { "No live preview (alerts play sound). Use Send a test alert on the Atlas dashboard." } else { "Live previews are off (Settings → General) to keep the CPU low" } } }
                            }
                        }
                        div { class: "wbody",
                            div { class: "row", span { class: "kind", Icon { name: kind_icon(k) } } b { "{k.label()}" } span { class: "muted small", "{k.native().0:.0} × {k.native().1:.0}" } }
                            p { class: "muted", "{k.blurb()}" }
                            div { class: "row",
                                button { class: "pill sm", disabled: link.is_none(), title: if link.is_none() { "Sign in with Atlas first" } else { "" }, onclick: move |_| { st.write().add_source(k); added.set(Some(k.label())); }, Icon { name: "plus" } "Add to {scene}" }
                            }
                        }
                    }
                }
            }
            if let Some(name) = added() {
                div { class: "toast glass", role: "status", "{name} added to {scene}. "
                    button { class: "pill xs", onclick: move |_| { st.write().page = Page::Editor; added.set(None); }, "Open in Editor" } }
            }
        }
    }
}

/// A live overlay preview, scaled down to fit its card.
#[component]
fn WidgetLive(url: String, kind: Kind) -> Element {
    let (w, h) = kind.native();
    let scale = (300.0 / w).min(130.0 / h).min(1.0);
    rsx! {
        div { class: "wlive", style: "width:{w * scale}px; height:{h * scale}px",
            iframe { src: "{url}", title: "{kind.label()} preview", tabindex: "-1", style: "width:{w}px; height:{h}px; transform:scale({scale})" }
        }
    }
}


/// "Sign in with Atlas" card: same account as the Atlas dashboard (Twitch / Kick login). Shows the code while
/// waiting for you to press Allow in the browser, then who you are, which channel the widgets follow, and Sign out.
#[component]
pub fn AtlasSignIn(why: &'static str) -> Element {
    use crate::account::{self, Account, Login};
    let st = use_studio();
    let acc = use_context::<Signal<Account>>();
    let a = acc.read().clone();
    let logo = crate::components::chrome::logo_uri();
    rsx! {
        div { class: "connect glass",
            img { class: "connect-logo", src: "{logo}", alt: "" }
            match a.login.clone() {
                Login::In => rsx! {
                    div { class: "grow",
                        b { "Signed in to Atlas as {a.name}" }
                        if a.channels.is_empty() {
                            p { class: "muted", "No Twitch or Kick channel is linked to this Atlas account yet. Link one on the Atlas dashboard, then sign in again." }
                        } else {
                            div { class: "row",
                                span { class: "muted small", "Widgets and chat follow" }
                                select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), class: "sel", "aria-label": "Channel",
                                    onchange: move |e| account::pick(acc, st, e.value()),
                                    for c in a.channels.clone() { option { value: "{c.key}", selected: Some(&c.key) == a.primary().map(|p| &p.key), "{c.platform}: {c.channel}" } }
                                }
                            }
                        }
                    }
                    button { class: "pill sm ghost", onclick: move |_| account::sign_out(acc, st), "Sign out" }
                },
                Login::Waiting { code, url } => rsx! {
                    div { class: "grow",
                        b { "Finish signing in in your browser" }
                        p { class: "muted", "Sign in to Atlas there (Twitch or Kick, like the dashboard) and press " b { "Allow" } ". Check the page shows this code:" }
                        div { class: "signin-code mono", "{code}" }
                    }
                    div { class: "col",
                        button { class: "pill sm", onclick: move |_| account::open_site_page(&url), "Open the page again" }
                        button { class: "pill sm ghost", onclick: move |_| account::cancel(acc), "Cancel" }
                    }
                },
                other => rsx! {
                    div { class: "grow",
                        b { "Sign in with Atlas" }
                        p { class: "muted", "{why} You sign in once, with the same Twitch or Kick login as the Atlas dashboard; after that it uses whatever you've linked on Atlas." }
                        if let Login::Failed(m) = other.clone() { p { class: "err", "{m}" } }
                    }
                    button { class: "pill", disabled: other == Login::Starting, onclick: move |_| account::sign_in(acc, st),
                        if other == Login::Starting { "Opening…" } else { "Sign in with Atlas" } }
                },
            }
        }
    }
}
