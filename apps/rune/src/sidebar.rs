use crate::{
    State,
    api::{Api, Result},
    theme::*,
};
use rune::{El, ScrollSpec, col, el, row};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
mod actions;
pub mod projects;
use actions::{Live, Menu, append, merge};
pub use actions::{overlay, thread_actions};

#[derive(Clone, Deserialize)]
pub struct Project {
    #[serde(default)]
    time: ProjectTime,
    pub vcs: Option<String>,
    pub id: String,
    pub canonical: String,
    pub name: Option<String>,
    #[serde(default)]
    pub icon: serde_json::Value,
}
#[derive(Clone, Default, Deserialize)]
struct ProjectTime {
    active: Option<i64>,
    updated: Option<i64>,
}
impl Project {
    fn image(&self) -> Option<&str> {
        self.icon["override"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                if self.icon["color"].is_null() {
                    self.icon["url"].as_str()
                } else {
                    None
                }
            })
    }
    pub fn color(&self, default: rune::Color) -> rune::Color {
        crate::settings::COLORS
            .iter()
            .find(|v| self.icon["color"] == v.0)
            .map_or(default, |v| rune::Color::srgb(v.1))
    }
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
    #[serde(default, rename = "projectID")]
    pub project_id: String,
    #[serde(default)]
    pub time: Time,
    pub fork: Option<serde_json::Value>,
    pub pinned: Option<f64>,
    pub done: Option<f64>,
    #[serde(default)]
    pub muted: bool,
    pub unread: Option<String>,
    pub id: String,
    pub title: String,
    pub directory: String,
    #[serde(rename = "updatedAt")]
    pub updated: i64,
}
#[derive(Default, Clone, Deserialize)]
pub struct Time {
    #[serde(default)]
    created: i64,
    idle: Option<i64>,
    viewed: Option<i64>,
}
impl Thread {
    fn activity(&self) -> i64 {
        self.time.idle.unwrap_or(if self.time.created > 0 {
            self.time.created
        } else {
            self.updated
        })
    }
    fn settled(&self) -> bool {
        self.done.is_some_and(|d| d >= self.activity() as f64)
    }
    fn unread(&self) -> bool {
        self.unread.is_some()
            || self.time.idle.unwrap_or_default() > self.time.viewed.unwrap_or_default()
    }
}
impl Sidebar {
    pub fn running(&self, id: &str) -> bool {
        self.live.running.contains(id)
    }
    pub fn active_ids(&self) -> impl Iterator<Item = &String> {
        self.live.running.iter()
    }
}
#[derive(Deserialize)]
struct Page {
    sessions: Vec<Thread>,
    #[serde(rename = "nextCursor")]
    next: Option<String>,
}
#[derive(Default)]
struct Group {
    epoch: u64,
    visible: usize,
    open: bool,
    loading: bool,
    error: Option<String>,
    page: Option<Page>,
}
enum Item {
    Heading,
    Pinned,
    EmptyFocus,
    EmptyInactive,
    EmptyProjects,
    Project,
    Thread(usize),
    Focus(usize),
    Inactive,
    FocusMore,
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
    pub catalog_read: rune::Latest<crate::Update>,
    by_id: HashMap<String, usize>,
    by_folder: HashMap<String, usize>,
    pub live_read: rune::Latest<crate::Update>,
    pub focus_read: rune::Latest<crate::Update>,
    pub pin_read: rune::Latest<crate::Update>,
    pub attention_read: rune::Latest<crate::Update>,
    pub recheck_pins: bool,
    pub due: Option<std::time::Instant>,
    live: Live,
    menu: Option<Menu>,
    hints: bool,
    advance: Option<(u64, String, String)>,
    bulk: actions::Bulk,
    all: Option<Page>,
    inactive: bool,
    inactive_limit: usize,
    hidden_inactive: bool,
    pin_drag: Option<(String, Option<usize>)>,
    next_minute: Option<std::time::Instant>,
    excluded: HashSet<String>,
    filter: Option<Vec<String>>,
    brand_menu: Option<usize>,
    icons: projects::Icons,
    busy: bool,
    notice: Option<String>,
    pub focused: bool,
    pub seen: actions::Seen,
    focus: bool,
    pub projects: Vec<Project>,
    opened: Vec<usize>,
    pub picker: projects::Picker,
    groups: Vec<Group>,
    rows: Vec<Entry>,
    version: u64,
}

fn page(api: &Api, scope: (&'static str, String), cursor: Option<&str>) -> Result<Page> {
    let mut query = vec![(scope.0, scope.1.as_str())];
    if let Some(c) = cursor {
        query.push(("cursor", c));
    }
    api.get("/sessions", &query)
}

impl Sidebar {
    // Navigation, callbacks and history use stable folder indices. OpenCode
    // may have several historical IDs for a folder, or none before first use.
    fn folder(&mut self, directory: &str) -> usize {
        if let Some(&i) = self.by_folder.get(directory) {
            return i;
        }
        let i = self.projects.len();
        self.by_folder.insert(directory.into(), i);
        self.projects.push(Project {
            canonical: directory.into(),
            id: String::new(),
            time: Default::default(),
            name: None,
            vcs: None,
            icon: Default::default(),
        });
        self.groups.push(Group::default());
        i
    }
    pub fn thread_folder(&mut self, thread: &Thread) -> usize {
        self.by_id
            .get(&thread.project_id)
            .copied()
            .unwrap_or_else(|| self.folder(&thread.directory))
    }
    fn catalog(&mut self, projects: Vec<Project>) {
        // The service puts the preferred identity first for each canonical path.
        let mut seen = HashSet::new();
        for p in projects {
            let i = self.folder(&p.canonical);
            if seen.insert(i) {
                self.metadata(i, p)
            } else {
                self.by_id.insert(p.id, i);
            }
        }
    }
    fn scope(&self, i: usize) -> (&'static str, String) {
        let p = &self.projects[i];
        if p.vcs.is_some() {
            ("project", p.id.clone())
        } else {
            ("directory", p.canonical.clone())
        }
    }
    pub fn restore(&mut self, prefs: &crate::composer::Preferences) -> usize {
        self.focus = prefs.focus;
        self.recheck_pins = true;
        self.excluded = prefs.excluded.iter().cloned().collect();
        let mut seen = HashSet::new();
        self.opened = prefs
            .opened
            .iter()
            .map(|path| self.folder(path))
            .filter(|i| seen.insert(*i))
            .collect();
        let current = prefs
            .selected
            .as_ref()
            .map(|path| self.folder(path))
            .unwrap_or(usize::MAX);
        self.rebuild();
        current
    }
    pub fn icon(&self, i: usize, _t: Theme, size: f32) -> El {
        let p = &self.projects[i];
        if let Some(pixels) = self.icons.get(i) {
            return el()
                .size(size, size)
                .radius(size * 0.25)
                .pixels_fit(pixels, rune::SurfaceFit::Fill);
        }
        let fallback = Self::initial(
            p.title(),
            size,
            p.color(rune::Color::srgb(crate::settings::COLORS[0].1)),
        );
        if p.image().is_none() {
            return fallback;
        }
        fallback
            .key(format!("icon-{i}-{}", self.icons.revision(i)))
            .on_intersection(Default::default(), move |s: &mut State, e, _| {
                if e.is_intersecting {
                    s.fetch_icon(i)
                }
            })
    }
    pub(crate) fn initial(name: &str, size: f32, color: rune::Color) -> El {
        let initial = name
            .trim()
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        el().size(size, size)
            .radius(size * 0.25)
            .fill(color)
            .center()
            .child(label(
                &initial,
                size * 0.625,
                500.,
                rune::Color::srgb(0xffffff),
            ))
    }
    fn folder_name<'a>(&'a self, dir: &'a str) -> &'a str {
        self.by_folder
            .get(dir)
            .map(|&i| self.projects[i].title())
            .unwrap_or_else(|| {
                Path::new(dir)
                    .file_name()
                    .and_then(|v| v.to_str())
                    .unwrap_or(dir)
            })
    }
    fn folder_icon(&self, dir: &str, t: Theme) -> El {
        if let Some(&i) = self.by_folder.get(dir) {
            self.icon(i, t, 16.)
        } else {
            Self::initial(
                self.folder_name(dir),
                16.,
                rune::Color::srgb(crate::settings::COLORS[0].1),
            )
        }
    }
    pub fn replace_project(&mut self, i: usize, p: Project) {
        self.catalog_read.cancel();
        self.metadata(i, p);
        self.rebuild()
    }
    fn metadata(&mut self, i: usize, p: Project) {
        self.by_id.insert(p.id.clone(), i);
        if self.projects[i].id != p.id || self.projects[i].vcs != p.vcs {
            let group = &mut self.groups[i];
            group.epoch += 1;
            group.loading = false;
            group.page = None;
            group.error = None;
        }
        if self.projects[i].image() != p.image() {
            self.icons.invalidate(i)
        }
        self.projects[i] = p;
    }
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
    pub fn load(api: &Api) -> Result<(Self, Option<(usize, Thread)>)> {
        let mut sidebar = Self::default();
        sidebar.catalog(api.get("/projects", &[])?);
        let mut selected = None;
        if let Ok(id) = std::env::var("OPENCODEX_SESSION") {
            if !id.starts_with("ses_")
                || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err("Invalid OPENCODEX_SESSION".into());
            }
            let info: serde_json::Value = api.get(&format!("/sessions/{id}"), &[])?;
            let thread = crate::composer::thread_info(info)?;
            selected = Some((sidebar.thread_folder(&thread), thread));
        }
        sidebar.rebuild();
        Ok((sidebar, selected))
    }
    fn rebuild(&mut self) {
        self.version += 1;
        self.rows.clear();
        self.focus_rows();
        let pins = self.live.pins.len();
        if pins > 0 {
            self.rows.insert(
                0,
                Entry {
                    key: "pinned-heading".into(),
                    group: 0,
                    item: Item::Pinned,
                },
            );
        }
        self.rows.insert(
            pins + usize::from(pins > 0),
            Entry {
                key: "thread-heading".into(),
                group: 0,
                item: Item::Heading,
            },
        );
        if self.focus {
            return;
        }
        if self.opened.is_empty() {
            self.rows.push(Entry {
                key: "no-projects".into(),
                group: 0,
                item: Item::EmptyProjects,
            });
        }
        for &i in &self.opened {
            let g = &self.groups[i];
            let id = if self.projects[i].id.is_empty() {
                format!("folder-{i}")
            } else {
                self.projects[i].id.clone()
            };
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
                let mut items = page
                    .sessions
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| !self.live.pins.contains(&t.id))
                    .collect::<Vec<_>>();
                items.sort_by_key(|(_, t)| {
                    std::cmp::Reverse(if self.live.running.contains(&t.id) {
                        t.updated
                    } else {
                        t.activity()
                    })
                });
                let limit = g.visible.max(4);
                for &(n, t) in items.iter().take(limit) {
                    push(t.id.clone(), Item::Thread(n))
                }
                if items.len() > limit {
                    push(format!("more-{id}"), Item::More);
                    continue;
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
    pub fn select_folder(&mut self) {
        let sb = &mut self.sidebar;
        sb.picker.reset();
        let i = self.project;
        self.prefs.selected = sb.projects.get(i).map(|p| p.canonical.clone());
        let Some(group) = sb.groups.get_mut(i) else {
            return;
        };
        if !sb.opened.contains(&i) {
            sb.opened.insert(0, i);
            self.prefs.opened = sb
                .opened
                .iter()
                .map(|&n| sb.projects[n].canonical.clone())
                .collect();
        }
        let load = group.page.is_none() && !group.loading;
        if !group.open {
            group.open = true;
            sb.rebuild()
        }
        if load {
            self.refresh_group(i)
        }
    }
    pub fn close_project(&mut self, i: usize) {
        self.sidebar.groups[i] = Group {
            epoch: self.sidebar.groups[i].epoch + 1,
            ..Group::default()
        };
        self.sidebar.opened.retain(|&n| n != i);
        self.prefs
            .opened
            .retain(|p| *p != self.sidebar.projects[i].canonical);
        self.sidebar.rebuild();
        if self.project == i {
            let next = self.sidebar.opened.first().copied().unwrap_or(usize::MAX);
            self.new_thread(next)
        }
    }
    pub fn register_project(&mut self, project: Project) -> usize {
        let index = self.sidebar.folder(&project.canonical);
        self.sidebar.replace_project(index, project);
        self.load_open_groups();
        index
    }
    fn load_open_groups(&mut self) {
        for i in self.sidebar.opened.clone() {
            let g = &self.sidebar.groups[i];
            if g.open && !g.loading && g.page.is_none() && g.error.is_none() {
                self.refresh_group(i)
            }
        }
    }
    pub fn refresh_projects(&mut self) {
        self.latest(
            |s| &s.sidebar.catalog_read,
            |api| api.get("/projects", &[]),
            |s, r| match r {
                Ok(items) => {
                    s.sidebar.catalog(items);
                    s.sidebar.rebuild();
                    s.load_open_groups();
                    s.check_checkout()
                }
                Err(e) => s.sidebar.notice = Some(e),
            },
        )
    }
    pub fn refresh_threads(&mut self) {
        self.refresh_group(self.project);
        self.sidebar_due()
    }
    fn refresh_group(&mut self, i: usize) {
        let Some(group) = self.sidebar.groups.get_mut(i) else {
            return;
        };
        if group.loading {
            return;
        }
        group.loading = true;
        let epoch = group.epoch;
        let scope = self.sidebar.scope(i);
        self.request(
            move |api| page(api, scope, None),
            move |s, result| {
                let g = &mut s.sidebar.groups[i];
                if g.epoch != epoch {
                    return;
                }
                g.loading = false;
                match result {
                    Ok(page) => {
                        g.page = Some(merge(g.page.take(), page));
                        g.error = None
                    }
                    Err(error) => g.error = Some(error),
                }
                s.sidebar.rebuild();
                s.index_pins()
            },
        )
    }
    fn expand(&mut self, i: usize, toggle: bool) {
        if toggle && !self.sidebar.groups[i].open && i != self.project {
            return self.new_thread(i);
        }
        let group = &mut self.sidebar.groups[i];
        if toggle {
            group.open = !group.open;
        } else if group.error.is_none() {
            let limit = group.visible.max(4);
            group.visible = limit + 4;
            if group.page.as_ref().is_some_and(|p| {
                p.sessions
                    .iter()
                    .filter(|v| !self.sidebar.live.pins.contains(&v.id))
                    .count()
                    > limit
            }) {
                self.sidebar.rebuild();
                return;
            }
        }
        if !group.open || group.loading || (toggle && group.page.is_some()) {
            self.sidebar.rebuild();
            return;
        }
        group.loading = true;
        let epoch = group.epoch;
        let cursor = group.page.as_ref().and_then(|p| p.next.clone());
        let scope = self.sidebar.scope(i);
        self.sidebar.rebuild();
        self.request(
            move |api| page(api, scope, cursor.as_deref()),
            move |s, result| {
                let group = &mut s.sidebar.groups[i];
                if group.epoch != epoch {
                    return;
                }
                group.loading = false;
                group.error = None;
                match result {
                    Ok(mut next) => {
                        if let Some(prev) = &mut group.page {
                            prev.next = next.next;
                            append(prev, &mut next.sessions);
                        } else {
                            group.page = Some(next)
                        }
                    }
                    Err(e) => group.error = Some(e),
                }
                s.sidebar.rebuild();
                s.index_pins()
            },
        );
    }
}
fn entry(s: &State, n: usize, t: Theme) -> El {
    let e = &s.sidebar.rows[n];
    let i = e.group;
    let button = |name: &str| t.button(&e.key, name).w_full().h(32.);
    match e.item {
        Item::Pinned => row()
            .h(35.)
            .pb(7.)
            .pl(8.)
            .center_y()
            .child(label("Pinned", 12., 500., t.muted)),
        Item::Heading => heading(s, t),
        Item::EmptyProjects => row().h(32.).pl(8.).center_y().child(label(
            "Open a project to get started.",
            12.,
            400.,
            t.muted,
        )),
        Item::EmptyInactive => {
            row()
                .h(32.)
                .pl(8.)
                .center_y()
                .child(label("No inactive threads", 13., 400., t.muted))
        }
        Item::EmptyFocus => {
            row()
                .h(32.)
                .pl(8.)
                .center_y()
                .child(label("Nothing needs focus", 13., 400., t.muted))
        }
        Item::Project => {
            let name = s.sidebar.projects[i].title();
            row()
                .w_full()
                .hover_group()
                .center_y()
                .child(
                    t.button(&e.key, name)
                        .h(32.)
                        .grow(1.)
                        .shrink()
                        .min_w(0.)
                        .child(if s.sidebar.projects[i].icon.is_object() {
                            s.sidebar.icon(i, t, 16.)
                        } else {
                            symbol(
                                &glyph::Folder01,
                                16.,
                                s.sidebar.projects[i].color(t.secondary),
                            )
                        })
                        .child(label(name, 13., 400., t.secondary))
                        .on_press(move |s: &mut State| s.expand(i, true)),
                )
                .child(
                    t.icon(
                        &format!("new-{i}"),
                        &format!("New chat in {name}"),
                        &glyph::Add01,
                    )
                    .group_opacity(0., 1.)
                    .on_press(move |s: &mut State| s.new_thread(i)),
                )
                .child(
                    t.icon(
                        &format!("close-project-{i}"),
                        &format!("Close project {name}"),
                        &glyph::Cancel01,
                    )
                    .group_opacity(0., 1.)
                    .on_press(move |s: &mut State| s.close_project(i)),
                )
        }
        Item::Thread(_) | Item::Focus(_) => actions::thread(s, t, n),
        Item::Inactive => button("Inactive")
            .h(48.)
            .pt(12.)
            .child(label("Inactive", 12., 550., t.muted))
            .child(symbol(
                if s.sidebar.inactive {
                    &glyph::ArrowDown01
                } else {
                    &glyph::ArrowRight01
                },
                13.,
                t.muted,
            ))
            .on_press(|s: &mut State| {
                s.sidebar.inactive = !s.sidebar.inactive;
                s.sidebar.rebuild()
            }),
        Item::FocusMore => button("Show more")
            .child(label("Show more", 12., 500., t.muted))
            .on_press(|s: &mut State| {
                s.sidebar.inactive_limit = s.sidebar.inactive_limit.max(10) + 10;
                if s.sidebar.hidden_inactive {
                    s.sidebar.rebuild()
                } else {
                    s.load_focus(true)
                }
            }),
        Item::More => button("Show more")
            .pl(32.)
            .child(label("Show more", 12., 500., t.muted))
            .on_press(move |s: &mut State| s.expand(i, false)),
        Item::Status => {
            let group = &s.sidebar.groups[i];
            if let Some(err) = &group.error {
                return button("Retry")
                    .child(label(&format!("Retry · {err}"), 12., 500., t.error))
                    .on_press(move |s: &mut State| s.expand(i, false));
            }
            row().h(32.).pl(29.).center_y().child(label(
                if group.loading {
                    "Loading…"
                } else {
                    "No threads yet"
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
pub fn brand(s: &State, t: Theme, wordmark: bool) -> El {
    let mut logo = row().center_y().child(el().size(24., 24.).pixels(&s.logo));
    if wordmark {
        logo = logo
            .child(label("open", 18., 800., t.muted).pl(5.))
            .child(label("codex", 18., 800., t.ink))
    }
    logo = logo.child(el().w(7.)).child(
        row()
            .size(29., 16.)
            .center()
            .radius(4.)
            .fill(t.project_blue)
            .child(label("Dev", 10., 600., rune::Color::srgb(0xffffff))),
    );
    if wordmark {
        logo = logo
            .key("brand")
            .role("button")
            .focusable(true)
            .label("OpenCodex Dev menu")
            .child(el().w(5.))
            .child(symbol(&glyph::ArrowDown01, 10., t.muted))
            .on_press(|s: &mut State| s.sidebar.brand_menu = Some(0))
    }
    logo
}
pub fn view(s: &State, t: Theme, leading: f32) -> El {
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
        .virtual_rows_version((s.sidebar.version, s.sidebar.hints));
    let nav = |key: &str, name: &str, svg: &'static rune::Icon| {
        let b = t
            .button(key, name)
            .w_full()
            .h(32.)
            .px(8.)
            .gap(9.)
            .child(symbol(svg, 16., t.ink))
            .child(label(name, 13.5, 400., t.ink));
        if s.board.title == Some(name) {
            b.fill(t.selected)
        } else {
            b
        }
    };
    let header = col()
        .w(300.)
        .h_full()
        .px(10.)
        .pb(10.)
        .fill(t.under)
        .child(
            row()
                .h(40.)
                .w_full()
                .window_drag()
                .pl(if leading > 0. { leading + 2. } else { 0. })
                .child(
                    t.icon("go-back", "Go back", &glyph::ArrowLeft02)
                        .on_press(|s: &mut State| s.back(false)),
                )
                .child(
                    t.icon("go-forward", "Go forward", &glyph::ArrowRight02)
                        .on_press(|s: &mut State| s.back(true)),
                )
                .child(spacer())
                .center_y()
                .child(
                    t.icon("hide-sidebar", "Hide sidebar", &glyph::PanelLeftClose)
                        .on_press(|s: &mut State| {
                            if s.settings.active() {
                                s.leave_settings()
                            } else {
                                s.hidden = true
                            }
                        }),
                ),
        )
        .child(
            row()
                .h(44.)
                .pl(8.)
                .center_y()
                .child(brand(s, t, true))
                .child(spacer())
                .child(
                    t.icon("search", "Search threads", &glyph::Search01)
                        .help("Search threads  ⌘K")
                        .on_press(|s: &mut State, tx: &mut rune::Tx| {
                            s.leave_settings();
                            s.lookup(false, tx)
                        }),
                ),
        )
        .child(el().h(4.));
    if s.settings.active() {
        return header.child(crate::settings::nav(s, t));
    }
    header
        .child(
            nav("new-thread", "New thread", &glyph::PencilEdit02)
                .disabled(s.directory().is_none())
                .opacity(if s.directory().is_none() { 0.45 } else { 1. })
                .on_press(|s: &mut State| {
                    if s.directory().is_some() {
                        s.new_thread(s.project)
                    }
                }),
        )
        .child(
            nav("open-project", "Open project", &glyph::FolderOpen)
                .on_press(|s: &mut State, tx: &mut rune::Tx| s.lookup(true, tx)),
        )
        .child(nav("tasks", "Tasks", &glyph::CheckList).on_press(|s: &mut State| s.board("Tasks")))
        .child(
            nav("apps", "Apps", &glyph::GridView)
                .fill(
                    if s.board.title == Some("Apps") && s.apps.detail.is_none() {
                        t.selected
                    } else {
                        t.under
                    },
                )
                .on_press(|s: &mut State| s.board("Apps")),
        )
        .child(crate::apps::sidebar(s, t))
        .child(el().h(18.))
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
        .child(actions::toolbar(s, t))
        .child(
            row()
                .h(32.)
                .pl(8.)
                .center_y()
                .gap(8.)
                .child(
                    t.button("settings", "Settings")
                        .px(0.)
                        .help(s.status.clone())
                        .child(symbol(&glyph::Settings01, 16., t.secondary))
                        .child(label(
                            if s.stream.offline {
                                "Settings · Reconnecting…"
                            } else {
                                "Settings"
                            },
                            13.5,
                            400.,
                            t.secondary,
                        ))
                        .on_press(|s: &mut State| s.settings("general")),
                )
                .child(spacer())
                .child(
                    t.icon("usage", "Usage", &glyph::DashboardSpeed01)
                        .on_press(|s: &mut State| s.settings("usage")),
                ),
        )
}
fn heading(s: &State, t: Theme) -> El {
    let offset = if s.sidebar.live.pins.is_empty() {
        0.
    } else {
        14.
    };
    row()
        .h(35. + offset)
        .pt(offset)
        .pb(7.)
        .w_full()
        .pl(8.)
        .center_y()
        .child(label(
            if s.sidebar.focus { "Focus" } else { "Projects" },
            12.,
            500.,
            t.muted,
        ))
        .child(spacer())
        .child(if s.sidebar.focus {
            t.icon(
                "filter-projects",
                "Filter projects",
                &glyph::FilterHorizontal,
            )
            .fill(if s.sidebar.excluded.is_empty() {
                t.under
            } else {
                t.selected
            })
            .on_press(|s: &mut State, tx: &mut rune::Tx| s.sidebar.show_filter(tx))
        } else {
            el()
        })
        .child(
            t.icon("focus", "Focus view", &glyph::Inbox)
                .fill(if s.sidebar.focus { t.selected } else { t.under })
                .on_press(|s: &mut State| {
                    s.sidebar.focus = !s.sidebar.focus;
                    s.prefs.focus = s.sidebar.focus;
                    s.sidebar.bulk = Default::default();
                    s.sidebar.inactive = false;
                    s.sidebar.inactive_limit = 10;
                    s.sidebar.rebuild();
                    if s.sidebar.focus {
                        s.load_focus(false)
                    }
                }),
        )
}
