//! Only browser content and explicit canvas previews use a native child view.
//! No IPC, cookies or privileged bridge shared with the application.
use crate::{
    State,
    api::{Api, Result},
    theme::*,
};
use rune::{El, NativeView, TextEdit, TextStyle, Tx, col, el, row, text_input};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use wry::{Rect, WebView, WebViewBuilder, dpi::LogicalSize};

pub struct Canvas {
    frame: String,
    html: String,
    values: serde_json::Map<String, Value>,
}
pub fn canvas(api: &Api, id: &str) -> Result<Canvas> {
    let source: Value = api.get(&format!("/canvases/{id}"), &[])?;
    let data: Value = api.get(&format!("/canvases/{id}/data"), &[])?;
    for response in [&source, &data] {
        if let Some(e) = response["errors"].as_array().and_then(|v| v.first()) {
            return Err(e.as_str().unwrap_or("Canvas failed to load").into());
        }
    }
    let html = source["html"].as_str().ok_or("No canvas HTML")?.into();
    let values = data["values"]
        .as_object()
        .ok_or("Missing canvas data")?
        .iter()
        .map(|(key, item)| (key.clone(), item["value"].clone()))
        .collect();
    Ok(Canvas {
        frame: format!("{}/api/canvas-runtime/frame.html", api.origin),
        html,
        values,
    })
}
impl Canvas {
    // As on iOS, the gateway's CSP-sandboxed frame is the top-level page.
    // Give that exact document its snapshot once. No write or server capability.
    fn script(&self, dark: bool) -> String {
        let vars = if dark {
            json!({"--text":"#ededf0","--surface":"#1a1a1d","--elevated":"#242427","--text-secondary":"#b0b0b3","--border":"#3b3b40","--accent":"#82b4ff"})
        } else {
            json!({"--text":"#18181a","--surface":"#f9f9f8","--elevated":"#fafaf9","--text-secondary":"#48484a","--border":"#dededd","--accent":"#2468b3"})
        };
        let msg = json!({"channel":"opencodex-canvas","type":"init","html":self.html,"data":self.values,
            "theme":{"scheme":if dark{"dark"}else{"light"},"vars":vars},"running":[],"scroll":0,
            "tasks":{"error":"Read-only preview"}});
        format!(
            r#"(() => {{
            if (location.href !== {}) return;
            let init = {msg};
            addEventListener('message', e => {{
                if (e.source !== window || e.data?.channel !== 'opencodex-canvas') return;
                if (e.data.type === 'ready' && init) {{
                    window.postMessage(init, '*'); init = null;
                }} else if (e.data.type === 'call') {{
                    window.postMessage({{channel:e.data.channel,type:'result',call:e.data.call,error:'Read-only preview'}}, '*');
                }}
            }});
        }})()"#,
            json!(self.frame)
        )
    }
}
#[derive(Default)]
pub struct Browser {
    web: Option<WebView>,
    host: Option<NativeView>,
    canvas: Option<Canvas>,
    bounds: Option<Rect>,
    address: TextEdit,
    error: Option<String>,
    location: Arc<Mutex<Option<String>>>,
    dark: bool,
}
fn allowed(input: &str) -> bool {
    url::Url::parse(input).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
    })
}
impl Browser {
    pub fn new(headless: bool, canvas: Option<Canvas>) -> Self {
        Self {
            canvas,
            host: (!headless).then(NativeView::new),
            ..Self::default()
        }
    }
    fn build(&self, wake: rune::Waker) -> wry::Result<WebView> {
        let mut builder = WebViewBuilder::new()
            .with_bounds(self.bounds.unwrap())
            .with_incognito(true)
            .with_download_started_handler(|_, _| false)
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny);
        builder = if let Some(canvas) = &self.canvas {
            let frame = canvas.frame.clone();
            builder
                .with_navigation_handler(move |u| u == frame)
                .with_initialization_script(canvas.script(self.dark))
                .with_url(&canvas.frame)
        } else {
            let location = self.location.clone();
            builder
                .with_navigation_handler(|u| allowed(&u))
                .with_back_forward_navigation_gestures(true)
                .with_on_page_load_handler(move |_, u| {
                    if allowed(&u) {
                        *location.lock().unwrap() = Some(u);
                        wake()
                    }
                })
        };
        builder.build_as_child(self.host.as_ref().unwrap())
    }
    pub fn poll(&mut self, tx: &mut Tx, wake: rune::Waker) -> bool {
        let Some(host) = &self.host else { return false };
        if self.web.is_none() && self.bounds.is_some() && self.error.is_none() {
            if !host.in_window() {
                tx.wake_after(Duration::from_millis(30));
                return false;
            }
            match self.build(wake) {
                Ok(web) => self.web = Some(web),
                Err(e) => self.error = Some(e.to_string()),
            }
            return true;
        }
        if let Some(url) = self.location.lock().unwrap().take() {
            self.address = TextEdit::new(url);
            return true;
        }
        false
    }
    fn navigate(&mut self) {
        let input = self.address.text.trim();
        let url = if input.contains("://") {
            input.to_owned()
        } else {
            format!("https://{input}")
        };
        if !allowed(&url) {
            self.error = Some("Enter an HTTP or HTTPS address.".into());
            return;
        }
        if let Some(web) = &self.web {
            self.error = web.load_url(&url).err().map(|e| e.to_string())
        }
    }
}
pub fn view(s: &State, t: Theme) -> El {
    let b = s.browser.as_ref().unwrap();
    let mut out = col().w_full().h(0.).grow(1.).gap(8.);
    if b.canvas.is_none() {
        let mut bar = row().w_full().center_y().gap(4.);
        for (key, name, action) in [
            (
                "previous",
                "‹",
                WebView::go_back as fn(&WebView) -> wry::Result<()>,
            ),
            ("next", "›", WebView::go_forward),
            ("refresh-page", "↻", WebView::reload),
        ] {
            bar = bar.child(
                t.button(key, key)
                    .child(label(name, 16., 500., t.ink))
                    .on_press(move |s: &mut State| {
                        if let Some(b) = &mut s.browser
                            && let Some(web) = &b.web
                        {
                            b.error = action(web).err().map(|e| e.to_string())
                        }
                    }),
            );
        }
        let go = |s: &mut State, _: &mut Tx| {
            if let Some(b) = &mut s.browser {
                b.navigate()
            }
        };
        out = out.child(
            bar.child(
                text_input(&b.address, TextStyle::new(13., 400.))
                    .key("address")
                    .w(0.)
                    .grow(1.)
                    .h(30.)
                    .px(8.)
                    .fill(t.under)
                    .radius(8.)
                    .color(t.ink)
                    .placeholder("Enter URL", t.muted)
                    .on_edit(|s: &mut State| &mut s.browser.as_mut().unwrap().address)
                    .on_submit(go),
            )
            .child(
                t.button("go", "Go")
                    .child(label("Go", 13., 500., t.ink))
                    .on_press(go),
            ),
        );
    } else {
        out = out.child(label("Read-only preview", 12., 450., t.muted))
    }
    if let Some(e) = &b.error {
        out = out.child(label(e, 13., 450., t.error).wrap())
    }
    let Some(host) = &b.host else {
        return out.child(label(
            "WebKit requires an interactive window.",
            13.,
            450.,
            t.muted,
        ));
    };
    let dark = t.ink == Theme::new(true).ink;
    out.child(
        el().key("web-content")
            .w_full()
            .h(0.)
            .grow(1.)
            .native_view(host)
            .on_layout_tx(move |s: &mut State, [_, _, w, h], tx| {
                if let Some(b) = &mut s.browser {
                    let rect = Rect {
                        size: LogicalSize::new(w as f64, h as f64).into(),
                        ..Default::default()
                    };
                    b.bounds = Some(rect);
                    b.dark = dark;
                    if let Some(web) = &b.web {
                        if let Err(e) = web.set_bounds(rect) {
                            b.error = Some(e.to_string())
                        }
                    } else {
                        tx.wake_after(Duration::from_millis(16))
                    }
                }
            }),
    )
}
