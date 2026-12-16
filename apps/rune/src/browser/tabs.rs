use super::*;
use crate::workbench::Page;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use url::Url;

const MAX_TABS: usize = 12;
#[derive(Default)]
pub(super) struct Pending {
    pub location: Option<(String, bool, Option<String>)>,
    pub title: Option<String>,
    pub comment: Option<(u64, Value)>,
    pub marked: Option<(u64, Value, Option<Vec<u8>>)>,
    pub frame: Option<Vec<u8>>,
    pub open: Option<String>,
}
#[derive(Default)]
pub(super) struct Tabs {
    pub selected: usize,
    key: String,
    // The foreground page lives in State::browser, not in the background slots.
    slots: Vec<Option<Browser>>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Layout {
    key: String,
    urls: Vec<String>,
    selected: usize,
}
#[derive(Default)]
pub struct Pages {
    layouts: VecDeque<Layout>,
    recent: VecDeque<Browser>,
    pub dirty: bool,
}
impl Pages {
    pub fn restore(&mut self, layouts: Vec<Layout>) {
        self.layouts = layouts
            .into_iter()
            .take(32)
            .filter(|layout| {
                layout.urls.len() <= MAX_TABS
                    && layout.urls.iter().all(|url| {
                        url.is_empty() || url.len() <= 8192 && (allowed(url) || files::is_file(url))
                    })
            })
            .collect()
    }
    pub fn saved(&self, active: Option<&Browser>) -> Vec<Layout> {
        let current = active.filter(|b| b.canvas.is_none()).map(Browser::layout);
        let mut bytes = 0;
        current
            .into_iter()
            .chain(self.layouts.iter().cloned())
            .take(32)
            .take_while(|layout| {
                bytes += layout.key.len() + layout.urls.iter().map(String::len).sum::<usize>();
                bytes < 128 * 1024
            })
            .collect()
    }
}
pub fn local(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|url| {
        allowed(raw)
            && url.host_str().is_some_and(|h| {
                matches!(h, "localhost" | "0.0.0.0" | "[::1]")
                    || h.ends_with(".localhost")
                    || h.parse::<std::net::Ipv4Addr>()
                        .is_ok_and(|addr| addr.is_loopback())
            })
    })
}
fn address(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 8192 {
        return None;
    }
    if raw.contains("://") {
        return (allowed(raw) || files::is_file(raw)).then(|| raw.to_owned());
    }
    let url = format!("https://{raw}");
    if !raw.contains(char::is_whitespace)
        && let Ok(parsed) = Url::parse(&url)
        && allowed(&url)
    {
        if url.len() > 8192 {
            return None;
        }
        if local(&url) || matches!(parsed.host(), Some(url::Host::Ipv4(_))) {
            return Some(format!("http://{raw}"));
        }
        if parsed.host_str().is_some_and(|h| h.contains('.')) {
            return Some(url);
        }
    }
    let mut query = Url::parse("https://www.google.com/search").ok()?;
    query.query_pairs_mut().append_pair("q", raw);
    (query.as_str().len() <= 8192).then(|| query.into())
}
impl Browser {
    fn tab(&self, i: usize) -> &Self {
        self.tabs.slots[i].as_ref().unwrap_or(self)
    }
    fn layout(&self) -> Layout {
        Layout {
            key: self.tabs.key.clone(),
            selected: self.tabs.selected,
            urls: (0..self.tabs.slots.len())
                .map(|i| self.tab(i).url.clone())
                .collect(),
        }
    }
    pub(super) fn cancel(&mut self) {
        if self.annotating {
            self.annotating = false;
            let mut update = self.updates.lock().unwrap();
            self.review_id += 1;
            update.comment = None;
            drop(update);
            if let Some(canvas) = &self.canvas {
                canvas.end("cancel");
            } else if let Some(web) = &self.web {
                opencodex_webkit::isolated(
                    web,
                    "globalThis.__opencodexAnnotation?.cancel()",
                    |_| {},
                );
            }
        }
    }
    fn select(&mut self, i: usize) {
        if i >= self.tabs.slots.len() || i == self.tabs.selected {
            return;
        }
        self.cancel();
        let mut tabs = std::mem::take(&mut self.tabs);
        let next = tabs.slots[i].take().unwrap();
        tabs.slots[tabs.selected] = Some(std::mem::replace(self, next));
        tabs.selected = i;
        self.tabs = tabs;
    }
    fn add(&mut self, headless: bool) {
        if self.tabs.slots.len() >= MAX_TABS {
            let index = usize::from(self.tabs.selected == 0);
            self.close(index)
        }
        let i = (self.tabs.selected + 1).min(self.tabs.slots.len());
        self.tabs.slots.insert(i, Some(Self::new(headless, None)));
        self.select(i);
        self.tabs.slots[i] = None;
    }
    fn close(&mut self, i: usize) {
        let len = self.tabs.slots.len();
        if i >= len {
            return;
        }
        if self.tabs.selected == i {
            if len == 1 {
                let key = self.tabs.key.clone();
                *self = Self::new(self.host.is_none(), None);
                self.tabs.key = key;
                return;
            }
            self.select(if i + 1 < len { i + 1 } else { i - 1 })
        }
        self.tabs.slots.remove(i);
        if self.tabs.selected > i {
            self.tabs.selected -= 1
        }
    }
    pub(super) fn go(&mut self, url: String) {
        self.cancel();
        self.files.reset();
        *self.updates.lock().unwrap() = Pending::default();
        self.loading = false;
        self.title.clear();
        self.address = TextEdit::new(&url);
        self.error = self
            .web
            .as_ref()
            .filter(|_| allowed(&url))
            .and_then(|web| web.load_url(&url).err())
            .map(|e| e.to_string());
        self.url = url;
    }
    pub fn annotate(&mut self, wake: rune::Waker) {
        if self.annotating {
            return self.cancel();
        }
        let Some(web) = &self.web else { return };
        let theme = annotation_theme(self.dark);
        let script = format!(
            r#"{} ;return JSON.stringify(await overlay.annotationOverlay({theme}))"#,
            include_str!(concat!(env!("OUT_DIR"), "/annotation.js"))
        );
        self.annotating = true;
        self.review_id += 1;
        if let Some(canvas) = &self.canvas {
            canvas.start(self.review_id, theme);
            return;
        }
        let id = self.review_id;
        let updates = self.updates.clone();
        opencodex_webkit::isolated(web, &script, move |value| {
            let data = value
                .filter(|s| s.len() <= 131072)
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(Value::Null);
            updates.lock().unwrap().comment = Some((id, data));
            wake()
        })
    }
}
pub(super) fn annotation_theme(dark: bool) -> Value {
    let (bg, fg, sub, border) = if dark {
        ("#242427", "#ededf0", "#a0a0a3", "#454549")
    } else {
        ("#fafafa", "#18181b", "#636367", "#d6d6db")
    };
    json!({"primary":fg,"onPrimary":bg,"surface":bg,"text":fg,"muted":sub,"border":border,"font":"-apple-system, sans-serif"})
}
impl State {
    pub fn park_browser(&mut self) {
        let Some(mut b) = self.browser.take() else {
            return;
        };
        if b.canvas.is_some() {
            return;
        }
        b.cancel();
        self.pages.layouts.push_front(b.layout());
        self.pages.layouts.truncate(32);
        self.pages.recent.push_front(b);
        while self.pages.recent.len() > 2
            || self
                .pages
                .recent
                .iter()
                .map(|b| b.tabs.slots.len())
                .sum::<usize>()
                > MAX_TABS
        {
            self.pages.recent.pop_back();
        }
    }
    pub fn restore_browser(&mut self) {
        let key = self.drafts.key.clone();
        let pages = &mut self.pages;
        let saved = pages
            .layouts
            .iter()
            .position(|l| l.key == key)
            .and_then(|i| pages.layouts.remove(i));
        if let Some(i) = pages.recent.iter().position(|b| b.tabs.key == key) {
            self.browser = pages.recent.remove(i);
            return;
        }
        let mut b = Browser::new(self.headless, None);
        b.tabs.key = key;
        if let Some(layout) = saved {
            for url in layout.urls {
                b.add(self.headless);
                if !url.is_empty() {
                    b.go(url)
                }
            }
            b.select(layout.selected);
        }
        self.browser = Some(b);
    }
    pub fn browse(&mut self, url: &str) {
        if !(allowed(url) || files::is_file(url)) || url.len() > 8192 {
            return;
        }
        if self.browser.as_ref().is_none_or(|b| b.canvas.is_some()) {
            self.show(Page::Browser)
        }
        if let Some(b) = &mut self.browser {
            if !b.url.is_empty() || b.tabs.slots.is_empty() {
                b.add(self.headless)
            }
            b.go(url.to_owned());
            self.pages.dirty = true
        }
    }
    pub fn browser_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        use rune::Key;
        if self.board.title.is_some() || self.settings.active() {
            return false;
        }
        let Some(b) = &mut self.browser else {
            return false;
        };
        if b.canvas.is_some() {
            return false;
        }
        let len = b.tabs.slots.len();
        match e.key {
            Key::Escape if b.annotating => b.cancel(),
            Key::Escape if tx.focused() == Some("address") && b.address.text.as_str() != b.url => {
                b.address = TextEdit::new(&b.url)
            }
            Key::Command('w') if len > 0 => {
                b.close(b.tabs.selected);
                self.pages.dirty = true;
            }
            Key::Command('l') => tx.focus("address", true),
            Key::Command('t') => {
                b.add(self.headless);
                self.pages.dirty = true;
                tx.focus_when_shown("address", false);
            }
            _ if len > 0
                && tx
                    .focused()
                    .is_some_and(|key| key.starts_with("browser-tab-")) =>
            {
                let i = match e.key {
                    Key::Left => (b.tabs.selected + len - 1) % len,
                    Key::Right => (b.tabs.selected + 1) % len,
                    Key::Home => 0,
                    Key::End => len - 1,
                    _ => return false,
                };
                b.select(i);
                self.pages.dirty = true;
                let key = format!("browser-tab-{i}");
                tx.scroll_into_view(key.clone());
                tx.focus_when_shown(key, false)
            }
            _ => return false,
        }
        true
    }
    pub fn poll_browser(&mut self, tx: &mut Tx) -> bool {
        let Some(b) = &mut self.browser else {
            return false;
        };
        let Some(api) = &self.api else { return false };
        let mut changed = b.poll(tx, self.wake.clone(), api);
        if b.canvas.is_some() {
            changed |= self.poll_canvas(tx)
        }
        let Some(b) = &mut self.browser else {
            return true;
        };
        let mut pending = std::mem::take(&mut *b.updates.lock().unwrap());
        if let Some(bytes) = pending.frame
            && let Some((w, h, rgba)) = rune::image::png_rgba_bytes(&bytes)
        {
            b.frame = Some(rune::Pixels::from_rgba(w, h, rgba));
            changed = true;
        }
        if let Some((url, loading, local)) = pending.location
            && !b.files.waiting(&b.url)
        {
            if url != b.url || loading {
                b.cancel();
                pending.comment = None
            }
            if tx.focused() != Some("address") || b.address.text.as_str() == b.url {
                b.address = TextEdit::new(&url)
            }
            b.url = url;
            b.files.target = local;
            b.loading = loading;
            changed = true;
            self.pages.dirty = true;
        }
        if let Some(title) = pending.title {
            b.title = title;
            changed = true
        }
        if let Some((id, result)) = pending.comment
            && b.annotating
            && id == b.review_id
            && let Some(web) = &b.web
        {
            if result.is_null() {
                b.annotating = false;
                return true;
            }
            let crop = &result["crop"];
            let bounds = (|| {
                Some([
                    crop["x"].as_f64()?,
                    crop["y"].as_f64()?,
                    crop["width"].as_f64()?,
                    crop["height"].as_f64()?,
                ])
            })();
            let updates = b.updates.clone();
            let wake = self.wake.clone();
            opencodex_webkit::snapshot(web, bounds, move |image| {
                updates.lock().unwrap().marked = Some((id, result.clone(), image));
                wake()
            });
        }
        if let Some((id, result, image)) = pending.marked
            && b.annotating
            && id == b.review_id
        {
            b.annotating = false;
            if let Some(canvas) = &b.canvas {
                canvas.end("close")
            } else if let Some(web) = &b.web {
                opencodex_webkit::isolated(
                    web,
                    "globalThis.__opencodexAnnotation?.close()",
                    |_| {},
                );
            }
            let url = b.url.clone();
            let title = b.title.clone();
            self.receive_annotation(&url, &title, &result, image, tx);
            return true;
        }
        if let Some(url) = pending.open {
            self.browse(&url);
            return true;
        }
        changed
    }
    pub(super) fn receive_annotation(
        &mut self,
        url: &str,
        title: &str,
        result: &Value,
        image: Option<Vec<u8>>,
        tx: &mut Tx,
    ) {
        let a = &result["annotation"];
        let Some(comment) = a["comment"].as_str() else {
            return;
        };
        let mut lines = vec![];
        if let Some(c) = self.browser.as_ref().and_then(|b| b.canvas.as_ref()) {
            lines.push(format!("canvas folder: {}", c.path))
        }
        for element in a["elements"].as_array().into_iter().flatten().take(20) {
            let field = |key: &str| element[key].as_str().unwrap_or_default();
            lines.push(format!(
                "<{}> \"{}\"\n  selector: {}\n  html: {}",
                field("tag"),
                field("text"),
                field("selector"),
                field("html")
            ))
        }
        for (key, name) in [("regions", "marked region"), ("drawings", "drawing")] {
            if let Some(n) = a[key].as_u64().filter(|n| *n > 0) {
                lines.push(format!("{n} {name}{}", if n == 1 { "" } else { "s" }))
            }
        }
        self.page_comment(url, title, lines.join("\n"), comment, image, tx)
    }
}
pub fn panel(s: &State, t: Theme, width: f32, inset: f32) -> El {
    let Some(b) = &s.browser else { return el() };
    let mut tabs = row().gap(4.).center_y();
    for i in 0..b.tabs.slots.len() {
        let tab = b.tab(i);
        let host = Url::parse(&tab.url).ok().and_then(|url| {
            if url.scheme() == "file" {
                url.to_file_path()
                    .ok()?
                    .file_name()?
                    .to_str()
                    .map(str::to_owned)
            } else {
                url.host_str().map(str::to_owned)
            }
        });
        let name = if tab.title.is_empty() {
            host.as_deref().unwrap_or("New tab")
        } else {
            &tab.title
        };
        let mut chip = row().h(28.).radius(7.).center_y();
        if b.tabs.selected == i {
            chip = chip.fill(t.hover)
        }
        tabs = tabs.child(
            chip.child(
                t.button(&format!("browser-tab-{i}"), name)
                    .h(28.)
                    .gap(6.)
                    .child(symbol(&glyph::Globe02, 14., t.secondary))
                    .child(label(name, 12.5, 400., t.ink).max_w(145.))
                    .on_press(move |s: &mut State| {
                        if let Some(b) = &mut s.browser {
                            b.select(i);
                            s.pages.dirty = true
                        }
                    }),
            )
            .child(
                t.icon(
                    &format!("close-tab-{i}"),
                    &format!("Close {name}"),
                    &glyph::Cancel01,
                )
                .size(23., 24.)
                .on_press(move |s: &mut State| {
                    if let Some(b) = &mut s.browser {
                        b.close(i);
                        s.pages.dirty = true
                    }
                }),
            ),
        )
    }
    let header = row()
        .h(39.)
        .w_full()
        .px(10.)
        .pl(inset + 12.)
        .window_drag()
        .center_y()
        .gap(4.)
        .child(
            el().key("browser-tabs")
                .w(0.)
                .grow(1.)
                .scroll_x()
                .child(tabs),
        )
        .child(t.icon("new-tab", "New tab", &glyph::Add01).on_press(
            |s: &mut State, tx: &mut Tx| {
                if let Some(b) = &mut s.browser {
                    b.add(s.headless);
                    tx.focus_when_shown("address", false);
                    tx.scroll_into_view(format!("browser-tab-{}", b.tabs.selected));
                    s.pages.dirty = true
                }
            },
        ))
        .child(
            t.icon(
                "expand-browser",
                if s.panel.expanded() {
                    "Restore workspace panel"
                } else {
                    "Expand workspace panel"
                },
                if s.panel.expanded() {
                    &glyph::MinimizeScreen
                } else {
                    &glyph::MaximizeScreen
                },
            )
            .on_press(|s: &mut State| s.panel.files.expanded_panel = !s.panel.files.expanded_panel),
        )
        .child(
            t.icon("close", "Close workspace panel", &glyph::Cancel01)
                .on_press(State::close_panel),
        );
    col()
        .w(width)
        .h_full()
        .fill(t.surface)
        .border(1., t.border)
        .child(header)
        .child(el().h(1.).w_full().fill(t.border))
        .child(view(s, t))
}
pub(super) fn toolbar(b: &Browser, t: Theme) -> El {
    let mut bar = row().h(38.).w_full().center_y().gap(8.).px(14.);
    for (key, name, icon, enabled) in [
        (
            "previous",
            "Back",
            &glyph::ArrowLeft01,
            b.web
                .as_ref()
                .is_some_and(|v| v.can_go_back().unwrap_or(false)),
        ),
        (
            "next",
            "Forward",
            &glyph::ArrowRight01,
            b.web
                .as_ref()
                .is_some_and(|v| v.can_go_forward().unwrap_or(false)),
        ),
        (
            "refresh-page",
            if b.loading { "Stop loading" } else { "Reload" },
            if b.loading {
                &glyph::Cancel01
            } else {
                &glyph::Refresh
            },
            !b.url.is_empty(),
        ),
    ] {
        bar = bar.child(
            t.icon(key, name, icon)
                .opacity(if enabled { 1. } else { 0.42 })
                .disabled(!enabled)
                .on_press(move |s: &mut State| {
                    if key == "refresh-page"
                        && let Some(b) = &mut s.browser
                        && b.error.is_some()
                    {
                        b.go(b.url.clone());
                        return;
                    }
                    if let Some(b) = &mut s.browser
                        && let Some(web) = &b.web
                    {
                        b.error = match key {
                            "previous" => web.go_back(),
                            "next" => web.go_forward(),
                            _ if b.loading => {
                                b.loading = false;
                                web.evaluate_script("window.stop()")
                            }
                            _ => web.reload(),
                        }
                        .err()
                        .map(|e| e.to_string())
                    }
                }),
        )
    }
    bar.child(
        text_input(&b.address, TextStyle::new(13., 400.))
            .single_line()
            .key("address")
            .label("Address")
            .w(0.)
            .grow(1.)
            .h(28.)
            .px(8.)
            .py(6.)
            .border(1., t.border)
            .radius(8.)
            .color(t.ink)
            .placeholder("Search or enter address, e.g. localhost:3000", t.muted)
            .on_edit(|s: &mut State| &mut s.browser.as_mut().unwrap().address)
            .on_submit(|s: &mut State, _| {
                let Some(b) = &mut s.browser else { return };
                if let Some(url) = address(&b.address.text) {
                    if b.tabs.slots.is_empty() {
                        b.add(s.headless)
                    }
                    b.go(url);
                    s.pages.dirty = true
                } else {
                    b.error = Some("Enter a web address or search.".into())
                }
            }),
    )
    .child(
        t.icon(
            "page-comment",
            if b.annotating {
                "Cancel comment"
            } else {
                "Comment on page"
            },
            &glyph::CommentAdd01,
        )
        .disabled(b.url.is_empty() || b.loading || b.error.is_some())
        .on_press(|s: &mut State, tx: &mut Tx| {
            if let Some(b) = &mut s.browser {
                if b.web.is_some() {
                    b.annotate(s.wake.clone())
                } else if !b.url.is_empty() {
                    let target = crate::composer::review::Comment::page(&b.url);
                    s.comment(target, tx)
                }
            }
        }),
    )
    .child(
        t.icon("open-web", "Open in system browser", &glyph::LinkSquare02)
            .disabled(!allowed(&b.url))
            .on_press(|s: &mut State, tx: &mut Tx| {
                if !s.headless
                    && let Some(b) = &mut s.browser
                    && allowed(&b.url)
                    && let Err(e) = tx.open_url(&b.url)
                {
                    b.error = Some(e.to_string())
                }
            }),
    )
}
pub(super) fn empty(b: &Browser, t: Theme) -> El {
    let mut empty = col().w_full().h(0.).grow(1.).center().gap(12.).px(16.);
    if let Some(e) = &b.error {
        empty = empty.child(label(e, 13., 450., t.error))
    }
    empty
        .child(symbol(&glyph::Globe02, 28., t.muted))
        .child(label("Preview your app", 14., 600., t.ink))
        .child(
            label(
                "Enter a local server such as localhost:3000, a web address, or a search.",
                12.,
                400.,
                t.secondary,
            )
            .wrap(),
        )
        .child(
            label(
                "Local server and HTML links in chat open here too.",
                12.,
                400.,
                t.secondary,
            )
            .wrap(),
        )
}
