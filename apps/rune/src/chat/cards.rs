//! Render parsed canvas links without rewriting the assistant's Markdown.
use super::*;
use crate::{apps, workbench::Page};
use rune::{InlineAlign, InlineBox, IntersectionSpec};
use rune_kit::{InlineBlockKind, InlineBoxItem, InlineDecorations};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

// Match CANVAS_LINK in packages/contracts/src/canvas.ts before building a route.
pub(crate) fn id(url: &str) -> Option<&str> {
    let id = url.strip_prefix("canvas:")?;
    let (slug, suffix) = id.rsplit_once('-')?;
    let valid = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    ((1..=63).contains(&slug.len())
        && valid(slug.as_bytes()[0])
        && slug.bytes().all(|c| valid(c) || c == b'-')
        && suffix.len() == 4
        && suffix.bytes().all(valid))
    .then_some(id)
}

#[derive(serde::Deserialize)]
struct Metadata {
    title: String,
    updated: i64,
    #[serde(default)]
    icon: Value,
    #[serde(default)]
    server: bool,
}
type Cache = Rc<RefCell<HashMap<String, (Option<Metadata>, Instant)>>>;
#[derive(Default)]
pub(crate) struct Cards {
    cache: Cache,
    pending: HashMap<String, Arc<()>>,
    queue: VecDeque<String>,
    dirty: HashSet<String>,
    running: usize,
    pub(super) version: u64,
}
impl Cards {
    pub fn reset(&mut self) {
        *self = Self {
            running: self.running,
            version: self.version + 1,
            ..Default::default()
        };
    }
    pub fn invalidate(&mut self, id: Option<&str>) {
        for key in self.cache.borrow().keys().chain(self.pending.keys()) {
            if id.is_none_or(|id| id == key) {
                self.dirty.insert(key.clone());
            }
        }
    }
    fn refresh(&mut self) -> bool {
        if self.dirty.is_empty() {
            return false;
        }
        let mut cache = self.cache.borrow_mut();
        for key in self.dirty.drain() {
            cache.remove(&key);
            // Supersede a read started before this source change. Its loading
            // placeholder is still mounted, so intersection won't fire again.
            if let Some(owner) = self.pending.get_mut(&key) {
                *owner = Arc::new(());
                if !self.queue.contains(&key) {
                    self.queue.push_back(key);
                }
            }
        }
        self.version += 1;
        true
    }
}
impl State {
    pub fn refresh_cards(&mut self) -> bool {
        if !self.cards.refresh() {
            return false;
        }
        self.start_cards();
        true
    }
    fn load_card(&mut self, key: &str) {
        let cards = &mut self.cards;
        if cards.pending.len() >= 32
            || cards.cache.borrow().contains_key(key)
            || cards.pending.contains_key(key)
        {
            return;
        }
        cards.pending.insert(key.into(), Arc::new(()));
        cards.queue.push_back(key.into());
        self.start_cards()
    }
    fn start_cards(&mut self) {
        while self.cards.running < 3 {
            let Some(key) = self.cards.queue.pop_front() else {
                break;
            };
            self.cards.running += 1;
            let owner = self.cards.pending[&key].clone();
            let path = format!("/canvases/{key}");
            self.request(
                move |api| api.get::<Metadata>(&path, &[]),
                move |s, result| {
                    let cards = &mut s.cards;
                    cards.running -= 1;
                    if cards
                        .pending
                        .get(&key)
                        .is_some_and(|v| Arc::ptr_eq(v, &owner))
                    {
                        cards.pending.remove(&key);
                        let mut cache = cards.cache.borrow_mut();
                        if cache.len() >= 64
                            && let Some(oldest) = cache
                                .iter()
                                .min_by_key(|(_, (_, at))| *at)
                                .map(|(k, _)| k.clone())
                        {
                            cache.remove(&oldest);
                        }
                        cache.insert(key, (result.ok(), Instant::now()));
                        cards.version += 1;
                    }
                    if !s.headless {
                        s.start_cards()
                    }
                },
            )
        }
    }
}

fn card(cache: &Cache, key: &str, fallback: &str, w: f32, t: Theme) -> El {
    let mut cache = cache.borrow_mut();
    let entry = cache.get_mut(key);
    let loading = entry.is_none();
    let data = entry.and_then(|(value, at)| {
        *at = Instant::now();
        value.as_ref()
    });
    let title = data.map_or(fallback, |v| v.title.as_str());
    let detail = match data {
        Some(v) => format!(
            "{} · Updated {}",
            if v.server { "App" } else { "Canvas" },
            apps::ago(v.updated)
        ),
        None if loading => "Canvas".into(),
        None => "Couldn’t load this canvas".into(),
    };
    let app = serde_json::json!({"id":key,"title":title});
    let icon = data.map_or(&Value::Null, |v| &v.icon);
    let page = Page::Canvas(key.into(), title.to_owned());
    let mut button = row()
        .key(format!("card-{key}-{loading}"))
        .size(w, 59.)
        .center_y()
        .gap(12.)
        .pl(11.)
        .pr(15.)
        .radius(14.)
        .border(1., t.border)
        .fill(t.elevated)
        .hover_fill(t.hover)
        .focusable(true)
        .role("button")
        .label(format!("Open {title}"))
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State| s.show(page.clone()))
        .child(apps::icon(&app, icon, 36.))
        .child(
            col()
                .w(0.)
                .grow(1.)
                .gap(1.)
                .child(label(title, 14., 550., t.ink).w_full())
                .child(
                    label(
                        &detail,
                        12.5,
                        400.,
                        if !loading && data.is_none() {
                            t.error
                        } else {
                            t.muted
                        },
                    )
                    .w_full(),
                ),
        );
    let mut open = row().center_y().gap(4.);
    if w > 386. {
        open = open.child(label("Open", 12.5, 550., t.secondary))
    }
    button = button.child(open.child(symbol(&glyph::ArrowUpRight01, 13., t.secondary)));
    if loading {
        let key = key.to_owned();
        button = button.on_intersection(IntersectionSpec::new(), move |s: &mut State, event, _| {
            if event.is_intersecting {
                s.load_card(&key)
            }
        })
    }
    button
}

pub(crate) fn attach(
    s: &State,
    md: Markdown,
    width: f32,
    t: Theme,
    chat: bool,
    images: Option<super::images::Inline>,
) -> Markdown {
    let cache = s.cards.cache.clone();
    md.on_inline_text_key((
        chat.then_some(s.cards.version),
        images.as_ref().map(|v| (v.key(), s.pictures.version)),
        width.to_bits(),
        t.dark,
        s.prefs.themes,
        s.prefs.colors,
        s.prefs.contrast,
    ))
    .on_inline_text(move |ctx, content| {
        let mut out = InlineDecorations::new();
        if let Some(images) = &images {
            images.decorate(ctx.kind(), content, &mut out);
        }
        for (start, end, url) in ctx.links() {
            if images
                .as_ref()
                .is_some_and(|v| v.contains(&content[*start..*end]))
            {
                continue;
            }
            if let Some(key) = id(url)
                && chat
                && *start == 0
                && *end == content.len()
                && !content.is_empty()
                && ctx.kind() == InlineBlockKind::Paragraph
                && !ctx.in_list()
                && !ctx.in_quote()
            {
                let width = width.min(440.);
                out.push_inline_box(
                    InlineBoxItem::replace(
                        0..content.len(),
                        InlineBox::new(width, 59.).align(InlineAlign::TextCenter),
                        card(&cache, key, content, width, t),
                    )
                    .a11y_exclude_replaced(true),
                );
            } else {
                let icon = if id(url).is_some() {
                    &glyph::DashboardSquare02
                } else if super::timeline::session_id(url).is_some() {
                    &glyph::BubbleChat
                } else if chat
                    && !url.is_empty()
                    && !url.starts_with('#')
                    && url::Url::parse(url).is_err()
                {
                    &glyph::SourceCode
                } else {
                    continue;
                };
                out.push_box_at(
                    *start,
                    InlineBox::new(17., 13.).align(InlineAlign::TextCenter),
                    symbol(icon, 13., t.ink),
                );
            }
        }
        out
    })
}
