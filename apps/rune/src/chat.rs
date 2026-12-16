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
use std::time::Instant;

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
    User,
    Reply,
    Reasoning,
    Tool(String),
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
                kind: Kind::User,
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
                            if !body.is_empty() || !complete {
                                blocks.push(Block {
                                    key,
                                    kind: if think { Kind::Reasoning } else { Kind::Reply },
                                    body,
                                    complete,
                                })
                            }
                        }
                        "tool" => {
                            let title = format!(
                                "{}   ·   {}",
                                part["name"].as_str().unwrap_or("Tool"),
                                part["state"]["status"].as_str().unwrap_or("unknown")
                            );
                            let mut body = serde_json::to_string_pretty(&part["state"])
                                .map_err(|e| e.to_string())?;
                            if body.len() > 32000 {
                                body.truncate(body.floor_char_boundary(32000));
                                body.push_str("\n… output truncated")
                            }
                            blocks.push(Block {
                                key: format!("{id}:tool:{}", part["id"]),
                                kind: Kind::Tool(title),
                                body,
                                complete,
                            });
                        }
                        _ => {}
                    }
                }
            }
            "idle" if m["outcome"] != "succeeded" => blocks.push(Block {
                key: id.into(),
                kind: Kind::Notice,
                body: format!(
                    "Run {}  {}",
                    m["outcome"].as_str().unwrap_or("ended"),
                    m["error"]["message"].as_str().unwrap_or("")
                ),
                complete: true,
            }),
            _ => {}
        }
    }
    Ok(Page { blocks, older })
}
impl Chat {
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
                self.version += 1;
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
        self.version += 1;
    }
    fn block(&self, n: usize) -> Option<&Block> {
        let n = n.checked_sub(self.older.is_some() as usize)?;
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
                let page = page(api, &id, None, since)?;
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
                        s.chat.version += 1;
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
    let Some(b) = c.block(n) else {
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
    };
    let expanded = c.expanded.contains(&b.key);
    let body = c
        .live
        .get(&b.key)
        .filter(|v| v.len() > b.body.len())
        .unwrap_or(&b.body);
    let font = TextStyle::new(14., 400.).lh(22.75);
    memo(
        b.key.as_str(),
        (c.version, body.len(), expanded, dark, width.to_bits()),
        || {
            let item = col().w_full().pb(16.);
            match &b.kind {
                Kind::User => row().w_full().pt(12.).pb(22.).child(spacer()).child(
                    col()
                        .max_w(width * 0.82)
                        .shrink()
                        .px(15.)
                        .py(10.)
                        .radius(16.)
                        .fill(t.user)
                        .child(
                            text(body.clone())
                                .font(font)
                                .wrap()
                                .color(t.ink)
                                .selectable(true),
                        ),
                ),
                Kind::Reply => item.child(
                    Markdown::new(body.clone())
                        .key(format!("md-{}", b.key))
                        .selectable(true)
                        .tasks_read_only()
                        .streaming(!b.complete)
                        .windowed(true)
                        .render(
                            &MarkdownStyle::neutral(dark)
                                .text(t.ink)
                                .muted(t.muted)
                                .body_font(font)
                                .inline_code_bg(t.hover)
                                .prose_width(width),
                        ),
                ),
                Kind::Notice => item.child(label(body, 13., 450., t.error)),
                Kind::Tool(_) | Kind::Reasoning => {
                    let title = if let Kind::Tool(title) = &b.kind {
                        title
                    } else {
                        body.lines()
                            .next()
                            .filter(|v| !v.is_empty())
                            .unwrap_or("Thinking…")
                    };
                    let key = b.key.clone();
                    let mut result = item.child(
                        t.button(&format!("fold-{key}"), title)
                            .w_full()
                            .child(label(if expanded { "⌄" } else { "›" }, 16., 500., t.muted))
                            .child(label(title, 13., 450., t.muted))
                            .on_press(move |s: &mut State| {
                                if !s.chat.expanded.remove(&key) {
                                    s.chat.expanded.insert(key.clone());
                                }
                            }),
                    );
                    if expanded {
                        let font = if matches!(b.kind, Kind::Reasoning) {
                            font
                        } else {
                            TextStyle::new(12., 400.).mono()
                        };
                        result = result.child(
                            text(body.clone())
                                .selectable(true)
                                .font(font)
                                .w_full()
                                .wrap()
                                .padding(12.)
                                .color(t.secondary)
                                .fill(t.under)
                                .radius(9.),
                        )
                    }
                    result
                }
            }
        },
    )
}
pub fn view(s: &State, t: Theme, dark: bool, width: f32) -> El {
    let c = &s.chat;
    let mut center = col().w_full().h(0.).grow(1.).items_center().pb(24.);
    if let Some(thread) = &s.thread {
        let count = c.rows.len() + c.history.len() + c.older.is_some() as usize;
        let stack = col()
            .key("blocks")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                count,
                72.,
                |s: &State, i| s.chat.block(i).map_or("earlier", |b| &b.key).into(),
                move |s: &State, i| render(s, i, t, dark, width),
            )
            .virtual_rows_version((s.generation, c.version));
        center = center.child(
            col()
                .key(format!("timeline-{}", thread.id))
                .w(width)
                .h(0.)
                .grow(1.)
                .scroll(ScrollSpec { stick_bottom: true })
                .child(stack),
        );
    } else {
        center = center
            .child(spacer().key("above"))
            .child(el().key("logo").size(60., 60.).pixels(&s.logo))
            .child(
                label("What should we work on?", 24., 600., t.ink)
                    .key("headline")
                    .pt(14.)
                    .pb(26.),
            );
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
    center
}
