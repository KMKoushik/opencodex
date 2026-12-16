use super::*;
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
    loaded: bool,
    referenced: bool,
    files: Vec<Mention>,
    trigger: Option<(usize, usize, char, String)>,
    visible: Vec<Mention>,
    selected: usize,
    version: u64,
    loading: bool,
}
fn slash(text: &str) -> Option<(&str, &str)> {
    let s = text.trim().strip_prefix('/')?;
    let (name, rest) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
    (!name.is_empty() && !name.contains('/')).then_some((name, rest.trim_start()))
}
fn token(edit: &TextEdit) -> Option<(usize, usize, char, String)> {
    let before = edit.text.get(..edit.focus)?;
    for (i, ch) in before.char_indices().rev().take(128) {
        if ch.is_whitespace() {
            break;
        }
        if ch == '@' || i == 0 && ch == '/' {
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
fn catalog(api: &crate::Api, dir: &str) -> crate::Result<Vec<Mention>> {
    let mut out = vec![];
    for (kind, path) in [("skill", "/workspace/skills"), ("command", "/commands")] {
        let items: Vec<Value> = api.get(path, &[("directory", dir)])?;
        for v in items {
            let Some(name) = v["name"].as_str() else {
                continue;
            };
            if kind == "command" && out.iter().any(|m: &Mention| m.name == name) {
                continue;
            }
            out.push(Mention {
                kind: kind.into(),
                id: v["id"].as_str().unwrap_or(name).into(),
                name: name.into(),
                note: v["description"].as_str().unwrap_or(kind).into(),
            })
        }
    }
    Ok(out)
}
fn references(api: &crate::Api, current: &str) -> crate::Result<Vec<Mention>> {
    let chats: Value = api.get("/session-search", &[("search", "")])?;
    let canvases: Vec<Value> = api.get("/canvases", &[])?;
    let mut out = vec![];
    for (kind, items) in [
        (
            "chat",
            chats["sessions"].as_array().ok_or("Missing chat results")?,
        ),
        ("canvas", &canvases),
    ] {
        for item in items {
            let (Some(id), Some(title)) = (item["id"].as_str(), item["title"].as_str()) else {
                continue;
            };
            if id != current {
                out.push(Mention {
                    kind: kind.into(),
                    id: id.into(),
                    name: title.into(),
                    note: kind.into(),
                })
            }
        }
    }
    Ok(out)
}
impl Suggestions {
    pub fn hide(&mut self) {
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
        if *prefix == '/' {
            for (name, note) in COMMANDS {
                if self.pane == Pane::Side && !matches!(name, "undo" | "redo" | "compact") {
                    continue;
                }
                if name.contains(q) || note.to_lowercase().contains(q) {
                    self.visible.push(Mention {
                        kind: "local".into(),
                        name: name.into(),
                        id: name.into(),
                        note: note.into(),
                    })
                }
            }
        } else {
            for (kind, limit) in [("skill", 6), ("canvas", 4), ("file", 6), ("chat", 5)] {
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
        for item in &self.catalog {
            if *prefix == '/' {
                if !matches!(item.kind.as_str(), "command" | "skill")
                    || COMMANDS.iter().any(|(name, _)| item.name == *name)
                {
                    continue;
                }
            } else if item.kind == "command" {
                continue;
            }
            if item.name.to_lowercase().contains(q) || item.id.to_lowercase().contains(q) {
                self.visible.push(item.clone())
            }
        }
        self.visible
            .sort_by_key(|item| !item.name.to_lowercase().starts_with(q));
        self.visible.truncate(50)
    }
}
impl State {
    pub fn reset_commands(&mut self) {
        self.drafts.lookup.cancel();
        self.drafts.suggestions = Default::default()
    }
    pub(super) fn suggesting(&self) -> bool {
        !self.drafts.suggestions.visible.is_empty()
    }
    pub(super) fn input_changed(&mut self, pane: Pane, tx: &mut Tx) {
        let draft = pane.edit(self);
        draft.revision += 1;
        draft.error = None;
        let input = token(&draft.editor);
        tx.follow_edge();
        self.drafts.menu = None;
        let suggestions = &mut self.drafts.suggestions;
        if pane != suggestions.pane {
            self.drafts.lookup.cancel();
            *suggestions = Suggestions {
                pane,
                ..Default::default()
            };
        }
        if input == suggestions.trigger {
            return;
        }
        suggestions.files.clear();
        suggestions.trigger = input;
        suggestions.filter();
        let Some((_, _, prefix, q)) = suggestions.trigger.clone() else {
            return;
        };
        if suggestions.loading {
            return;
        }
        let initial = !suggestions.loaded;
        if !initial && prefix == '/' {
            return;
        }
        let refs = prefix == '@' && !suggestions.referenced;
        if !initial && !refs {
            self.search_files(q);
            return;
        }
        let current = pane.key(self).to_owned();
        let dir = self.directory().unwrap_or_default().to_owned();
        self.drafts.suggestions.loading = true;
        self.latest(
            |s| &s.drafts.lookup,
            move |api| {
                let commands = if initial { catalog(api, &dir)? } else { vec![] };
                let extra = if refs {
                    references(api, &current)?
                } else {
                    vec![]
                };
                Ok((commands, extra))
            },
            move |s, r| {
                let suggestions = &mut s.drafts.suggestions;
                suggestions.loading = false;
                match r {
                    Err(e) => pane.edit(s).error = Some(e),
                    Ok((commands, extra)) => {
                        suggestions.loaded = true;
                        suggestions.referenced |= refs;
                        suggestions.catalog.extend(commands);
                        suggestions.catalog.extend(extra);
                        suggestions.filter();
                        if let Some((_, _, '@', query)) = suggestions.trigger.clone() {
                            s.search_files(query)
                        }
                    }
                }
            },
        );
    }
    fn search_files(&mut self, q: String) {
        if q.is_empty() {
            return;
        }
        let dir = self.directory().unwrap_or_default().to_owned();
        let expected = q.clone();
        let pane = self.drafts.suggestions.pane;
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
                            note: v["type"].as_str().unwrap_or("file").into(),
                        })
                    })
                    .take(50)
                    .collect())
            },
            move |s, r| {
                let menu = &mut s.drafts.suggestions;
                if !matches!(&menu.trigger,Some((_,_,'@',q)) if q==&expected) {
                    return;
                }
                match r {
                    Ok(items) => {
                        menu.files = items;
                        menu.filter()
                    }
                    Err(e) => pane.edit(s).error = Some(e),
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
            d.mentions.retain(|m| {
                mentions(&d.editor.text, &format!("@{}", m.name))
                    .next()
                    .is_some()
            });
            if d.mentions.len() >= 32
                || matches!(entry.kind.as_str(), "chat" | "canvas")
                    && d.mentions
                        .iter()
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
        d.editor.set_selection(start, end);
        d.editor.insert(&format!("{prefix}{} ", entry.name));
        if prefix == '@' {
            d.mentions.push(entry)
        }
        d.revision += 1;
        tx.focus(format!("draft-{}", pane.key(self)), false)
    }
    pub(super) fn suggest_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        let m = &mut self.drafts.suggestions;
        let n = m.visible.len();
        if n == 0 || e.mods.cmd || e.mods.shift {
            return false;
        }
        match e.key {
            rune::Key::Up => m.selected = (m.selected + n - 1) % n,
            rune::Key::Down => m.selected = (m.selected + 1) % n,
            rune::Key::Tab | rune::Key::Enter => {
                let i = m.selected;
                if matches!(e.key, rune::Key::Enter)
                    && m.trigger.as_ref().is_some_and(|(_, _, p, q)| {
                        *p == '/' && m.visible[i].name.to_lowercase() == *q
                    })
                {
                    return false;
                }
                self.choose(i, tx);
                return true;
            }
            _ => return false,
        }
        tx.scroll_into_view(format!("suggest-{}", m.selected));
        true
    }
    pub(super) fn prompt_body(&self, pane: Pane) -> Value {
        let d = pane.draft(self);
        let mut text = &*d.editor.text;
        let mut out = json!({});
        if let Some((name, args)) = slash(text)
            && let Some(cmd) = self
                .drafts
                .suggestions
                .catalog
                .iter()
                .find(|v| v.name == name && matches!(v.kind.as_str(), "command" | "skill"))
        {
            if cmd.kind == "skill" {
                out["skill"] = json!(cmd.id)
            } else {
                out["command"] = json!(name)
            }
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
        let error = if !COMMANDS.iter().any(|(n, _)| *n == name) {
            if self
                .drafts
                .suggestions
                .catalog
                .iter()
                .any(|c| c.name == name && matches!(c.kind.as_str(), "command" | "skill"))
            {
                return false;
            }
            if self.drafts.suggestions.loading {
                "Loading commands…".into()
            } else {
                format!("Unknown command /{name}. Type / to see available commands.")
            }
        } else if !matches!(name, "undo" | "redo" | "compact") {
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
                            d.editor = Default::default();
                            d.mentions.clear();
                            d.revision += 1;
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
            if !self
                .drafts
                .suggestions
                .catalog
                .iter()
                .any(|c| c.name == name && matches!(c.kind.as_str(), "command" | "skill"))
            {
                self.drafts.current.error = Some(if self.drafts.suggestions.loading {
                    "Loading commands…".into()
                } else {
                    format!("Unknown command /{name}. Type / to see available commands.")
                });
                return true;
            }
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
            self.drafts.current.editor = Default::default();
            self.drafts.current.revision += 1;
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
                self.drafts.current.editor = Default::default();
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
                self.drafts.current.editor = Default::default();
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
                    d.editor = Default::default();
                    d.mentions.clear();
                    d.revision += 1;
                    d.error = None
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
    let h = menu.visible.len().min(7) as f32 * 39. + 12.;
    col()
        .key("suggestions")
        .absolute(0., -h - 4.)
        .w(width)
        .h(h)
        .radius(12.)
        .fill(t.elevated)
        .border(1., t.border)
        .padding(6.)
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
                    39.,
                    |_: &State, n| format!("suggest-{n}").into(),
                    move |s: &State, n| {
                        let m = &s.drafts.suggestions;
                        let v = &m.visible[n];
                        let prefix = m.trigger.as_ref().unwrap().2;
                        let b = t
                            .button(&format!("suggest-{n}"), &v.name)
                            .h(39.)
                            .w_full()
                            .child(label(&format!("{prefix}{}", v.name), 13., 500., t.ink))
                            .child(label(&v.note, 12., 400., t.muted).grow(1.))
                            .on_press(move |s: &mut State, tx: &mut Tx| s.choose(n, tx));
                        if m.selected == n {
                            b.fill(t.selected)
                        } else {
                            b
                        }
                    },
                )
                .virtual_rows_version(menu.version),
        )
}
