use super::*;
use std::time::{Duration, Instant};
const COMMANDS: [(&str, &str); 9] = [
    (
        "undo",
        "Stage undo of the last turn; apply when you next send",
    ),
    ("redo", "Cancel staged undo and restore the conversation"),
    (
        "side",
        "Ask in a side chat without interrupting · /side question",
    ),
    ("fork", "Fork this conversation into a new thread"),
    ("new", "Start a new thread in this project"),
    ("compact", "Summarize the conversation to free context"),
    (
        "rename",
        "Rename this thread · /rename New title, or alone for a new AI title",
    ),
    (
        "export",
        "Download this conversation as Markdown · /export json",
    ),
    ("agent", "Choose the primary agent for the next prompt"),
];
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Mention {
    kind: String,
    id: String,
    name: String,
    note: String,
}
impl Mention {
    pub(super) fn restored(message: &Value) -> Vec<Self> {
        let files = message["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| (false, v));
        let skills = message["skills"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| (true, v));
        files
            .chain(skills)
            .filter_map(|(skill, v)| {
                let name = v["mention"]["text"].as_str()?.strip_prefix('@')?;
                let (kind, id) = if skill {
                    ("skill", v["id"].as_str()?)
                } else if v["source"]["type"] == "uri" {
                    ("file", name)
                } else {
                    let description = v["description"].as_str()?;
                    let (_, id) = description.strip_suffix(')')?.rsplit_once('(')?;
                    (
                        if description.starts_with("Canvas \"") {
                            "canvas"
                        } else {
                            "chat"
                        },
                        id,
                    )
                };
                Some(Self {
                    kind: kind.into(),
                    id: id.into(),
                    name: name.into(),
                    note: String::new(),
                })
            })
            .collect()
    }
}
#[derive(Default)]
pub(super) struct Suggestions {
    pub(super) pane: Pane,
    catalog: Vec<Mention>,
    skills: bool,
    commands: bool,
    chats: bool,
    canvases: bool,
    loaded_at: Option<Instant>,
    files: Vec<Mention>,
    trigger: Option<(usize, usize, char, String)>,
    visible: Vec<Mention>,
    selected: usize,
    version: u64,
    loading: bool,
    error: Option<String>,
    searching: bool,
    file_due: Option<Instant>,
}
fn slash(text: &str) -> Option<(&str, &str)> {
    let s = text.trim().strip_prefix('/')?;
    let (name, rest) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
    (!name.is_empty() && !name.contains('/')).then_some((name, rest.trim_start()))
}
fn token(edit: &TextEdit) -> Option<(usize, usize, char, String)> {
    if edit.focus != edit.anchor {
        return None;
    }
    let before = edit.text.get(..edit.focus)?;
    if edit.text.starts_with('/')
        && !edit.text.contains(char::is_whitespace)
        && !edit.text[1..].contains('/')
    {
        return Some((0, edit.text.len(), '/', edit.text[1..].to_lowercase()));
    }
    let mut units = 0;
    for (i, ch) in before.char_indices().rev() {
        units += ch.len_utf16();
        if units > 128 || ch.is_whitespace() {
            break;
        }
        if ch == '@' {
            return boundary(&before[..i])
                .then(|| (i, edit.focus, ch, before[i + 1..].to_lowercase()));
        }
    }
    None
}
fn boundary(before: &str) -> bool {
    before
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || "([{\"'`".contains(c))
}
fn mentions<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    text.match_indices(word).filter_map(move |(i, _)| {
        (boundary(&text[..i])
            && text[i + word.len()..]
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || ")]}\"'`,.;:!?".contains(c)))
        .then_some(i)
    })
}
impl Draft {
    // Keep ranges on the draft. Streaming frames only paint them, never
    // rescan the draft text. An edited-away token loses its attachment.
    pub(super) fn refresh_mentions(&mut self) {
        let ranges = &mut self.mention_ranges;
        ranges.clear();
        self.mentions.retain(|item| {
            let word = format!("@{}", item.name);
            let mut matches = mentions(&self.editor.text, &word).peekable();
            if matches.peek().is_none() {
                return false;
            }
            ranges.extend(
                matches
                    .take(2048 - ranges.len())
                    .map(|i| (i, i + word.len())),
            );
            true
        });
        ranges.sort_unstable_by_key(|&(i, _)| i);
        let mut end = 0;
        ranges.retain(|&(i, j)| {
            if i < end {
                return false;
            }
            end = j;
            true
        });
    }
    fn clear_command(&mut self) {
        self.editor = Default::default();
        self.mentions.clear();
        self.mention_ranges.clear();
        self.error = None;
        self.revision += 1;
    }
}
pub(crate) fn marks(ranges: &[(usize, usize)], t: Theme) -> Vec<rune::Span> {
    ranges
        .iter()
        .map(|&(a, b)| rune::Span::new(a, b).bg(t.selected, 2.))
        .collect()
}
fn catalog(api: &crate::Api, dir: &str, kind: &str) -> crate::Result<Vec<Mention>> {
    let mut out = vec![];
    let path = if kind == "skill" {
        "/workspace/skills"
    } else {
        "/commands"
    };
    let items: Vec<Value> = api.get(path, &[("directory", dir)])?;
    for v in items {
        let Some(name) = v["name"].as_str() else {
            continue;
        };
        out.push(Mention {
            kind: kind.into(),
            id: v["id"].as_str().unwrap_or(name).into(),
            name: name.into(),
            note: v["description"]
                .as_str()
                .unwrap_or(if kind == "skill" {
                    "Use skill"
                } else {
                    "Run command"
                })
                .into(),
        })
    }
    Ok(out)
}
impl Capture {
    // Resolve on the worker at admission, even for a pasted or restored
    // command that never opened the menu. Do so before creating a session.
    pub(super) fn resolve(&mut self, api: &crate::Api) -> crate::Result<()> {
        let Some(dir) = self.command_directory.take() else {
            return Ok(());
        };
        let name = self.input["command"].as_str().ok_or("Missing command")?;
        if let Some(skill) = catalog(api, &dir, "skill")?
            .into_iter()
            .find(|c| c.name == name)
        {
            self.input.as_object_mut().unwrap().remove("command");
            self.input["skill"] = Value::String(skill.id);
        } else if !catalog(api, &dir, "command")?
            .iter()
            .any(|c| c.name == name)
        {
            return Err(format!(
                "Unknown command /{name}. Type / to see available commands."
            ));
        }
        Ok(())
    }
}
fn references(api: &crate::Api, current: &str, kind: &str) -> crate::Result<Vec<Mention>> {
    let results: Value = if kind == "chat" {
        api.get("/session-search", &[("search", "")])?
    } else {
        api.get("/canvases", &[])?
    };
    let items = if kind == "chat" {
        &results["sessions"]
    } else {
        &results
    };
    let mut out = vec![];
    for item in items.as_array().ok_or("Missing mention results")? {
        let (Some(id), Some(title)) = (item["id"].as_str(), item["title"].as_str()) else {
            continue;
        };
        if id != current {
            out.push(Mention {
                kind: kind.into(),
                id: id.into(),
                name: title.into(),
                note: if kind == "canvas" {
                    if item["sessionID"] == current {
                        "Canvas · this chat"
                    } else {
                        "Canvas"
                    }
                } else {
                    item["directory"]
                        .as_str()
                        .unwrap_or_default()
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or_default()
                }
                .into(),
            })
        }
    }
    Ok(out)
}
impl Suggestions {
    pub fn hide(&mut self) {
        self.file_due = None;
        self.searching = false;
        self.visible.clear();
        self.trigger = None;
        self.selected = 0;
        self.version += 1
    }
    fn filter(&mut self) {
        self.version += 1;
        self.visible.clear();
        self.selected = 0;
        let Some((_, _, prefix, q)) = &self.trigger else {
            return;
        };
        if *prefix == '@' {
            for starts in [true, false] {
                self.visible.extend(
                    self.catalog
                        .iter()
                        .filter(|item| {
                            if item.kind != "skill" {
                                return false;
                            }
                            let name = item.name.to_lowercase();
                            name.starts_with(q) == starts
                                && (starts
                                    || name.contains(q)
                                    || item.id.to_lowercase().contains(q))
                        })
                        .take(5 - self.visible.len())
                        .cloned(),
                );
            }
            for (kind, limit) in [("canvas", 4), ("file", 6), ("chat", 5)] {
                let source = if kind == "file" {
                    &self.files
                } else {
                    &self.catalog
                };
                self.visible.extend(
                    source
                        .iter()
                        .filter(|item| {
                            item.kind == kind
                                && (kind == "file" || item.name.to_lowercase().contains(q))
                        })
                        .take(limit)
                        .cloned(),
                )
            }
            return;
        }
        let mut ranked: [Vec<Mention>; 4] = Default::default();
        let mut add = |name: &str, note: &str, item: Option<&Mention>| {
            let lower = name.to_lowercase();
            let rank = if lower == *q {
                0
            } else if lower.starts_with(q) {
                1
            } else if lower.contains(q) {
                2
            } else if note.to_lowercase().contains(q) {
                3
            } else {
                return;
            };
            if ranked[rank].len() < 50 {
                ranked[rank].push(item.cloned().unwrap_or_else(|| Mention {
                    kind: "local".into(),
                    name: name.into(),
                    id: name.into(),
                    note: note.into(),
                }));
            }
        };
        for (name, note) in COMMANDS {
            if self.pane == Pane::Main || matches!(name, "undo" | "redo" | "compact") {
                add(name, note, None)
            }
        }
        let mut seen: std::collections::HashSet<_> = COMMANDS.iter().map(|v| v.0).collect();
        for kind in ["skill", "command"] {
            for item in &self.catalog {
                if item.kind == kind && seen.insert(&item.name) {
                    add(&item.name, &item.note, Some(item))
                }
            }
        }
        self.visible.extend(ranked.into_iter().flatten().take(50))
    }
}
impl State {
    pub fn reset_commands(&mut self) {
        self.drafts.lookup.cancel();
        self.drafts.suggestions = Default::default()
    }
    pub(super) fn suggesting(&self) -> bool {
        self.drafts.suggestions.trigger.is_some()
    }
    pub(super) fn input_changed(&mut self, pane: Pane, tx: &mut Tx) {
        let draft = pane.edit(self);
        draft.revision += 1;
        draft.error = None;
        draft.refresh_mentions();
        tx.follow_edge();
        self.drafts.menu = None;
        self.suggest_at_caret(pane, tx)
    }
    pub(super) fn suggest_at_caret(&mut self, pane: Pane, tx: &mut Tx) {
        let input = token(&pane.draft(self).editor);
        let suggestions = &mut self.drafts.suggestions;
        if pane != suggestions.pane
            || (suggestions.trigger.is_none()
                && suggestions
                    .loaded_at
                    .is_some_and(|at| at.elapsed() >= Duration::from_secs(30)))
        {
            self.drafts.lookup.cancel();
            *suggestions = Suggestions {
                pane,
                ..Default::default()
            };
        }
        if input == suggestions.trigger {
            return;
        }
        suggestions.error = None;
        suggestions.searching = false;
        suggestions.file_due = None;
        suggestions.files.clear();
        suggestions.trigger = input;
        suggestions.filter();
        let Some((_, _, prefix, q)) = suggestions.trigger.clone() else {
            return;
        };
        if suggestions.loading {
            return;
        }
        if !suggestions.skills
            || (if prefix == '@' {
                !suggestions.chats || !suggestions.canvases
            } else {
                !suggestions.commands
            })
        {
            self.load_suggestions(prefix);
        } else if prefix == '@' {
            self.schedule_files(q, tx);
        }
    }
    fn load_suggestions(&mut self, prefix: char) {
        let menu = &mut self.drafts.suggestions;
        let pane = menu.pane;
        let skills = !menu.skills;
        let commands = prefix == '/' && !menu.commands;
        let chats = prefix == '@' && !menu.chats;
        let canvases = prefix == '@' && !menu.canvases;
        menu.loaded_at.get_or_insert_with(Instant::now);
        menu.loading = true;
        menu.error = None;
        let current = pane.key(self).to_owned();
        let dir = self.directory().unwrap_or_default().to_owned();
        self.latest(
            |s| &s.drafts.lookup,
            move |api| {
                Ok([
                    skills.then(|| catalog(api, &dir, "skill")),
                    commands.then(|| catalog(api, &dir, "command")),
                    chats.then(|| references(api, &current, "chat")),
                    canvases.then(|| references(api, &current, "canvas")),
                ])
            },
            move |s, r| {
                let suggestions = &mut s.drafts.suggestions;
                suggestions.loading = false;
                let Ok(parts) = r else { return };
                for (part, loaded) in parts.into_iter().zip([
                    &mut suggestions.skills,
                    &mut suggestions.commands,
                    &mut suggestions.chats,
                    &mut suggestions.canvases,
                ]) {
                    match part {
                        Some(Err(e)) => suggestions.error = Some(e),
                        Some(Ok(items)) => {
                            *loaded = true;
                            suggestions.catalog.extend(items)
                        }
                        None => {}
                    }
                }
                suggestions.filter();
                if let Some((_, _, active, query)) = suggestions.trigger.clone() {
                    if prefix != active {
                        s.load_suggestions(active)
                    } else if active == '@' {
                        s.search_files(query)
                    }
                }
            },
        );
    }
    fn schedule_files(&mut self, q: String, tx: &mut Tx) {
        if q.is_empty() {
            return;
        }
        if self.headless {
            return self.search_files(q);
        }
        let wait = Duration::from_millis(80);
        self.drafts.suggestions.file_due = Some(Instant::now() + wait);
        tx.wake_after(wait);
    }
    pub fn poll_suggestions(&mut self, tx: &mut Tx) -> bool {
        let menu = &mut self.drafts.suggestions;
        let Some(due) = menu.file_due else {
            return false;
        };
        let wait = due.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            tx.wake_after(wait);
            return false;
        }
        menu.file_due = None;
        if let Some((_, _, '@', q)) = menu.trigger.clone() {
            self.search_files(q);
            return true;
        }
        false
    }
    fn search_files(&mut self, q: String) {
        if q.is_empty() {
            return;
        }
        let dir = self.directory().unwrap_or_default().to_owned();
        let expected = q.clone();
        self.drafts.suggestions.searching = true;
        self.latest(
            |s| &s.drafts.lookup,
            move |api| {
                let files: Vec<Value> =
                    api.get("/workspace/files", &[("directory", &dir), ("query", &q)])?;
                Ok(files
                    .iter()
                    .filter_map(|v| {
                        let path = v["path"].as_str()?;
                        Some(Mention {
                            kind: "file".into(),
                            name: path.into(),
                            id: path.into(),
                            note: path.rsplit_once('/').map_or("", |(dir, _)| dir).into(),
                        })
                    })
                    .take(6)
                    .collect())
            },
            move |s, r| {
                let menu = &mut s.drafts.suggestions;
                if !matches!(&menu.trigger,Some((_,_,'@',q)) if q==&expected) {
                    return;
                }
                menu.searching = false;
                match r {
                    Ok(items) => {
                        menu.files = items;
                        menu.filter()
                    }
                    Err(e) => menu.error = Some(e),
                }
            },
        )
    }
    fn choose(&mut self, i: usize, tx: &mut Tx) {
        let menu = &mut self.drafts.suggestions;
        let Some(entry) = menu.visible.get(i).cloned() else {
            return;
        };
        let pane = menu.pane;
        menu.hide();
        let d = pane.edit(self);
        let Some((start, end, prefix, _)) = token(&d.editor) else {
            return;
        };
        if prefix == '@' {
            let other = || d.mentions.iter().filter(|m| m.name != entry.name);
            if other().count() >= 32
                || matches!(entry.kind.as_str(), "chat" | "canvas")
                    && other()
                        .filter(|m| matches!(m.kind.as_str(), "chat" | "canvas"))
                        .count()
                        >= 8
            {
                d.error =
                    Some("Use at most 32 mentions, including up to 8 chats and canvases.".into());
                return;
            }
        }
        if prefix == '/' && entry.kind == "local" && entry.name == "agent" {
            d.editor.set_selection(start, end);
            d.editor.insert("");
            d.revision += 1;
            self.open_agents();
            return;
        }
        let end = end + usize::from(d.editor.text[end..].starts_with(' '));
        d.editor.set_selection(start, end);
        d.editor.insert(&format!("{prefix}{} ", entry.name));
        if prefix == '@' {
            d.mentions.retain(|m| m.name != entry.name);
            d.mentions.push(entry)
        }
        d.refresh_mentions();
        d.revision += 1;
        tx.focus(format!("draft-{}", pane.key(self)), false)
    }
    pub(super) fn suggest_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        let m = &mut self.drafts.suggestions;
        let n = m.visible.len();
        if m.trigger.is_some() && e.key == rune::Key::Escape {
            m.hide();
            return true;
        }
        if n == 0 || e.mods.cmd || e.mods.shift {
            return false;
        }
        match e.key {
            rune::Key::Up => m.selected = (m.selected + n - 1) % n,
            rune::Key::Down => m.selected = (m.selected + 1) % n,
            rune::Key::Tab | rune::Key::Enter => {
                let i = m.selected;
                self.choose(i, tx);
                return true;
            }
            _ => return false,
        }
        tx.scroll_into_view_in("suggestions", format!("suggest-{}", m.selected));
        true
    }
    pub(super) fn prompt_body(&self, pane: Pane) -> Value {
        let d = pane.draft(self);
        let mut text = &*d.editor.text;
        let mut out = json!({});
        if let Some((name, args)) = slash(text) {
            out["command"] = json!(name);
            text = args;
        }
        super::review::encode(&mut out, text, &d.comments);
        Self::add_mentions(d, text, &mut out);
        out
    }
    fn add_mentions(d: &Draft, text: &str, out: &mut Value) {
        let mut mentions = vec![];
        let mut taken = std::collections::HashSet::new();
        for item in &d.mentions {
            let word = format!("@{}", item.name);
            let Some(start) = self::mentions(text, &word).find(|at| !taken.contains(at)) else {
                continue;
            };
            taken.insert(start);
            let offset = text[..start].encode_utf16().count();
            let mut m = json!({"type":item.kind,"mention":{"start":offset,"end":offset+word.encode_utf16().count(),"text":word}});
            m[if item.kind == "file" { "path" } else { "id" }] = json!(item.id);
            mentions.push(m)
        }
        if !mentions.is_empty() {
            out["mentions"] = json!(mentions)
        }
    }
    pub(super) fn side_command(&mut self) -> bool {
        let d = Pane::Side.draft(self);
        let Some((name, args)) = slash(&d.editor.text) else {
            return false;
        };
        if !COMMANDS.iter().any(|(n, _)| *n == name) {
            return false;
        }
        let error = if !matches!(name, "undo" | "redo" | "compact") {
            format!("/{name} isn’t available in side chats. Use it in the main chat.")
        } else if !args.trim().is_empty() {
            format!("/{name} does not take arguments.")
        } else if name != "compact" {
            self.rewind_pane(Pane::Side, name == "undo", true);
            return true;
        } else if !d.files.is_empty() || !d.comments.is_empty() {
            "Send or remove attached context before running a thread action.".into()
        } else {
            let revision = d.revision;
            let key = Pane::Side.key(self).to_owned();
            let path = format!("/sessions/{key}/action");
            Pane::Side.edit(self).sending = true;
            self.request(
                move |api| api.post(&path, json!({"action":"compact"})),
                move |s, r| {
                    let Some(d) = s.drafts.existing(&key) else {
                        return;
                    };
                    d.sending = false;
                    match r {
                        Err(e) => d.error = Some(e),
                        Ok(_) if revision == d.revision => {
                            d.clear_command();
                            s.store.dirty = true
                        }
                        _ => {}
                    }
                    if s.children.id() == Some(&key) {
                        s.load_children(false)
                    }
                },
            );
            return true;
        };
        Pane::Side.edit(self).error = Some(error);
        true
    }
    pub(super) fn local_command(&mut self, tx: &mut Tx) -> bool {
        let Some((name, args)) = slash(&self.drafts.current.editor.text) else {
            return false;
        };
        let name = name.to_owned();
        let args = args.trim().to_owned();
        if !COMMANDS.iter().any(|(n, _)| *n == name) {
            return false;
        }
        self.drafts.suggestions.hide();
        if name == "agent" {
            let selected = self.chat.catalog.agents.iter().position(|a| {
                a.id.eq_ignore_ascii_case(&args) || a.name.eq_ignore_ascii_case(&args)
            });
            if !args.is_empty() && selected.is_none() {
                self.drafts.current.error = Some(format!("Unknown primary agent: {args}"));
                return true;
            }
            self.drafts.current.clear_command();
            if let Some(i) = selected {
                self.pick_agent(i, tx)
            } else {
                self.open_agents()
            }
            return true;
        }
        if self.thread.is_none() && name != "new" {
            self.drafts.current.error = Some("Open a thread to use this command.".into());
            return true;
        }
        if !args.is_empty() && !matches!(name.as_str(), "rename" | "side" | "export") {
            self.drafts.current.error = Some(format!("/{name} takes no arguments."));
            return true;
        }
        if matches!(name.as_str(), "undo" | "redo") {
            self.rewind(name == "undo", true);
            return true;
        }
        if !self.drafts.current.files.is_empty() || !self.drafts.current.comments.is_empty() {
            self.drafts.current.error = Some(
                if name == "side" {
                    "Send or remove attached context before starting a side chat."
                } else {
                    "Send or remove attached context before running a thread action."
                }
                .into(),
            );
            return true;
        }
        let action = match name.as_str() {
            "new" => {
                self.drafts.current.clear_command();
                self.new_thread(self.project);
                return true;
            }
            "export" => {
                self.export_thread(
                    if args.eq_ignore_ascii_case("json") {
                        "json"
                    } else {
                        "markdown"
                    },
                    tx,
                );
                self.drafts.current.clear_command();
                return true;
            }
            "side" => json!({}),
            "rename" if args.is_empty() => json!({"action":"regenerate-title"}),
            "rename" => json!({"action":"rename","title":args}),
            _ => json!({"action":name}),
        };
        let key = self.drafts.key.clone();
        let revision = self.drafts.current.revision;
        let question = (name == "side" && !args.is_empty()).then(|| {
            let mut input = json!({"text":args});
            Self::add_mentions(&self.drafts.current, &args, &mut input);
            input
        });
        let path = format!(
            "/sessions/{key}/{}",
            if name == "side" {
                "side-chats"
            } else {
                "action"
            }
        );
        self.drafts.current.sending = true;
        self.request(
            move |api| {
                let result = api.post(&path, action)?;
                if let Some(input) = question {
                    let id = result["id"].as_str().ok_or("Missing side chat ID")?;
                    if let Err(e) = api.post(&format!("/sessions/{id}/prompt"), input) {
                        let _ = api.delete(&format!("{path}/{id}"));
                        return Err(e);
                    }
                }
                Ok(result)
            },
            move |s, r| {
                let Some(d) = s.drafts.existing(&key) else {
                    return;
                };
                d.sending = false;
                let v = match r {
                    Ok(v) => v,
                    Err(e) => {
                        d.send_failed(e, Pane::Main);
                        return;
                    }
                };
                if revision == d.revision {
                    d.clear_command()
                }
                s.store.dirty = true;
                if s.drafts.key != key {
                    return;
                }
                if matches!(name.as_str(), "fork" | "side") {
                    match thread_info(v) {
                        Ok(t) if name == "side" => s.side(t),
                        Ok(t) => {
                            s.sidebar.upsert(s.project, t.clone());
                            s.open(s.project, t)
                        }
                        Err(e) => s.drafts.current.error = Some(e),
                    }
                } else {
                    s.refresh();
                    s.refresh_threads()
                }
            },
        );
        true
    }
}
pub(super) fn view(s: &State, t: Theme, width: f32) -> El {
    let menu = &s.drafts.suggestions;
    let prefix = menu.trigger.as_ref().unwrap().2;
    let commands = prefix == '/';
    let note = if menu.loading && commands {
        Some("Loading project commands…")
    } else if menu.visible.is_empty() && menu.error.is_none() {
        Some(
            if menu.loading || menu.searching || menu.file_due.is_some() {
                "Searching…"
            } else if commands {
                "No matching commands"
            } else {
                "No matches"
            },
        )
    } else {
        None
    };
    let h = ((menu.visible.len() + usize::from(menu.error.is_some())) as f32 * 37.
        + 14.
        + if note.is_some() { 18. } else { 0. })
    .min(320.);
    let mut list = col()
        .key("suggestions")
        .role("listbox")
        .label(if commands {
            "Slash commands"
        } else {
            "Mentions"
        })
        .absolute(0., -h - 2.)
        .w(width)
        .h(h)
        .radius(12.)
        .fill(t.elevated)
        .border(1., t.border)
        .padding(7.)
        .shadow(3., 9., t.shadow)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    menu.visible.len(),
                    37.,
                    |_: &State, n| format!("suggest-{n}").into(),
                    move |s: &State, n| {
                        let m = &s.drafts.suggestions;
                        let v = &m.visible[n];
                        let title = if commands {
                            format!("/{}", v.name)
                        } else if v.kind == "file" {
                            v.name.rsplit('/').next().unwrap_or_default().to_owned()
                        } else {
                            v.name.clone()
                        };
                        let selected = m.selected == n;
                        let mut b = t
                            .button(&format!("suggest-{n}"), &title)
                            .role("option")
                            .px(10.)
                            .gap(10.)
                            .radius(6.)
                            .h(37.)
                            .w_full()
                            .on_hover(move |s: &mut State| s.drafts.suggestions.selected = n)
                            .on_press(move |s: &mut State, tx: &mut Tx| s.choose(n, tx));
                        if !commands {
                            let icon = match v.kind.as_str() {
                                "file" => &glyph::File01,
                                "skill" => &glyph::Layers01,
                                "canvas" => &glyph::DashboardSquare02,
                                _ => &glyph::BubbleChat,
                            };
                            b = b.child(symbol(
                                icon,
                                16.,
                                if selected { t.secondary } else { t.muted },
                            ));
                        }
                        b = b
                            .child(
                                label(
                                    &title,
                                    14.,
                                    400.,
                                    if selected { t.ink } else { t.secondary },
                                )
                                .max_w(width * 0.55),
                            )
                            .child(label(&v.note, 12., 400., t.muted).w(0.).grow(1.));
                        if selected { b.fill(t.selected) } else { b }
                    },
                )
                .virtual_rows_version((menu.version, menu.selected)),
        );
    if let Some(error) = &menu.error {
        let title = if commands {
            "Could not load commands. Retry"
        } else {
            "Some results could not load. Retry"
        };
        list = list.child(
            t.button("retry-suggestions", title)
                .w_full()
                .h(37.)
                .help(error.clone())
                .child(label(title, 14., 400., t.secondary))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    let pane = s.drafts.suggestions.pane;
                    tx.focus_when_shown(format!("draft-{}", pane.key(s)), false);
                    s.load_suggestions(prefix)
                }),
        )
    }
    if let Some(note) = note {
        list = list.child(label(note, 12., 400., t.muted).key("suggest-note").h(18.))
    }
    list
}
