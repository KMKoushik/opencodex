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
use wry::{Rect, WebView, WebViewBuilder, WebViewBuilderExtDarwin, dpi::LogicalSize};
mod annotation;
mod canvas;
mod files;
mod tabs;
pub use canvas::{Canvas, canvas};
pub use files::html_link;
pub use tabs::{Layout, Pages, local, panel};

#[derive(Default)]
pub struct Browser {
    files: files::Local,
    tabs: tabs::Tabs,
    url: String,
    title: String,
    updates: Arc<Mutex<tabs::Pending>>,
    pub annotating: bool,
    loading: bool,
    crashed: bool,
    navigation: Option<opencodex_webkit::Navigation>,
    history: tabs::History,
    web: Option<WebView>,
    hidden_at: Option<std::time::Instant>,
    host: Option<NativeView>,
    offscreen: Option<opencodex_webkit::Offscreen>,
    snap: bool,
    frame: Option<rune::Pixels>,
    step: usize,
    review_id: u64,
    capture: Option<annotation::Capture>,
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
    // A native child is above the Rune surface. Show its last frame instead
    // while an app dialog owns pointer and keyboard interaction.
    pub fn freeze(&self, wake: rune::Waker) {
        if !self.snap
            && let Some(web) = &self.web
        {
            let updates = self.updates.clone();
            opencodex_webkit::snapshot(web, None, move |png| {
                updates.lock().unwrap().frame = png;
                wake()
            })
        }
    }
    pub fn new(headless: bool, canvas: Option<Canvas>) -> Self {
        Self {
            url: canvas
                .as_ref()
                .map_or_else(String::new, |c| format!("canvas:{}", c.id)),
            title: canvas
                .as_ref()
                .map_or_else(String::new, |c| c.title.clone()),
            canvas,
            host: (!headless).then(NativeView::new),
            snap: headless && std::env::var("OPENCODEX_RUNE_WEBKIT_SNAP").as_deref() == Ok("1"),
            ..Self::default()
        }
    }
    fn build(&mut self, wake: rune::Waker, api: &Api) -> wry::Result<WebView> {
        let progress = wake.clone();
        let mut builder = WebViewBuilder::new()
            .with_focused(false)
            .with_bounds(self.bounds.unwrap())
            .with_incognito(true)
            .with_download_started_handler(|_, _| false)
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny);
        builder = if let Some(canvas) = &mut self.canvas {
            canvas.builder(builder, wake)
        } else {
            let updates = self.updates.clone();
            let titles = self.updates.clone();
            let new_tab = self.updates.clone();
            let changed = wake.clone();
            let opened = wake.clone();
            let crashed = self.updates.clone();
            let terminated = wake.clone();
            let navigation = self.files.clone_grants();
            let locations = navigation.clone();
            builder = self.files.protocol(builder, api.clone());
            builder
                .with_navigation_handler(move |u| files::display(&navigation, &u).is_some())
                .with_on_web_content_process_terminate_handler(move || {
                    crashed.lock().unwrap().load = Some(tabs::Load::Crashed);
                    terminated()
                })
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
                    if let Some(url) = files::display(&locations, &u) {
                        let local = url.starts_with("file:").then_some(u);
                        updates.lock().unwrap().load = Some(tabs::Load::Location(
                            url,
                            matches!(event, wry::PageLoadEvent::Started),
                            local,
                        ));
                        wake()
                    }
                })
        };
        let web = if let Some(host) = &self.offscreen {
            builder.build_as_child(host)?
        } else {
            builder.build_as_child(self.host.as_ref().unwrap())?
        };
        if self.canvas.is_none() {
            let updates = self.updates.clone();
            self.navigation = opencodex_webkit::Navigation::observe(&web, move |event| {
                let mut pending = updates.lock().unwrap();
                match event {
                    opencodex_webkit::Progress::AddressChanged => {
                        if pending.address_changed {
                            return;
                        }
                        pending.address_changed = true;
                    }
                    opencodex_webkit::Progress::Started => pending.load = Some(tabs::Load::Started),
                    opencodex_webkit::Progress::Failed(url, e) => {
                        pending.load = Some(tabs::Load::Failed(url, e))
                    }
                }
                drop(pending);
                progress()
            });
            if let Some(url) = self.files.destination(&self.url) {
                web.load_url(url)?
            }
        }
        Ok(web)
    }
    pub fn poll(&mut self, tx: &mut Tx, wake: rune::Waker, api: &Api) -> bool {
        if self.poll_local(api, &wake) {
            return true;
        }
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
            match self.build(wake, api) {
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
        if b.crashed || b.error.is_some() {
            let mut notice = col()
                .role("alert")
                .w_full()
                .h(0.)
                .grow(1.)
                .center()
                .gap(10.)
                .padding(24.)
                .child(label(
                    if b.crashed {
                        "This page crashed"
                    } else {
                        "This page could not be loaded"
                    },
                    14.,
                    500.,
                    t.ink,
                ));
            if let Some(e) = &b.error {
                notice = notice
                    .child(
                        label(e, 13., 400., t.secondary)
                            .wrap()
                            .w_full()
                            .align(rune::Align::Center),
                    )
                    .child(
                        label(&b.url, 12., 400., t.muted)
                            .wrap_anywhere()
                            .align(rune::Align::Center)
                            .w_full()
                            .selectable(true),
                    );
            }
            return out.child(
                notice.child(
                    t.button("browser-retry", "Try again")
                        .w(82.)
                        .h(30.)
                        .fill(t.hover)
                        .child(label("Try again", 13., 500., t.ink))
                        .on_press(|s: &mut State| {
                            if let Some(b) = &mut s.browser {
                                b.go(b.url.clone())
                            }
                        }),
                ),
            );
        }
    }
    if let Some(e) = &b.error {
        out = out.child(label(e, 13., 450., t.error).wrap())
    }
    if b.files.waiting(&b.url) {
        return out.child(el().grow(1.));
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
    if let Some(host) = &b.host
        && !s.apps.dialog_open()
        && !s.preview_open()
        && !s.review_group_open()
        && !s.launcher.open()
        && !s.chat.activity.dialog_open()
    {
        slot = slot.native_view(host)
    } else if let Some(frame) = &b.frame {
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
            if let Some(canvas) = &mut b.canvas {
                canvas.theme(t)
            }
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
