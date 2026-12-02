//! Right panel (Streamlabs-style): Properties of the selection, Recent Events and live Chat, as tabs.
use dioxus::prelude::*;
use crate::{components::{icons::Icon, inspector::Properties}, state::{EvKind, Feed, Live, Side}, telemetry::{alert_text, clock}, use_studio};

#[component]
pub fn SidePanel() -> Element {
    let mut st = use_studio();
    let feed = use_context::<Signal<Feed>>();
    let side = st.read().side;
    let n_ev = feed.read().events.len();
    rsx! {
        aside { class: "side glass", "aria-label": "Properties, events and chat",
            div { class: "seg", role: "tablist",
                for (t, label, icon) in [(Side::Properties, "Properties", "sliders"), (Side::Events, "Events", "zap"), (Side::Chat, "Chat", "chat")] {
                    button { role: "tab", class: if side == t { "on" } else { "" }, "aria-selected": "{side == t}", onclick: move |_| st.write().side = t,
                        Icon { name: icon } "{label}"
                        if t == Side::Events && n_ev > 0 { span { class: "count", "{n_ev}" } }
                    }
                }
            }
            div { class: "side-body",
                match side { Side::Properties => rsx! { Properties {} }, Side::Events => rsx! { Events {} }, Side::Chat => rsx! { Chat {} } }
            }
        }
    }
}

fn ev_icon(k: EvKind) -> &'static str { match k { EvKind::Follow => "heart", EvKind::Sub => "star", EvKind::Bits => "gem", EvKind::Tip => "dollar", EvKind::Raid => "users" } }

#[component]
fn Events() -> Element {
    let st = use_studio();
    let mut feed = use_context::<Signal<Feed>>();
    let live = matches!(st.read().live, Live::On | Live::Stopping);
    let evs = feed.read().events.clone();
    let mut filter = use_signal(|| None::<EvKind>);
    let shown: Vec<_> = evs.into_iter().filter(|e| filter().map(|k| k == e.kind).unwrap_or(true)).collect();
    rsx! {
        p { class: "demo-note", "Shows the demo audience when it's on (Settings). Your real alerts and events come through the Atlas overlays on the canvas." }
        div { class: "chips",
            button { class: if filter().is_none() { "chip on" } else { "chip" }, onclick: move |_| filter.set(None), "All" }
            for k in [EvKind::Follow, EvKind::Sub, EvKind::Bits, EvKind::Tip, EvKind::Raid] {
                button { class: if filter() == Some(k) { "chip on" } else { "chip" }, onclick: move |_| filter.set(Some(k)), "{k.label()}" }
            }
        }
        if shown.is_empty() {
            div { class: "empty-insp", p { if live { "No events yet. They show here as they come in." } else { "Go live to see follows, subs, bits, tips and raids here." } } }
        }
        div { class: "evlist",
            for e in shown {
                div { key: "{e.id}", class: "ev",
                    span { class: "ev-ico {e.kind.label().to_lowercase()}", Icon { name: ev_icon(e.kind) } }
                    div { class: "grow",
                        b { "{e.who}" }
                        small { match e.kind { EvKind::Follow => "followed".to_string(), EvKind::Sub => format!("subscribed · {} months", e.amount), EvKind::Bits => format!("cheered {} bits", e.amount),
                            EvKind::Tip => format!("tipped ${:.2} · {}", e.amount, e.note), EvKind::Raid => format!("raided with {} viewers", e.amount) } }
                    }
                    span { class: "mono muted small", "{clock(e.secs)}" }
                    button { class: "icon", title: "Replay alert", "aria-label": "Replay alert for {e.who}",
                        onclick: { let e = e.clone(); move |_| { let now = e.secs.max(0); let mut f = feed.write(); let t = f.events.first().map(|x| x.secs).unwrap_or(now); f.alert = Some(alert_text(&e, t)); } },
                        Icon { name: "replay" } }
                }
            }
        }
    }
}

#[component]
fn Chat() -> Element {
    let st = use_studio();
    let mut feed = use_context::<Signal<Feed>>();
    let live = matches!(st.read().live, Live::On | Live::Stopping);
    let msgs = feed.read().chat.clone();
    let acc = use_context::<Signal<crate::account::Account>>();
    let signed_in = acc.read().signed_in();
    let demo = st.read().demo_feed;
    let mut text = use_signal(String::new);
    let mut send = move || {
        let t = text().trim().to_string();
        if t.is_empty() { return; }
        let mut f = feed.write(); f.next += 1; let id = f.next;
        f.chat.push(crate::state::ChatMsg { id, who: "Onyx".into(), color: "#f5c76b".into(), text: t, badge: "broadcaster", platform: "" });
        drop(f); text.set(String::new());
    };
    rsx! {
        if signed_in {
            p { class: "demo-note", "All your chats in one place: Twitch, Kick and YouTube (add YouTube in Atlas → Chat box → Combined chat)." }
        } else {
            crate::components::pages::AtlasSignIn { why: "See your Twitch, Kick and YouTube chat together here." }
        }
        div { class: "chat",
            if msgs.is_empty() { div { class: "empty-insp", p { if signed_in { "Waiting for chat messages…" } else if live { "Chat is quiet so far." } else { "Chat fills in when you go live." } } } }
            // Newest first in a column-reverse list, so the view stays pinned to the latest message.
            for m in msgs.iter().rev().take(80) {
                div { key: "{m.id}", class: "msg",
                    if !m.platform.is_empty() { span { class: "plat {m.platform}", title: "{m.platform}", "aria-label": "{m.platform}" } }
                    if !m.badge.is_empty() { span { class: "badge {m.badge}", "{m.badge}" } }
                    b { style: "color:{m.color}", "{m.who}" } span { "{m.text}" }
                }
            }
        }
        if demo && !signed_in { form { class: "chat-send", onsubmit: move |e| { e.prevent_default(); send(); },
            input { class: "txt", placeholder: if live { "Send a message" } else { "Chat opens when you're live" }, disabled: !live, value: "{text}", maxlength: "300",
                "aria-label": "Chat message", oninput: move |e| text.set(e.value()), onkeydown: move |e: KeyboardEvent| { e.stop_propagation(); if e.key() == Key::Enter { send() } } }
            button { class: "pill sm", r#type: "submit", disabled: !live, "Chat" }
        } }
    }
}
