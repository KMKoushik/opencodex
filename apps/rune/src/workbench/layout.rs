//! Per-thread presentation state. Live viewers, file contents and edit buffers
//! are never serialized. Capture on navigation and debounced writes only.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Default, Clone, Serialize, Deserialize, PartialEq)]
enum Target {
    #[default]
    Files,
    Changes,
    Browser,
    Canvas,
    Children,
    Side,
}
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    key: String,
    directory: String,
    open: bool,
    expanded: bool,
    width: u16,
    tree_width: u16,
    tree_hidden: bool,
    split: bool,
    branch: bool,
    panel: Target,
    // Path, diff flag. One unpinned preview, identified by index.
    tabs: Vec<(String, bool)>,
    browsed: Vec<usize>,
    preview: Option<usize>,
    document: Option<usize>,
    canvases: Vec<(String, String)>,
    canvas: Option<usize>,
}
impl Layout {
    fn bytes(&self) -> usize {
        self.key.len()
            + self.directory.len()
            + self.tabs.iter().map(|(p, _)| p.len()).sum::<usize>()
            + self
                .canvases
                .iter()
                .map(|(id, title)| id.len() + title.len())
                .sum::<usize>()
    }
    fn valid(&self) -> bool {
        !self.key.is_empty()
            && self.key.len() <= 4096
            && self.directory.len() <= 4096
            && self.tabs.len() <= 64
            && self.browsed.len() <= self.tabs.len()
            && self.canvases.len() <= 12
            && self.tabs.iter().all(|(p, diff)| {
                let path = if *diff {
                    p.as_str()
                } else {
                    p.strip_prefix('/').unwrap_or(p)
                };
                !path.is_empty()
                    && !path.contains(['\0', '\\'])
                    && p.len() <= 4096
                    && std::path::Path::new(path)
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_)))
            })
            && self.canvases.iter().all(|(id, title)| {
                !id.is_empty()
                    && id.len() <= 128
                    && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    && title.len() <= 2048
            })
    }
}
#[derive(Default)]
pub(super) struct Layouts {
    recent: VecDeque<Layout>,
    key: String,
    directory: String,
    last: Option<Page>,
    document: Option<Page>,
    canvas: Option<String>,
    pub(super) open: bool,
    pub(super) dirty: bool,
}
pub(super) fn persistent(page: &Page) -> bool {
    page.workspace()
        || matches!(
            page,
            Page::Browser | Page::Canvas(..) | Page::Canvases | Page::Children(_) | Page::Side
        )
}
impl Layouts {
    pub(super) fn select(&mut self, page: &Page) {
        if !persistent(page) {
            return;
        }
        self.open = true;
        self.dirty = true;
        match page {
            Page::Document(..) => self.document = Some(page.clone()),
            Page::Canvas(id, _) => self.canvas = Some(id.clone()),
            Page::Canvases => self.canvas = None,
            Page::Files(_) | Page::Changes => self.document = None,
            _ => {}
        }
        self.last = Some(match page {
            Page::Children(_) => Page::Children(None),
            _ => page.clone(),
        })
    }
}
impl Panel {
    pub fn take_layout_dirty(&mut self) -> bool {
        std::mem::take(&mut self.layouts.dirty)
    }
    pub fn restore_layouts(&mut self, saved: Vec<Layout>) {
        self.layouts.recent = saved.into_iter().filter(Layout::valid).take(64).collect();
    }
}
impl State {
    fn capture_layout(&self) -> Option<Layout> {
        let l = &self.panel.layouts;
        let panel = match l.last.as_ref()? {
            Page::Changes | Page::Document(_, true) => Target::Changes,
            Page::Browser => Target::Browser,
            Page::Canvas(..) | Page::Canvases => Target::Canvas,
            Page::Children(_) => Target::Children,
            Page::Side => Target::Side,
            _ => Target::Files,
        };
        let f = &self.panel.files;
        let index = |page: &Page| f.tabs.iter().position(|tab| tab == page);
        let item = Layout {
            key: l.key.clone(),
            directory: l.directory.clone(),
            open: l.open,
            panel,
            expanded: f.expanded_panel,
            width: self.prefs.panel_width,
            tree_width: self.prefs.tree_width,
            tree_hidden: self.prefs.tree_hidden,
            split: self.prefs.diff_split,
            branch: f.branch,
            tabs: f
                .tabs
                .iter()
                .filter_map(|page| match page {
                    Page::Document(path, diff) => Some((path.clone(), *diff)),
                    _ => None,
                })
                .collect(),
            browsed: f
                .tabs
                .iter()
                .enumerate()
                .filter_map(|(i, p)| {
                    matches!(p,Page::Document(path,false) if f.browsed.contains(path)).then_some(i)
                })
                .collect(),
            preview: f.preview.as_ref().and_then(index),
            document: l.document.as_ref().and_then(index),
            canvases: self.panel.canvas_tabs.clone(),
            canvas: l
                .canvas
                .as_ref()
                .and_then(|id| self.panel.canvas_tabs.iter().position(|(key, _)| key == id)),
        };
        item.valid().then_some(item)
    }
    pub fn saved_layouts(&self) -> Vec<Layout> {
        let mut size = 0;
        self.capture_layout()
            .into_iter()
            .chain(self.panel.layouts.recent.iter().cloned())
            .take(64)
            .take_while(|v| {
                size += v.bytes();
                size <= 512 * 1024
            })
            .collect()
    }
    pub fn leave_workspace(&mut self) {
        if let Some(item) = self.capture_layout() {
            let recent = &mut self.panel.layouts.recent;
            recent.push_front(item);
            recent.truncate(64)
        }
        self.close_panel();
        let recent = std::mem::take(&mut self.panel.layouts.recent);
        self.panel.layouts = Layouts {
            recent,
            ..Default::default()
        };
        self.panel.files = Default::default();
        self.reset_canvas_tabs()
    }
    pub fn enter_workspace(&mut self) {
        let dir = self.directory().unwrap_or_default().to_owned();
        let l = &mut self.panel.layouts;
        l.key = self.drafts.key.clone();
        l.directory = dir.clone();
        let item = l
            .recent
            .iter()
            .position(|v| v.key == l.key)
            .and_then(|i| l.recent.remove(i))
            .filter(|item| item.directory == dir)
            .unwrap_or_default();
        self.prefs.panel_width = item.width.min(2400);
        self.prefs.tree_width = item.tree_width.min(360);
        self.prefs.tree_hidden = item.tree_hidden;
        self.prefs.diff_split = item.split;
        if item.key.is_empty() {
            return;
        }
        let f = &mut self.panel.files;
        f.directory = dir;
        f.expanded_panel = item.expanded;
        f.branch = item.branch;
        f.tabs = item
            .tabs
            .into_iter()
            .map(|(p, d)| Page::Document(p, d))
            .collect();
        f.preview = item.preview.and_then(|i| f.tabs.get(i).cloned());
        f.browsed = item
            .browsed
            .into_iter()
            .filter_map(|i| match f.tabs.get(i) {
                Some(Page::Document(path, false)) => Some(path.clone()),
                _ => None,
            })
            .collect();
        l.document = item.document.and_then(|i| f.tabs.get(i).cloned());
        self.panel.canvas_tabs = item.canvases;
        l.canvas = item
            .canvas
            .and_then(|i| self.panel.canvas_tabs.get(i).map(|t| t.0.clone()));
        l.last = Some(match item.panel {
            Target::Files => Page::Files(String::new()),
            Target::Changes => Page::Changes,
            Target::Browser => Page::Browser,
            Target::Canvas => Page::Canvases,
            Target::Children => Page::Children(None),
            Target::Side => Page::Side,
        });
        l.open = item.open;
        self.resume_workspace()
    }
    pub(super) fn resume_tab(&self, page: Page) -> Page {
        match &page {
            Page::Files(_) | Page::Changes => {
                if let Some(doc @ Page::Document(_, diff)) = &self.panel.layouts.document
                    && *diff == (page == Page::Changes)
                    && self.panel.files.tabs.contains(doc)
                {
                    return doc.clone();
                }
            }
            Page::Canvases => {
                if let Some(key) = &self.panel.layouts.canvas
                    && let Some((id, name)) = self.panel.canvas_tabs.iter().find(|t| &t.0 == key)
                {
                    return Page::Canvas(id.clone(), name.clone());
                }
            }
            _ => {}
        }
        page
    }
    pub fn reopen_workspace(&mut self) {
        let page = self
            .panel
            .layouts
            .last
            .clone()
            .unwrap_or(Page::Files(String::new()));
        self.show(self.resume_tab(page))
    }
    pub fn suspend_workspace(&mut self) {
        let open = self.panel.layouts.open;
        self.close_panel();
        self.panel.layouts.open = open;
    }
    pub fn resume_workspace(&mut self) {
        if self.panel.layouts.open
            && !self.panel.active()
            && self.board.title.is_none()
            && !self.settings.active()
        {
            self.reopen_workspace()
        }
    }
    pub fn close_selected_tab(&mut self) {
        if let Some(i) = self
            .panel
            .files
            .tabs
            .iter()
            .position(|p| Some(p) == self.panel.page.as_ref())
        {
            self.close_tab(i)
        } else {
            self.close_panel()
        }
    }
}
