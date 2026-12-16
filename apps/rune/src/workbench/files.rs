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
pub(super) mod inline;
mod pdf;
pub(super) mod preview;
pub(super) use preview::Document;

// A checkout can emit thousands of filesystem events. The SSE reader only
// wakes the UI for the first relevant one in each batch.
const TREE: u8 = 1;
const DOCUMENT: u8 = 2;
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
        if directory.is_some_and(|d| d != dir) {
            return false;
        }
        let document = path.as_ref().is_some_and(|p| {
            file.is_none_or(|name| {
                let name = std::path::Path::new(name);
                name.strip_prefix(dir).unwrap_or(name) == std::path::Path::new(p)
            })
        });
        self.pending.fetch_or(
            if document { TREE | DOCUMENT } else { TREE },
            Ordering::AcqRel,
        ) == 0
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
    annotate: bool,
    compact_tree: bool,
    refreshing: bool,
    pub read: rune::Latest<crate::Update>,
    pub raster: rune::Latest<crate::Update>,
    pub(super) directory: String,
    changes: bool,
    pub(super) branch: bool,
    filter: TextEdit,
    expanded: BTreeSet<String>,
    collapsed: BTreeSet<String>,
    tree: Tree,
    error: Option<String>,
    revision: u64,
    pub(super) tabs: Vec<Page>,
    pub(super) preview: Option<Page>,
    pub(super) review: diff::Review,
    zoom: f32,
}
#[derive(Clone)]
struct Entry {
    path: String,
    folder: bool,
    depth: usize,
    status: &'static str,
    open: bool,
}
#[derive(Default)]
struct Tree {
    siblings: BTreeMap<String, (Option<String>, Option<String>)>,
    cache: BTreeMap<String, Arc<[Entry]>>,
    paths: Vec<Entry>,
    stats: Arc<Stats>,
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
            string(&item, "file")?,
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
        if self.changes {
            let mut seen = BTreeSet::new();
            let filter = self.filter.to_lowercase();
            for (path, status) in &stats.files {
                if !filter.is_empty() && !path.to_lowercase().contains(&filter) {
                    continue;
                }
                let mut hidden = false;
                for (i, _) in path.match_indices('/') {
                    let prefix = &path[..i];
                    let open = !self.toggled.contains(prefix);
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
        } else if !self.filter.is_empty() {
            for item in list(api, "/workspace/files", &[dir, ("query", &self.filter)])? {
                let mut entry = Entry::new(string(&item, "path")?, item["type"] == "directory");
                entry.depth = 0;
                paths.push(entry);
            }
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
                            let child = Entry::new(string(&v, "path")?, v["type"] == "directory");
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
        self.cache
            .retain(|path, _| path.is_empty() || self.changes || self.toggled.contains(path));
        let mut siblings = BTreeMap::new();
        let mut previous: Option<&Entry> = None;
        for entry in paths.iter().filter(|e| !e.folder) {
            let prev = previous.filter(|e| {
                e.path.rsplit_once('/').map(|v| v.0) == entry.path.rsplit_once('/').map(|v| v.0)
            });
            if let Some(e) = prev {
                let pair: &mut (Option<String>, Option<String>) =
                    siblings.get_mut(&e.path).unwrap();
                pair.1 = Some(entry.path.clone())
            }
            siblings.insert(entry.path.clone(), (prev.map(|e| e.path.clone()), None));
            previous = Some(entry);
        }
        Ok(Tree {
            siblings,
            paths,
            cache: self.cache,
            stats,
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
    /// A link opens a pinned file with the whole panel available to it.
    pub fn linked_document(&mut self, path: String) {
        let page = Page::Document(path, false);
        self.show(page.clone());
        self.panel.files.pin(&page);
        self.prefs.tree_hidden = true;
        self.panel.layouts.dirty = true;
    }
    pub fn poll_files(&mut self, tx: &mut Tx) -> bool {
        if !self.panel.page.as_ref().is_some_and(Page::workspace) {
            return false;
        }
        let f = &mut self.panel.files;
        let now = Instant::now();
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
        self.load_tree(true);
        if bits & DOCUMENT != 0 {
            self.load_document();
        }
        true
    }
    fn load_tree(&mut self, reset: bool) {
        let f = &mut self.panel.files;
        f.error = None;
        if reset {
            f.tree.cache.clear();
            f.refreshing = true;
        }
        let scan = Scan {
            dir: f.directory.clone(),
            mode: f.mode(),
            changes: f.changes,
            filter: f.filter.text.trim().into(),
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
                        f.tree = tree;
                        f.refreshing = false
                    }
                    Err(e) => {
                        f.tree = Tree::default();
                        f.error = Some(e)
                    }
                }
            },
        )
    }
    fn tree_press(&mut self, n: usize, pin: bool) {
        let f = &mut self.panel.files;
        let Some(item) = f.tree.paths.get(n) else {
            return;
        };
        let path = item.path.clone();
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
            f.filter = Default::default()
        }
        f.changes = changes;
        f.compact_tree = !matches!(page, Page::Document(..));
        f.video_full = false;
        f.annotate = false;
        f.review = Default::default();
        f.raster.cancel();
        f.zoom = 1.;
        if refresh {
            self.load_tree(true)
        }
        let Page::Document(path, diff) = &page else {
            return;
        };
        let f = &mut self.panel.files;
        if !f.tabs.contains(&page) {
            if let Some(old) = f.preview.take() {
                f.tabs.retain(|tab| tab != &old)
            }
            if f.tabs.len() >= 64 {
                f.tabs.remove(0);
            }
            f.tabs.push(page.clone());
            f.preview = Some(page.clone());
        }
        if !diff {
            self.edits.resume(dir, path.clone());
        }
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
            move |api| preview::load(api, &dir, &path, diff, mode, split),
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
                        s.edits
                            .start(s.panel.files.directory.clone(), path.clone(), *draft);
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
    pub(super) fn close_tab(&mut self, i: usize) {
        let f = &mut self.panel.files;
        if i >= f.tabs.len() {
            return;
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
    let name = if !f.filter.text.is_empty() && !f.changes {
        &entry.path
    } else {
        entry.path.rsplit('/').next().unwrap_or_default()
    };
    let active = matches!(&s.panel.page,Some(Page::Document(path,_)) if *path==entry.path);
    let mut b = t
        .button(&format!("node-{n}"), &entry.path)
        .w_full()
        .h(24.)
        .pl(6. + (entry.depth.min(8) * 14) as f32)
        .gap(6.);
    if active {
        b = b.fill(t.selected)
    }
    let icon = if entry.folder {
        if entry.open {
            &glyph::ArrowDown01
        } else {
            &glyph::ArrowRight01
        }
    } else {
        &glyph::File01
    };
    let color = match entry.status {
        "A" => t.success,
        "D" => t.error,
        "M" | "•" => t.warning,
        _ => t.muted,
    };
    b.child(symbol(icon, 14., t.secondary))
        .child(
            label(name, 12.5, 400., if active { t.ink } else { t.secondary })
                .w(0.)
                .grow(1.),
        )
        .child(label(entry.status, 11., 500., color))
        .on_press(move |s: &mut State| s.tree_press(n, false))
        .on_double_press(move |s: &mut State| s.tree_press(n, true))
}
fn tree(s: &State, t: Theme, width: f32) -> El {
    let f = &s.panel.files;
    let stats = &f.tree.stats;
    let mut options = row().w_full().h(40.).center_y().px(6.).gap(2.);
    for (i, name) in ["All files", "Changes"].iter().enumerate() {
        let mut b = t
            .button(&format!("tree-mode-{i}"), name)
            .px(6.)
            .h(27.)
            .grow(1.)
            .center();
        if f.changes == (i == 1) {
            b = b.fill(t.selected)
        }
        b = b.child(label(name, 11.5, 500., t.ink));
        if i == 1 && width > 200. {
            b = b.child(label(&stats.files.len().to_string(), 10., 450., t.muted))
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
            options.child(
                t.icon("reload", "Refresh workspace", &glyph::Refresh)
                    .size(25., 26.)
                    .on_press(State::refresh_workspace),
            ),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .px(8.)
                .gap(4.)
                .py(5.)
                .child(
                    text_input(&f.filter, TextStyle::new(12., 400.))
                        .key("file-filter")
                        .label("Find files")
                        .placeholder("Filter files…", t.muted)
                        .color(t.ink)
                        .w(0.)
                        .grow(1.)
                        .h(27.)
                        .px(7.)
                        .border(1., t.border)
                        .radius(7.)
                        .on_edit(|s: &mut State| &mut s.panel.files.filter)
                        .on_input_change(|s: &mut State, _| s.load_tree(false)),
                )
                .child(
                    t.button("collapse", "Collapse folders")
                        .size(23., 24.)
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
        out = out.child(label(e, 12., 400., t.error).wrap_anywhere().padding(8.))
    }
    out.child(
        col()
            .key("file-tree")
            .w_full()
            .px(9.)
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
    )
    .child(
        row()
            .w_full()
            .h(32.)
            .center_y()
            .px(10.)
            .gap(6.)
            .child(
                label(
                    if f.changes {
                        "Changes"
                    } else {
                        "Project files"
                    },
                    11.5,
                    400.,
                    t.muted,
                )
                .grow(1.),
            )
            .child(label(&format!("+{}", stats.plus), 11., 500., t.success))
            .child(label(&format!("−{}", stats.minus), 11., 500., t.error)),
    )
}
fn header(s: &State, t: Theme) -> El {
    let f = &s.panel.files;
    let mut tabs = row().gap(3.).center_y();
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
        let mut tab = row().h(28.).radius(7.).center_y();
        if active {
            tab = tab.fill(t.hover)
        }
        let mut title = label(&name, 12., 400., t.ink).max_w(142.);
        if f.preview.as_ref() == Some(page) {
            title = title.font(TextStyle::new(12., 400.).italic())
        }
        let dirty = matches!(page,Page::Document(path,false) if s.edits.dirty(&f.directory,path));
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
                        if let Some(page) = s.panel.files.tabs.get(i).cloned() {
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
            label(&path.replace('/', "  ›  "), 12., 400., t.secondary)
                .w(0.)
                .grow(1.),
        )
    } else {
        bar = bar.child(spacer())
    }
    if w > 385.
        && let Some(Page::Document(path, false)) = &s.panel.page
        && let Some((prev, next)) = f.tree.siblings.get(path)
    {
        for (key, title, icon, path) in [
            ("previous-file", "Previous file", &glyph::ArrowLeft02, prev),
            ("next-file", "Next file", &glyph::ArrowRight02, next),
        ] {
            let path = path.clone();
            bar = bar.child(t.icon(key, title, icon).size(23., 26.).on_press(
                move |s: &mut State| {
                    if let Some(p) = &path {
                        s.show(Page::Document(p.clone(), false))
                    }
                },
            ))
        }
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
                });
                if matches!(&s.panel.page, Some(Page::Document(path,false)) if crate::docx::supported(path)){
                    crate::docx::pending(t,error)
                }else{error}
            },
            _ => {
                let mut view = preview::view(s, t, w);
                if let Some(Page::Document(path, diff)) = &s.panel.page {
                    let target = crate::composer::review::Comment::file(
                        &f.directory,
                        path,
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
