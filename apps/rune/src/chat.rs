use crate::{
    State,
    api::{Api, Result},
    composer::{self, Catalog, Model},
    theme::*,
};
use rune::{El, GrowthSpec, ScrollSpec, TextStyle, col, el, memo, row, text};
use rune_kit::{Markdown, MarkdownStyle};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
mod timeline;
use timeline::{Display, Find};

#[derive(Default)]
pub struct Chat {
    pub permissions: rune::Latest<crate::Update>,
    pending: Option<Permission>,
    deciding: bool,
    permission_error: Option<String>,
    pub info: Value,
    pub catalog: Catalog,
    pub model: Option<Model>,
    pub active: bool,
    pub stopping: bool,
    pub failure: Option<String>,
    pub due: Option<Instant>,
    loading: bool,
    again: bool,
    history: Vec<Block>,
    rows: Vec<Block>,
    older: Option<String>,
    loading_older: bool,
    version: u64,
    expanded: HashSet<String>,
    display: Vec<Display>,
    overrides: HashMap<String, bool>,
    prefix: (usize, usize),
    ticker: u64,
    detached: bool,
    find: Option<Find>,
    // Live parts exist only between their native start and a completed snapshot.
    live: HashMap<String, String>,
    locations: HashMap<String, usize>,
}
#[derive(serde::Deserialize)]
struct Permission {
    id: String,
    action: String,
    message: Option<String>,
    resources: Vec<String>,
}
enum Kind {
    User(i64),
    End(i64, bool),
    Reply,
    Reasoning,
    Tool(timeline::Tool),
    Note,
    Notice,
}
struct Block {
    key: String,
    kind: Kind,
    body: String,
    complete: bool,
}
struct Page {
    blocks: Vec<Block>,
    older: Option<String>,
}
fn page(api: &Api, id: &str, cursor: Option<&str>, since: i64) -> Result<Page> {
    let query = cursor.map(|c| [("cursor", c)]);
    let raw: Value = api.get(
        &format!("/sessions/{id}/messages"),
        query.as_ref().map_or(&[], |q| q.as_slice()),
    )?;
    let messages = raw["data"].as_array().ok_or("Missing message page")?;
    let mut blocks = vec![];
    let mut older = raw["cursor"]["next"]
        .as_str()
        .filter(|_| messages.len() == 50)
        .map(str::to_owned);
    for m in messages.iter().rev() {
        let id = m["id"].as_str().ok_or("Missing message ID")?;
        if m["time"]["created"].as_i64().unwrap_or(0) < since {
            older = None;
            continue;
        }
        let complete = m["time"]["completed"].is_number();
        match m["type"].as_str().unwrap_or_default() {
            "user" => blocks.push(Block {
                key: id.into(),
                kind: Kind::User(m["time"]["created"].as_i64().unwrap_or_default()),
                body: m["text"].as_str().unwrap_or_default().to_owned(),
                complete: true,
            }),
            "assistant" => {
                let mut ordinals = [0, 0];
                for part in m["content"].as_array().into_iter().flatten() {
                    match part["type"].as_str().unwrap_or_default() {
                        ty @ ("text" | "reasoning") => {
                            let think = ty == "reasoning";
                            let index = &mut ordinals[think as usize];
                            let key = format!("{id}:{ty}:{index}");
                            *index += 1;
                            let body = part["text"].as_str().unwrap_or_default().to_owned();
                            if !body.trim().is_empty() || !complete {
                                blocks.push(Block {
                                    key,
                                    kind: if think { Kind::Reasoning } else { Kind::Reply },
                                    body,
                                    complete,
                                })
                            }
                        }
                        "tool" => {
                            let (tool, body) = timeline::Tool::read(part);
                            blocks.push(Block {
                                key: format!("{id}:tool:{}", part["id"]),
                                kind: Kind::Tool(tool),
                                body,
                                complete,
                            });
                        }
                        _ => {}
                    }
                }
                if let Some(error) = m["error"]["message"]
                    .as_str()
                    .or(m["retry"]["error"]["message"].as_str())
                {
                    blocks.push(Block {
                        key: format!("{id}:error"),
                        kind: Kind::Notice,
                        body: if m["retry"].is_object() {
                            format!("Retrying: {error}")
                        } else {
                            error.into()
                        },
                        complete,
                    })
                }
                if let Some(end) = m["time"]["completed"].as_i64() {
                    blocks.push(Block {
                        key: format!("{id}:end"),
                        kind: Kind::End(end, false),
                        body: String::new(),
                        complete: true,
                    })
                }
            }
            "idle" => blocks.push(Block {
                key: id.into(),
                kind: Kind::End(
                    m["time"]["created"].as_i64().unwrap_or_default(),
                    m["outcome"] == "interrupted",
                ),
                body: String::new(),
                complete: true,
            }),
            "skill" => blocks.push(Block {
                key: id.into(),
                kind: Kind::Tool(timeline::Tool::skill(m)),
                body: m["skill"].as_str().unwrap_or_default().into(),
                complete: true,
            }),
            ty => {
                let body = match ty {
                    "agent-switched" => {
                        format!("Agent: {}", m["agent"].as_str().unwrap_or_default())
                    }
                    "model-switched" => format!(
                        "Model: {}{}",
                        m["model"]["id"].as_str().unwrap_or_default(),
                        m["model"]["variant"]
                            .as_str()
                            .map(|v| format!(" · {v}"))
                            .unwrap_or_default()
                    ),
                    "location-switched" => format!(
                        "Directory: {}",
                        m["location"]["directory"].as_str().unwrap_or_default()
                    ),
                    "compaction" => m["error"]["message"]
                        .as_str()
                        .unwrap_or("Context compacted")
                        .to_owned(),
                    "shell" => format!(
                        "$ {}\n{}",
                        m["command"].as_str().unwrap_or_default(),
                        m["output"].as_str().unwrap_or_default()
                    ),
                    _ => continue,
                };
                blocks.push(Block {
                    key: id.into(),
                    kind: Kind::Note,
                    body,
                    complete: true,
                });
            }
        }
    }
    Ok(Page { blocks, older })
}
impl Chat {
    pub fn last_prompt(&self) -> Option<&str> {
        self.history
            .iter()
            .chain(&self.rows)
            .rev()
            .find(|b| matches!(b.kind, Kind::User(_)))
            .map(|b| b.key.as_str())
    }
    pub fn clear_overlay(&mut self) {
        self.live.clear();
        self.locations.clear()
    }
    pub fn part(&mut self, key: String, reasoning: bool, delta: Option<&str>) {
        if let Some(delta) = delta {
            if let Some(body) = self.live.get_mut(&key) {
                body.push_str(delta)
            }
        } else if !self.live.contains_key(&key) {
            if !self.locations.contains_key(&key) {
                self.locations.insert(key.clone(), self.rows.len());
                self.rows.push(Block {
                    key: key.clone(),
                    kind: if reasoning {
                        Kind::Reasoning
                    } else {
                        Kind::Reply
                    },
                    body: String::new(),
                    complete: false,
                });
                self.project(false);
            }
            self.live.insert(key, String::new());
        }
    }
    fn replace(&mut self, mut page: Page) {
        // Keep already loaded pages anchored as the newest 50-message window moves.
        if !self.history.is_empty() {
            if let Some(first) = page.blocks.first()
                && let Some(boundary) = self.rows.iter().position(|v| v.key == first.key)
            {
                self.history.extend(self.rows.drain(..boundary));
            }
        } else {
            self.older = page.older;
        }
        self.locations.clear();
        for (i, b) in page.blocks.iter().enumerate() {
            if b.complete {
                self.live.remove(&b.key);
            }
            self.locations.insert(b.key.clone(), i);
        }
        // A response may have been in flight when the next part started.
        for b in self.rows.drain(..) {
            if self.live.contains_key(&b.key) && !self.locations.contains_key(&b.key) {
                self.locations.insert(b.key.clone(), page.blocks.len());
                page.blocks.push(b)
            }
        }
        self.rows = page.blocks;
        self.project(false);
    }
    fn block(&self, n: usize) -> Option<&Block> {
        if n < self.history.len() {
            self.history.get(n)
        } else {
            self.rows.get(n - self.history.len())
        }
    }
}
impl State {
    pub fn load_permissions(&mut self) {
        if self.thread.is_none() {
            return;
        }
        let path = format!("/sessions/{}/permissions", self.drafts.key);
        self.latest(
            |s| &s.chat.permissions,
            move |api| api.get::<Vec<Permission>>(&path, &[]),
            |s, res| match res {
                Ok(pending) => {
                    s.chat.pending = pending.into_iter().next();
                    s.chat.permission_error = None
                }
                Err(e) => s.chat.permission_error = Some(e),
            },
        );
    }
    fn decide(&mut self, id: &str, decision: &str) {
        if self.chat.deciding || self.chat.pending.as_ref().is_none_or(|p| p.id != id) {
            return;
        }
        self.chat.deciding = true;
        let generation = self.generation;
        let path = format!("/sessions/{}/permissions/{id}", self.drafts.key);
        let input = serde_json::json!({"decision":decision});
        self.request(
            move |api| api.post(&path, input),
            move |s, res| {
                if generation != s.generation {
                    return;
                }
                s.chat.deciding = false;
                match res {
                    Ok(_) => {
                        s.chat.pending = None;
                        s.load_permissions()
                    }
                    Err(e) => s.chat.permission_error = Some(e),
                }
            },
        )
    }
    pub fn refresh(&mut self) {
        let Some(thread) = &self.thread else { return };
        if self.chat.loading {
            self.chat.again = true;
            return;
        }
        self.chat.loading = true;
        let id = thread.id.clone();
        let generation = self.generation;
        self.latest(
            |s| &s.snapshot,
            move |api| {
                let info: Value = api.get(&format!("/sessions/{id}"), &[])?;
                let since = side_start(&info);
                let mut page = page(api, &id, None, since)?;
                if let Some(revert) = info["revert"]["messageID"].as_str()
                    && let Some(index) = page.blocks.iter().position(|b| b.key == revert)
                {
                    page.blocks.truncate(index)
                }
                let active: Value = api.get("/sessions/active", &[])?;
                Ok((info, page, active.get(&id).is_some()))
            },
            move |s, result| {
                if s.generation != generation {
                    return;
                }
                s.chat.loading = false;
                match result {
                    Ok((info, page, active)) => {
                        s.chat.failure = None;
                        if let Some(t) = s.thread.as_mut() {
                            let old_title = t.title.clone();
                            if let Some(title) = info["title"].as_str() {
                                t.title = title.to_owned()
                            }
                            t.updated = info["time"]["updated"].as_i64().unwrap_or(t.updated);
                            if t.title != old_title
                                && !s.child_reader
                                && !info["metadata"]["opencodexSideChat"].is_object()
                            {
                                s.sidebar.upsert(s.project, t.clone())
                            }
                        }
                        s.chat.model = serde_json::from_value(info["model"].clone()).ok();
                        s.chat.info = info;
                        s.chat.active = active;
                        s.chat.replace(page);
                    }
                    Err(e) => s.chat.failure = Some(e),
                }
                if std::mem::take(&mut s.chat.again) {
                    s.refresh()
                }
            },
        );
    }
    fn older(&mut self) {
        if self.chat.loading_older {
            return;
        }
        let Some(t) = &self.thread else { return };
        let Some(cursor) = self.chat.older.clone() else {
            return;
        };
        self.chat.loading_older = true;
        let id = t.id.clone();
        let since = side_start(&self.chat.info);
        let generation = self.generation;
        self.request(
            move |api| page(api, &id, Some(&cursor), since),
            move |s, res| {
                if s.generation != generation {
                    return;
                }
                s.chat.loading_older = false;
                match res {
                    Ok(mut p) => {
                        p.blocks.append(&mut s.chat.history);
                        s.chat.history = p.blocks;
                        s.chat.older = p.older;
                        s.chat.project(true);
                    }
                    Err(e) => s.chat.failure = Some(e),
                }
            },
        );
    }
}
fn side_start(info: &Value) -> i64 {
    if info["metadata"]["opencodexSideChat"].is_object() {
        info["time"]["created"].as_i64().unwrap_or(0)
    } else {
        0
    }
}
fn render(s: &State, n: usize, t: Theme, dark: bool, width: f32) -> El {
    let c = &s.chat;
    if n == 0 {
        if c.older.is_none() {
            return row().w_full().h(43.).center().child(label(
                "Beginning of conversation",
                11.,
                400.,
                t.muted,
            ));
        }
        return t
            .button("older", "Earlier messages")
            .child(label(
                if c.loading_older {
                    "Loading…"
                } else {
                    "Load earlier messages"
                },
                13.,
                500.,
                t.secondary,
            ))
            .on_press(State::older);
    }
    let Some(display) = c.display.get(n - 1) else {
        return col();
    };
    let Display::Part(i, answer) = display else {
        return display.header(c, t);
    };
    let Some(b) = c.block(*i) else { return col() };
    let expanded = c.expanded.contains(&b.key);
    let body = c
        .live
        .get(&b.key)
        .filter(|v| v.len() > b.body.len())
        .unwrap_or(&b.body);
    let font = TextStyle::new(14., 400.).lh(22.75);
    memo(
        b.key.as_str(),
        (
            c.version,
            body.len(),
            expanded,
            dark,
            width.to_bits(),
            (*answer, c.find.as_ref().map(|f| f.current)),
        ),
        || {
            let matches = c.find.as_ref().map(|f| f.highlights(b)).unwrap_or_default();
            let item = col().w_full().pb(16.);
            match &b.kind {
                Kind::User(_) => row().w_full().pb(28.).child(spacer()).child(
                    col()
                        .max_w(width * 0.82)
                        .shrink()
                        .px(13.)
                        .py(8.)
                        .radius(16.)
                        .fill(t.user)
                        .child(
                            text(body.clone())
                                .text_highlights(matches.into_iter().flat_map(|(rs, active)| {
                                    rs.into_iter().map(move |r| {
                                        rune::TextHighlight::new(
                                            r,
                                            rune::Color::srgb(0xffbe46).alpha(if active {
                                                0.5
                                            } else {
                                                0.27
                                            }),
                                        )
                                    })
                                }))
                                .font(font)
                                .wrap()
                                .color(t.ink)
                                .selectable(true),
                        ),
                ),
                Kind::Reply => {
                    let item = item.child(
                        Markdown::new(body.clone())
                            .highlights(matches.into_iter().map(|(rs, active)| {
                                (
                                    rs,
                                    rune_kit::markdown::Highlight::new().current_match(active),
                                )
                            }))
                            .key(format!("md-{}", b.key))
                            .on_link_tx(timeline::link)
                            .selectable(true)
                            .tasks_read_only()
                            .streaming(!b.complete)
                            .windowed(true)
                            .render(
                                &MarkdownStyle::neutral(dark)
                                    .text(t.ink)
                                    .muted(t.muted)
                                    .body_font(font)
                                    .heading_font(1, TextStyle::new(24., 600.).lh(32.))
                                    .heading_font(2, TextStyle::new(20., 600.).lh(29.))
                                    .heading_font(3, TextStyle::new(17., 600.).lh(26.))
                                    .heading_margin(2, 0., 15.)
                                    .code_block(t.under, t.hover)
                                    .code_block_font(TextStyle::new(13., 400.).mono().lh(24.))
                                    .code_block_padding(16., 14.)
                                    .code_block_radius(10.)
                                    .list(24., 5.)
                                    .inline_code_bg(t.hover)
                                    .prose_width(width),
                            ),
                    );
                    if *answer {
                        let index = *i;
                        item.child(
                            t.icon(&format!("copy-{}", b.key), "Copy response", &glyph::Copy01)
                                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                                    if let Some(block) = s.chat.block(index) {
                                        tx.copy(block.body.clone())
                                    }
                                }),
                        )
                    } else {
                        item
                    }
                }
                Kind::Notice | Kind::Note => item.child(
                    text(body.clone())
                        .w_full()
                        .wrap()
                        .font(TextStyle::new(13., 400.))
                        .selectable(true)
                        .color(if matches!(b.kind, Kind::Note) {
                            t.muted
                        } else {
                            t.error
                        }),
                ),
                Kind::Tool(_) | Kind::Reasoning => timeline::detail(t, b, body, expanded),
                Kind::End(..) => col(),
            }
        },
    )
}
pub fn view(s: &State, t: Theme, dark: bool, viewport: f32) -> El {
    let width = (viewport - 48.).clamp(160., 720.);
    let c = &s.chat;
    let mut center = col().w_full().h(0.).grow(1.).items_center().pb(12.);
    if let Some(thread) = &s.thread {
        let count = 1 + c.display.len();
        let stack = col()
            .key("blocks")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                count,
                72.,
                |s: &State, i| {
                    if i == 0 {
                        "earlier".into()
                    } else {
                        s.chat.display[i - 1].key(&s.chat).into()
                    }
                },
                move |s: &State, i| render(s, i, t, dark, width),
            )
            .virtual_rows_version((s.generation, c.version));
        center = center.child(
            col()
                .key(format!("timeline-{}", thread.id))
                .w(width)
                .h(0.)
                .grow(1.)
                .scroll(ScrollSpec {
                    stick_bottom: !c.detached,
                })
                .on_scroll_tail_gap_if(8., |s: &mut State, far| {
                    std::mem::replace(&mut s.chat.detached, far) != far
                })
                .child(stack),
        );
        if c.detached {
            let key = format!("timeline-{}", thread.id);
            center = center.child(
                el().w(width).h(0.).child(
                    t.ceramic(
                        t.button("jump", "Jump to latest")
                            .absolute(width / 2. - 61., -37.)
                            .radius(14.)
                            .h(27.),
                    )
                    .child(symbol(&glyph::ArrowDown01, 12., t.ink))
                    .child(label("Jump to latest", 12., 400., t.ink))
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.chat.detached = false;
                        tx.scroll_to_bottom(key.clone())
                    }),
                ),
            )
        }
    } else {
        let mut hero = col()
            .w(width)
            .items_center()
            .pt(2.)
            .child(el().key("logo").size(176., 176.).pixels(&s.hero))
            .child(
                label("What should we build?", 28., 600., t.ink)
                    .pt(6.)
                    .pb(12.),
            )
            .child(
                label(
                    "Any model, any provider. Your repo stays on your machine.",
                    14.,
                    400.,
                    t.secondary,
                )
                .pb(10.),
            )
            .child(
                t.button("project-picker", "Choose project")
                    .h(44.)
                    .border(1., t.hover)
                    .radius(10.)
                    .child(label(
                        s.sidebar.projects[s.project].title(),
                        19.,
                        400.,
                        t.secondary,
                    ))
                    .child(symbol(&glyph::ArrowDown01, 12., t.muted))
                    .on_press(|s: &mut State, tx: &mut rune::Tx| s.lookup(true, tx)),
            );
        if width >= 610. {
            let mut starters = row().w_full().gap(12.).pt(28.);
            for (key, svg, name, prompt) in [
                (
                    "explain",
                    &glyph::BookOpen01,
                    "Explain how this repo is put together",
                    "Explain how this repo is put together: the main modules, how data flows between them, and where to start reading.",
                ),
                (
                    "fix",
                    &glyph::TestTube01,
                    "Find and fix the failing test",
                    "Run the tests, find the failing one, and fix the underlying bug.",
                ),
                (
                    "review",
                    &glyph::PlusMinus,
                    "Review my uncommitted changes",
                    "Review my uncommitted changes for bugs, missed edge cases, and anything that should be simpler.",
                ),
                (
                    "plan",
                    &glyph::LeftToRightListBullet,
                    "Plan a refactor before touching code",
                    "Plan a refactor before touching any code: what to change, in what order, and how to verify each step.",
                ),
            ] {
                starters = starters.child(
                    t.ceramic(
                        col()
                            .key(key)
                            .role("button")
                            .label(name)
                            .focusable(true)
                            .w(0.)
                            .grow(1.)
                            .min_h(106.)
                            .padding(14.)
                            .gap(12.)
                            .radius(15.)
                            .hover_fill(t.hover),
                    )
                    .child(
                        row()
                            .center()
                            .size(30., 30.)
                            .fill(t.ink)
                            .radius(8.)
                            .shadow(1., 5., t.shadow)
                            .child(symbol(svg, 16., t.surface)),
                    )
                    .child(
                        text(name)
                            .font(TextStyle::new(13.5, 500.).lh(19.))
                            .color(t.ink)
                            .w_full()
                            .wrap(),
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| s.starter(prompt, tx)),
                )
            }
            hero = hero.child(starters)
        }
        center = center
            .child(
                col()
                    .w_full()
                    .items_center()
                    .max_h(470.)
                    .shrink()
                    .key("hero-scroll")
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(hero),
            )
            .child(el().h(34.).shrink());
    }
    if let Some(msg) = &c.failure {
        center = center.child(
            t.button("refresh", "Refresh thread")
                .w(width)
                .child(label(&format!("Retry · {msg}"), 13., 450., t.error))
                .on_press(State::refresh),
        )
    }
    if let Some(e) = &c.permission_error {
        center = center.child(
            t.button("retry-access", "Refresh permissions")
                .w(width)
                .child(label(
                    &format!("Retry permissions · {e}"),
                    13.,
                    450.,
                    t.error,
                ))
                .on_press(State::load_permissions),
        )
    }
    if let Some(request) = &c.pending {
        let mut actions = row().w_full().center_y().gap(6.);
        for (id, name) in [("once", "Allow once"), ("reject", "Reject")] {
            let key = request.id.clone();
            actions = actions.child(
                t.button(id, name)
                    .child(label(name, 13., 500., t.ink))
                    .on_press(move |s: &mut State| s.decide(&key, id)),
            )
        }
        let description = format!(
            "{}\n{}",
            request.message.as_deref().unwrap_or_default(),
            request.resources.join("\n")
        );
        center = center.child(
            col()
                .key(format!("permission-{}", request.id))
                .w(width)
                .padding(12.)
                .fill(t.elevated)
                .radius(12.)
                .child(label(&request.action, 14., 600., t.ink))
                .child(
                    col()
                        .key("resources")
                        .w_full()
                        .max_h(128.)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(
                            text(description)
                                .w_full()
                                .wrap()
                                .selectable(true)
                                .font(TextStyle::new(13., 400.).mono())
                                .color(t.secondary),
                        ),
                )
                .child(actions),
        )
    }
    if s.child_reader {
        center = center.child(label("Subagent · Read only", 13., 450., t.muted))
    } else {
        center = center.child(composer::view(s, t, width));
    }
    if s.thread.is_none() {
        center = center.child(spacer().key("below"))
    }
    if let Some(find) = &c.find {
        center = center.child(find.view(t, viewport - 12.))
    }
    center
}
