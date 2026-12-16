use crate::{State, theme::*};
use chrono::Local;
use rune::{El, ScrollSpec, TextEdit, TextStyle, col, el, row, text_input};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
mod cards;

#[derive(Default)]
pub struct Board {
    pub title: Option<&'static str>,
    read: rune::Latest<crate::Update>,
    ready: bool,
    busy: bool,
    starting: Option<String>,
    owner: std::sync::Arc<()>,
    action_error: Option<String>,
    error: Option<String>,
    plugin: Value,
    items: Vec<Value>,
    columns: [Vec<usize>; 4],
    edit: Option<Edit>,
    filter: Option<String>,
    menu: Option<Menu>,
    refresh: Option<Instant>,
    invalidated: Option<Instant>,
    checks: usize,
    drag: Option<(usize, usize)>,
    date: Option<chrono::NaiveDate>,
    delayed: usize,
    version: u64,
}
#[derive(Copy, Clone, PartialEq)]
enum Menu {
    Filter,
    Project,
    Bucket,
    Assignee,
}
struct Drag(String);
struct Edit {
    id: Option<String>,
    original: Value,
    title: TextEdit,
    notes: TextEdit,
    agent: bool,
    project: Value,
    bucket: usize,
    deleting: bool,
}
const BUCKETS: [&str; 4] = ["today", "week", "someday", "done"];
const NAMES: [&str; 4] = ["Today", "This week", "Someday", "Done"];
impl Board {
    pub fn update(&self) -> Option<crate::Update> {
        self.read.take()
    }
    fn index(&mut self, assignee: u8) {
        self.version += 1;
        self.date = Some(Local::now().date_naive());
        for (i, column) in self.columns.iter_mut().enumerate() {
            column.clear();
            column.extend(self.items.iter().enumerate().filter_map(|(n, item)| {
                (item["bucket"] == BUCKETS[i]
                    && (assignee == 0 || (item["assignee"] == "agent") == (assignee == 2))
                    && self.filter.as_deref().is_none_or(|dir| {
                        item["project"]["directory"].as_str().unwrap_or_default() == dir
                    }))
                .then_some(n)
            }));
            column.sort_by(|a, b| {
                if i == 3 {
                    return self.items[*b]["time"]["completed"]
                        .as_i64()
                        .cmp(&self.items[*a]["time"]["completed"].as_i64());
                }
                self.items[*a]["order"]
                    .as_f64()
                    .unwrap_or_default()
                    .total_cmp(&self.items[*b]["order"].as_f64().unwrap_or_default())
            })
        }
        self.count_delays();
    }
    fn count_delays(&mut self) {
        self.delayed = self.columns[0]
            .iter()
            .filter(|&&n| cards::delayed(&self.items[n], self.date) > 0)
            .count();
    }
}
enum Write {
    Install,
    Create(Value),
    Change(String, Value),
    Delete(String),
    Start(String, Value),
}
impl State {
    pub fn task_input(&self, directory: Option<&str>) -> Value {
        directory
            .and_then(|dir| self.drafts.project_model(dir))
            .map_or_else(|| json!({}), |model| json!({"model":model}))
    }
    pub fn task_key(&mut self, e: &rune::KeyEvent) -> bool {
        if self.board.title != Some("Tasks") {
            return false;
        }
        if e.key == rune::Key::Escape {
            if self.board.menu.take().is_some() {
                return true;
            }
            if self.board.edit.take().is_some() {
                self.board.version += 1;
                return true;
            }
        }
        if self.board.edit.is_some() && matches!(e.key, rune::Key::Command('s')) {
            self.save_task();
            return true;
        }
        false
    }
    pub fn poll_board(&mut self, tx: &mut rune::Tx) -> bool {
        if self.board.title != Some("Tasks") {
            return false;
        }
        if let Some(at) = self.board.invalidated {
            let wait = at.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                tx.wake_after(wait);
            } else if !self.board.busy && !self.board.read.is_pending() {
                self.load_tasks();
                return false;
            }
        }
        if let Some(at) = self.board.refresh {
            let wait = at.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                tx.wake_after(wait);
                return false;
            }
            self.board.refresh = None;
            if self.board.plugin["state"] == "loading" || self.stream.offline {
                self.load_tasks()
            } else {
                self.board.refresh = Some(Instant::now() + Duration::from_secs(60));
                tx.wake_after(Duration::from_secs(60));
                let date = Some(Local::now().date_naive());
                if self.board.date != date {
                    self.board.date = date;
                    self.board.count_delays();
                    self.board.version += 1;
                    return true;
                }
            }
        }
        false
    }
    pub fn tasks_changed(&mut self) {
        self.sync_canvas(None, "tasks");
        if self.board.title == Some("Tasks") {
            self.board
                .invalidated
                .get_or_insert_with(|| Instant::now() + Duration::from_millis(120));
        }
    }
    pub fn board(&mut self, title: &'static str) {
        self.suspend_workspace();
        self.hide_terminal();
        self.apps.reset();
        if self.board.title != Some(title) {
            self.board = Board {
                title: Some(title),
                ..Default::default()
            }
        }
        if title == "Apps" {
            if !self.apps.ready {
                self.refresh_apps()
            }
            return;
        }
        self.board.checks = 0;
        self.load_tasks()
    }
    fn load_tasks(&mut self) {
        let cached = (self.board.invalidated.is_some() && self.board.plugin["state"] == "active")
            .then(|| self.board.plugin.clone());
        self.board.invalidated = None;
        self.latest(
            |s| &s.board.read,
            move |api| {
                let plugin: Value = match cached {
                    Some(p) => p,
                    None => api.get("/tasks/plugin", &[])?,
                };
                let tasks = if matches!(plugin["state"].as_str(), Some("active" | "outdated")) {
                    api.get("/tasks", &[])?
                } else {
                    vec![]
                };
                Ok((plugin, tasks))
            },
            |s, r| match r {
                Ok((plugin, items)) => {
                    s.board.ready = true;
                    s.board.plugin = plugin;
                    s.board.items = items;
                    s.board.error = None;
                    s.board.index(s.prefs.task_assignee);
                    s.board.checks += 1;
                    s.board.refresh = match s.board.plugin["state"].as_str() {
                        Some("loading") if s.board.checks < 30 => {
                            Some(Instant::now() + Duration::from_secs(2))
                        }
                        Some("active" | "outdated") => {
                            Some(Instant::now() + Duration::from_secs(60))
                        }
                        _ => None,
                    }
                }
                Err(e) => {
                    s.board.error = Some(e);
                    s.board.refresh = s
                        .stream
                        .offline
                        .then(|| Instant::now() + Duration::from_secs(15));
                }
            },
        )
    }
    fn task(&mut self, op: Write) {
        if self.board.busy {
            return;
        }
        self.board.busy = true;
        self.board.action_error = None;
        self.board.menu = None;
        let create = matches!(op, Write::Create(_));
        let edit = self
            .board
            .edit
            .as_ref()
            .filter(|e| match &op {
                Write::Create(_) => e.id.is_none(),
                Write::Change(id, _) | Write::Delete(id) => e.id.as_ref() == Some(id),
                _ => false,
            })
            .map(|e| {
                (
                    e.id.clone(),
                    e.title.text.to_string(),
                    e.notes.text.to_string(),
                    e.bucket,
                    e.project.clone(),
                    e.agent,
                )
            });
        let owner = self.board.owner.clone();
        if let Write::Start(id, _) = &op {
            self.board.starting = Some(id.clone());
            self.board.version += 1;
        }
        self.request(
            move |api| match op {
                Write::Install => api.put("/tasks/plugin", json!({})),
                Write::Create(body) => api.post("/tasks", body),
                Write::Change(id, body) => api.patch(&format!("/tasks/{id}"), body),
                Write::Delete(id) => api.delete(&format!("/tasks/{id}")),
                Write::Start(id, input) => api.post(&format!("/tasks/{id}/start"), input),
            },
            move |s, result| {
                if !std::sync::Arc::ptr_eq(&owner, &s.board.owner) {
                    return;
                }
                s.board.busy = false;
                let launch = s.board.starting.take().is_some();
                if launch {
                    s.board.version += 1;
                    s.sidebar_due();
                }
                match result {
                    Ok(mut v) if launch => s.open_session(v["session"].take()),
                    Ok(_) => {
                        if let (Some(e), Some((id, title, notes, bucket, project, agent))) =
                            (&mut s.board.edit, edit)
                            && id == e.id
                            && title == e.title.text.as_str()
                            && notes == e.notes.text.as_str()
                            && bucket == e.bucket
                            && project == e.project
                            && agent == e.agent
                        {
                            if create {
                                e.title = TextEdit::new("")
                            } else {
                                s.board.edit = None
                            }
                        }
                        s.board.checks = 0;
                        s.load_tasks()
                    }
                    Err(e) => {
                        s.board.action_error = Some(e);
                        // A failed prompt may already have linked the newly created chat.
                        if launch {
                            s.load_tasks()
                        }
                    }
                }
            },
        )
    }
    fn open_session(&mut self, session: Value) {
        let Some(i) = self
            .sidebar
            .projects
            .iter()
            .position(|p| session["projectID"] == p.id)
        else {
            self.board.action_error = Some("Open the task project first".into());
            return;
        };
        match crate::composer::thread_info(session) {
            Ok(t) => self.open(i, t),
            Err(e) => self.board.action_error = Some(e),
        }
    }
    fn edit_task(&mut self, n: Option<usize>, bucket: usize, tx: &mut rune::Tx) {
        if !self.finish_task_edit() {
            return;
        }
        let item = n.map(|n| &self.board.items[n]).unwrap_or(&Value::Null);
        let mut project = item["project"].clone();
        if n.is_none()
            && let Some(p) = self
                .sidebar
                .projects
                .iter()
                .find(|p| Some(&p.canonical) == self.board.filter.as_ref())
        {
            project = json!({"directory":p.canonical,"id":p.id})
        }
        self.board.menu = None;
        self.board.version += 1;
        self.board.edit = Some(Edit {
            id: item["id"].as_str().map(str::to_owned),
            original: item.clone(),
            title: TextEdit::new(item["title"].as_str().unwrap_or_default()),
            notes: TextEdit::new(item["notes"].as_str().unwrap_or_default()),
            agent: item["assignee"] == "agent" || n.is_none() && self.prefs.task_assignee == 2,
            project,
            bucket,
            deleting: false,
        });
        tx.focus_when_shown("task-title", true);
        if n.is_none() {
            tx.scroll_to_bottom(BUCKETS[bucket])
        }
    }
    fn finish_task_edit(&mut self) -> bool {
        let Some(e) = &self.board.edit else {
            return true;
        };
        if self.board.busy {
            return false;
        }
        if e.id.is_some() {
            self.save_task();
            if self.board.edit.is_some() && !self.board.busy {
                return false;
            }
        } else if !e.title.text.trim().is_empty() {
            return false;
        }
        if !self.board.busy {
            self.board.edit = None;
            self.board.version += 1;
        }
        true
    }
    fn save_task(&mut self) {
        let Some(e) = &self.board.edit else { return };
        if e.id.is_none() && e.title.text.trim().is_empty() {
            return;
        }
        if e.title.text.encode_utf16().count() > 500 || e.notes.text.encode_utf16().count() > 10_000
        {
            self.board.action_error =
                Some("Use at most 500 characters for the title and 10,000 for notes.".into());
            return;
        }
        let mut body = json!({"title":e.title.text.trim(),"notes":e.notes.text.trim(),"project":e.project,"bucket":BUCKETS[e.bucket],"assignee":if e.agent{"agent"}else{"user"}});
        self.task(if let Some(id) = &e.id {
            // Only patch fields touched in this editor. A live refresh may
            // have already changed other fields on the same card.
            let before = &e.original;
            body.as_object_mut()
                .unwrap()
                .retain(|key, value| match key.as_str() {
                    "title" if value == "" => false,
                    "notes" => before[key].as_str().unwrap_or_default() != value,
                    "assignee" => before[key].as_str().unwrap_or("user") != value,
                    _ => before[key] != *value,
                });
            if body.as_object().unwrap().is_empty() {
                self.board.edit = None;
                self.board.version += 1;
                return;
            }
            Write::Change(id.clone(), body)
        } else {
            Write::Create(body)
        })
    }
}
fn button(t: Theme, key: &str, name: &str) -> El {
    t.button(key, name).child(label(name, 13., 500., t.ink))
}
fn editor(s: &State, t: Theme) -> El {
    let e = s.board.edit.as_ref().unwrap();
    let mut actions = row().w_full().center_y().gap(6.);
    if let Some(id) = e.id.clone() {
        actions = actions.child(
            t.button("delete-task", "Delete task")
                .px(4.)
                .child(label(
                    if e.deleting { "Confirm" } else { "Delete" },
                    12.,
                    500.,
                    t.error,
                ))
                .on_press(move |s: &mut State| {
                    let edit = s.board.edit.as_mut().unwrap();
                    if edit.deleting {
                        s.task(Write::Delete(id.clone()))
                    } else {
                        edit.deleting = true
                    }
                }),
        )
    }
    let title = text_input(&e.title, TextStyle::new(13., 500.))
        .key("task-title")
        .placeholder("New task", t.muted)
        .w_full()
        .h(20.)
        .color(t.ink)
        .on_edit(|s: &mut State| &mut s.board.edit.as_mut().unwrap().title)
        .on_submit(|s: &mut State, _| s.save_task());
    if e.id.is_none() {
        return row()
            .w_full()
            .on_background_press(|_: &mut State| {})
            .px(12.)
            .h(42.)
            .gap(10.)
            .radius(10.)
            .center_y()
            .fill(t.elevated)
            .border(1., t.selected)
            .child(el().size(17., 17.).radius(9.).border(1.5, t.muted))
            .child(title.w(0.).grow(1.));
    }
    col()
        .w_full()
        .on_background_press(|_: &mut State| {})
        .gap(10.)
        .padding(12.)
        .radius(10.)
        .border(1., t.selected)
        .fill(t.elevated)
        .child(title)
        .child(
            text_input(&e.notes, TextStyle::new(13., 400.))
                .key("task-notes")
                .placeholder("Notes", t.muted)
                .w_full()
                .min_h(57.)
                .max_h(120.)
                .wrap()
                .color(t.secondary)
                .on_edit(|s: &mut State| &mut s.board.edit.as_mut().unwrap().notes),
        )
        .child(
            col()
                .w_full()
                .gap(6.)
                .child(cards::select(t, Menu::Bucket, NAMES[e.bucket]))
                .child(cards::select(
                    t,
                    Menu::Assignee,
                    if e.agent { "For an agent" } else { "For me" },
                ))
                .child(cards::select(
                    t,
                    Menu::Project,
                    cards::project_name(s, Some(e.project["directory"].as_str().unwrap_or(""))),
                )),
        )
        .child(
            actions
                .child(spacer())
                .gap(0.)
                .child(
                    button(t, "cancel-task", "Cancel")
                        .px(5.)
                        .on_press(|s: &mut State| {
                            s.board.edit = None;
                            s.board.version += 1
                        }),
                )
                .child(
                    t.button("save-task", "Save")
                        .px(9.)
                        .h(28.)
                        .fill(t.ink)
                        .child(label("Save", 12., 500., t.surface))
                        .on_press(State::save_task),
                ),
        )
}
pub fn view(s: &State, t: Theme, space: f32) -> El {
    let b = &s.board;
    let title = b.title.unwrap();
    let mut out = col()
        .w_full()
        .grow(1.)
        .h(0.)
        .padding(24.)
        .gap(14.)
        .items_center();
    if let Some(e) = &b.error {
        out = out.child(
            button(t, "retry-board", &format!("Retry · {e}"))
                .on_press(move |s: &mut State| s.board(title)),
        );
    }
    if title == "Apps" {
        if let Some(view) = crate::apps::view(s, t, space) {
            return view;
        }
    } else if !b.ready {
        return out;
    }
    if title == "Apps" {
        let mut empty = col()
            .pt(120.)
            .gap(4.)
            .items_center()
            .child(symbol(&glyph::GridView, 25., t.muted))
            .child(label("No apps yet", 15., 600., t.ink).py(6.));
        for line in [
            "An app is a canvas with code behind it that can call OpenCode.",
            "Ask for one in any chat, for example: “Every day, check open PRs",
            "and issues in my repo, fix the easy ones, and show me a",
            "dashboard of what needs my decision.”",
        ] {
            empty = empty.child(label(line, 13., 400., t.muted))
        }
        return out.child(empty);
    }
    let plugin = b.plugin["state"].as_str().unwrap_or_default();
    if !matches!(plugin, "active" | "outdated") {
        let mut setup = col()
            .pt(95.)
            .items_center()
            .gap(6.)
            .child(
                t.ceramic(el().size(44., 44.).radius(12.).center().child(symbol(
                    &glyph::CheckList,
                    22.,
                    t.ink,
                ))),
            )
            .child(label("Tasks", 20., 600., t.ink).py(7.));
        for line in [
            "Plan your day across Today, This week, and Someday. Tasks are",
            "saved in OpenCode by a small OpenCodex plugin, so agents can",
            "add and update them when you ask.",
        ] {
            setup = setup.child(label(line, 14., 400., t.secondary))
        }
        if let Some(msg) = b
            .action_error
            .as_deref()
            .or_else(|| b.plugin["message"].as_str())
        {
            setup = setup.child(
                rune::text(msg.to_owned())
                    .color(t.error)
                    .font(TextStyle::new(13., 400.).lh(20.))
                    .w(440.)
                    .wrap()
                    .pt(6.),
            )
        }
        let mut setup = match plugin {
            "failed" | "unavailable" => setup,
            "loading" => setup.child(
                button(t, "check-plugin", "Check again").on_press(|s: &mut State| s.board("Tasks")),
            ),
            _ => setup.child(
                button(t, "install", "Turn on Tasks")
                    .fill(t.selected)
                    .on_press(|s: &mut State| s.task(Write::Install)),
            ),
        };
        if let Some(path) = b.plugin["path"].as_str() {
            setup = setup.child(
                rune::text(path.to_owned())
                    .font(TextStyle::new(12., 400.).mono().lh(18.))
                    .w(440.)
                    .wrap_anywhere()
                    .color(t.muted)
                    .pt(10.),
            )
        }
        return out.child(setup);
    }
    cards::view(s, t, space, out)
}
