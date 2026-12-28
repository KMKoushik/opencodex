use super::*;
use rune::{TextEdit, Tx, text_input};

#[derive(Default)]
pub(super) struct Tool {
    name: String,
    target: String,
    status: String,
    input_end: usize,
    error: Option<String>,
    child: Option<String>,
    changes: Vec<(String, Arc<crate::workbench::Patch>)>,
    notice: Option<String>,
}
impl Tool {
    pub fn skill(v: &Value) -> Self {
        Self {
            name: "skill".into(),
            target: v["name"]
                .as_str()
                .or(v["skill"].as_str())
                .unwrap_or_default()
                .into(),
            status: "completed".into(),
            ..Default::default()
        }
    }
    pub fn read(part: &Value) -> (Self, String) {
        let state = &part["state"];
        let input = &state["input"];
        let target = [
            "path",
            "filePath",
            "command",
            "pattern",
            "query",
            "url",
            "description",
            "name",
            "id",
        ]
        .iter()
        .find_map(|k| input[*k].as_str())
        .or(state["title"].as_str())
        .unwrap_or_default();
        let mut tool = Self {
            name: part["name"].as_str().unwrap_or("tool").into(),
            target: target.to_owned(),
            status: state["status"].as_str().unwrap_or_default().into(),
            error: state["error"]["message"].as_str().map(str::to_owned),
            ..Default::default()
        };
        let metadata = &state["metadata"];
        if tool.name == "subagent" {
            tool.child = metadata["sessionID"]
                .as_str()
                .filter(|id| {
                    id.starts_with("ses_")
                        && id.len() <= 128
                        && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                })
                .map(str::to_owned);
        }
        let mut budget = 256 * 1024;
        for file in metadata["files"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(std::iter::once(&metadata["filediff"]))
        {
            let Some(raw) = file["patch"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            if raw.len() > budget || tool.changes.len() >= 8 {
                tool.notice = Some("Additional changes exceed the inline preview limit.".into());
                break;
            }
            budget -= raw.len();
            let path = file["file"].as_str().unwrap_or(target);
            match crate::workbench::Patch::parse(file) {
                Ok(patch) => tool.changes.push((path.into(), Arc::new(patch))),
                Err(e) => tool.notice = Some(e),
            }
        }
        if metadata["truncated"] == true {
            tool.notice = Some("Output truncated by OpenCode.".into())
        }
        let mut body = input
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| serde_json::to_string_pretty(input).unwrap_or_default());
        tool.input_end = body.floor_char_boundary(body.len().min(65536));
        for content in state["content"].as_array().into_iter().flatten() {
            if body.len() > 65536 {
                break;
            }
            body.push_str("\n\n");
            if let Some(text) = content["text"].as_str() {
                body.push_str(&text[..text.floor_char_boundary(text.len().min(65537))])
            } else if let Some(mime) = content["mime"].as_str() {
                body.push_str(&format!("File output ({mime})"))
            }
        }
        if body.len() > 65536 {
            body.truncate(body.floor_char_boundary(65536));
            body.push_str("\n… preview truncated")
        }
        (tool, body)
    }
    fn class(&self) -> usize {
        match self.name.as_str() {
            "read" | "read_file" => 0,
            "grep" | "glob" | "search" | "list" | "ls" => 1,
            "shell" | "bash" | "exec" | "execute" => 2,
            "edit" | "write" | "patch" | "apply_patch" | "write_file" => 3,
            "question" => 4,
            "skill" => 5,
            _ => 6,
        }
    }
}
pub(super) enum Display {
    Part(usize, bool),
    Turn {
        key: String,
        start: i64,
        end: Option<i64>,
        live: bool,
        stopped: bool,
        open: bool,
    },
    Activity {
        key: String,
        summary: String,
        failed: usize,
        active: bool,
    },
}
pub(super) fn duration(ms: i64) -> String {
    let total = (ms.max(0) + 500) / 1000;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    match (h, m, s) {
        (0, 0, _) => format!("{s}s"),
        (0, _, 0) => format!("{m}m"),
        (0, _, _) => format!("{m}m {s}s"),
        (_, 0, _) => format!("{h}h"),
        _ => format!("{h}h {m}m"),
    }
}
pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
impl Display {
    pub fn key<'a>(&'a self, c: &'a Chat) -> &'a str {
        match self {
            Self::Part(i, _) => &c.block(*i).unwrap().key,
            Self::Turn { key, .. } | Self::Activity { key, .. } => key,
        }
    }
    pub fn header(&self, c: &Chat, t: Theme, scope: Scope) -> El {
        match self {
            Self::Turn {
                key,
                start,
                end,
                live,
                stopped,
                open,
            } => {
                let label_text = if *live {
                    let elapsed = now() as i64 - start;
                    if *start == 0 || elapsed < 1000 {
                        "Working".into()
                    } else {
                        format!("Working for {}", duration(elapsed))
                    }
                } else {
                    match (end.filter(|_| *start > 0), stopped) {
                        (Some(v), true) => format!("Stopped after {}", duration(v - start)),
                        (Some(v), false) => format!("Worked for {}", duration(v - start)),
                        (_, true) => "Stopped".into(),
                        _ => "Worked".into(),
                    }
                };
                let key = key.clone();
                let next = !*open;
                col().w_full().pb(12.).child(
                    t.button(&key, &label_text)
                        .h(24.)
                        .px(0.)
                        .gap(6.)
                        .w_full()
                        .child(label(&label_text, 13., 400., t.muted))
                        .child(symbol(
                            if *open {
                                &glyph::ArrowDown01
                            } else {
                                &glyph::ArrowRight01
                            },
                            12.,
                            t.muted,
                        ))
                        .on_press(move |s: &mut State| {
                            let c = scope.get_mut(s);
                            c.detached |= next;
                            c.overrides.insert(key.clone(), next);
                            c.project(true)
                        }),
                )
            }
            Self::Activity {
                key,
                summary,
                failed,
                active,
            } => {
                let open = c.expanded.contains(key);
                let mut b = t.button(key, summary).h(32.).px(2.).w_full();
                if *active {
                    b = b.child(label("Working", 13., 500., t.secondary))
                }
                b = b.child(label(summary, 13., 400., t.secondary));
                if *failed > 0 {
                    b = b.child(label(&format!("{failed} failed"), 13., 400., t.error))
                }
                let k = key.clone();
                col()
                    .w_full()
                    .pb(if open { 4. } else { 8. })
                    .child(b.on_press(move |s: &mut State| scope.get_mut(s).toggle(&k)))
            }
            _ => unreachable!(),
        }
    }
}
fn summary(blocks: &[&Block], key: String) -> Display {
    let mut counts = [0; 7];
    let mut failed = 0;
    let mut active = false;
    for b in blocks {
        if let Kind::Tool(tool) = &b.kind {
            counts[tool.class()] += 1;
            failed += usize::from(tool.status == "error");
            active |= matches!(tool.status.as_str(), "running" | "streaming")
        } else {
            active |= !b.complete
        }
    }
    let mut items = vec![];
    for (n, (verb, name, plural)) in counts.into_iter().zip([
        ("Read ", "file", "files"),
        ("", "search", "searches"),
        ("ran ", "command", "commands"),
        ("", "edit", "edits"),
        ("", "question", "questions"),
        ("used ", "skill", "skills"),
        ("", "tool call", "tool calls"),
    ]) {
        if n > 0 {
            items.push(format!("{verb}{n} {}", if n == 1 { name } else { plural }))
        }
    }
    let mut summary = if items.is_empty() {
        "Thought process".into()
    } else {
        items.join(" · ")
    };
    summary[..1].make_ascii_uppercase();
    Display::Activity {
        key,
        summary,
        failed,
        active,
    }
}
fn work(b: &Block) -> bool {
    matches!(b.kind, Kind::Tool(_) | Kind::Reasoning)
}
impl Chat {
    pub(super) fn toggle(&mut self, key: &str) {
        if !self.expanded.remove(key) {
            self.detached = true;
            self.expanded.insert(key.to_owned());
        }
        self.project(true)
    }
    pub fn tick(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        if let Some((_, Some(until))) = &self.copy {
            let wait = until.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                self.copy = None;
                self.feedback_version += 1;
                changed = true
            } else {
                tx.wake_after(wait)
            }
        }
        if !self.active {
            return changed;
        }
        let time = now();
        tx.wake_after(Duration::from_millis(1000 - time % 1000));
        std::mem::replace(&mut self.ticker, time / 1000) != time / 1000 || changed
    }
    // A page boundary can split a turn. Reuse the closed history prefix and
    // rebuild only the boundary turn and the latest page on snapshots. Deltas
    // never run this projection; they touch just the part's live text buffer.
    pub(super) fn project(&mut self, all: bool) {
        self.version += 1;
        if all {
            self.prefix = (0, 0)
        }
        let (base, keep) = self.prefix;
        self.display.truncate(keep);
        self.prompts
            .truncate(self.prompts.partition_point(|&i| i < base));
        let blocks: Vec<_> = self.history[base..].iter().chain(&self.rows).collect();
        let mut i = 0;
        let needle = self
            .find
            .as_ref()
            .map(|v| v.field.text.to_lowercase())
            .filter(|v| !v.is_empty());
        while i < blocks.len() {
            let start = i;
            if start + base <= self.history.len() {
                self.prefix = (start + base, self.display.len())
            }
            let (time, user) = if let Kind::User(ms, _) = blocks[i].kind {
                self.prompts.push(base + i);
                self.display.push(Display::Part(base + i, false));
                i += 1;
                (ms, true)
            } else {
                (0, false)
            };
            let mut end = i;
            let mut finish = None;
            let mut stopped = false;
            while end < blocks.len() && !matches!(blocks[end].kind, Kind::User(..)) {
                if let Kind::End(at, stop) = blocks[end].kind {
                    finish = Some(at);
                    stopped = stop
                }
                end += 1;
            }
            let latest = end == blocks.len();
            let live = latest && self.active;
            let answer = (i..end)
                .rev()
                .find(|n| matches!(blocks[*n].kind, Kind::Reply(_)) || live && work(blocks[*n]))
                .filter(|n| !work(blocks[*n]));
            let key = format!("turn:{}", blocks[start].key);
            let hit = |slice: &[&Block]| {
                needle.as_ref().is_some_and(|q| {
                    slice.iter().any(|b| {
                        matches!(b.kind, Kind::Reply(_)) && b.body.to_lowercase().contains(q)
                    })
                })
            };
            let open = self.overrides.get(&key).copied().unwrap_or(latest) || hit(&blocks[i..end]);
            let mut header = false;
            while i < end {
                let b = blocks[i];
                let member = work(b) || matches!(b.kind, Kind::Reply(_)) && Some(i) != answer;
                if member && !header {
                    self.display.push(Display::Turn {
                        key: key.clone(),
                        start: time,
                        end: finish,
                        live,
                        stopped,
                        open,
                    });
                    header = true
                }
                if member && !open || matches!(b.kind, Kind::End(..)) {
                    i += 1;
                    continue;
                }
                if !work(b) {
                    self.display
                        .push(Display::Part(base + i, !live && Some(i) == answer));
                    i += 1;
                    continue;
                }
                let first = i;
                while i < end && (work(blocks[i]) || matches!(blocks[i].kind, Kind::End(..))) {
                    i += 1
                }
                let key = format!("activity:{}", b.key);
                let slice = &blocks[first..i];
                let expanded = self.expanded.contains(&key) || hit(slice);
                self.display.push(summary(slice, key));
                if expanded {
                    for (offset, part) in slice.iter().enumerate() {
                        if work(part) {
                            self.display
                                .push(Display::Part(base + first + offset, false))
                        }
                    }
                }
            }
            debug_assert!(i > start || user)
        }
        if let Some(f) = &mut self.find {
            f.matches.clear();
            f.ranges.clear();
            if let Some(q) = needle {
                for d in &self.display {
                    if let Display::Part(i, _) = d {
                        let b = if *i < self.history.len() {
                            &self.history[*i]
                        } else {
                            &self.rows[*i - self.history.len()]
                        };
                        if !matches!(b.kind, Kind::User(..) | Kind::Reply(_)) {
                            continue;
                        }
                        let hits = if matches!(b.kind, Kind::User(..)) {
                            let mut hits = vec![];
                            let lower = b.body.to_lowercase();
                            if lower.len() == b.body.len() {
                                for (start, _) in lower.match_indices(&q) {
                                    hits.push(std::iter::once(start..start + q.len()).collect())
                                }
                            } else {
                                hits = Markdown::find(&b.body, &q, rune_kit::Case::Insensitive)
                            }
                            hits
                        } else if let Kind::Reply(layout) = &b.kind
                            && let Some(nested) = &layout.nested
                        {
                            Markdown::find_with_transform(
                                &b.body,
                                &q,
                                rune_kit::Case::Insensitive,
                                rune_kit::markdown::Dialect::new(),
                                &nested.transform(),
                            )
                        } else {
                            Markdown::find(&b.body, &q, rune_kit::Case::Insensitive)
                        };
                        if hits.is_empty() {
                            continue;
                        }
                        let first = f.matches.len();
                        f.matches.extend(std::iter::repeat_n(*i, hits.len()));
                        f.ranges.insert(b.key.clone(), (first, hits));
                    }
                }
            }
            f.current = f.current.min(f.matches.len().saturating_sub(1))
        }
    }
}
fn pre(t: Theme, key: String, value: &str) -> El {
    col()
        .key(key)
        .w_full()
        .max_h(320.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            text(value.to_owned())
                .font(TextStyle::new(12., 400.).lh(19.2).mono())
                .wrap_anywhere()
                .w_full()
                .selectable(true)
                .color(t.ink),
        )
}
pub(super) fn detail(t: Theme, b: &Block, body: &str, expanded: bool, scope: Scope) -> El {
    let key = b.key.clone();
    let trigger = t
        .button(&format!("fold-{key}"), "Show details")
        .px(2.)
        .w_full()
        .on_press(move |s: &mut State| scope.get_mut(s).toggle(&key));
    let mut out = col().w_full().pl(20.);
    if let Kind::Shell(command, truncated) = &b.kind {
        let mut shell = col().w_full().child(
            trigger
                .h(32.)
                .child(symbol(&glyph::CommandLine, 14., t.secondary))
                .child(
                    label(command, 12., 400., t.ink)
                        .font(TextStyle::new(12., 400.).mono())
                        .shrink(),
                ),
        );
        if expanded {
            shell = shell.child(
                pre(t, format!("shell-{}", b.key), body)
                    .fill(t.hover)
                    .padding(12.)
                    .radius(8.),
            );
            if *truncated {
                shell = shell.child(label("Output truncated by OpenCode.", 12., 400., t.muted))
            }
        }
        return shell;
    }
    if let Kind::Tool(tool) = &b.kind {
        if tool.name == "skill" {
            let verb = match tool.status.as_str() {
                "completed" => "Used skill",
                "error" => "Failed to load skill",
                _ => "Loading skill",
            };
            out = out.child(
                row()
                    .h(32.)
                    .center_y()
                    .gap(6.)
                    .child(symbol(&glyph::Layers01, 14., t.accent))
                    .child(label(&format!("{verb}: {}", tool.target), 12., 450., t.ink)),
            );
            if let Some(e) = &tool.error {
                out = out.child(label(e, 12., 400., t.error).wrap())
            }
            return out;
        }
        let (title, svg) = match tool.class() {
            0 => ("Read", &glyph::File01),
            1 => (tool.name.as_str(), &glyph::Search01),
            2 => ("Run", &glyph::CommandLine),
            3 => (tool.name.as_str(), &glyph::FileEdit),
            4 => ("Question", &glyph::BubbleChatQuestion),
            _ => (&*tool.name, &glyph::Bot),
        };
        let failed = tool.status == "error";
        out = out.child(
            trigger
                .h(32.)
                .child(symbol(svg, 14., t.secondary))
                .child(label(title, 12., 400., t.secondary))
                .child(
                    label(&tool.target, 11., 400., t.muted)
                        .font(TextStyle::new(11., 400.).mono())
                        .w(0.)
                        .grow(1.),
                )
                .child(if matches!(tool.status.as_str(), "running" | "streaming") {
                    label(
                        if tool.status == "running" {
                            "Running…"
                        } else {
                            "Preparing…"
                        },
                        12.,
                        400.,
                        t.muted,
                    )
                } else {
                    symbol(
                        if failed {
                            &glyph::Cancel01
                        } else {
                            &glyph::CheckmarkCircle02
                        },
                        14.,
                        if failed { t.error } else { t.muted },
                    )
                }),
        );
        if expanded {
            let (input, output) = body.split_at(tool.input_end);
            let mut content = col()
                .w_full()
                .px(12.)
                .py(10.)
                .gap(10.)
                .radius(8.)
                .fill(t.hover)
                .child(label("Input", 11., 400., t.muted))
                .child(pre(t, format!("input-{}", b.key), input));
            if let Some(e) = &tool.error {
                content = content.child(
                    text(e.split_whitespace().collect::<Vec<_>>().join(" "))
                        .font(TextStyle::new(12., 400.).lh(18.))
                        .color(t.error)
                        .w_full()
                        .wrap_anywhere()
                        .selectable(true),
                )
            }
            for (i, (path, patch)) in tool.changes.iter().enumerate() {
                content =
                    content.child(patch.inline(format!("patch-{}-{i}", b.key), path.clone(), t))
            }
            if let Some(id) = &tool.child {
                let id = id.clone();
                content = content.child(
                    t.button("read-subagent", "Open subagent")
                        .child(symbol(&glyph::Bot, 14., t.secondary))
                        .child(label("Open subagent", 12., 500., t.ink))
                        .on_press(move |s: &mut State| {
                            s.show(crate::workbench::Page::Children(Some(id.clone())))
                        }),
                )
            }
            if !output.is_empty() {
                content = content.child(pre(
                    t,
                    format!("output-{}", b.key),
                    output.trim_start_matches('\n'),
                ))
            }
            if let Some(note) = &tool.notice {
                content = content.child(label(note, 12., 400., t.muted).wrap())
            }
            out = out.child(col().w_full().pl(22.).pr(8.).pt(4.).pb(12.).child(content))
        }
    } else {
        let mut thought = text(if body.is_empty() {
            "Thinking…".into()
        } else {
            body.to_owned()
        })
        .font(TextStyle::new(12., 400.).lh(19.))
        .color(t.muted)
        .w_full()
        .wrap_anywhere();
        if !expanded {
            thought = thought.max_lines(2)
        }
        out = out.child(trigger.py(5.).child(thought))
    }
    out
}
#[derive(Default)]
pub(super) struct Find {
    field: TextEdit,
    matches: Vec<usize>,
    pub current: usize,
    ranges: HashMap<String, (usize, Hits)>,
}
type Hits = Vec<Vec<std::ops::Range<usize>>>;
impl Find {
    pub fn highlights(&self, b: &Block) -> Vec<(Vec<std::ops::Range<usize>>, bool)> {
        self.ranges
            .get(&b.key)
            .map(|(first, hits)| {
                hits.iter()
                    .enumerate()
                    .map(|(i, h)| (h.clone(), first + i == self.current))
                    .collect()
            })
            .unwrap_or_default()
    }
    pub(super) fn view(&self, t: Theme, width: f32, scope: Scope) -> El {
        row()
            .absolute((width - 340.).max(0.), 9.)
            .on_escape(|s: &mut State, _| s.close_find())
            .w(width.min(340.))
            .h(38.)
            .center_y()
            .gap(4.)
            .px(7.)
            .radius(9.)
            .fill(t.elevated)
            .border(1., t.border)
            .shadow(2., 10., t.shadow)
            .child(
                text_input(&self.field, TextStyle::new(13., 400.))
                    .key("find")
                    .label("Find in thread")
                    .placeholder("Find in thread", t.muted)
                    .color(t.ink)
                    .w(0.)
                    .grow(1.)
                    .on_edit(move |s: &mut State| {
                        &mut scope.get_mut(s).find.as_mut().unwrap().field
                    })
                    .on_input_change(move |s: &mut State, tx| {
                        scope.get_mut(s).project(true);
                        s.find_step(scope, 0, tx)
                    })
                    .on_submit(move |s: &mut State, tx| s.find_step(scope, 1, tx)),
            )
            .child(label(
                &format!(
                    "{} / {}",
                    if self.matches.is_empty() {
                        0
                    } else {
                        1 + self.current
                    },
                    self.matches.len()
                ),
                12.,
                400.,
                t.muted,
            ))
            .child(
                t.icon("previous", "Previous match", &glyph::ArrowLeft02)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.find_step(scope, -1, tx)),
            )
            .child(
                t.icon("next", "Next match", &glyph::ArrowRight02)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.find_step(scope, 1, tx)),
            )
            .child(
                t.icon("close-find", "Close find", &glyph::Cancel01)
                    .on_press(|s: &mut State| s.close_find()),
            )
    }
}
impl State {
    pub fn open_find(&mut self, tx: &mut Tx) {
        let scope = if self.panel.side_active()
            && self.children.id().is_some()
            && (self.panel.expanded()
                || tx.focused().and_then(|key| key.strip_prefix("draft-"))
                    != Some(&self.drafts.key))
        {
            Scope::Child
        } else {
            Scope::Main
        };
        if scope.get(self).find.is_none() {
            self.close_find();
            scope.get_mut(self).find = Some(Default::default());
        }
        tx.focus_when_shown("find", false)
    }
    pub fn finding(&self) -> bool {
        self.chat.find.is_some() || self.children.chat.find.is_some()
    }
    pub fn close_find(&mut self) {
        for c in [&mut self.chat, &mut self.children.chat] {
            if c.find.take().is_some() {
                c.project(true)
            }
        }
    }
    fn find_step(&mut self, scope: Scope, step: isize, tx: &mut Tx) {
        if let Some(f) = &mut scope.get_mut(self).find
            && !f.matches.is_empty()
        {
            f.current = (f.current as isize + step).rem_euclid(f.matches.len() as isize) as usize;
            let i = f.matches[f.current];
            if let Some(b) = scope.get(self).block(i) {
                tx.scroll_center_in(format!("timeline-{}", scope.id(self)), b.key.clone())
            }
        }
    }
}
pub(super) fn session_id(url: &str) -> Option<&str> {
    url.strip_prefix("opencodex://session/")
        .map(|v| v.strip_suffix('/').unwrap_or(v))
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 128
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}
impl State {
    pub fn session_link(&mut self, url: &str) -> bool {
        let Some(id) = session_id(url) else {
            return false;
        };
        if self.api.is_none() {
            self.pending_link = Some(url.to_owned());
            return true;
        }
        let path = format!("/sessions/{id}");
        self.latest(
            |s| &s.link_read,
            move |api| api.get::<Value>(&path, &[]),
            |s, r| {
                let result = r.and_then(|v| {
                    let parent = v["parentID"].as_str().map(str::to_owned);
                    let t = composer::thread_info(v)?;
                    Ok((s.sidebar.thread_folder(&t), parent, t))
                });
                match result {
                    Ok((i, parent, t)) => {
                        if let Some(parent) = parent {
                            if parent == s.drafts.key {
                                s.show(crate::workbench::Page::Children(Some(t.id)));
                                return;
                            }
                            s.open(i, t);
                            s.child_reader = true;
                            return;
                        }
                        s.open(i, t);
                        s.refresh_threads()
                    }
                    Err(e) => s.chat.failure = Some(e),
                }
            },
        );
        true
    }
}
pub(super) fn link(s: &mut State, url: &str, tx: &mut Tx) {
    if s.session_link(url) {
        return;
    }
    if let Some(id) = super::cards::id(url) {
        return s.show(crate::workbench::Page::Canvas(id.into(), "Canvas".into()));
    }
    if url.starts_with("canvas:") {
        return;
    }
    if !tx.mods().cmd && !tx.mods().ctrl && crate::browser::local(url) {
        return s.browse(url);
    }
    if let Some(file) = s
        .directory()
        .and_then(|dir| crate::browser::html_link(dir, url))
    {
        return s.browse(&file);
    }
    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
        if !s.headless
            && let Err(e) = tx.open_url(url)
        {
            s.chat.failure = Some(e.to_string())
        }
    } else if !url.starts_with('#')
        && let Some(dir) = s.directory()
        && let Some(path) = super::images::document_link(dir, std::path::Path::new(dir), url)
    {
        s.linked_document(path, true)
    }
}
