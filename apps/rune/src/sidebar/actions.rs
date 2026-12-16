use super::*;
use rune::{Key, Mods, Tx};
use serde_json::{Value, json};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
fn active_since() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
        - 259_200_000
}

#[derive(Default)]
pub(super) struct Live {
    pub running: HashSet<String>,
    pub pins: HashSet<String>,
    attention: HashMap<String, String>,
    dirs: Vec<String>,
}
#[derive(Default)]
pub(super) struct Bulk {
    picked: HashSet<String>,
    anchor: Option<String>,
    undo: Vec<String>,
}
pub(super) struct Menu {
    at: Option<(f32, f32)>,
    target: Thread,
    cursor: Option<usize>,
    readonly: bool,
    copied: Option<Instant>,
    copy_error: bool,
}
impl Menu {
    fn new(target: Thread, at: Option<(f32, f32)>, readonly: bool) -> Self {
        Self {
            at,
            target,
            cursor: None,
            readonly,
            copied: None,
            copy_error: false,
        }
    }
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
    pub fn show_hints(&mut self, held: bool) {
        self.hints = held;
    }
    // Pinned and active rows precede inactive and project rows. Only the two
    // section headers can come between the nine shortcut targets.
    fn shortcuts(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows
            .iter()
            .enumerate()
            .take_while(|(_, r)| matches!(r.item, Item::Heading | Item::Pinned | Item::Focus(_)))
            .filter_map(|(i, r)| matches!(r.item, Item::Focus(_)).then_some(i))
            .take(9)
    }
    fn neighbor(&self, index: usize, key: &Key) -> Option<usize> {
        let session = |i: &usize| matches!(self.rows[*i].item, Item::Focus(_) | Item::Thread(_));
        match key {
            Key::Home => (0..self.rows.len()).find(session),
            Key::End => (0..self.rows.len()).rfind(session),
            Key::Up => (0..index).rfind(session),
            Key::Down => (index + 1..self.rows.len()).find(session),
            _ => None,
        }
    }
    pub(super) fn focus_rows(&mut self) {
        self.live.pins.clear();
        let Some(all) = &self.all else { return };
        let cutoff = active_since();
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
        let limit = split + self.inactive_limit.max(10);
        self.hidden_inactive = rows.len() > limit;
        rows.truncate(limit);
        self.rows.extend(rows.into_iter().map(|v| v.1));
        if self.focus && !self.groups.is_empty() {
            let mut split = split;
            if split == self.live.pins.len() {
                self.rows.insert(
                    split,
                    Entry {
                        key: "focus-empty".into(),
                        group: 0,
                        item: Item::EmptyFocus,
                    },
                );
                split += 1;
            }
            self.rows.insert(
                split,
                Entry {
                    key: "inactive".into(),
                    group: 0,
                    item: Item::Inactive,
                },
            );
            if self.inactive && (self.hidden_inactive || all.next.is_some()) {
                self.rows.push(Entry {
                    key: "focus-more".into(),
                    group: 0,
                    item: Item::FocusMore,
                })
            } else if self.inactive && self.rows.len() == split + 1 {
                self.rows.push(Entry {
                    key: "inactive-empty".into(),
                    group: 0,
                    item: Item::EmptyInactive,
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
    pub fn dismiss(&mut self) {
        self.brand_menu = None;
        self.menu = None;
        self.filter = None;
    }
    pub(super) fn show_filter(&mut self, tx: &mut Tx) {
        let mut dirs: Vec<_> = self
            .all
            .iter()
            .flat_map(|p| &p.sessions)
            .map(|v| &v.directory)
            .chain(&self.excluded)
            .collect::<HashSet<_>>()
            .into_iter()
            .cloned()
            .collect();
        dirs.sort_by_cached_key(|dir| (self.folder_name(dir).to_lowercase(), dir.clone()));
        if !dirs.is_empty() {
            tx.focus_when_shown("filter-0", false)
        }
        self.filter = Some(dirs)
    }
}
impl State {
    // Keep only IDs in preferences. A pin can outlive the newest page of
    // sessions; only those absent from that page need a separate info read.
    fn remember_pin(&mut self, id: &str, pinned: bool) {
        let ids = &mut self.prefs.pinned_ids;
        if pinned {
            if !ids.iter().any(|v| v == id) {
                ids.insert(0, id.to_owned());
                ids.truncate(50);
            }
        } else {
            ids.retain(|v| v != id);
        }
    }
    pub(super) fn index_pins(&mut self) {
        let sb = &mut self.sidebar;
        let Some(all) = &mut sb.all else { return };
        let known: HashSet<_> = all.sessions.iter().map(|v| &v.id).collect();
        let extra: Vec<_> = sb
            .groups
            .iter()
            .filter_map(|g| g.page.as_ref())
            .flat_map(|p| &p.sessions)
            .filter(|v| v.pinned.is_some() && !known.contains(&v.id))
            .cloned()
            .collect();
        if !extra.is_empty() {
            all.sessions.extend(extra);
            sb.rebuild()
        }
        let ids = &mut self.prefs.pinned_ids;
        for key in sb
            .rows
            .iter()
            .skip(1)
            .take(sb.live.pins.len())
            .map(|e| &e.key)
            .rev()
        {
            if !ids.contains(key) {
                ids.insert(0, key.clone());
                ids.truncate(50)
            }
        }
    }
    fn missing_pins(&mut self, fresh: &Page) -> Vec<String> {
        let ids = &mut self.prefs.pinned_ids;
        ids.truncate(50);
        let recheck = std::mem::take(&mut self.sidebar.recheck_pins);
        if recheck {
            self.sidebar.pin_read.cancel()
        }
        if ids.is_empty() {
            return vec![];
        }
        let current: HashMap<_, _> = fresh
            .sessions
            .iter()
            .map(|v| (v.id.as_str(), v.pinned.is_some()))
            .collect();
        ids.retain(|v| {
            v.starts_with("ses_")
                && v.len() <= 256
                && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && current.get(v.as_str()) != Some(&false)
        });
        if !recheck {
            return vec![];
        }
        ids.iter()
            .filter(|id| !current.contains_key(id.as_str()))
            .cloned()
            .collect()
    }
    fn fetch_pins(&mut self, missing: Vec<String>) {
        if missing.is_empty() {
            return;
        }
        self.latest(
            |s| &s.sidebar.pin_read,
            move |api| {
                let mut loaded = vec![];
                let mut failure = None;
                for id in missing {
                    let info = api
                        .pinned_session(&id)
                        .and_then(|v| v.map(crate::composer::thread_info).transpose());
                    match info {
                        Ok(thread) => loaded.push((id, thread)),
                        Err(e) => {
                            failure = Some(e);
                            break;
                        }
                    }
                }
                Ok((loaded, failure))
            },
            |s, r| {
                let Ok((loaded, failure)) = r else { return };
                if let Some(e) = failure {
                    s.sidebar.notice = Some(format!("Could not refresh pinned threads: {e}"))
                }
                for (id, thread) in loaded {
                    if !s.prefs.pinned_ids.contains(&id) {
                        continue;
                    }
                    let Some(thread) = thread else {
                        s.remember_pin(&id, false);
                        if let Some(page) = &mut s.sidebar.all {
                            page.sessions.retain(|v| v.id != id)
                        }
                        continue;
                    };
                    if thread.pinned.is_none() {
                        s.remember_pin(&thread.id, false)
                    }
                    if let Some(page) = &mut s.sidebar.all {
                        if let Some(prev) = page.sessions.iter_mut().find(|v| v.id == thread.id) {
                            if prev.updated <= thread.updated {
                                *prev = thread
                            }
                        } else if thread.pinned.is_some() {
                            page.sessions.push(thread)
                        }
                    }
                }
                s.sidebar.rebuild()
            },
        )
    }
    fn filter_directory(&mut self, dir: Option<&str>) {
        if let Some(dir) = dir {
            if !self.sidebar.excluded.remove(dir) {
                self.sidebar.excluded.insert(dir.to_owned());
            }
        } else {
            self.sidebar.excluded.clear()
        }
        self.prefs.excluded = self.sidebar.excluded.iter().cloned().collect();
        self.sidebar.clear();
        self.sidebar.rebuild()
    }
    // Apply native events to every loaded copy, including older pages that
    // a refresh of the first page cannot reach.
    pub fn session_markers(&mut self, id: &str, metadata: Option<&Value>, idle: Option<i64>) {
        if let Some(m) = metadata {
            self.remember_pin(id, m["opencodexPinned"].is_number())
        }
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
        if metadata.is_some_and(|m| m["opencodexPinned"].is_number()) && !sb.live.pins.contains(id)
        {
            self.sidebar_due()
        }
    }
    fn drag_pin(&mut self, id: &str, d: &rune::Drag) {
        let sb = &mut self.sidebar;
        let gap = sb.rows.iter().position(|r| r.key == id).and_then(|n| {
            let y = (n as f32 - 1.) * 32. + d.y;
            (d.x >= 0. && d.x <= d.w && y >= 0. && y <= (sb.live.pins.len() * 32) as f32)
                .then(|| (y / 32.).round() as usize)
        });
        if d.phase == rune::Phase::Up || d.cancelled() {
            sb.pin_drag = None;
            sb.version += 1;
            if !d.cancelled()
                && let Some(gap) = gap
            {
                self.drop_pin(id, gap)
            }
        } else if !sb
            .pin_drag
            .as_ref()
            .is_some_and(|(key, prev)| key == id && *prev == gap)
        {
            sb.pin_drag = Some((id.to_owned(), gap));
            sb.version += 1
        }
    }
    fn drop_pin(&mut self, id: &str, gap: usize) {
        let sb = &self.sidebar;
        let Some(from) = sb
            .rows
            .iter()
            .skip(1)
            .take(sb.live.pins.len())
            .position(|v| v.key == id)
        else {
            return;
        };
        if gap == from || gap == from + 1 || gap > sb.live.pins.len() {
            return;
        }
        let above = sb.row(gap).and_then(|t| t.pinned);
        let below = sb.row(gap + 1).and_then(|t| t.pinned);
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
    pub fn poll_sidebar(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        if !self.sidebar.busy
            && let Some((generation, from, to)) = self.sidebar.advance.take()
            && self.generation == generation
            && tx.focused().is_none_or(|id| id == from)
            && let Some(i) = self.sidebar.rows.iter().position(|r| r.key == to)
        {
            self.visit_thread(i, true, tx);
            changed = true;
        }
        let sb = &mut self.sidebar;
        if let Some(until) = sb.menu.as_ref().and_then(|m| m.copied) {
            let delay = until.saturating_duration_since(Instant::now());
            if delay.is_zero() {
                sb.dismiss();
                changed = true
            } else {
                tx.wake_after(delay)
            }
        }
        if sb.focus && !self.hidden {
            let now = Instant::now();
            if sb.next_minute.is_some_and(|t| now >= t) {
                sb.rebuild();
                sb.next_minute = None;
                changed = true
            }
            let next = *sb.next_minute.get_or_insert(now + Duration::from_secs(60));
            tx.wake_after(next.saturating_duration_since(now))
        }
        if let Some(due) = self.sidebar.due {
            let wait = due.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                tx.wake_after(wait);
                return changed;
            }
            self.sidebar.due = None;
            self.sync_sidebar()
        }
        changed
    }
    pub fn sync_sidebar(&mut self) {
        self.load_focus(false);
        self.latest(
            |s| &s.sidebar.live_read,
            move |api| {
                let active: HashMap<String, Value> = api.get("/sessions/active", &[])?;
                Ok(active.into_keys().collect())
            },
            |s, result| match result {
                Ok(running) => {
                    s.sidebar.live.running = running;
                    s.running_agents();
                    s.refresh_attention(true);
                    s.sidebar.rebuild()
                }
                Err(e) => s.sidebar.notice = Some(e),
            },
        )
    }
    fn refresh_attention(&mut self, force: bool) {
        let sb = &mut self.sidebar;
        let mut dirs: Vec<_> = sb
            .all
            .iter()
            .flat_map(|p| &p.sessions)
            .filter(|v| sb.live.running.contains(&v.id))
            .map(|v| v.directory.clone())
            .collect();
        dirs.sort_unstable();
        dirs.dedup();
        dirs.truncate(32);
        if !force && dirs == sb.live.dirs {
            return;
        }
        sb.live.dirs.clone_from(&dirs);
        if dirs.is_empty() {
            sb.attention_read.cancel();
            sb.live.attention.clear();
            return;
        }
        self.latest(
            |s| &s.sidebar.attention_read,
            move |api| {
                let q: Vec<_> = dirs.iter().map(|d| ("directory", d.as_str())).collect();
                api.get("/attention", &q)
            },
            |s, r| match r {
                Ok(attention) => {
                    s.sidebar.live.attention = attention;
                    s.sidebar.rebuild()
                }
                Err(e) => s.sidebar.notice = Some(e),
            },
        );
    }
    pub(super) fn load_focus(&mut self, more: bool) {
        let focus = self.sidebar.focus;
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
                let mut page = api.get::<Page>("/session-search", &q)?;
                // Updated times are descending. A page ending before the
                // active cutoff means all later pages are inactive too.
                if focus && !more {
                    let cutoff = active_since();
                    for _ in 1..4 {
                        let Some(next) = page.next.as_deref() else {
                            break;
                        };
                        if page.sessions.last().is_none_or(|t| t.updated < cutoff) {
                            break;
                        }
                        let mut extra = api
                            .get::<Page>("/session-search", &[("search", ""), ("cursor", next)])?;
                        if extra.next == page.next {
                            return Err("OpenCode repeated a thread page.".into());
                        }
                        page.next = extra.next;
                        append(&mut page, &mut extra.sessions)
                    }
                }
                Ok(page)
            },
            move |s, res| match res {
                Ok(mut page) => {
                    let missing = if more { vec![] } else { s.missing_pins(&page) };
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
                    sb.rebuild();
                    s.fetch_pins(missing);
                    s.index_pins();
                    s.refresh_attention(false)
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
                if !result.as_ref().is_ok_and(|(ids, _)| !ids.is_empty()) {
                    s.sidebar.advance = None;
                }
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
    pub fn focus_thread(&mut self, tx: &mut Tx) {
        self.hidden = false;
        let current = self
            .thread
            .as_ref()
            .and_then(|t| self.sidebar.rows.iter().position(|r| r.key == t.id));
        if let Some(i) = current.or_else(|| self.sidebar.neighbor(0, &Key::Home)) {
            self.visit_thread(i, false, tx)
        } else {
            tx.focus_when_shown("new-thread", true)
        }
    }
    fn visit_thread(&mut self, i: usize, open: bool, tx: &mut Tx) {
        let key = self.sidebar.rows[i].key.clone();
        if open
            && let Some(t) = self.sidebar.row(i)
            && (self.board.title.is_some() || t.id != self.drafts.key)
        {
            self.open(self.sidebar.rows[i].group, t.clone())
        }
        tx.scroll_into_view_in("threads", key.clone());
        tx.focus_when_shown_in("threads", key, true);
    }
    pub fn quick_thread(&mut self, n: usize, tx: &mut Tx) -> bool {
        let Some(i) = self.sidebar.shortcuts().nth(n) else {
            return false;
        };
        let Some(t) = self.sidebar.row(i).cloned() else {
            return false;
        };
        self.sidebar.clear();
        self.sidebar.bulk.anchor = Some(t.id.clone());
        if self.board.title.is_some() || self.drafts.key != t.id {
            self.open(self.sidebar.rows[i].group, t)
        }
        self.panel.files.expanded_panel = false;
        self.choose_prompt("composer.focus", tx);
        true
    }
    fn thread_key(&mut self, i: usize, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        if self.sidebar.menu.is_some() || e.mods.alt || e.mods.shift || e.mods.ctrl {
            return false;
        }
        let Some(t) = self.sidebar.row(i) else {
            return false;
        };
        if tx.focused() != Some(t.id.as_str()) {
            return false;
        }
        if e.key == Key::Enter && e.mods.cmd {
            if !tx.key_repeat() && !self.sidebar.busy {
                if !self.sidebar.bulk.picked.is_empty() {
                    self.bulk_done()
                } else if !t.settled() && !self.sidebar.running(&t.id) {
                    let id = t.id.clone();
                    self.sidebar.advance = self
                        .sidebar
                        .neighbor(i, &Key::Down)
                        .or_else(|| self.sidebar.neighbor(i, &Key::Up))
                        .map(|next| {
                            (
                                self.generation,
                                id.clone(),
                                self.sidebar.rows[next].key.clone(),
                            )
                        });
                    self.thread_write(vec![id], "focus", json!({"action":"done"}))
                }
            }
            return true;
        }
        if e.mods.cmd {
            return false;
        }
        if e.key == Key::Enter && t.id == self.drafts.key && self.board.title.is_none() {
            self.choose_prompt("composer.focus", tx);
            return true;
        }
        if matches!(e.key, Key::Up | Key::Down | Key::Home | Key::End) {
            if let Some(next) = self.sidebar.neighbor(i, &e.key)
                && next != i
            {
                self.visit_thread(next, self.sidebar.bulk.picked.is_empty(), tx)
            }
            return true;
        }
        false
    }
    fn title_menu(&mut self, tx: &mut Tx) {
        if self.panel.details() {
            self.close_panel()
        }
        let Some(thread) = self.thread.as_ref() else {
            return;
        };
        self.sidebar.menu = Some(Menu::new(thread.clone(), None, self.child_reader));
        tx.focus_when_shown(
            if self.child_reader {
                "context-copy"
            } else {
                "context-pin"
            },
            false,
        );
    }
    fn menu_action(&mut self, key: &'static str, tx: &mut Tx) {
        if key == "copy" {
            let Some(menu) = self.sidebar.menu.as_ref() else {
                return;
            };
            let id = menu.target.id.clone();
            tx.copy_then(
                format!("opencodex://session/{id}"),
                move |s: &mut State, result, tx| {
                    if let Some(menu) = &mut s.sidebar.menu
                        && menu.target.id == id
                    {
                        menu.copy_error = result.is_err();
                        menu.copied = result.ok().map(|_| {
                            let delay = Duration::from_millis(600);
                            tx.wake_after(delay);
                            Instant::now() + delay
                        });
                    }
                },
            );
            return;
        }
        let Some(menu) = self.sidebar.menu.take() else {
            return;
        };
        if matches!(key, "markdown" | "json") {
            return State::export_session(&menu.target, key, tx);
        }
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
        if self.sidebar.menu.is_none()
            && tx.focused() == Some("thread-actions")
            && matches!(e.key, Key::Down | Key::Up)
        {
            self.title_menu(tx);
            return true;
        }
        if let Some(menu) = &self.sidebar.menu {
            let items = options(&self.sidebar, menu);
            let enabled = items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| item.2.then_some(i))
                .collect::<Vec<_>>();
            let n = enabled.len();
            let i = menu
                .cursor
                .and_then(|i| enabled.iter().position(|&j| j == i))
                .unwrap_or(0);
            let next = match e.key {
                Key::Escape | Key::Tab => {
                    if menu.at.is_none() {
                        tx.focus("thread-actions", false)
                    }
                    self.sidebar.dismiss();
                    return e.key != Key::Tab;
                }
                Key::Down => (i + 1) % n,
                Key::Up => (i + n - 1) % n,
                Key::Home => 0,
                Key::End => n - 1,
                Key::Enter => {
                    if !tx.key_repeat() {
                        self.menu_action(items[enabled[i]].0, tx)
                    }
                    return true;
                }
                _ => return true,
            };
            let next = enabled[next];
            self.sidebar.menu.as_mut().unwrap().cursor = Some(next);
            let key = format!("context-{}", items[next].0);
            tx.focus(key.clone(), false);
            tx.scroll_into_view(key);
            return true;
        }
        if let Some(dirs) = &self.sidebar.filter {
            let n = dirs.len() + usize::from(!self.sidebar.excluded.is_empty());
            let i = tx
                .focused()
                .and_then(|k| k.strip_prefix("filter-")?.parse::<usize>().ok())
                .unwrap_or_default()
                .min(n.saturating_sub(1));
            let next = match e.key {
                Key::Escape | Key::Tab => {
                    self.sidebar.dismiss();
                    tx.focus("filter-projects", false);
                    return e.key != Key::Tab;
                }
                _ if n == 0 => return true,
                Key::Down => (i + 1) % n,
                Key::Up => (i + n - 1) % n,
                Key::Home => 0,
                Key::End => n - 1,
                _ if e.key == Key::Enter || matches!(&e.key,Key::Text(v) if v==" ") => {
                    let dir = dirs.get(i).cloned();
                    self.filter_directory(dir.as_deref());
                    if dir.is_none() {
                        tx.focus_when_shown("filter-0", false)
                    }
                    return true;
                }
                _ => return true,
            };
            tx.focus(format!("filter-{next}"), false);
            return true;
        }
        if e.key == Key::Escape && !self.sidebar.bulk.picked.is_empty() {
            self.sidebar.clear();
            return true;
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
        .on_key_preview(move |s: &mut State, e, tx| s.thread_key(n, e, tx))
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
        b = b.child(
            if sb.hints
                && let Some(index) = sb.shortcuts().position(|row| row == n)
            {
                el().size(16., 16.)
                    .center()
                    .radius(4.)
                    .border(1., t.border)
                    .fill(t.elevated)
                    .child(label(&(index + 1).to_string(), 10., 400., t.secondary))
            } else if picked {
                el().size(16., 16.)
                    .center()
                    .radius(4.)
                    .fill(t.ink)
                    .child(symbol(&glyph::Tick02, 12., t.surface))
            } else if picking {
                el().size(16., 16.).radius(4.).border(1., t.border)
            } else {
                sb.folder_icon(&thread.directory, t)
            },
        );
    } else {
        b = b.pl(32.)
    }
    if thread.fork.is_some() {
        b = b.child(symbol(&glyph::GitBranch, 13., t.muted))
    }
    if !focus && !Path::new(&thread.directory).starts_with(&sb.projects[i].canonical) {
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
    if focus && thread.pinned.is_some() && !picking {
        let id = thread.id.clone();
        b = b
            .drag_threshold(5.)
            .on_drag(move |s: &mut State, d, _| s.drag_pin(&id, d));
        if let Some((id, gap)) = &sb.pin_drag {
            if id == &thread.id {
                b = b.opacity(0.4)
            }
            let after = *gap == Some(n) && n == sb.live.pins.len();
            if after || *gap == Some(n - 1) {
                b = b.child(
                    el().absolute(6., if after { 30. } else { 0. })
                        .w(268.)
                        .h(2.)
                        .radius(1.)
                        .fill(t.accent),
                )
            }
        }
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
        s.sidebar.menu = Some(Menu::new(target.clone(), Some((p.x, p.y)), false));
    })
    .on_press(move |s: &mut State| {
        if focus && !s.sidebar.bulk.picked.is_empty() {
            s.sidebar.pick(current.id.clone(), false, None)
        } else {
            s.open(i, current.clone())
        }
    })
}
pub fn thread_actions(s: &State, t: Theme) -> El {
    let b = t
        .icon("thread-actions", "Thread actions", &glyph::MoreHorizontal)
        .on_press(State::title_menu);
    if s.sidebar
        .menu
        .as_ref()
        .is_some_and(|menu| menu.at.is_none())
    {
        b.fill(t.selected)
    } else {
        b
    }
}
fn options(sb: &Sidebar, menu: &Menu) -> Vec<(&'static str, String, bool)> {
    let target = &menu.target;
    if menu.at.is_some() && sb.bulk.picked.contains(&target.id) {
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
        (
            "copy",
            if menu.copied.is_some() {
                "Link copied"
            } else {
                "Copy link"
            }
            .into(),
            true,
        ),
        ("markdown", "Export as Markdown".into(), true),
        ("json", "Export as JSON".into(), true),
    ];
    if menu.readonly {
        items.drain(..5);
    } else if menu.at.is_some() && (sb.focus || target.pinned.is_some()) {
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
        let entries = options(sb, menu);
        let height = entries.len() as f32 * 32. + 10. + if menu.copy_error { 50. } else { 0. };
        let width = if entries.len() < 3 { 210. } else { 180. };
        let (left, top) = menu.at.unwrap_or_else(|| {
            let [x, y, w, h] =
                cx.window_layout("thread-actions")
                    .unwrap_or([w - 168., 6., 28., 28.]);
            (x + w - width, y + h + 4.)
        });
        panel = panel
            .role("menu")
            .label(format!("{} actions", menu.target.title))
            .absolute(
                left.min(w - width - 8.).max(8.),
                top.min(h - height - 8.).max(8.),
            )
            .w(width)
            .max_h(h - 16.);
        for (i, (key, name, enabled)) in entries.into_iter().enumerate() {
            let mut b = t
                .button(&format!("context-{key}"), &name)
                .role("menuitem")
                .radius(4.)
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
            if menu.at.is_some() && sb.focus && key == "done" && !menu.target.settled() {
                b = b.child(spacer()).child(label("⌘↵", 12., 400., t.muted))
            }
            if enabled {
                b = b.on_press(move |s: &mut State, tx: &mut Tx| s.menu_action(key, tx))
            }
            panel = panel.child(b.disabled(!enabled))
        }
        if menu.copy_error {
            panel = panel.child(
                label("Could not copy the link. Try again.", 12., 400., t.error)
                    .wrap()
                    .w_full()
                    .px(10.)
                    .py(6.),
            )
        }
    } else if let Some(dirs) = &sb.filter {
        let [x, y, width, height] = cx
            .window_layout("filter-projects")
            .unwrap_or([228., 264., 28., 28.]);
        let max = (h - 80.).clamp(54., 360.);
        let size =
            (38. + 30. * dirs.len().max(1) as f32 + if sb.excluded.is_empty() { 0. } else { 34. })
                .min(max);
        panel = panel
            .absolute(
                (x + width - 220.).max(4.),
                (y + height + 4.).min(h - size - 8.).max(4.),
            )
            .w(220.)
            .max_h(max)
            .role("menu")
            .label("Projects shown in Focus")
            .child(row().h(28.).pl(8.).center_y().child(label(
                "Show in Focus",
                12.,
                500.,
                t.muted,
            )));
        if dirs.is_empty() {
            panel = panel.child(label("No recent projects", 12., 500., t.muted).pl(8.))
        }
        for (i, dir) in dirs.iter().enumerate() {
            let shown = !sb.excluded.contains(dir);
            let name = sb.folder_name(dir);
            let key = format!("filter-{i}");
            let mut b = t
                .button(&key, name)
                .h(30.)
                .role("menuitemcheckbox")
                .focusable(true)
                .help(dir.clone())
                .gap(8.)
                .px(8.)
                .w_full()
                .child(sb.folder_icon(dir, t).opacity(if shown { 1. } else { 0.5 }))
                .child(
                    label(name, 13., 400., if shown { t.ink } else { t.muted })
                        .grow(1.)
                        .shrink(),
                );
            if shown {
                b = b.child(symbol(&glyph::Tick02, 14., t.secondary))
            }
            let dir = dir.clone();
            panel = panel.child(b.on_press(move |s: &mut State| s.filter_directory(Some(&dir))))
        }
        if !sb.excluded.is_empty() {
            let key = format!("filter-{}", dirs.len());
            let reset = t
                .button(&key, "Show all projects")
                .h(30.)
                .w_full()
                .px(8.)
                .focusable(true)
                .child(label("Show all projects", 13., 400., t.secondary))
                .on_press(|s: &mut State| s.filter_directory(None));
            panel = panel
                .child(el().h(3.))
                .child(el().h(1.).w_full().fill(t.border))
                .child(reset)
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
