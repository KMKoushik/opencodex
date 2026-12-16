use crate::{
    State,
    api::{Api, Result},
    composer::{self, Catalog, Model},
    theme::*,
};
use rune::{El, GrowthSpec, ScrollSpec, TextStyle, col, el, memo, row, text};
use rune_kit::Markdown;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
pub mod activity;
pub(crate) mod cards;
pub mod children;
mod forms;
pub(crate) mod images;
pub mod prompt;
mod timeline;
pub mod title;
use timeline::{Display, Find};

#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Main,
    Child,
}
impl Scope {
    fn id(self, s: &State) -> &str {
        match self {
            Self::Main => &s.drafts.key,
            Self::Child => s.children.id().unwrap_or_default(),
        }
    }
    fn get(self, s: &State) -> &Chat {
        match self {
            Self::Main => &s.chat,
            Self::Child => &s.children.chat,
        }
    }
    fn get_mut(self, s: &mut State) -> &mut Chat {
        match self {
            Self::Main => &mut s.chat,
            Self::Child => &mut s.children.chat,
        }
    }
}
#[derive(Default)]
pub struct Chat {
    rename: Option<title::Rename>,
    pub image_read: rune::Latest<crate::Update>,
    preview: Option<prompt::Preview>,
    pub inbox: rune::Latest<crate::Update>,
    waiting: Vec<Pending>,
    inbox_error: Option<String>,
    pub activity: activity::Tray,
    blocking: Vec<activity::Blocker>,
    moving: bool,
    pub context: Option<(u64, Model)>,
    pub form_read: rune::Latest<crate::Update>,
    form: Option<forms::Form>,
    form_error: Option<String>,
    pub permissions: rune::Latest<crate::Update>,
    pending: Option<Permission>,
    deciding: bool,
    permission_error: Option<String>,
    pub info: Value,
    pub catalog: Catalog,
    pub model: Option<Model>,
    pub active: bool,
    pub stopping: bool,
    pub execution_error: Option<String>,
    pub failure: Option<String>,
    pub due: Option<Instant>,
    loading: bool,
    again: bool,
    history: Vec<Block>,
    rows: Vec<Block>,
    prompts: Vec<usize>,
    older: Option<String>,
    seeking_revert: bool,
    loading_older: bool,
    history_error: Option<String>,
    copy: Option<(String, Option<Instant>)>,
    feedback_version: u64,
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
    #[serde(default)]
    save: Vec<Value>,
}
enum Kind {
    User(i64, Arc<prompt::Context>),
    End(i64, bool),
    Reply,
    Reasoning,
    Tool(timeline::Tool),
    Shell(String, bool),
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
    blocking: Vec<activity::Blocker>,
    context: Option<(u64, Model)>,
}
impl Page {
    // A staged revert can be older than the newest 50 messages. Don't
    // reveal later turns while paging backwards to the boundary.
    fn before(&mut self, id: &str) -> bool {
        let end = self.blocks.iter().position(|b| b.key == id);
        self.blocks.truncate(end.unwrap_or(0));
        end.is_none()
    }
}
struct Pending {
    id: String,
    text: String,
    files: Vec<String>,
}
fn page(
    api: &Api,
    id: &str,
    cursor: Option<&str>,
    since: i64,
    mut cached: HashMap<String, Arc<prompt::Context>>,
) -> Result<Page> {
    let query = cursor.map(|c| [("cursor", c)]);
    let raw: Value = api.get(
        &format!("/sessions/{id}/messages"),
        query.as_ref().map_or(&[], |q| q.as_slice()),
    )?;
    let messages = raw["data"].as_array().ok_or("Missing message page")?;
    let mut blocks = vec![];
    let mut thumbnails = 16;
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
                kind: Kind::User(
                    m["time"]["created"].as_i64().unwrap_or_default(),
                    cached.remove(id).unwrap_or_else(|| {
                        Arc::new(prompt::Context::read(m, &mut thumbnails, cursor))
                    }),
                ),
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
                if let Some(error) = m["retry"]["error"]["message"].as_str() {
                    blocks.push(Block {
                        key: format!("{id}:retry"),
                        kind: Kind::Note,
                        body: format!("Retrying: {error}"),
                        complete,
                    })
                }
                if let Some(error) = m["error"]["message"].as_str() {
                    blocks.push(Block {
                        key: format!("{id}:error"),
                        kind: Kind::Notice,
                        body: error.into(),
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
            "shell" => blocks.push(Block {
                key: id.into(),
                kind: Kind::Shell(
                    m["command"].as_str().unwrap_or_default().into(),
                    m["output"]["truncated"] == true,
                ),
                body: m["output"]["output"]
                    .as_str()
                    .or(m["output"].as_str())
                    .unwrap_or_default()
                    .into(),
                complete,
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
                            .map(|v| format!(" · {}", crate::composer::title(v)))
                            .unwrap_or_default()
                    ),
                    "location-switched" => format!(
                        "Directory: {}",
                        m["location"]["directory"].as_str().unwrap_or_default()
                    ),
                    "compaction" => match m["status"].as_str() {
                        Some("running") => "Compacting context…".into(),
                        Some("failed") => format!(
                            "Compaction failed: {}",
                            m["error"]["message"].as_str().unwrap_or_default()
                        ),
                        _ => "Context compacted".into(),
                    },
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
    let mut latest = messages.iter().filter(|m| m["type"] == "assistant");
    let blocking = latest
        .clone()
        .next()
        .filter(|m| !m["time"]["completed"].is_number())
        .and_then(|m| m["content"].as_array())
        .into_iter()
        .flatten()
        .filter_map(activity::Blocker::read)
        .collect();
    let context = latest.find_map(|m| {
        let tok = &m["tokens"];
        let n = [
            &tok["input"],
            &tok["output"],
            &tok["reasoning"],
            &tok["cache"]["read"],
            &tok["cache"]["write"],
        ]
        .into_iter()
        .filter_map(Value::as_u64)
        .sum::<u64>();
        if n == 0 {
            return None;
        }
        Some((n, serde_json::from_value(m["model"].clone()).ok()?))
    });
    Ok(Page {
        blocks,
        older,
        blocking,
        context,
    })
}
impl Chat {
    fn cached_prompts(&self) -> HashMap<String, Arc<prompt::Context>> {
        self.rows
            .iter()
            .filter_map(|block| match &block.kind {
                Kind::User(_, context) => Some((block.key.clone(), context.clone())),
                _ => None,
            })
            .collect()
    }
    pub fn empty(&self) -> bool {
        self.info["id"].is_string()
            && self.rows.is_empty()
            && self.history.is_empty()
            && self.waiting.is_empty()
            && !self.active
    }
    pub fn last_prompt(&self) -> Option<(&str, Option<&str>)> {
        let b = self.block(*self.prompts.last()?)?;
        let Kind::User(_, ctx) = &b.kind else {
            return None;
        };
        Some((&b.key, ctx.cursor.as_deref()))
    }
    pub fn fork_count(&self) -> usize {
        1 + self.prompts.len() + usize::from(self.older.is_some())
    }
    pub fn fork_prompt(&self, row: usize) -> Option<(&str, &str)> {
        if row == 0 {
            return None;
        }
        let b = self.block(*self.prompts.get(self.prompts.len().checked_sub(row)?)?)?;
        Some((&b.key, &b.body))
    }
    pub fn fork_history(&self) -> (u64, bool, Option<&str>) {
        (
            self.version,
            self.loading_older,
            self.history_error.as_deref(),
        )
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
    fn replace(&mut self, mut page: Page, info: Value) {
        let boundary = info["revert"]["messageID"].as_str();
        let changed = boundary != self.info["revert"]["messageID"].as_str();
        let missing = boundary.is_some_and(|id| page.before(id));
        if changed {
            self.seeking_revert = missing;
            self.history_error = None;
            self.clear_overlay();
            if missing || self.info["revert"].is_object() {
                self.history.clear();
                self.prefix = (0, 0);
            }
        }
        self.info = info;
        self.context = page.context;
        self.blocking = page.blocking;
        self.waiting
            .retain(|v| !page.blocks.iter().any(|b| b.key == v.id));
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
fn inbox(api: &Api, id: &str) -> Result<Vec<Pending>> {
    let items: Vec<Value> = api.get(&format!("/sessions/{id}/inbox"), &[])?;
    Ok(items
        .iter()
        .filter(|v| v["type"] == "user")
        .map(|v| Pending {
            id: v["id"].as_str().unwrap_or_default().into(),
            text: v["payload"]["text"].as_str().unwrap_or_default().into(),
            files: v["payload"]["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["name"].as_str().map(str::to_owned))
                .collect(),
        })
        .collect::<Vec<_>>())
}
impl State {
    pub fn load_inbox(&mut self) {
        let Some(thread) = &self.thread else { return };
        let id = thread.id.clone();
        self.latest(
            |s| &s.chat.inbox,
            move |api| inbox(api, &id),
            |s, r| match r {
                Ok(mut items) => {
                    items.retain(|i| !s.chat.locations.contains_key(&i.id));
                    s.chat.waiting = items;
                    s.chat.inbox_error = None
                }
                Err(e) => s.chat.inbox_error = Some(e),
            },
        )
    }
    pub fn background_work(&mut self) {
        if self.chat.moving || self.chat.blocking.is_empty() {
            return;
        }
        let path = format!("/sessions/{}/background", self.drafts.key);
        let generation = self.generation;
        self.chat.moving = true;
        self.request(
            move |api| api.post(&path, serde_json::json!({})),
            move |s, r| {
                if s.generation != generation {
                    return;
                }
                s.chat.moving = false;
                match r {
                    Ok(_) => s.refresh(),
                    Err(e) => s.chat.failure = Some(e),
                }
            },
        )
    }
    pub fn load_permissions(&mut self) {
        if self.thread.is_none() {
            return;
        }
        self.load_forms();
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
    fn decide(&mut self, scope: Scope, id: &str, decision: &str) {
        let c = scope.get(self);
        if c.deciding || self.drafts.access_busy() || c.pending.as_ref().is_none_or(|p| p.id != id)
        {
            return;
        }
        scope.get_mut(self).deciding = true;
        let generation = self.generation;
        let session = scope.id(self).to_owned();
        let path = format!("/sessions/{session}/permissions/{id}");
        let input = serde_json::json!({"decision":decision});
        self.request(
            move |api| api.post(&path, input),
            move |s, res| {
                if generation != s.generation || scope.id(s) != session {
                    return;
                }
                let c = scope.get_mut(s);
                c.deciding = false;
                match res {
                    Ok(_) => {
                        c.pending = None;
                        if scope == Scope::Child {
                            s.load_children(false)
                        } else {
                            s.load_permissions()
                        }
                    }
                    Err(e) => c.permission_error = Some(e),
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
        // V2 user messages are immutable. Reuse only the newest page, so a
        // streaming refresh never decodes already-visible images again.
        let cached = self.chat.cached_prompts();
        let id = thread.id.clone();
        let generation = self.generation;
        self.latest(
            |s| &s.snapshot,
            move |api| {
                let info: Value = api.get(&format!("/sessions/{id}"), &[])?;
                let since = side_start(&info);
                let page = page(api, &id, None, since, cached)?;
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
                            if let Ok(updated) = composer::thread_summary(&info) {
                                *t = updated
                            } else if let Some(title) = info["title"].as_str() {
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
                        s.chat.active = active;
                        s.chat.replace(page, info);
                        if s.chat.empty() {
                            s.check_checkout()
                        }
                        s.acknowledge();
                    }
                    Err(e) => s.chat.failure = Some(e),
                }
                if std::mem::take(&mut s.chat.again) {
                    s.refresh()
                }
            },
        );
    }
    pub fn earlier_prompts(&mut self) {
        self.older(Scope::Main)
    }
    fn older(&mut self, scope: Scope) {
        let id = scope.id(self).to_owned();
        let chat = scope.get_mut(self);
        if chat.loading_older {
            return;
        }
        let Some(cursor) = chat.older.clone() else {
            return;
        };
        chat.loading_older = true;
        chat.history_error = None;
        chat.feedback_version += 1;
        let since = side_start(&chat.info);
        let boundary = chat.info["revert"]["messageID"].clone();
        let generation = self.generation;
        let session = id.clone();
        let anchor = cursor.clone();
        self.request(
            move |api| page(api, &id, Some(&cursor), since, HashMap::new()),
            move |s, res| {
                if s.generation != generation || scope.id(s) != session {
                    return;
                }
                let chat = scope.get_mut(s);
                chat.loading_older = false;
                chat.feedback_version += 1;
                if chat.older.as_ref() != Some(&anchor)
                    || chat.info["revert"]["messageID"] != boundary
                {
                    return;
                }
                match res {
                    Ok(p) if p.older.as_ref() == Some(&anchor) => {
                        chat.history_error = Some("OpenCode repeated a message page.".into());
                    }
                    Ok(mut p) => {
                        if chat.seeking_revert
                            && let Some(id) = boundary.as_str()
                        {
                            chat.seeking_revert = p.before(id);
                        }
                        p.blocks.append(&mut chat.history);
                        chat.history = p.blocks;
                        chat.older = p.older;
                        chat.project(true);
                    }
                    Err(e) => chat.history_error = Some(e),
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
fn render(s: &State, n: usize, t: Theme, dark: bool, width: f32, scope: Scope) -> El {
    let c = scope.get(s);
    if n == 0 {
        if c.older.is_none() {
            return row().w_full().h(44.).center().child(label(
                "Beginning of conversation",
                11.,
                400.,
                t.muted,
            ));
        }
        let mut header = row().w_full().h(44.).center().no_scroll_anchor();
        if let Some(e) = &c.history_error {
            return header.child(
                t.button("older", "Retry loading history")
                    .help(e.clone())
                    .child(label("Retry loading history", 13., 500., t.secondary))
                    .on_press(move |s: &mut State| s.older(scope)),
            );
        }
        if c.loading_older {
            header = header.child(label("Loading earlier messages…", 11., 400., t.muted))
        }
        let session = scope.id(s).to_owned();
        let root = format!("timeline-{session}");
        let spec = rune::IntersectionSpec::new()
            .root(root)
            .root_margin([196., 0., 0., 0.]);
        return header.on_intersection(spec, move |s: &mut State, entry, _| {
            if entry.is_intersecting
                && scope.id(s) == session
                && scope.get(s).history_error.is_none()
            {
                s.older(scope)
            }
        });
    }
    let Some(display) = c.display.get(n - 1) else {
        return col();
    };
    let Display::Part(i, answer) = display else {
        return display.header(c, t, scope);
    };
    let Some(b) = c.block(*i) else { return col() };
    let expanded = c.expanded.contains(&b.key);
    let feedback = c
        .copy
        .as_ref()
        .filter(|(k, _)| k == &b.key)
        .map(|(_, end)| end.is_some());
    let body = c
        .live
        .get(&b.key)
        .filter(|v| v.len() > b.body.len())
        .unwrap_or(&b.body);
    let font = TextStyle::new(s.font_size(), 400.).lh(s.font_size() * 1.625);
    memo(
        b.key.as_str(),
        (
            c.version,
            (s.pictures.version, s.cards.version),
            body.len(),
            expanded,
            (
                dark,
                s.prefs.font,
                s.prefs.themes,
                s.prefs.colors,
                s.prefs.contrast,
            ),
            width.to_bits(),
            (*answer, c.find.as_ref().map(|f| f.current), feedback),
        ),
        || {
            let matches = c.find.as_ref().map(|f| f.highlights(b)).unwrap_or_default();
            let item = col().w_full().pb(20.);
            match &b.kind {
                Kind::User(_, context) => {
                    let mut bubble = col()
                        .max_w(if scope == Scope::Child && s.panel.side_active() {
                            width
                        } else {
                            (width * 0.7).min(456.)
                        })
                        .shrink()
                        .px(12.)
                        .py(8.)
                        .radius(16.)
                        .fill(t.user);
                    let own = context.own(body);
                    if !own.is_empty() {
                        bubble = bubble.child(
                            text(own.to_owned())
                                .spans(composer::suggest::marks(&context.mentions, t))
                                .text_highlights(matches.into_iter().flat_map(|(rs, active)| {
                                    rs.into_iter().filter(|r| r.end <= own.len()).map(move |r| {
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
                                .wrap_anywhere()
                                .color(t.ink)
                                .selectable(true),
                        )
                    }
                    row().w_full().pb(28.).child(spacer()).child(context.render(
                        (!own.is_empty()).then_some(bubble),
                        t,
                        &b.key,
                        width,
                        scope,
                    ))
                }
                Kind::Reply => {
                    let size = s.font_size();
                    let heading =
                        |scale: f32| TextStyle::new(size * scale, 600.).lh(size * scale * 1.4);
                    let mut md = Markdown::new(body.clone());
                    if body.contains("canvas:") {
                        md = cards::attach(s, md, width, t);
                    }
                    if body.contains("![")
                        && let Some(dir) = s.directory()
                    {
                        md = images::attach(
                            s,
                            md,
                            scope.id(s),
                            std::path::Path::new(dir),
                            false,
                            width,
                            t,
                        )
                    }
                    let item = item.child(
                        md.highlights(matches.into_iter().map(|(rs, active)| {
                            (
                                rs,
                                rune_kit::markdown::Highlight::new().current_match(active),
                            )
                        }))
                        .key(format!("md-{}", b.key))
                        .on_link_tx(timeline::link)
                        .selectable(true)
                        .tasks_read_only()
                        .scroll_wide(true)
                        .wrap_anywhere(true)
                        .streaming(!b.complete)
                        .windowed(true)
                        .render(
                            &crate::theme::markdown(t, width, font)
                                .image_margin(12., 12.)
                                .heading_font(1, heading(1.75))
                                .heading_font(2, heading(1.5))
                                .heading_font(3, heading(1.25))
                                .heading_font(4, heading(1.))
                                .heading_margin(1, 24., 16.)
                                .heading_margin(2, 24., 16.)
                                .heading_margin(3, 24., 16.)
                                .heading_margin(4, 24., 16.)
                                .inline_code_font(13. / size, 400.)
                                .code_block_font(
                                    TextStyle::new(13., 400.).mono().lh(size * 1.625 + 1.),
                                ),
                        ),
                    );
                    let item = if scope == Scope::Main {
                        crate::composer::review::selectable(
                            item,
                            crate::composer::review::Comment::response(&b.key),
                        )
                    } else {
                        item
                    };
                    if *answer {
                        let index = *i;
                        let key = b.key.clone();
                        let mut controls = row().h(28.).gap(8.).center_y().child(
                            t.icon(
                                &format!("copy-{key}"),
                                "Copy response",
                                if feedback == Some(true) {
                                    &glyph::Tick02
                                } else {
                                    &glyph::Copy01
                                },
                            )
                            .help(if feedback == Some(true) {
                                "Copied"
                            } else {
                                "Copy response"
                            })
                            .on_press(
                                move |s: &mut State, tx: &mut rune::Tx| {
                                    if feedback == Some(true) {
                                        return;
                                    }
                                    let Some(block) =
                                        scope.get(s).block(index).filter(|v| v.key == key)
                                    else {
                                        return;
                                    };
                                    let id = scope.id(s).to_owned();
                                    let copied = key.clone();
                                    tx.copy_then(
                                        block.body.clone(),
                                        move |s: &mut State, result, tx| {
                                            if scope.id(s) != id {
                                                return;
                                            }
                                            let c = scope.get_mut(s);
                                            let until = result.ok().map(|_| {
                                                tx.wake_after(Duration::from_secs(2));
                                                Instant::now() + Duration::from_secs(2)
                                            });
                                            c.copy = Some((copied, until));
                                            c.feedback_version += 1;
                                        },
                                    )
                                },
                            ),
                        );
                        controls = match feedback {
                            Some(true) => controls.child(label("Copied", 12., 400., t.muted)),
                            Some(false) => controls.child(label(
                                "Could not copy. Try again.",
                                12.,
                                400.,
                                t.error,
                            )),
                            None => controls.group_opacity(0., 1.),
                        };
                        item.hover_group().gap(14.).child(controls)
                    } else {
                        item
                    }
                }
                Kind::Notice | Kind::Note => item.child(
                    text(body.clone())
                        .w_full()
                        .wrap()
                        .font(if matches!(b.kind, Kind::Note) {
                            TextStyle::new(12., 400.).lh(18.)
                        } else {
                            font
                        })
                        .selectable(true)
                        .color(if matches!(b.kind, Kind::Note) {
                            t.muted
                        } else {
                            t.error
                        }),
                ),
                Kind::Tool(_) | Kind::Reasoning | Kind::Shell(..) => {
                    timeline::detail(t, b, body, expanded, scope)
                }
                Kind::End(..) => col(),
            }
        },
    )
}
fn transcript(s: &State, t: Theme, width: f32, scope: Scope, mut center: El) -> El {
    let c = scope.get(s);
    let dark = t.dark;
    let id = scope.id(s);
    let count = 1 + c.display.len();
    let stack = col()
        .key("blocks")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            72.,
            move |s: &State, i| {
                if i == 0 {
                    scope.get(s).older.as_deref().unwrap_or("earlier").into()
                } else {
                    let c = scope.get(s);
                    c.display[i - 1].key(c).into()
                }
            },
            move |s: &State, i| render(s, i, t, dark, width, scope),
        )
        .virtual_rows_version((
            s.generation,
            c.version,
            c.feedback_version,
            (s.pictures.version, s.cards.version),
        ));
    let mut scroll = col()
        .key(format!("timeline-{id}"))
        .w(width)
        .h(0.)
        .grow(1.)
        .scroll(ScrollSpec {
            stick_bottom: !c.detached,
        })
        .on_scroll_tail_gap_if(40., move |s: &mut State, far| {
            std::mem::replace(&mut scope.get_mut(s).detached, far) != far
        })
        .child(stack);
    if !c.waiting.is_empty() {
        scroll = scroll.child(
            col()
                .key("inbox")
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    c.waiting.len(),
                    75.,
                    move |s: &State, i| scope.get(s).waiting[i].id.as_str().into(),
                    move |s: &State, i| {
                        let v = &scope.get(s).waiting[i];
                        let mut bubble = col()
                            .max_w(width * 0.82)
                            .fill(t.user)
                            .radius(16.)
                            .padding(12.)
                            .gap(6.)
                            .child(
                                text(v.text.clone())
                                    .font(TextStyle::new(14., 400.).lh(22.))
                                    .wrap()
                                    .color(t.ink),
                            );
                        for file in &v.files {
                            bubble = bubble.child(label(file, 13., 400., t.secondary))
                        }
                        row()
                            .w_full()
                            .pb(12.)
                            .child(spacer())
                            .child(bubble.child(label("Pending in OpenCode", 12., 400., t.muted)))
                    },
                )
                .virtual_rows_version(c.waiting.len()),
        )
    }
    if c.info["revert"]["messageID"].is_string() {
        let subject = if side_start(&c.info) > 0 {
            "Side chat"
        } else {
            "Conversation"
        };
        scroll=scroll.child(label(&format!("{subject} undone. Use /redo to restore it, or send a message to continue from here."),12.,400.,t.muted).w(width).wrap().pb(16.));
    }
    let status = if c.pending.is_some() {
        "Waiting for permission"
    } else if c.form.is_some() {
        if scope == Scope::Child && !s.panel.side_active() {
            "Waiting for an answer"
        } else {
            "Waiting for your answer"
        }
    } else if c.active {
        ""
    } else if !c.waiting.is_empty() {
        "Message accepted; waiting to run…"
    } else if c.info["outcome"] == "interrupted" {
        "Stopped"
    } else if scope == Scope::Child && !s.panel.side_active() && c.info["id"].is_string() {
        children::outcome(&c.info)
    } else {
        ""
    };
    if !status.is_empty() {
        scroll = scroll.child(label(status, 12., 400., t.muted).pb(16.))
    }
    if !c.active && (c.execution_error.is_some() || c.info["outcome"] == "failed") {
        let error = c
            .execution_error
            .as_deref()
            .unwrap_or("The run failed. Check OpenCode’s provider configuration and try again.");
        scroll = scroll.child(
            text(error.to_owned())
                .font(TextStyle::new(s.font_size(), 400.).lh(s.font_size() * 1.5))
                .color(t.error)
                .w(width)
                .wrap()
                .selectable(true)
                .pb(16.),
        )
    }
    let footer = if scope == Scope::Main { 58. } else { 20. };
    center = center.child(scroll.child(el().h(footer)));
    if let Some(err) = &c.inbox_error {
        center = center.child(
            t.button("inbox-retry", "Refresh pending messages")
                .child(label(err, 13., 400., t.error))
                .on_press(State::load_inbox),
        )
    }
    if c.detached {
        let key = format!("timeline-{id}");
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
                    scope.get_mut(s).detached = false;
                    tx.scroll_to_bottom(key.clone())
                }),
            ),
        )
    }
    center
}
pub fn side_view(s: &State, t: Theme, viewport: f32, form_height: f32) -> El {
    let width = (viewport - 34.).clamp(160., 720.);
    let c = &s.children.chat;
    let main = &s.chat;
    let mut body = col()
        .w_full()
        .h(0.)
        .grow(1.)
        .items_center()
        .pb(12.)
        .key(format!("side-{}", s.children.id().unwrap_or_default()));
    if let Some(error) = c
        .failure
        .as_ref()
        .or(c.permission_error.as_ref())
        .or(c.form_error.as_ref())
    {
        body = body.child(
            t.button("side-retry", "Retry")
                .child(label(&format!("Retry · {error}"), 13., 400., t.error).wrap())
                .on_press(|s: &mut State| s.load_children(false)),
        )
    }
    if c.info.is_null() {
        return body;
    }
    if c.empty()
        && c.pending.is_none()
        && c.failure.is_none()
        && c.execution_error.is_none()
        && c.info["outcome"] != "failed"
        && c.info["revert"].is_null()
    {
        let time = chrono::DateTime::from_timestamp_millis(side_start(&c.info))
            .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_else(|| "now".into());
        let mut intro=col().w(width).grow(1.).pt(24.).gap(8.)
            .child(label("Side chat",14.,500.,t.ink))
            .child(text(format!("It knows the main chat up to {time}. Questions here don’t interrupt the main chat. Edits ask for approval first.")).font(TextStyle::new(14.,400.).lh(21.)).color(t.secondary).w_full().wrap());
        if s.side_hint() {
            intro=intro.child(label("To let side chats check the main chat’s latest progress, install the live context plugin in Settings → General.",12.,400.,t.muted).w_full().wrap())
        }
        body = body.child(intro)
    } else {
        body = transcript(s, t, width, Scope::Child, body)
    }
    body = permission(body, c, Scope::Child, t, width);
    let attention = main.pending.is_some() || main.form.is_some();
    let (status, color) = if main.pending.is_some() {
        ("Main chat needs approval", t.warning)
    } else if main.form.is_some() {
        ("Main chat has a question", t.warning)
    } else if main.active {
        ("Main chat is working", t.accent)
    } else if main.info["outcome"] == "failed" || main.execution_error.is_some() {
        ("Main chat’s last run failed", t.error)
    } else {
        ("Main chat is idle", t.muted)
    };
    body = body.child(
        row()
            .key("main-status")
            .role("status")
            .w(width)
            .h(20.)
            .center_y()
            .gap(6.)
            .child(el().size(6., 6.).radius(3.).fill(color))
            .child(label(
                status,
                12.,
                400.,
                if attention { t.warning } else { t.muted },
            )),
    );
    body = if let Some(form) = c.questions(t, width, form_height, Scope::Child) {
        body.child(form)
    } else {
        body.child(composer::side_view(s, t, width))
    };
    if let Some(find) = &c.find {
        body = body.child(find.view(t, viewport - 12., Scope::Child))
    }
    body
}
pub fn view(s: &State, t: Theme, viewport: f32, form_height: f32) -> El {
    let width = (viewport - 48.).clamp(160., 720.);
    let c = &s.chat;
    let mut center = col().w_full().h(0.).grow(1.).items_center().pb(12.);
    if s.thread.is_some() {
        center = transcript(s, t, width, Scope::Main, center);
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
                t.button("project-picker", "Switch project")
                    .h(44.)
                    .max_w(width.min(480.))
                    .radius(10.)
                    .child(label(
                        s.sidebar.projects[s.project].title(),
                        20.,
                        400.,
                        t.secondary,
                    ))
                    .child(symbol(&glyph::ArrowDown01, 12., t.muted))
                    .on_press(State::switch_folder),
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
                            .padding(12.)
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
                            .font(TextStyle::new(13., 500.).lh(19.))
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
    if let Some(e) = &c.form_error {
        center = center.child(
            t.button("retry-form", "Retry questions")
                .w(width)
                .child(label(e, 13., 400., t.error))
                .on_press(State::load_forms),
        )
    }
    if let Some(tray) = activity::view(s, t, width) {
        center = center.child(tray)
    }
    center = permission(center, c, Scope::Main, t, width);
    if let Some(form) = c.questions(t, width, form_height, Scope::Main) {
        center = center.child(form)
    } else if s.child_reader {
        center = center.child(label("Subagent · Read only", 13., 450., t.muted))
    } else {
        center = center.child(composer::view(s, t, width));
    }
    if s.thread.is_none() {
        center = center.child(spacer().key("below"))
    }
    if let Some(find) = &c.find {
        center = center.child(find.view(t, viewport - 12., Scope::Main))
    }
    center
}
fn permission(mut center: El, c: &Chat, scope: Scope, t: Theme, width: f32) -> El {
    if let Some(request) = &c.pending {
        let mut actions = row().w_full().center_y().gap(6.);
        for (id, name) in [
            ("once", "Allow once"),
            ("always", "Always allow"),
            ("reject", "Reject"),
        ] {
            if id == "always" && request.save.is_empty() {
                continue;
            }
            let key = request.id.clone();
            actions = actions.child(
                t.button(id, name)
                    .child(label(name, 13., 500., t.ink))
                    .on_press(move |s: &mut State| s.decide(scope, &key, id)),
            )
        }
        if scope == Scope::Main {
            actions = actions.child(
                t.button("access-request", "Enable full access for this thread")
                    .child(label("Enable full access…", 13., 400., t.secondary))
                    .on_press(State::confirm_access),
            );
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
    center
}
