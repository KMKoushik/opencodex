use crate::{State, theme::*, workbench::Page};
use rune::{El, ScrollSpec, TextEdit, TextStyle, col, el, row, text_input};
use serde_json::{Value, json};

#[derive(Default)]
pub struct Board {
    pub title: Option<&'static str>,
    read: rune::Latest<crate::Update>,
    ready: bool,
    busy: bool,
    error: Option<String>,
    plugin: Value,
    items: Vec<Value>,
    columns: [Vec<usize>; 4],
    edit: Option<Edit>,
    filter: Option<usize>,
    version: u64,
}
struct Edit {
    id: Option<String>,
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
    fn index(&mut self, project: Option<&str>) {
        self.version += 1;
        for (i, column) in self.columns.iter_mut().enumerate() {
            column.clear();
            column.extend(self.items.iter().enumerate().filter_map(|(n, item)| {
                (item["bucket"] == BUCKETS[i]
                    && project.is_none_or(|id| item["project"]["id"] == id))
                .then_some(n)
            }));
            column.sort_by(|a, b| {
                self.items[*a]["order"]
                    .as_f64()
                    .partial_cmp(&self.items[*b]["order"].as_f64())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        }
    }
}
enum Write {
    Install,
    Create(Value),
    Change(String, Value),
    Delete(String),
    Start(String),
}
impl State {
    pub fn board(&mut self, title: &'static str) {
        self.close_panel();
        self.hide_terminal();
        if self.board.title != Some(title) {
            self.board = Board {
                title: Some(title),
                ..Default::default()
            }
        }
        self.latest(
            |s| &s.board.read,
            move |api| {
                if title == "Apps" {
                    return Ok((Value::Null, api.get::<Vec<Value>>("/apps", &[])?));
                }
                let plugin: Value = api.get("/tasks/plugin", &[])?;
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
                    s.board
                        .index(s.board.filter.map(|i| s.sidebar.projects[i].id.as_str()))
                }
                Err(e) => s.board.error = Some(e),
            },
        )
    }
    fn task(&mut self, op: Write) {
        if self.board.busy {
            return;
        }
        self.board.busy = true;
        let launch = matches!(op, Write::Start(_));
        self.request(
            move |api| match op {
                Write::Install => api.put("/tasks/plugin", json!({})),
                Write::Create(body) => api.post("/tasks", body),
                Write::Change(id, body) => api.patch(&format!("/tasks/{id}"), body),
                Write::Delete(id) => api.delete(&format!("/tasks/{id}")),
                Write::Start(id) => api.post(&format!("/tasks/{id}/start"), json!({})),
            },
            move |s, result| {
                if s.board.title != Some("Tasks") {
                    return;
                }
                s.board.busy = false;
                match result {
                    Ok(mut v) if launch => s.open_session(v["session"].take()),
                    Ok(_) => {
                        s.board.edit = None;
                        s.board("Tasks")
                    }
                    Err(e) => s.board.error = Some(e),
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
            self.board.error = Some("Open the task project first".into());
            return;
        };
        match crate::composer::thread_info(session) {
            Ok(t) => self.open(i, t),
            Err(e) => self.board.error = Some(e),
        }
    }
    fn edit_task(&mut self, n: Option<usize>, bucket: usize, tx: &mut rune::Tx) {
        let item = n.map(|n| &self.board.items[n]).unwrap_or(&Value::Null);
        let mut project = item["project"].clone();
        if n.is_none()
            && let Some(i) = self.board.filter
        {
            let p = &self.sidebar.projects[i];
            project = json!({"directory":p.canonical,"id":p.id})
        }
        self.board.edit = Some(Edit {
            id: item["id"].as_str().map(str::to_owned),
            title: TextEdit::new(item["title"].as_str().unwrap_or_default()),
            notes: TextEdit::new(item["notes"].as_str().unwrap_or_default()),
            agent: item["assignee"] == "agent",
            project,
            bucket,
            deleting: false,
        });
        tx.focus_when_shown("task-title", true)
    }
    fn save_task(&mut self) {
        let Some(e) = &self.board.edit else { return };
        if e.title.text.trim().is_empty() {
            return;
        }
        let body = json!({"title":e.title.text.trim(),"notes":e.notes.text,"project":e.project,"bucket":BUCKETS[e.bucket],"assignee":if e.agent{"agent"}else{"user"}});
        self.task(if let Some(id) = &e.id {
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
            button(
                t,
                "delete-task",
                if e.deleting {
                    "Confirm deletion"
                } else {
                    "Delete"
                },
            )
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
    let mut buckets = row().w_full();
    for (i, name) in NAMES
        .iter()
        .enumerate()
        .take(if e.id.is_some() { 4 } else { 3 })
    {
        let b = button(t, BUCKETS[i], name)
            .on_press(move |s: &mut State| s.board.edit.as_mut().unwrap().bucket = i);
        buckets = buckets.child(if i == e.bucket { b.fill(t.selected) } else { b })
    }
    let project = s
        .sidebar
        .projects
        .iter()
        .position(|p| e.project["id"] == p.id);
    col()
        .w_full()
        .max_w(550.)
        .gap(10.)
        .padding(14.)
        .radius(14.)
        .fill(t.elevated)
        .child(
            text_input(&e.title, TextStyle::new(15., 500.))
                .key("task-title")
                .placeholder("Task title", t.muted)
                .w_full()
                .color(t.ink)
                .on_edit(|s: &mut State| &mut s.board.edit.as_mut().unwrap().title)
                .on_submit(|s: &mut State, _| s.save_task()),
        )
        .child(
            text_input(&e.notes, TextStyle::new(13., 400.))
                .key("task-notes")
                .placeholder("Notes", t.muted)
                .w_full()
                .min_h(50.)
                .wrap()
                .color(t.secondary)
                .on_edit(|s: &mut State| &mut s.board.edit.as_mut().unwrap().notes),
        )
        .child(buckets)
        .child(
            row()
                .child(
                    button(t, "assign", if e.agent { "Agent" } else { "You" }).on_press(
                        |s: &mut State| {
                            let e = s.board.edit.as_mut().unwrap();
                            e.agent = !e.agent
                        },
                    ),
                )
                .child(
                    button(
                        t,
                        "project",
                        project.map_or("No project", |i| s.sidebar.projects[i].title()),
                    )
                    .on_press(move |s: &mut State| {
                        s.board.edit.as_mut().unwrap().project = s
                            .sidebar
                            .projects
                            .get(project.map_or(0, |i| i + 1))
                            .map_or(Value::Null, |p| json!({"id":p.id,"directory":p.canonical}))
                    }),
                ),
        )
        .child(
            actions
                .child(spacer())
                .child(
                    button(t, "cancel-task", "Cancel")
                        .on_press(|s: &mut State| s.board.edit = None),
                )
                .child(
                    button(t, "save-task", "Save")
                        .fill(t.selected)
                        .on_press(State::save_task),
                ),
        )
}
fn card(s: &State, t: Theme, i: usize, j: usize) -> El {
    let n = s.board.columns[i][j];
    let item = &s.board.items[n];
    let id = item["id"].as_str().unwrap().to_owned();
    let name = item["title"].as_str().unwrap();
    let bucket = if i == 3 {
        item["reopen"].as_str().unwrap_or("today")
    } else {
        "done"
    }
    .to_owned();
    let mut card = col()
        .w_full()
        .gap(4.)
        .radius(9.)
        .padding(7.)
        .fill(t.elevated)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    t.icon(
                        &format!("done-{id}"),
                        if i == 3 { "Reopen" } else { "Complete" },
                        if i == 3 {
                            &glyph::Tick02
                        } else {
                            &glyph::CheckmarkCircle02
                        },
                    )
                    .on_press(move |s: &mut State| {
                        s.task(Write::Change(id.clone(), json!({"bucket":bucket})))
                    }),
                )
                .child(
                    button(t, &format!("task-{n}"), name)
                        .min_h(32.)
                        .grow(1.)
                        .shrink()
                        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                            s.edit_task(Some(n), i, tx)
                        }),
                ),
        );
    if let Some(notes) = item["notes"].as_str() {
        card = card.child(label(notes, 12., 400., t.secondary))
    }
    if let Some(id) = item["workSessionID"]
        .as_str()
        .or(item["sessionID"].as_str())
    {
        let path = format!("/sessions/{id}");
        card = card.child(button(t, &format!("chat-{n}"), "Open chat").on_press(
            move |s: &mut State| {
                let path = path.clone();
                s.request(
                    move |api| api.get(&path, &[]),
                    |s, r| match r {
                        Ok(v) => s.open_session(v),
                        Err(e) => s.board.error = Some(e),
                    },
                )
            },
        ))
    } else if item["assignee"] == "agent" && i != 3 {
        let id = item["id"].as_str().unwrap().to_owned();
        card = card.child(
            button(t, &format!("start-{n}"), "Start agent")
                .on_press(move |s: &mut State| s.task(Write::Start(id.clone()))),
        )
    }
    col().pb(6.).w_full().child(card)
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
    if !b.ready {
        return out;
    }
    if title == "Apps" {
        if b.items.is_empty() {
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
        return out.child(
            col()
                .w_full()
                .h_full()
                .key("apps")
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .w_full()
                        .growth(Default::default())
                        .virtual_rows(
                            b.items.len(),
                            38.,
                            |s: &State, n| s.board.items[n]["id"].as_str().unwrap().into(),
                            move |s: &State, n| {
                                let a = &s.board.items[n];
                                let id = a["id"].as_str().unwrap();
                                let title = a["title"].as_str().unwrap();
                                let page = Page::Canvas(id.into(), title.into());
                                button(t, id, title)
                                    .w_full()
                                    .h(38.)
                                    .child(spacer())
                                    .child(label(
                                        a["lastRun"]["status"].as_str().unwrap_or(""),
                                        12.,
                                        400.,
                                        t.secondary,
                                    ))
                                    .on_press(move |s: &mut State| s.show(page.clone()))
                            },
                        )
                        .virtual_rows_version(b.version),
                ),
        );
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
        if let Some(msg) = b.plugin["message"].as_str() {
            setup = setup.child(
                rune::text(msg.to_owned())
                    .color(t.error)
                    .font(TextStyle::new(13., 400.).lh(20.))
                    .w(440.)
                    .wrap()
                    .pt(6.),
            )
        }
        return out.child(match plugin {
            "failed" | "unavailable" => setup,
            "loading" => setup.child(
                button(t, "check-plugin", "Check again").on_press(|s: &mut State| s.board("Tasks")),
            ),
            _ => setup.child(
                button(t, "install", "Enable tasks")
                    .fill(t.selected)
                    .on_press(|s: &mut State| s.task(Write::Install)),
            ),
        });
    }
    let mut bar = row()
        .w_full()
        .center_y()
        .child(label("Tasks", 20., 600., t.ink))
        .child(spacer());
    if plugin == "outdated" {
        bar = bar.child(
            button(t, "install", "Update plugin").on_press(|s: &mut State| s.task(Write::Install)),
        )
    }
    out = out.child(
        bar.child(
            button(
                t,
                "filter",
                b.filter
                    .map_or("All projects", |i| s.sidebar.projects[i].title()),
            )
            .on_press(|s: &mut State| {
                let i = s.board.filter.map_or(0, |i| i + 1);
                s.board.filter = (i < s.sidebar.projects.len()).then_some(i);
                s.board
                    .index(s.sidebar.projects.get(i).map(|p| p.id.as_str()))
            }),
        )
        .child(
            t.icon("refresh-board", "Refresh", &glyph::Refresh)
                .on_press(|s: &mut State| s.board("Tasks")),
        ),
    );
    if b.edit.is_some() {
        out = out.child(editor(s, t))
    }
    let mut columns = row().w_full().h(0.).grow(1.).gap(12.);
    for (i, name) in NAMES.iter().enumerate() {
        let mut bar = row()
            .w_full()
            .h(32.)
            .center_y()
            .child(label(name, 13., 600., t.ink))
            .child(spacer());
        if i != 3 {
            bar = bar.child(
                t.icon(&format!("add-{i}"), "Add task", &glyph::Add01)
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| s.edit_task(None, i, tx)),
            )
        }
        let list = col()
            .w_full()
            .growth(Default::default())
            .virtual_rows(
                b.columns[i].len(),
                64.,
                move |s: &State, j| {
                    s.board.items[s.board.columns[i][j]]["id"]
                        .as_str()
                        .unwrap()
                        .into()
                },
                move |s: &State, j| card(s, t, i, j),
            )
            .virtual_rows_version(b.version);
        columns = columns.child(
            col()
                .w(0.)
                .grow(1.)
                .h_full()
                .padding(if space < 760. { 4. } else { 8. })
                .radius(12.)
                .fill(t.under)
                .child(bar)
                .child(
                    col()
                        .key(BUCKETS[i])
                        .w_full()
                        .h(0.)
                        .grow(1.)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(list),
                ),
        )
    }
    out.child(columns)
}
