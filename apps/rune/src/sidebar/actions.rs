use super::*;
use rune::{Key, Mods, Tx};
use serde_json::{Value, json};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub(super) struct Live {
    pub running: HashSet<String>,
    pub pins: HashSet<String>,
    attention: HashMap<String, String>,
}
#[derive(Default)]
pub(super) struct Bulk {
    picked: HashSet<String>,
    anchor: Option<String>,
    undo: Vec<String>,
}
pub(super) struct Menu {
    at: (f32, f32),
    target: Thread,
    cursor: Option<usize>,
}
#[derive(Default)]
pub struct Seen {
    opened: bool,
    last: i64,
}
pub(super) fn append(prev: &mut Page, next: &mut Vec<Thread>) {
    let ids: HashSet<_> = prev.sessions.iter().map(|t| &t.id).collect();
    next.retain(|t| !ids.contains(&t.id));
    prev.sessions.append(next);
}
// A refresh replaces the head without discarding older, explicitly loaded pages.
pub(super) fn merge(old: Option<Page>, mut page: Page) -> Page {
    if page.next.is_some()
        && let Some(mut old) = old
        && old.sessions.len() > page.sessions.len()
    {
        append(&mut page, &mut old.sessions);
        page.next = old.next;
    }
    page
}
impl Sidebar {
    pub(super) fn focus_rows(&mut self) {
        self.live.pins.clear();
        let Some(all) = &self.all else { return };
        let cutoff = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
            - 259_200_000;
        let projects: HashMap<_, _> = self
            .projects
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.as_str(), i))
            .collect();
        let mut rows = vec![];
        for (index, t) in all.sessions.iter().enumerate() {
            let Some(&group) = projects.get(t.project_id.as_str()) else {
                continue;
            };
            let request = self.live.attention.contains_key(&t.id);
            let running = self.live.running.contains(&t.id);
            let (section, rank, age) = if let Some(pinned) = t.pinned {
                self.live.pins.insert(t.id.clone());
                (0, 0, pinned.to_bits())
            } else if !self.focus || !request && self.excluded.contains(&t.directory) {
                continue;
            } else if !request && !running && (t.settled() || t.activity() < cutoff) {
                if !self.inactive {
                    continue;
                }
                (2, 0, t.activity() as u64)
            } else {
                (
                    1,
                    if request {
                        0
                    } else if running {
                        1
                    } else if t.unread() {
                        0
                    } else {
                        2
                    },
                    t.activity() as u64,
                )
            };
            rows.push((
                (section, rank, std::cmp::Reverse(age)),
                Entry {
                    key: t.id.clone(),
                    group,
                    item: Item::Focus(index),
                },
            ))
        }
        rows.sort_by_key(|v| v.0);
        let split = rows.partition_point(|v| v.0.0 < 2);
        self.rows.extend(rows.into_iter().map(|v| v.1));
        if self.focus && !self.groups.is_empty() {
            self.rows.insert(
                split,
                Entry {
                    key: "inactive".into(),
                    group: 0,
                    item: Item::Inactive,
                },
            );
            if self.inactive && all.next.is_some() {
                self.rows.push(Entry {
                    key: "focus-more".into(),
                    group: 0,
                    item: Item::FocusMore,
                })
            }
        }
    }
    pub(super) fn row(&self, n: usize) -> Option<&Thread> {
        let entry = self.rows.get(n)?;
        match entry.item {
            Item::Focus(i) => self.all.as_ref()?.sessions.get(i),
            Item::Thread(i) => self.groups[entry.group].page.as_ref()?.sessions.get(i),
            _ => None,
        }
    }
    fn pick(&mut self, id: String, range: bool, current: Option<&str>) {
        let anchor = self.bulk.anchor.as_deref().or(current);
        if range
            && let Some(a) = self
                .rows
                .iter()
                .position(|r| Some(r.key.as_str()) == anchor)
            && let Some(b) = self.rows.iter().position(|r| r.key == id)
        {
            self.bulk.picked.extend(
                self.rows[a.min(b)..=a.max(b)]
                    .iter()
                    .filter(|r| matches!(r.item, Item::Focus(_)))
                    .map(|r| r.key.clone()),
            );
        } else if !self.bulk.picked.remove(&id) {
            self.bulk.picked.insert(id.clone());
        }
        self.bulk.anchor = Some(id);
        self.version += 1;
    }
    fn ready(&self) -> Vec<String> {
        self.bulk
            .picked
            .difference(&self.live.running)
            .cloned()
            .collect()
    }
    fn clear(&mut self) {
        self.bulk = Bulk::default();
        self.version += 1;
    }
    fn dismiss(&mut self) {
        self.brand_menu = None;
        self.menu = None;
        self.filtering = false;
    }
}
impl State {
    // Apply native events to every loaded copy, including older pages that
    // a refresh of the first page cannot reach.
    pub fn session_markers(&mut self, id: &str, metadata: Option<&Value>, idle: Option<i64>) {
        let sb = &mut self.sidebar;
        let mut changed = false;
        let pages = sb
            .groups
            .iter_mut()
            .filter_map(|g| g.page.as_mut())
            .chain(sb.all.iter_mut());
        let threads = pages
            .flat_map(|p| p.sessions.iter_mut())
            .chain(self.thread.iter_mut())
            .chain(sb.menu.iter_mut().map(|m| &mut m.target));
        for t in threads.filter(|t| t.id == id) {
            if let Some(m) = metadata {
                t.unread = m["opencodexUnread"].as_str().map(str::to_owned);
                t.muted = m["opencodexMuted"] == true;
                t.pinned = m["opencodexPinned"].as_f64();
                t.done = m["opencodexDone"].as_f64();
                changed = true;
            }
            if let Some(idle) = idle
                && idle > t.time.viewed.unwrap_or_default()
            {
                t.time.viewed = Some(idle);
                changed = true;
            }
        }
        if changed {
            sb.rebuild()
        }
    }
    fn drop_pin(&mut self, id: &str, dy: f32) {
        let sb = &self.sidebar;
        let Some(from) = sb.rows.iter().position(|v| v.key == id) else {
            return;
        };
        let Some(to) = from.checked_add_signed((dy / 32.).round() as isize) else {
            return;
        };
        if to == from || to >= sb.live.pins.len() {
            return;
        }
        let gap = if to > from { to + 1 } else { to };
        let above = gap.checked_sub(1).and_then(|i| sb.row(i)?.pinned);
        let below = sb.row(gap).and_then(|t| t.pinned);
        let pinned = match (above, below) {
            (Some(a), Some(b)) => (a + b) / 2.,
            (None, Some(b)) => b + 1.,
            (Some(a), None) => (a - 1.).max(a / 2.),
            _ => return,
        };
        self.thread_write(
            vec![id.into()],
            "focus",
            json!({"action":"pin","pinned":pinned}),
        )
    }
    pub fn sidebar_due(&mut self) {
        self.sidebar
            .due
            .get_or_insert_with(|| Instant::now() + Duration::from_millis(180));
    }
    pub fn poll_sidebar(&mut self, tx: &mut Tx) {
        if let Some(due) = self.sidebar.due {
            let wait = due.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                tx.wake_after(wait);
                return;
            }
            self.sidebar.due = None;
            self.sync_sidebar()
        }
    }
    pub fn sync_sidebar(&mut self) {
        self.load_focus(false);
        let dirs = self
            .sidebar
            .projects
            .iter()
            .map(|p| p.canonical.clone())
            .take(32)
            .collect::<Vec<_>>();
        self.latest(
            |s| &s.sidebar.live_read,
            move |api| {
                let active: HashMap<String, Value> = api.get("/sessions/active", &[])?;
                let query = dirs
                    .iter()
                    .map(|d| ("directory", d.as_str()))
                    .collect::<Vec<_>>();
                let attention = api.get("/attention", &query)?;
                Ok((active.into_keys().collect(), attention))
            },
            |s, result| match result {
                Ok((running, attention)) => {
                    s.sidebar.live.running = running;
                    s.sidebar.live.attention = attention;
                    s.sidebar.rebuild()
                }
                Err(e) => s.sidebar.notice = Some(e),
            },
        )
    }
    pub(super) fn load_focus(&mut self, more: bool) {
        let cursor = if more {
            self.sidebar.all.as_ref().and_then(|p| p.next.clone())
        } else {
            None
        };
        self.latest(
            |s| &s.sidebar.focus_read,
            move |api| {
                let mut q = vec![("search", "")];
                if let Some(cursor) = &cursor {
                    q.push(("cursor", cursor))
                }
                api.get::<Page>("/session-search", &q)
            },
            move |s, res| match res {
                Ok(mut page) => {
                    let sb = &mut s.sidebar;
                    if more && let Some(prev) = &mut sb.all {
                        prev.next = page.next;
                        append(prev, &mut page.sessions)
                    } else {
                        // Keep metadata in the project view in sync for background threads too.
                        let current: HashMap<_, _> =
                            page.sessions.iter().map(|v| (v.id.as_str(), v)).collect();
                        if let Some(thread) = &mut s.thread
                            && let Some(next) = current.get(thread.id.as_str())
                        {
                            *thread = (*next).clone()
                        }
                        for group in &mut sb.groups {
                            if let Some(p) = &mut group.page {
                                for thread in &mut p.sessions {
                                    if let Some(next) = current.get(thread.id.as_str()) {
                                        *thread = (*next).clone()
                                    }
                                }
                            }
                        }
                        sb.all = Some(merge(sb.all.take(), page));
                    }
                    sb.rebuild()
                }
                Err(e) => s.sidebar.notice = Some(e),
            },
        )
    }
    pub fn acknowledge(&mut self) {
        if self.headless
            || !self.sidebar.focused
            || self.settings.active()
            || self.board.title.is_some()
            || self.chat.info["id"] != self.drafts.key
        {
            return;
        }
        let seen = &mut self.sidebar.seen;
        let marker = if !seen.opened {
            self.chat.info["metadata"]["opencodexUnread"]
                .as_str()
                .map(str::to_owned)
        } else {
            None
        };
        seen.opened = true;
        let time = &self.chat.info["time"];
        let idle = time["idle"]
            .as_i64()
            .filter(|v| *v > seen.last.max(time["viewed"].as_i64().unwrap_or_default()));
        if idle.is_none() && marker.is_none() {
            return;
        }
        if let Some(at) = idle {
            seen.last = at
        }
        let id = self.drafts.key.clone();
        self.request(
            move |api| {
                if let Some(marker) = marker {
                    api.post(
                        &format!("/sessions/{id}/unread"),
                        json!({"action":"clear","marker":marker}),
                    )?;
                }
                if let Some(idle) = idle {
                    api.post(&format!("/sessions/{id}/view"), json!({"idle":idle}))?;
                }
                Ok(())
            },
            |s, r| match r {
                Ok(()) => s.sidebar_due(),
                Err(e) => s.sidebar.notice = Some(e),
            },
        )
    }
    fn thread_write(&mut self, ids: Vec<String>, route: &'static str, body: Value) {
        if ids.is_empty() || self.sidebar.busy {
            return;
        }
        self.sidebar.busy = true;
        let done = body["action"] == "done";
        let undo = body["action"] == "undone";
        self.request(
            move |api| {
                let mut success = vec![];
                let mut failures = vec![];
                for id in ids {
                    match api.post(&format!("/sessions/{id}/{route}"), body.clone()) {
                        Ok(_) => success.push(id),
                        Err(e) => failures.push(e),
                    }
                }
                Ok((success, failures))
            },
            move |s, result| {
                s.sidebar.busy = false;
                match result {
                    Ok((ids, errors)) => {
                        s.sidebar.notice = errors.first().cloned();
                        for id in &ids {
                            s.sidebar.bulk.picked.remove(id);
                        }
                        if ids.iter().any(|v| v == &s.drafts.key) {
                            s.refresh()
                        }
                        if done {
                            s.sidebar.bulk.undo = ids
                        } else if undo {
                            s.sidebar.bulk.undo.retain(|v| !ids.contains(v))
                        }
                        s.sync_sidebar()
                    }
                    Err(e) => s.sidebar.notice = Some(e),
                }
            },
        )
    }
    fn bulk_done(&mut self) {
        self.thread_write(self.sidebar.ready(), "focus", json!({"action":"done"}))
    }
    fn menu_action(&mut self, key: &str, tx: &mut Tx) {
        let Some(menu) = self.sidebar.menu.take() else {
            return;
        };
        let t = menu.target;
        let settled = t.settled();
        let id = t.id;
        let (route, input) = match key {
            "pin" => (
                "focus",
                json!({"action":if t.pinned.is_some(){"unpin"}else{"pin"}}),
            ),
            "done" => ("focus", json!({"action":if settled{"undone"}else{"done"}})),
            "unread" => ("unread", json!({"action":"mark"})),
            "mute" => ("mute", json!({"muted":!t.muted})),
            "retitle" => ("action", json!({"action":"regenerate-title"})),
            "copy" => return tx.copy(format!("opencodex://session/{id}")),
            "markdown" => return self.export_session(id, "markdown", tx),
            "json" => return self.export_session(id, "json", tx),
            "pick" => return self.sidebar.pick(id, false, None),
            "bulk" => return self.bulk_done(),
            "clear" => return self.sidebar.clear(),
            _ => return,
        };
        self.thread_write(vec![id], route, input)
    }
    pub fn sidebar_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        if let Some(i) = self.sidebar.brand_menu {
            let n = BRAND.len();
            let next = match e.key {
                Key::Escape | Key::Tab => {
                    self.sidebar.dismiss();
                    tx.focus("brand", false);
                    return e.key != Key::Tab;
                }
                Key::Enter => {
                    self.sidebar.dismiss();
                    self.settings(BRAND[i].0);
                    return true;
                }
                Key::Down => (i + 1) % n,
                Key::Up => (i + n - 1) % n,
                Key::Home => 0,
                Key::End => n - 1,
                _ => return true,
            };
            self.sidebar.brand_menu = Some(next);
            return true;
        }
        if let Some(menu) = &self.sidebar.menu {
            let items = options(&self.sidebar, &menu.target);
            let i = menu.cursor;
            let n = items.len();
            let next = match e.key {
                Key::Escape => {
                    self.sidebar.dismiss();
                    return true;
                }
                Key::Down => i.map_or(0, |v| (v + 1) % n),
                Key::Up => i.map_or(n - 1, |v| (v + n - 1) % n),
                Key::Home => 0,
                Key::End => n - 1,
                Key::Enter => {
                    if let Some((key, _, true)) = i.and_then(|i| items.get(i)) {
                        self.menu_action(key, tx)
                    }
                    return true;
                }
                _ => return true,
            };
            self.sidebar.menu.as_mut().unwrap().cursor = Some(next);
            return true;
        }
        if e.key == Key::Escape {
            if self.sidebar.filtering {
                self.sidebar.dismiss();
                return true;
            }
            if !self.sidebar.bulk.picked.is_empty() {
                self.sidebar.clear();
                return true;
            }
        }
        if e.key == Key::Enter && e.mods.cmd && !self.sidebar.bulk.picked.is_empty() {
            self.bulk_done();
            return true;
        }
        false
    }
}
pub(super) fn thread(s: &State, t: Theme, n: usize) -> El {
    let sb = &s.sidebar;
    let thread = sb.row(n).unwrap();
    let entry = &sb.rows[n];
    let i = entry.group;
    let active = s.board.title.is_none() && s.thread.as_ref().is_some_and(|v| v.id == thread.id);
    let picked = sb.bulk.picked.contains(&thread.id);
    let focus = matches!(entry.item, Item::Focus(_));
    let mut b = t
        .button(&entry.key, &thread.title)
        .w_full()
        .h(32.)
        .gap(8.)
        .px(8.)
        .help(format!("{} · {}", thread.title, age(thread.activity())));
    let picking = focus && !sb.bulk.picked.is_empty();
    if picked || active && !picking {
        b = b.fill(t.selected)
    }
    if focus {
        b = b.child(if picked {
            el().size(16., 16.)
                .center()
                .radius(4.)
                .fill(t.ink)
                .child(symbol(&glyph::Tick02, 12., t.surface))
        } else if picking {
            el().size(16., 16.).radius(4.).border(1., t.border)
        } else {
            sb.icon(i, t, 16.)
        });
    } else {
        b = b.pl(32.)
    }
    if thread.fork.is_some() {
        b = b.child(symbol(&glyph::GitBranch, 13., t.muted))
    }
    if !Path::new(&thread.directory).starts_with(&sb.projects[i].canonical) {
        b = b.child(
            label(
                Path::new(&thread.directory)
                    .file_name()
                    .and_then(|p| p.to_str())
                    .unwrap_or("Worktree"),
                11.,
                450.,
                t.muted,
            )
            .max_w(74.),
        )
    }
    b = b.child(
        label(
            &thread.title,
            13.,
            400.,
            if active || picked { t.ink } else { t.secondary },
        )
        .w(0.)
        .grow(1.)
        .shrink(),
    );
    if thread.pinned.is_some() {
        let id = thread.id.clone();
        b = b.drag_threshold(5.).on_drag(move |s: &mut State, d, _| {
            if d.phase == rune::Phase::Up && d.x >= 0. && d.x <= d.w {
                s.drop_pin(&id, d.dy)
            }
        });
        b = b.child(symbol(&glyph::Pin, 13., t.muted))
    }
    if thread.settled() {
        b = b.child(symbol(&glyph::Tick02, 14., t.muted))
    }
    if let Some(kind) = sb.live.attention.get(&thread.id) {
        b = b.child(symbol(
            if kind == "permission" {
                &glyph::Shield01
            } else {
                &glyph::BubbleChatQuestion
            },
            15.,
            t.accent,
        ))
    } else if sb.live.running.contains(&thread.id) || active && s.chat.active {
        b = b.child(symbol(&glyph::Refresh, 14., t.secondary).label("Working"))
    } else if thread.unread() {
        b = b.child(
            el().label("Unread reply")
                .size(6., 6.)
                .radius(3.)
                .fill(t.ink),
        )
    }
    if focus {
        for mods in [
            Mods {
                cmd: true,
                ..Mods::NONE
            },
            Mods {
                ctrl: true,
                ..Mods::NONE
            },
            Mods {
                shift: true,
                ..Mods::NONE
            },
        ] {
            let id = thread.id.clone();
            b = b.on_press_with(mods, move |s: &mut State| {
                s.sidebar.pick(
                    id.clone(),
                    mods.shift,
                    s.thread.as_ref().map(|v| v.id.as_str()),
                )
            })
        }
    }
    let target = thread.clone();
    let current = thread.clone();
    b.on_secondary_press(move |s: &mut State, p, _| {
        s.sidebar.menu = Some(Menu {
            at: (p.x, p.y),
            target: target.clone(),
            cursor: None,
        });
    })
    .on_press(move |s: &mut State| {
        if focus && !s.sidebar.bulk.picked.is_empty() {
            s.sidebar.pick(current.id.clone(), false, None)
        } else {
            s.open(i, current.clone())
        }
    })
}
fn options(sb: &Sidebar, target: &Thread) -> Vec<(&'static str, String, bool)> {
    if sb.bulk.picked.contains(&target.id) {
        let count = sb.bulk.picked.len();
        let n = sb.ready().len();
        return vec![
            (
                "bulk",
                if n == count {
                    format!("Mark {n} threads as done")
                } else {
                    format!("Mark {n} of {count} as done")
                },
                n > 0 && !sb.busy,
            ),
            ("clear", "Clear selection".into(), true),
        ];
    }
    let mut items = vec![
        (
            "pin",
            if target.pinned.is_some() {
                "Unpin thread"
            } else {
                "Pin thread"
            }
            .into(),
            !sb.busy,
        ),
        (
            "done",
            if target.settled() {
                "Mark as not done"
            } else {
                "Mark as done"
            }
            .into(),
            !sb.busy && (target.settled() || !sb.live.running.contains(&target.id)),
        ),
        ("unread", "Mark as unread".into(), !sb.busy),
        (
            "mute",
            if target.muted {
                "Unmute notifications"
            } else {
                "Mute notifications"
            }
            .into(),
            !sb.busy,
        ),
        ("retitle", "Regenerate title".into(), !sb.busy),
        ("copy", "Copy link".into(), true),
        ("markdown", "Export as Markdown".into(), true),
        ("json", "Export as JSON".into(), true),
    ];
    if sb.focus || target.pinned.is_some() {
        items.push(("pick", "Select".into(), true))
    }
    items
}
const BRAND: [(&str, &str); 4] = [
    ("projects", "Projects"),
    ("appearance", "Appearance"),
    ("shortcuts", "Shortcuts"),
    ("usage", "Usage"),
];
pub fn overlay(s: &State, t: Theme, cx: &rune::Cx<State>, root: El) -> El {
    let sb = &s.sidebar;
    let (w, h) = cx.window_size();
    let mut panel = col()
        .key("sidebar-menu")
        .padding(4.)
        .radius(8.)
        .fill(t.elevated)
        .border(1., t.border)
        .shadow(5., 18., t.shadow)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if let Some(cursor) = sb.brand_menu {
        panel = panel
            .role("menu")
            .absolute(18., 80.)
            .w(180.)
            .max_h((h - 88.).max(40.));
        for (i, (section, title)) in BRAND.into_iter().enumerate() {
            let entry = t
                .button(&format!("brand-{section}"), title)
                .role("menuitem")
                .px(10.)
                .w_full()
                .h(31.5)
                .child(label(title, 13., 400., t.ink))
                .on_press(move |s: &mut State| {
                    s.sidebar.dismiss();
                    s.settings(section)
                });
            panel = panel.child(if i == cursor {
                entry.fill(t.hover)
            } else {
                entry
            })
        }
    } else if let Some(menu) = &sb.menu {
        let entries = options(sb, &menu.target);
        let height = entries.len() as f32 * 32. + 10.;
        let width = if entries.len() < 3 { 210. } else { 180. };
        panel = panel
            .absolute(
                menu.at.0.min(w - width - 8.).max(8.),
                menu.at.1.min(h - height - 8.).max(8.),
            )
            .w(width)
            .max_h(h - 16.);
        for (i, (key, name, enabled)) in entries.into_iter().enumerate() {
            let mut b = t
                .button(&format!("context-{key}"), &name)
                .h(32.)
                .px(10.)
                .w_full()
                .child(label(
                    &name,
                    13.,
                    400.,
                    if enabled { t.ink } else { t.muted },
                ));
            if menu.cursor == Some(i) {
                b = b.fill(t.hover)
            }
            if sb.focus && key == "done" && !menu.target.settled() {
                b = b.child(spacer()).child(label("⌘↵", 12., 400., t.muted))
            }
            if enabled {
                b = b.on_press(move |s: &mut State, tx: &mut Tx| s.menu_action(key, tx))
            }
            panel = panel.child(b)
        }
    } else if sb.filtering {
        panel = panel.absolute(32., 262.).w(252.).max_h((h - 270.).max(80.));
        for (i, p) in sb.projects.iter().enumerate() {
            let dir = p.canonical.clone();
            let mut b = t
                .button(&format!("filter-{i}"), p.title())
                .h(32.)
                .w_full()
                .child(sb.icon(i, t, 16.))
                .child(label(p.title(), 13., 400., t.ink).grow(1.).shrink());
            if !sb.excluded.contains(&dir) {
                b = b.child(symbol(&glyph::Tick02, 14., t.secondary))
            }
            panel = panel.child(b.on_press(move |s: &mut State| {
                if !s.sidebar.excluded.remove(&dir) {
                    s.sidebar.excluded.insert(dir.clone());
                }
                s.prefs.excluded = s.sidebar.excluded.iter().cloned().collect();
                s.sidebar.clear();
                s.sidebar.rebuild()
            }))
        }
    } else {
        return root;
    }
    root.child(
        el().absolute(0., 0.)
            .w_full()
            .h_full()
            .on_press(|s: &mut State| s.sidebar.dismiss()),
    )
    .child(panel)
}
pub(super) fn toolbar(s: &State, t: Theme) -> El {
    let sb = &s.sidebar;
    let bar = row()
        .h(34.)
        .w_full()
        .px(8.)
        .gap(5.)
        .center_y()
        .radius(8.)
        .fill(t.elevated);
    let n = sb.bulk.picked.len();
    if let Some(error) = &sb.notice {
        return bar
            .child(
                label(error, 12., 400., t.error)
                    .grow(1.)
                    .shrink()
                    .help(error.clone()),
            )
            .child(
                t.icon("close-notice", "Dismiss", &glyph::Cancel01)
                    .on_press(|s: &mut State| s.sidebar.notice = None),
            );
    }
    if n > 0 {
        return bar
            .child(label(&format!("{n} selected"), 12., 400., t.secondary))
            .child(spacer())
            .child(
                t.button("bulk-done", "Mark as done")
                    .child(label("Mark as done", 12., 500., t.ink))
                    .on_press(State::bulk_done),
            )
            .child(
                t.icon("clear-picked", "Clear selection (Esc)", &glyph::Cancel01)
                    .on_press(|s: &mut State| s.sidebar.clear()),
            );
    }
    if !sb.bulk.undo.is_empty() {
        return bar
            .child(label("Marked as done", 12., 400., t.secondary))
            .child(spacer())
            .child(
                t.button("undo-done", "Undo")
                    .child(label("Undo", 12., 500., t.ink))
                    .on_press(|s: &mut State| {
                        s.thread_write(
                            s.sidebar.bulk.undo.clone(),
                            "focus",
                            json!({"action":"undone"}),
                        )
                    }),
            )
            .child(
                t.icon("dismiss-undo", "Dismiss", &glyph::Cancel01)
                    .on_press(|s: &mut State| s.sidebar.clear()),
            );
    }
    el()
}
