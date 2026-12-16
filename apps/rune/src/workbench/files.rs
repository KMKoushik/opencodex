use super::*;
use rune::{TextEdit, Tx, el, text_input};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
pub(super) mod diff;
mod folder;
mod image;
pub(super) mod inline;
mod pdf;
pub(super) mod preview;
pub(super) use preview::Document;

// A checkout can emit thousands of filesystem events. The SSE reader only
// wakes the UI for the first relevant one in each batch.
const TREE: u8 = 1;
const DOCUMENT: u8 = 2;
// Only explicit links may select a different directory. Listings and diffs
// must not supply absolute tab identities.
fn listed_path(item: &Value, key: &str) -> Result<String> {
    let path = string(item, key)?;
    if path.is_empty()
        || !std::path::Path::new(&path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err("Invalid workspace entry.".into());
    }
    Ok(path)
}
// Normal tabs use project-relative keys. A link outside that root keeps its
// absolute identity but the gateway always gets a directory and relative path.
pub(super) fn target<'a>(root: &'a str, key: &'a str) -> (&'a str, &'a str) {
    if key.starts_with('/')
        && let Some((parent, name)) = key.rsplit_once('/')
    {
        return (if parent.is_empty() { "/" } else { parent }, name);
    }
    (root, key)
}
#[derive(Default)]
pub struct FileEvents {
    active: RwLock<Option<(String, Option<String>)>>,
    pending: AtomicU8,
}
impl FileEvents {
    pub(super) fn clear(&self) {
        let mut active = self.active.write().unwrap();
        *active = None;
        self.pending.store(0, Ordering::Release);
    }
    pub fn changed(&self, directory: Option<&str>, file: Option<&str>) -> bool {
        let active = self.active.read().unwrap();
        let Some((dir, path)) = active.as_ref() else {
            return false;
        };
        let tree = directory.is_none_or(|d| d == dir);
        let document = path.as_ref().is_some_and(|p| {
            let (base, relative) = target(dir, p);
            if directory.is_some_and(|d| d != base) {
                return false;
            }
            file.is_none_or(|name| {
                let name = std::path::Path::new(name);
                name.strip_prefix(base).unwrap_or(name) == std::path::Path::new(relative)
            })
        });
        let bits = if tree { TREE } else { 0 } | if document { DOCUMENT } else { 0 };
        bits != 0 && self.pending.fetch_or(bits, Ordering::AcqRel) == 0
    }
}

impl Page {
    pub(super) fn workspace(&self) -> bool {
        matches!(self, Self::Document(..) | Self::Files(_) | Self::Changes)
    }
}
#[derive(Default)]
pub struct Workspace {
    due: Option<Instant>,
    fallback: Option<Instant>,
    pub expanded_panel: bool,
    pub video_full: bool,
    image: image::Viewport,
    compact_tree: bool,
    refreshing: bool,
    pub read: rune::Latest<crate::Update>,
    pub raster: rune::Latest<crate::Update>,
    pub(super) directory: String,
    changes: bool,
    pub(super) branch: bool,
    filter: TextEdit,
    filter_due: Option<Instant>,
    reveal: Option<String>,
    focus_row: Option<usize>,
    reveal_tab: Option<usize>,
    expanded: BTreeSet<String>,
    collapsed: BTreeSet<String>,
    tree: Tree,
    error: Option<String>,
    revision: u64,
    pub(super) tabs: Vec<Page>,
    pub(super) browsed: BTreeSet<String>,
    pub steps: rune::Latest<crate::Update>,
    folder: Option<folder::Navigation>,
    pub(super) preview: Option<Page>,
    pub(super) review: diff::Review,
}
#[derive(Clone)]
struct Entry {
    path: String,
    folder: bool,
    depth: usize,
    parent: Option<usize>,
    status: &'static str,
    open: bool,
}
#[derive(Default)]
struct Tree {
    cache: BTreeMap<String, Arc<[Entry]>>,
    paths: Vec<Entry>,
    stats: Arc<Stats>,
    limited: bool,
    reveal: Option<usize>,
}
#[derive(Default)]
struct Stats {
    files: BTreeMap<String, &'static str>,
    plus: u64,
    minus: u64,
    warning: Option<String>,
}
fn stats(api: &Api, dir: &str, mode: &str) -> Result<Stats> {
    let mut stats = Stats::default();
    for item in list(
        api,
        "/workspace/diff",
        &[("directory", dir), ("mode", mode)],
    )? {
        stats.files.insert(
            listed_path(&item, "file")?,
            match item["status"].as_str() {
                Some("added") => "A",
                Some("deleted") => "D",
                _ => "M",
            },
        );
        stats.plus += item["additions"].as_u64().unwrap_or_default();
        stats.minus += item["deletions"].as_u64().unwrap_or_default();
    }
    Ok(stats)
}
impl Entry {
    fn new(path: String, folder: bool) -> Self {
        let path = path.trim_end_matches('/').to_owned();
        Self {
            depth: path.matches('/').count(),
            parent: None,
            path,
            folder,
            status: "",
            open: false,
        }
    }
}
struct Scan {
    dir: String,
    mode: &'static str,
    changes: bool,
    filter: String,
    reveal: Option<String>,
    toggled: BTreeSet<String>,
    cache: BTreeMap<String, Arc<[Entry]>>,
    stats: Option<Arc<Stats>>,
}
impl Scan {
    fn load(mut self, api: &Api) -> Result<Tree> {
        let stats = match self.stats {
            Some(stats) => stats,
            None => Arc::new(match stats(api, &self.dir, self.mode) {
                Err(e) if !self.changes => Stats {
                    warning: Some(e),
                    ..Default::default()
                },
                result => result?,
            }),
        };
        let dir = ("directory", self.dir.as_str());
        let mut paths = Vec::new();
        let mut limited = false;
        if self.changes || !self.filter.is_empty() {
            let mut results = BTreeMap::new();
            if !self.changes {
                let entries = list(api, "/workspace/files", &[dir, ("query", &self.filter)])?;
                limited = entries.len() >= 200;
                for item in entries.into_iter().take(200) {
                    let path = listed_path(&item, "path")?;
                    results.insert(path.trim_end_matches('/').to_owned(), "");
                }
            }
            let mut seen = BTreeSet::new();
            let filter = self.filter.to_lowercase();
            let files = if self.changes { &stats.files } else { &results };
            for (path, status) in files {
                if !filter.is_empty() && !path.to_lowercase().contains(&filter) {
                    continue;
                }
                let mut hidden = false;
                for (i, _) in path.match_indices('/') {
                    let prefix = &path[..i];
                    let open = !self.changes || !self.toggled.contains(prefix);
                    if seen.insert(prefix) {
                        let mut folder = Entry::new(prefix.into(), true);
                        folder.open = open;
                        folder.status = "•";
                        paths.push(folder);
                    }
                    if !open {
                        hidden = true;
                        break;
                    }
                }
                if !hidden {
                    let mut entry = Entry::new(path.clone(), false);
                    entry.status = status;
                    paths.push(entry);
                }
            }
            // Compare one component at a time, with each directory immediately
            // followed by its descendants and ahead of its sibling files.
            fn parts(e: &Entry) -> impl Iterator<Item = (bool, &str)> {
                e.path
                    .split('/')
                    .enumerate()
                    .map(move |(i, name)| (i == e.depth && !e.folder, name))
            }
            paths.sort_unstable_by(|a, b| parts(a).cmp(parts(b)));
        } else {
            // Build the flat virtual list on the read worker. Reuse immutable
            // directory listings; expanding one folder only fetches that folder.
            let mut stack = vec![Entry::new(String::new(), true)];
            while let Some(mut entry) = stack.pop() {
                let root = entry.path.is_empty();
                entry.open = root || entry.folder && self.toggled.contains(&entry.path);
                if entry.open {
                    if !self.cache.contains_key(&entry.path) {
                        let mut params = vec![dir];
                        if !root {
                            params.push(("path", &entry.path))
                        }
                        let mut entries = vec![];
                        for v in list(api, "/workspace/files", &params)? {
                            let child =
                                Entry::new(listed_path(&v, "path")?, v["type"] == "directory");
                            if child.path.is_empty()
                                || child.depth != if root { 0 } else { entry.depth + 1 }
                            {
                                continue;
                            }
                            entries.push(child)
                        }
                        self.cache.insert(entry.path.clone(), entries.into());
                    }
                    stack.extend(self.cache[&entry.path].iter().rev().cloned());
                }
                if !root {
                    paths.push(entry)
                }
                if paths.len() > 200_000 {
                    return Err("Collapse a folder to view more files.".into());
                }
            }
        }
        if !self.changes {
            for item in &mut paths {
                item.status = stats.files.get(&item.path).copied().unwrap_or("");
                if item.folder {
                    let prefix = format!("{}/", item.path);
                    if stats
                        .files
                        .range(prefix.clone()..)
                        .next()
                        .is_some_and(|(p, _)| p.starts_with(&prefix))
                    {
                        item.status = "•"
                    }
                }
            }
        }
        let mut parents = Vec::new();
        let mut reveal = None;
        for (i, item) in paths.iter_mut().enumerate() {
            if self.reveal.as_ref() == Some(&item.path) {
                reveal = Some(i);
            }
            parents.truncate(item.depth);
            item.parent = parents.last().copied();
            if item.folder {
                parents.push(i)
            }
        }
        self.cache
            .retain(|path, _| path.is_empty() || self.changes || self.toggled.contains(path));
        Ok(Tree {
            paths,
            cache: self.cache,
            stats,
            limited,
            reveal,
        })
    }
}
impl Workspace {
    pub fn pin_edit(&mut self) {
        self.preview = None
    }
    fn mode(&self) -> &'static str {
        if self.branch { "branch" } else { "working" }
    }
    fn home(&self) -> Page {
        if self.changes {
            Page::Changes
        } else {
            Page::Files(String::new())
        }
    }
    fn pin(&mut self, page: &Page) {
        if self.preview.as_ref() == Some(page) {
            self.preview = None
        }
    }
}
impl State {
    /// Chat links use the full panel; document links keep the tree in place.
    pub fn linked_document(&mut self, path: String, from_chat: bool) {
        let page = Page::Document(path, false);
        self.show(page.clone());
        self.panel.files.pin(&page);
        self.prefs.tree_hidden |= from_chat;
        self.panel.layouts.dirty = true;
    }
    pub fn poll_files(&mut self, tx: &mut Tx) -> bool {
        if !self.panel.page.as_ref().is_some_and(Page::workspace) {
            return false;
        }
        let now = Instant::now();
        if let Some(i) = self.panel.files.reveal_tab.take() {
            tx.scroll_into_view_in("file-tabs", format!("file-tab-{i}"));
        }
        if let Some(i) = self.panel.files.focus_row.take()
            && tx.focus_within("file-tree")
        {
            let key = format!("path-{i}");
            tx.scroll_into_view_in("file-tree", key.clone());
            tx.focus_when_shown_in("file-tree", key, false);
        }
        if let Some(at) = self.panel.files.filter_due {
            if at <= now {
                self.load_tree(false);
                return true;
            }
            tx.wake_after(at - now);
        }
        let f = &mut self.panel.files;
        if self.stream.offline {
            let fallback = *f.fallback.get_or_insert(now + Duration::from_secs(15));
            if now >= fallback {
                f.fallback = None;
                self.stream.files.changed(None, None);
            }
            tx.wake_after(fallback.saturating_duration_since(now));
        } else {
            f.fallback = None
        }
        if self.stream.files.pending.load(Ordering::Acquire) == 0 {
            return false;
        }
        let due = *f.due.get_or_insert(now + Duration::from_millis(500));
        if now < due {
            tx.wake_after(due - now);
            return false;
        }
        // An outstanding read will wake us. Don't supersede it continually
        // during an agent's write loop or a large tree might never land.
        if f.read.is_busy() || self.panel_read.is_busy() || self.edits.saving() {
            return false;
        }
        f.due = None;
        let bits = self.stream.files.pending.swap(0, Ordering::AcqRel);
        if bits & TREE != 0 {
            self.load_tree(true);
        }
        if bits & DOCUMENT != 0 {
            self.load_document();
        }
        true
    }
    fn load_tree(&mut self, reset: bool) {
        let f = &mut self.panel.files;
        f.filter_due = None;
        f.error = None;
        if reset {
            f.tree.cache.clear();
            f.steps.cancel();
            f.folder = None;
            f.refreshing = true;
        }
        let scan = Scan {
            dir: f.directory.clone(),
            mode: f.mode(),
            changes: f.changes,
            filter: f.filter.text.trim().into(),
            reveal: f.reveal.clone(),
            toggled: if f.changes {
                f.collapsed.clone()
            } else {
                f.expanded.clone()
            },
            cache: f.tree.cache.clone(),
            stats: (!f.refreshing && f.tree.stats.warning.is_none()).then(|| f.tree.stats.clone()),
        };
        self.latest(
            |s| &s.panel.files.read,
            move |api| scan.load(api),
            |s, result| {
                let f = &mut s.panel.files;
                f.revision += 1;
                match result {
                    Ok(tree) => {
                        f.reveal = None;
                        f.focus_row = tree.reveal;
                        f.tree = tree;
                        f.refreshing = false;
                        s.load_steps()
                    }
                    Err(e) => f.error = Some(e),
                }
            },
        )
    }
    fn filter_tree(&mut self, tx: &mut Tx) {
        let f = &mut self.panel.files;
        f.reveal = None;
        f.focus_row = None;
        tx.scroll_to_y("file-tree", 0.);
        if f.changes || f.filter.text.trim().is_empty() {
            self.load_tree(false);
            return;
        }
        f.read.cancel();
        let delay = Duration::from_millis(180);
        f.filter_due = Some(Instant::now() + delay);
        tx.wake_after(delay);
    }
    fn tree_key(&mut self, n: usize, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        use rune::Key;
        if e.mods != rune::Mods::default() {
            return false;
        }
        let paths = &self.panel.files.tree.paths;
        let Some(entry) = paths.get(n) else {
            return false;
        };
        let last = paths.len() - 1;
        let next = match e.key {
            Key::Left | Key::Right if entry.folder && entry.open == (e.key == Key::Left) => {
                if !tx.key_repeat() {
                    self.tree_press(n, false)
                }
                return true;
            }
            Key::Home => 0,
            Key::End => last,
            Key::Up => n.saturating_sub(1),
            Key::Down | Key::Right => (n + 1).min(last),
            Key::Left => entry.parent.unwrap_or(n),
            Key::Enter => {
                if !tx.key_repeat() {
                    self.tree_press(n, false)
                }
                return true;
            }
            _ => return false,
        };
        let key = format!("path-{next}");
        tx.scroll_into_view_in("file-tree", key.clone());
        tx.focus_when_shown_in("file-tree", key, true);
        true
    }
    fn tree_press(&mut self, n: usize, pin: bool) {
        let f = &mut self.panel.files;
        let Some(item) = f.tree.paths.get(n) else {
            return;
        };
        let path = item.path.clone();
        f.reveal = None;
        if item.folder {
            if pin {
                return;
            }
            if !f.filter.text.is_empty() && !f.changes {
                f.filter = Default::default();
                for (i, _) in path.match_indices('/') {
                    f.expanded.insert(path[..i].into());
                }
            }
            let set = if f.changes {
                &mut f.collapsed
            } else {
                &mut f.expanded
            };
            if !set.remove(&path) {
                set.insert(path);
            }
            self.load_tree(false);
        } else {
            if !f.filter.text.is_empty() {
                f.filter = Default::default();
                f.reveal = Some(path.clone());
                for (i, _) in path.match_indices('/') {
                    if f.changes {
                        f.collapsed.remove(&path[..i]);
                    } else {
                        f.expanded.insert(path[..i].into());
                    }
                }
                self.load_tree(false)
            }
            let f = &mut self.panel.files;
            let page = Page::Document(path, f.changes);
            if self.panel.page.as_ref() != Some(&page) {
                self.show(page.clone())
            }
            if pin {
                self.panel.layouts.dirty = true;
                self.panel.files.pin(&page)
            }
        }
    }
    pub(super) fn show_workspace(&mut self, page: Page, entering: bool) {
        let dir = self.directory().unwrap_or_default().to_owned();
        let path = match &page {
            Page::Document(path, _) => Some(path.clone()),
            _ => None,
        };
        *self.stream.files.active.write().unwrap() = Some((dir.clone(), path));
        let f = &mut self.panel.files;
        let changes = matches!(page, Page::Changes | Page::Document(_, true));
        if f.directory != dir {
            *f = Workspace {
                directory: dir.clone(),
                ..Default::default()
            }
        }
        let refresh = entering || f.changes != changes;
        if !matches!(page, Page::Document(..)) && (f.changes != changes || f.tabs.is_empty()) {
            self.prefs.tree_hidden = false;
        }
        if f.changes != changes {
            f.filter = Default::default();
            f.reveal = None;
            f.focus_row = None;
            f.tree = Tree::default()
        }
        f.changes = changes;
        f.compact_tree = !matches!(page, Page::Document(..));
        f.video_full = false;
        f.image = Default::default();
        f.steps.cancel();
        f.review = Default::default();
        f.raster.cancel();
        let mut expand = false;
        if let Page::Document(path, false) = &page
            && !path.starts_with('/')
        {
            for (i, _) in path.match_indices('/') {
                expand |= f.expanded.insert(path[..i].into());
            }
        }
        if refresh || expand {
            self.load_tree(refresh)
        }
        let Page::Document(path, diff) = &page else {
            return;
        };
        let f = &mut self.panel.files;
        if !f.tabs.contains(&page) {
            if let Some(old) = f.preview.take() {
                if let Page::Document(path, false) = &old {
                    f.browsed.remove(path);
                }
                f.tabs.retain(|tab| tab != &old)
            }
            if f.tabs.len() >= 64
                && let Some(i) = f.tabs.iter().position(|p| {
                    let (dir, path) = target(&f.directory, p.title());
                    !self.edits.dirty(dir, path)
                })
                && let Page::Document(path, false) = f.tabs.remove(i)
            {
                f.browsed.remove(&path);
            }
            f.tabs.push(page.clone());
            f.preview = Some(page.clone());
        }
        f.reveal_tab = f.tabs.iter().position(|p| p == &page);
        if !diff {
            let (dir, relative) = target(&dir, path);
            self.edits.resume(dir.into(), relative.into());
        }
        self.load_steps();
        self.load_document()
    }
    fn load_document(&mut self) {
        let Some(Page::Document(path, diff)) = self.panel.page.clone() else {
            return;
        };
        let f = &self.panel.files;
        let (dir, mode, split) = (f.directory.clone(), f.mode(), self.prefs.diff_split);
        let version = self.edits.visible_version().map(str::to_owned);
        self.latest(
            |s| &s.panel_read,
            move |api| {
                let (base, relative) = target(&dir, &path);
                let mut doc = preview::load(api, base, relative, diff, mode, split)?;
                if path.starts_with('/')
                    && let Document::Directory(list) = &mut doc
                {
                    list.qualify(base)
                }
                Ok(doc)
            },
            move |s, res| {
                if s.edits.saving() || s.edits.visible_version() != version.as_deref() {
                    s.stream.files.changed(None, None);
                    return;
                }
                s.panel.revision += 1;
                s.panel.files.raster.cancel();
                if let Ok(Document::Diff(prepared)) = res {
                    s.panel.files.review.adopt(*prepared, s.prefs.diff_split);
                    s.sync_diff_annotations();
                    s.panel.data = None;
                    return;
                }
                if let Ok(Document::Text(draft)) = res {
                    if let Some(Page::Document(path, false)) = &s.panel.page {
                        let (base, relative) = target(&s.panel.files.directory, path);
                        s.edits.start(base.into(), relative.into(), *draft);
                        s.sync_source_notes();
                        s.panel.data = None;
                    }
                    return;
                }
                if s.edits.active() {
                    let message = res
                        .as_ref()
                        .err()
                        .map(String::as_str)
                        .unwrap_or("This file is no longer text.");
                    if s.edits.retain_unsaved(message) {
                        return;
                    }
                    s.edits.hide()
                }
                s.panel.data = Some(res.map(|doc| Content::Document(Box::new(doc))));
                if let Some(Document::Video(player)) = s.document() {
                    player.set_waker(s.wake.clone());
                    if !s.headless {
                        player.preload()
                    }
                }
            },
        )
    }
    fn document(&self) -> Option<&Document> {
        if let Some(Ok(Content::Document(doc))) = &self.panel.data {
            Some(doc)
        } else {
            None
        }
    }
    fn file_tab_key(&mut self, i: usize, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        use rune::Key;
        let tabs = &self.panel.files.tabs;
        let len = tabs.len();
        if i >= len || e.mods != rune::Mods::default() {
            return false;
        }
        let next = match e.key {
            Key::Left => (i + len - 1) % len,
            Key::Right => (i + 1) % len,
            Key::Home => 0,
            Key::End => len - 1,
            _ => return false,
        };
        if self.panel.page.as_ref() != Some(&tabs[next]) {
            self.show(tabs[next].clone());
        }
        tx.focus_when_shown_in("file-tabs", format!("file-tab-{next}"), true);
        true
    }
    pub(super) fn close_tab(&mut self, i: usize) {
        let f = &mut self.panel.files;
        if i >= f.tabs.len() {
            return;
        }
        if let Page::Document(path, false) = &f.tabs[i] {
            let (dir, relative) = target(&f.directory, path);
            if self.edits.dirty(dir, relative) {
                return;
            }
            f.browsed.remove(path);
        }
        let page = f.tabs.remove(i);
        self.panel.layouts.dirty = true;
        f.pin(&page);
        if self.panel.page.as_ref() == Some(&page) {
            let next = f
                .tabs
                .get(i.min(f.tabs.len().saturating_sub(1)))
                .cloned()
                .unwrap_or_else(|| f.home());
            self.show(next)
        }
    }
    fn refresh_workspace(&mut self) {
        self.load_tree(true);
        self.load_document()
    }
}
fn tree_row(s: &State, t: Theme, n: usize) -> El {
    let f = &s.panel.files;
    let entry = &f.tree.paths[n];
    let name = entry.path.rsplit('/').next().unwrap_or_default();
    let active = matches!(&s.panel.page,Some(Page::Document(path,_)) if *path==entry.path);
    let mut b = t
        .button(&format!("node-{n}"), &entry.path)
        .role("treeitem")
        .a11y_selected(active)
        .focus_ring(1., -1., t.border)
        .on_key_preview(move |s: &mut State, e, tx| s.tree_key(n, e, tx))
        .w_full()
        .h(24.)
        .pl(6. + (entry.depth.min(8) * 18) as f32)
        .gap(4.);
    if active {
        b = b.fill(t.selected)
    }
    let icon = if entry.folder {
        b = b.expanded(entry.open);
        if entry.open {
            &glyph::ArrowDown01
        } else {
            &glyph::ArrowRight01
        }
    } else {
        glyph::file(&name.to_ascii_lowercase())
    };
    let color = match entry.status {
        "A" => t.success,
        "D" => t.error,
        "M" | "•" => t.warning,
        _ => t.muted,
    };
    if entry.depth > 0 {
        b = b.child(
            el().absolute(13. + (entry.depth.min(8) - 1) as f32 * 18., 0.)
                .w(1.)
                .h(24.)
                .fill(t.hover),
        )
    }
    b.child(symbol(
        icon,
        16.,
        if active {
            t.ink
        } else if entry.status.is_empty() {
            t.muted
        } else {
            t.secondary
        },
    ))
    .child(
        label(name, 12.5, 400., if active { t.ink } else { t.secondary })
            .w(0.)
            .grow(1.),
    )
    .child(if entry.status == "•" {
        el().size(6., 6.).radius(3.).fill(color.alpha(0.45))
    } else {
        label(entry.status, 12., 500., color)
    })
    .on_press(move |s: &mut State| s.tree_press(n, false))
    .on_double_press(move |s: &mut State| s.tree_press(n, true))
}
fn tree(s: &State, t: Theme, width: f32) -> El {
    let f = &s.panel.files;
    let stats = &f.tree.stats;
    let mut options = row()
        .w(0.)
        .grow(1.)
        .h(28.)
        .padding(2.)
        .center_y()
        .gap(2.)
        .radius(9.)
        .fill(t.shadow);
    for (i, name) in ["All files", "Changes"].iter().enumerate() {
        let selected = f.changes == (i == 1);
        let color = if selected { t.ink } else { t.secondary };
        let mut b = t
            .button(&format!("tree-mode-{i}"), name)
            .px(5.)
            .gap(5.)
            .h(24.)
            .a11y_selected(selected)
            .grow(1.)
            .center();
        if selected {
            b = t.ceramic(b)
        }
        b = b.child(label(name, 12., 500., color));
        if i == 1 && width > 200. {
            b = b.child(
                row()
                    .h(16.)
                    .px(5.)
                    .radius(4.)
                    .center()
                    .fill(t.hover)
                    .child(label(&stats.files.len().to_string(), 10.5, 500., color)),
            )
        }
        options = options.child(b.on_press(move |s: &mut State| {
            s.show(if i == 1 {
                Page::Changes
            } else {
                Page::Files(String::new())
            })
        }))
    }
    let mut out = col()
        .w(width)
        .h_full()
        .fill(t.under)
        .child(
            row()
                .w_full()
                .h(35.)
                .pl(13.)
                .pr(8.)
                .center_y()
                .child(options)
                .child(
                    t.button("reload", "Refresh workspace")
                        .size(28., 28.)
                        .px(0.)
                        .center()
                        .child(symbol(&glyph::Refresh, 14., t.secondary))
                        .on_press(State::refresh_workspace),
                ),
        )
        .child(el().w_full().h(1.).fill(t.hover))
        .child(
            row()
                .w_full()
                .center_y()
                .pl(9.)
                .pr(8.)
                .gap(4.)
                .py(8.)
                .child(
                    text_input(&f.filter, TextStyle::new(12., 400.).lh(26.))
                        .key("file-filter")
                        .label(if f.changes {
                            "Filter changed files"
                        } else {
                            "Find files"
                        })
                        .placeholder("Filter files…", t.muted)
                        .color(t.ink)
                        .w(0.)
                        .grow(1.)
                        .h(28.)
                        .px(7.)
                        .border(1., t.border)
                        .radius(7.)
                        .on_edit(|s: &mut State| &mut s.panel.files.filter)
                        .on_input_change(State::filter_tree),
                )
                .child(
                    t.button("collapse", "Collapse folders")
                        .size(28., 28.)
                        .px(0.)
                        .center()
                        .child(label("−", 14., 500., t.secondary))
                        .on_press(|s: &mut State| {
                            let f = &mut s.panel.files;
                            if f.changes {
                                f.collapsed = f
                                    .tree
                                    .paths
                                    .iter()
                                    .filter(|p| p.folder)
                                    .map(|p| p.path.clone())
                                    .collect()
                            } else {
                                f.expanded.clear()
                            }
                            s.load_tree(false)
                        }),
                ),
        );
    if let Some(e) = f.error.as_ref().or(stats.warning.as_ref()) {
        out = out.child(
            col()
                .key("tree-error")
                .role("alert")
                .w_full()
                .padding(8.)
                .child(label(e, 12., 400., t.error).w_full().wrap_anywhere())
                .child(
                    t.button("retry-tree", "Retry")
                        .child(label("Retry", 12., 500., t.ink))
                        .on_press(|s: &mut State| s.load_tree(true)),
                ),
        )
    }
    out = out.child(
        col()
            .key("file-tree")
            .role("tree")
            .label(if f.changes {
                "Changes explorer"
            } else {
                "File explorer"
            })
            .w_full()
            .pl(17.)
            .pr(16.)
            .h(0.)
            .grow(1.)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                col()
                    .key("tree-nodes")
                    .w_full()
                    .growth(GrowthSpec::default())
                    .virtual_rows(
                        f.tree.paths.len(),
                        24.,
                        |_: &State, i| format!("path-{i}").into(),
                        move |s: &State, i| tree_row(s, t, i),
                    )
                    .virtual_rows_version(f.revision.wrapping_add(s.panel.revision)),
            ),
    );
    if f.tree.limited {
        out = out.child(
            label("First 200 results. Narrow your search.", 12., 400., t.muted)
                .key("tree-limit")
                .w_full()
                .wrap()
                .padding(8.),
        )
    }
    let totals = |sign: &str, value: u64, color| {
        let mut digits = value.to_string();
        for i in (1..digits.len()).rev().skip(2).step_by(3) {
            digits.insert(i, ',')
        }
        label(&format!("{sign}{digits}"), 11., 400., color).font(TextStyle::new(11., 400.).mono())
    };
    let caption = if f.changes {
        format!("{} changed", stats.files.len())
    } else {
        "Project files".into()
    };
    out.child(el().w_full().h(1.).fill(t.hover)).child(
        row()
            .w_full()
            .h(32.)
            .center_y()
            .px(10.)
            .gap(8.)
            .child(
                label(&caption, 11., 400., t.muted)
                    .font(TextStyle::new(11., 400.).mono())
                    .grow(1.),
            )
            .child(totals("+", stats.plus, t.success))
            .child(totals("−", stats.minus, t.error)),
    )
}
fn header(s: &State, t: Theme) -> El {
    let f = &s.panel.files;
    let mut tabs = row().role("tablist").label("Open files").gap(3.).center_y();
    if f.tabs.is_empty() {
        tabs = tabs.child(label(f.home().title(), 12., 450., t.secondary))
    }
    for (i, page) in f.tabs.iter().enumerate() {
        let name = page.title().rsplit('/').next().unwrap_or_default();
        let name = if matches!(page, Page::Document(_, true)) {
            format!("{name} diff")
        } else {
            name.into()
        };
        let active = Some(page) == s.panel.page.as_ref();
        let mut tab = row()
            .key(format!("tab-strip-{i}"))
            .h(28.)
            .radius(7.)
            .center_y()
            .on_key_preview(move |s: &mut State, e, tx| s.file_tab_key(i, e, tx));
        if active {
            tab = tab.fill(t.hover)
        }
        let mut title = label(&name, 12., 400., t.ink).max_w(142.);
        if f.preview.as_ref() == Some(page) {
            title = title.font(TextStyle::new(12., 400.).italic())
        }
        let (base, relative) = target(&f.directory, page.title());
        let dirty = matches!(page, Page::Document(_, false)) && s.edits.dirty(base, relative);
        let close_key = format!("close-file-{i}");
        let close = if dirty {
            t.button(&close_key, "Close file · Unsaved edits")
                .center()
                .px(0.)
                .child(el().size(8., 8.).radius(4.).fill(t.ink))
        } else {
            t.icon(&close_key, "Close file", &glyph::Cancel01)
        }
        .size(23., 24.)
        .on_press(move |s: &mut State| s.close_tab(i));
        tabs = tabs.child(
            tab.child(
                t.button(&format!("file-tab-{i}"), page.title())
                    .role("tab")
                    .a11y_selected(active)
                    .help(format!("{}/{relative}", base.trim_end_matches('/')))
                    .h(28.)
                    .child(symbol(
                        if matches!(page, Page::Document(_, true)) {
                            &glyph::FileEdit
                        } else {
                            &glyph::File01
                        },
                        14.,
                        t.secondary,
                    ))
                    .child(title)
                    .on_press(move |s: &mut State| {
                        if let Some(page) = s.panel.files.tabs.get(i).cloned()
                            && s.panel.page.as_ref() != Some(&page)
                        {
                            s.show(page)
                        }
                    })
                    .on_double_press(move |s: &mut State| {
                        if let Some(page) = s.panel.files.tabs.get(i).cloned() {
                            s.panel.layouts.dirty = true;
                            s.panel.files.pin(&page)
                        }
                    }),
            )
            .child(close),
        )
    }
    row()
        .w_full()
        .h(40.)
        .px(10.)
        .gap(4.)
        .center_y()
        .child(el().key("file-tabs").w(0.).grow(1.).scroll_x().child(tabs))
        .child(
            t.icon("expand-files", "Expand workspace", &glyph::PanelLeftClose)
                .on_press(|s: &mut State| {
                    s.panel.files.expanded_panel = !s.panel.files.expanded_panel
                }),
        )
        .child(
            t.icon("close", "Close workspace", &glyph::Cancel01)
                .on_press(State::close_panel),
        )
}
pub(super) fn view(s: &State, t: Theme, width: f32, inset: f32) -> El {
    let f = &s.panel.files;
    let show = !s.prefs.tree_hidden && width >= 440.;
    let tw = if show {
        (if s.prefs.tree_width == 0 {
            220.
        } else {
            s.prefs.tree_width as f32
        })
        .clamp(168., 360f32.min(width - 246.))
    } else {
        0.
    };
    let w = width - tw - 2.;
    let mut bar = row().w_full().h(39.).px(8.).gap(4.).center_y();
    if f.changes {
        for (n, title) in ["Uncommitted", "Base branch"].iter().enumerate() {
            let mut b = t.button(&format!("git-mode-{n}"), title).h(27.).px(6.);
            if f.branch == (n == 1) {
                b = b.fill(t.hover)
            }
            bar = bar.child(
                b.child(label(
                    if w < 355. {
                        if n == 0 { "Local" } else { "Base" }
                    } else {
                        title
                    },
                    12.,
                    450.,
                    t.ink,
                ))
                .on_press(move |s: &mut State| {
                    s.panel.files.branch = n == 1;
                    s.show(Page::Changes);
                    s.load_tree(true)
                }),
            )
        }
        bar = bar.child(spacer())
    } else if let Some(Page::Document(path, _)) = &s.panel.page {
        bar = bar.child(
            label(
                &path.trim_start_matches('/').replace('/', "  ›  "),
                12.,
                400.,
                t.secondary,
            )
            .w(0.)
            .grow(1.),
        )
    } else {
        bar = bar.child(spacer())
    }
    if let Some(stepper) = folder::stepper(s, t, w) {
        bar = bar.child(stepper)
    }
    bar = preview::toolbar(s, t, bar);
    if s.panel.file_active() {
        bar = bar.child(row().pr(4.).child(launcher::trigger(s, t, true)))
    }
    bar = bar.child(
        t.icon(
            "toggle-tree",
            if show {
                "Hide file tree"
            } else {
                "Show file tree"
            },
            &glyph::PanelRightOpen,
        )
        .on_press(move |s: &mut State| {
            if width < 440. {
                s.panel.files.compact_tree = true
            } else {
                s.prefs.tree_hidden = show
            }
        }),
    );
    let mut main = col()
        .key("file-content")
        .h_full()
        .w(0.)
        .grow(1.)
        .child(bar)
        .child(el().h(1.).w_full().fill(t.hover));
    main = main.child(if s.edits.active() && s.edits.markdown().is_none() {
        crate::editor::view(s, t)
    } else if matches!(s.panel.page, Some(Page::Document(..))) {
        match &s.panel.data {
            Some(Err(e)) => {
                let error=preview_error(t,e,|s,_|{
                    s.panel.data=None;
                    s.load_document()
                }).key("file-error");
                if matches!(&s.panel.page, Some(Page::Document(path,false)) if crate::docx::supported(path)){
                    crate::docx::pending(t,error)
                }else{error}
            },
            _ => {
                let mut view = preview::view(s, t, w);
                if let Some(Page::Document(path, diff)) = &s.panel.page {
                    let (base,relative)=target(&f.directory,path);
                    let target = crate::composer::review::Comment::file(
                        base,
                        relative,
                        diff.then(|| f.mode()),
                    );
                    view = crate::composer::review::selectable(view, target)
                }
                view
            }
        }
    } else {
        col()
            .w_full()
            .h(0.)
            .grow(1.)
            .center()
            .gap(11.)
            .child(symbol(
                if f.changes {
                    &glyph::FileEdit
                } else {
                    &glyph::File01
                },
                28.,
                t.muted,
            ))
            .child(label(
                if f.changes {
                    "Review your changes"
                } else {
                    "Your workspace"
                },
                14.,
                500.,
                t.ink,
            ))
            .child(label(
                "Select a file in the tree to open it.",
                12.5,
                400.,
                t.secondary,
            ))
            .child(label(
                "Double-click to keep a tab open.",
                12.,
                400.,
                t.muted,
            ))
    });
    if !f.review.inline_editor()
        && !s.edits.pending_note()
        && let Some(editor) = crate::composer::review::file_editor(s, t)
    {
        main = main.child(editor)
    }
    let mut body = row().w_full().h(0.).grow(1.);
    if width < 440. && f.compact_tree {
        body = body.child(tree(s, t, width - 2.))
    } else {
        body = body.child(main);
        if show {
            body = body.child(tree(s, t, tw)).child(
                el().absolute(w - 4., 0.)
                    .key("tree-resize")
                    .w(8.)
                    .h_full()
                    .cursor(rune::Cursor::ResizeColumn)
                    .on_drag(move |s: &mut State, d, _| {
                        if d.data == 0. {
                            d.data = tw
                        }
                        s.prefs.tree_width = (d.data - d.dx).clamp(168., 360.) as u16
                    }),
            )
        }
    }
    col()
        .key("workspace-files")
        .w(width)
        .h_full()
        .fill(t.surface)
        .border(1., t.hover)
        .child(header(s, t).pl(inset + 12.).window_drag())
        .child(el().w_full().h(1.).fill(t.hover))
        .child(body)
}
