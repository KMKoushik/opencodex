use crate::{
    State,
    api::{Api, Result},
    theme::*,
};
use rune::{El, ScrollSpec, col, el, row};
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize)]
pub struct Project {
    pub id: String,
    pub canonical: String,
    name: Option<String>,
}
impl Project {
    pub fn title(&self) -> &str {
        self.name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| Path::new(&self.canonical).file_name()?.to_str())
            .unwrap_or(&self.canonical)
    }
}
#[derive(Clone, Deserialize)]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub directory: String,
    #[serde(rename = "updatedAt")]
    pub updated: i64,
}
#[derive(Deserialize)]
struct Page {
    sessions: Vec<Thread>,
    #[serde(rename = "nextCursor")]
    next: Option<String>,
}
#[derive(Default)]
struct Group {
    open: bool,
    loading: bool,
    error: Option<String>,
    page: Option<Page>,
}
enum Item {
    Project,
    Thread(usize),
    More,
    Status,
}
struct Entry {
    key: String,
    group: usize,
    item: Item,
}
#[derive(Default)]
pub struct Sidebar {
    pub projects: Vec<Project>,
    groups: Vec<Group>,
    rows: Vec<Entry>,
    version: u64,
}

fn page(api: &Api, project: &str, cursor: Option<&str>) -> Result<Page> {
    let mut query = vec![("project", project)];
    if let Some(c) = cursor {
        query.push(("cursor", c));
    }
    api.get("/sessions", &query)
}

impl Sidebar {
    pub fn upsert(&mut self, i: usize, thread: Thread) {
        let g = &mut self.groups[i];
        let Some(page) = &mut g.page else { return };
        if let Some(prev) = page.sessions.iter_mut().find(|v| v.id == thread.id) {
            *prev = thread;
        } else {
            page.sessions.insert(0, thread);
        }
        self.rebuild();
    }
    pub fn load(api: &Api) -> Result<(Self, Option<Thread>)> {
        let mut projects: Vec<Project> = api.get("/projects", &[])?;
        let mut selected = None;
        if let Ok(id) = std::env::var("OPENCODEX_SESSION") {
            if !id.starts_with("ses_")
                || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err("Invalid OPENCODEX_SESSION".into());
            }
            let info: serde_json::Value = api.get(&format!("/sessions/{id}"), &[])?;
            let index = projects
                .iter()
                .position(|p| info["projectID"] == p.id)
                .ok_or("Thread project not available")?;
            projects.swap(0, index);
            selected = Some(crate::composer::thread_info(info)?);
        }
        let mut groups: Vec<_> = projects.iter().map(|_| Group::default()).collect();
        if let Some(first) = projects.first() {
            groups[0].open = true;
            groups[0].page = Some(page(api, &first.id, None)?);
        }
        let mut sidebar = Self {
            projects,
            groups,
            ..Self::default()
        };
        sidebar.rebuild();
        Ok((sidebar, selected))
    }
    fn rebuild(&mut self) {
        self.version += 1;
        self.rows.clear();
        for (i, g) in self.groups.iter().enumerate() {
            let id = &self.projects[i].id;
            let mut push = |key, item| {
                self.rows.push(Entry {
                    key,
                    group: i,
                    item,
                })
            };
            push(format!("project-{id}"), Item::Project);
            if !g.open {
                continue;
            }
            if let Some(page) = &g.page {
                for (n, t) in page.sessions.iter().enumerate() {
                    push(t.id.clone(), Item::Thread(n))
                }
            }
            if g.loading
                || g.error.is_some()
                || g.page.as_ref().is_none_or(|p| p.sessions.is_empty())
            {
                push(format!("status-{id}"), Item::Status)
            } else if g.page.as_ref().is_some_and(|p| p.next.is_some()) {
                push(format!("more-{id}"), Item::More)
            }
        }
    }
}
impl State {
    pub fn register_project(&mut self, project: Project) -> usize {
        if let Some(index) = self
            .sidebar
            .projects
            .iter()
            .position(|p| p.id == project.id)
        {
            self.sidebar.groups[index].open = true;
            self.sidebar.rebuild();
            return index;
        }
        let index = self.sidebar.projects.len();
        self.sidebar.projects.push(project);
        self.sidebar.groups.push(Group {
            open: true,
            ..Group::default()
        });
        self.sidebar.rebuild();
        index
    }
    pub fn refresh_threads(&mut self) {
        let i = self.project;
        let Some(group) = self.sidebar.groups.get_mut(i) else {
            return;
        };
        if group.loading {
            return;
        }
        group.loading = true;
        let id = self.sidebar.projects[i].id.clone();
        self.request(
            move |api| page(api, &id, None),
            move |s, result| {
                let g = &mut s.sidebar.groups[i];
                g.loading = false;
                match result {
                    Ok(page) => {
                        g.page = Some(page);
                        g.error = None
                    }
                    Err(error) => g.error = Some(error),
                }
                s.sidebar.rebuild()
            },
        )
    }
    fn expand(&mut self, i: usize, toggle: bool) {
        let group = &mut self.sidebar.groups[i];
        if toggle {
            group.open = !group.open;
        }
        if !group.open || group.loading || (toggle && group.page.is_some()) {
            self.sidebar.rebuild();
            return;
        }
        group.loading = true;
        let cursor = group.page.as_ref().and_then(|p| p.next.clone());
        let id = self.sidebar.projects[i].id.clone();
        self.sidebar.rebuild();
        self.request(
            move |api| page(api, &id, cursor.as_deref()),
            move |s, result| {
                let group = &mut s.sidebar.groups[i];
                group.loading = false;
                group.error = None;
                match result {
                    Ok(mut next) => {
                        if let Some(prev) = &mut group.page {
                            prev.next = next.next;
                            prev.sessions.append(&mut next.sessions);
                        } else {
                            group.page = Some(next)
                        }
                    }
                    Err(e) => group.error = Some(e),
                }
                s.sidebar.rebuild();
            },
        );
    }
}
fn entry(s: &State, n: usize, t: Theme) -> El {
    let e = &s.sidebar.rows[n];
    let i = e.group;
    let group = &s.sidebar.groups[i];
    let button = |name: &str| t.button(&e.key, name).w_full().h(32.);
    match e.item {
        Item::Project => {
            let name = s.sidebar.projects[i].title();
            row()
                .w_full()
                .center_y()
                .child(
                    t.button(&e.key, name)
                        .h(32.)
                        .grow(1.)
                        .shrink()
                        .min_w(0.)
                        .child(label(if group.open { "⌄" } else { "›" }, 15., 500., t.muted).w(12.))
                        .child(label(name, 13., 600., t.ink))
                        .on_press(move |s: &mut State| s.expand(i, true)),
                )
                .child(
                    t.button(&format!("new-{i}"), "New thread")
                        .child(label("+", 18., 450., t.secondary))
                        .on_press(move |s: &mut State| s.new_thread(i)),
                )
        }
        Item::Thread(j) => {
            let thread = &group.page.as_ref().unwrap().sessions[j];
            let selected = s.thread.as_ref().is_some_and(|v| v.id == thread.id);
            let b = button(&thread.title).pl(29.);
            let b = if selected { b.fill(t.selected) } else { b };
            b.child(label(&thread.title, 13., 400., t.secondary).grow(1.))
                .child(label(&age(thread.updated), 11., 400., t.muted))
                .on_press(move |s: &mut State| {
                    let thread = s.sidebar.groups[i].page.as_ref().unwrap().sessions[j].clone();
                    s.open(i, thread);
                })
        }
        Item::More => button("Show more")
            .pl(29.)
            .child(label("Show more", 12., 500., t.muted))
            .on_press(move |s: &mut State| s.expand(i, false)),
        Item::Status => {
            if let Some(err) = &group.error {
                return button("Retry")
                    .child(label(&format!("Retry · {err}"), 12., 500., t.error))
                    .on_press(move |s: &mut State| s.expand(i, false));
            }
            row().h(32.).pl(29.).center_y().child(label(
                if group.loading {
                    "Loading…"
                } else {
                    "No threads"
                },
                12.,
                400.,
                t.muted,
            ))
        }
    }
}
fn age(ms: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let min = (now - ms / 1000) / 60;
    match min {
        ..=0 => "now".into(),
        1..60 => format!("{min}m"),
        60..1440 => format!("{}h", min / 60),
        _ => format!("{}d", min / 1440),
    }
}
pub fn view(s: &State, t: Theme) -> El {
    let list = col()
        .key("thread-rows")
        .w_full()
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            s.sidebar.rows.len(),
            32.,
            |s: &State, n| s.sidebar.rows[n].key.as_str().into(),
            move |s: &State, n| entry(s, n, t),
        )
        .virtual_rows_version(s.sidebar.version);
    let status = if s.stream.offline {
        t.error
    } else if s.api.is_some() {
        t.success
    } else {
        t.muted
    };
    col()
        .w(300.)
        .h_full()
        .px(10.)
        .pb(12.)
        .fill(t.under)
        .child(
            row()
                .h(40.)
                .w_full()
                .window_drag()
                .child(spacer())
                .center_y()
                .child(
                    t.button("hide-sidebar", "Hide sidebar")
                        .child(label("◧", 18., 400., t.secondary))
                        .on_press(|s: &mut State| s.hidden = true),
                ),
        )
        .child(
            row()
                .h(46.)
                .px(8.)
                .center_y()
                .child(el().size(26., 26.).pixels(&s.logo))
                .child(label("open", 18., 800., t.muted).pl(8.))
                .child(label("codex", 18., 800., t.ink))
                .child(spacer())
                .child(
                    t.button("search", "Search threads")
                        .help("Search threads  ⌘K")
                        .child(label("Search", 13., 500., t.secondary))
                        .on_press(|s: &mut State, tx: &mut rune::Tx| s.lookup(false, tx)),
                ),
        )
        .child(
            row()
                .h(36.)
                .w_full()
                .px(10.)
                .center_y()
                .child(label("Projects", 12., 550., t.muted))
                .child(spacer())
                .child(
                    t.button("refresh-threads", "Refresh current project")
                        .help("Refresh current project")
                        .child(label("↻", 15., 450., t.secondary))
                        .on_press(State::refresh_threads),
                )
                .child(
                    t.button("open-project", "Open project")
                        .help("Open project  ⌘O")
                        .child(label("+", 16., 500., t.secondary))
                        .on_press(|s: &mut State, tx: &mut rune::Tx| s.lookup(true, tx)),
                ),
        )
        .child(
            col()
                .key("threads")
                .h(0.)
                .grow(1.)
                .w_full()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
        .child(
            row()
                .h(32.)
                .px(10.)
                .center_y()
                .gap(8.)
                .child(el().size(7., 7.).radius(4.).fill(status))
                .child(label(
                    if s.stream.offline {
                        "Reconnecting…"
                    } else {
                        &s.status
                    },
                    12.,
                    450.,
                    t.muted,
                )),
        )
}
