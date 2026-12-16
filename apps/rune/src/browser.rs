//! Only browser content and explicit canvas previews use a native child view.
//! Browser tabs have no IPC. User-initiated annotations run in an isolated world.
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
mod tabs;
pub use tabs::{Layout, Pages, local, panel};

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
    tabs: tabs::Tabs,
    url: String,
    title: String,
    updates: Arc<Mutex<tabs::Pending>>,
    annotating: bool,
    loading: bool,
    web: Option<WebView>,
    host: Option<NativeView>,
    offscreen: Option<opencodex_webkit::Offscreen>,
    snap: bool,
    frame: Option<rune::Pixels>,
    step: usize,
    review_id: u64,
    canvas: Option<Canvas>,
    bounds: Option<Rect>,
    address: TextEdit,
    error: Option<String>,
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
            snap: headless && std::env::var("OPENCODEX_RUNE_WEBKIT_SNAP").as_deref() == Ok("1"),
            ..Self::default()
        }
    }
    fn build(&self, wake: rune::Waker) -> wry::Result<WebView> {
        let mut builder = WebViewBuilder::new()
            .with_focused(false)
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
            let updates = self.updates.clone();
            let titles = self.updates.clone();
            let new_tab = self.updates.clone();
            let changed = wake.clone();
            let opened = wake.clone();
            if !self.url.is_empty() {
                builder = builder.with_url(&self.url)
            }
            builder
                .with_navigation_handler(|u| allowed(&u) && u.len() <= 8192)
                .with_back_forward_navigation_gestures(true)
                .with_new_window_req_handler(move |url, _| {
                    if allowed(&url) && url.len() <= 8192 {
                        new_tab.lock().unwrap().open = Some(url);
                        opened()
                    }
                    wry::NewWindowResponse::Deny
                })
                .with_document_title_changed_handler(move |title| {
                    titles.lock().unwrap().title = Some(title.chars().take(256).collect());
                    changed()
                })
                .with_on_page_load_handler(move |event, u| {
                    if allowed(&u) && u.len() <= 8192 {
                        updates.lock().unwrap().location =
                            Some((u, matches!(event, wry::PageLoadEvent::Started)));
                        wake()
                    }
                })
        };
        if let Some(host) = &self.offscreen {
            return builder.build_as_child(host);
        }
        builder.build_as_child(self.host.as_ref().unwrap())
    }
    pub fn poll(&mut self, tx: &mut Tx, wake: rune::Waker) -> bool {
        if self.snap
            && let Some(bounds) = self.bounds
        {
            let size = bounds.size.to_logical::<f64>(1.);
            let host = self
                .offscreen
                .get_or_insert_with(|| opencodex_webkit::Offscreen::new(size.width, size.height));
            host.step();
            tx.wake_after(Duration::from_millis(12));
            self.step += 1;
            if self.step % 12 == 4
                && let Some(web) = &self.web
            {
                let updates = self.updates.clone();
                opencodex_webkit::snapshot(web, None, move |png| {
                    updates.lock().unwrap().frame = png
                })
            }
        }
        if self.web.is_none() && self.bounds.is_some() && self.error.is_none() {
            if !self.snap && self.host.as_ref().is_none_or(|host| !host.in_window()) {
                tx.wake_after(Duration::from_millis(30));
                return false;
            }
            match self.build(wake) {
                Ok(web) => self.web = Some(web),
                Err(e) => self.error = Some(e.to_string()),
            }
            return true;
        }
        false
    }
}
pub fn view(s: &State, t: Theme) -> El {
    let b = s.browser.as_ref().unwrap();
    let mut out = col().w_full().h(0.).grow(1.);
    if b.canvas.is_none() {
        out = out.child(tabs::toolbar(b, t));
        out = out.child(el().h(1.).w_full().fill(t.border));
        if b.url.is_empty() {
            return out.child(tabs::empty(b, t));
        }
    } else {
        out = out.child(label("Read-only preview", 12., 450., t.muted))
    }
    if let Some(e) = &b.error {
        out = out.child(label(e, 13., 450., t.error).wrap())
    }
    if b.host.is_none() && !b.snap {
        return out.child(label(
            "WebKit requires an interactive window.",
            13.,
            450.,
            t.muted,
        ));
    }
    let dark = t.dark;
    let mut slot = el()
        .key(format!("web-content-{}", b.tabs.selected))
        .w_full()
        .h(0.)
        .grow(1.);
    if let Some(host) = &b.host {
        slot = slot.native_view(host)
    }
    if let Some(frame) = &b.frame {
        slot = slot.pixels_fit(frame, rune::SurfaceFit::Fit)
    }
    out.child(slot.on_layout_tx(move |s: &mut State, [_, _, w, h], tx| {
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
    }))
}
