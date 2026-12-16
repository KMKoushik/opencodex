use crate::{
    State,
    api::{Api, Result},
    composer::thread_info,
    theme::*,
};
use rune::{El, GrowthSpec, ScrollSpec, TextStyle, col, icon, row, text};
use serde_json::Value;
mod canvases;
mod files;
mod layout;
mod side;
pub use canvases::delete_dialog;
pub use files::FileEvents;
pub use files::inline::Patch;
pub use files::preview::code_line;
pub use layout::Layout;
pub use side::side_dialog;

#[derive(Clone, PartialEq)]
pub enum Page {
    Search(String, Option<String>),
    Children(Option<String>),
    Browser,
    Canvas(String, String),
    Terminals,
    Details,
    Files(String),
    Changes,
    Document(String, bool),
    Side,
    Canvases,
    Source(String, String),
}
impl Page {
    fn title(&self) -> &str {
        match self {
            Self::Search(..) => "Search threads",
            Self::Children(_) => "Subagents",
            Self::Browser => "Browser",
            Self::Canvas(_, title) => title,
            Self::Terminals => "Terminals",
            Self::Details => "Session details",
            Self::Files(path) if path.is_empty() => "Files",
            Self::Files(path) | Self::Document(path, _) | Self::Source(_, path) => path,
            Self::Changes => "Changes",
            Self::Side => "Side chats",
            Self::Canvases => "Canvases",
        }
    }
    fn back(&self) -> Option<Self> {
        match self {
            Self::Document(_, true) => Some(Self::Changes),
            Self::Document(path, false) | Self::Files(path) if !path.is_empty() => {
                let folder = path
                    .trim_end_matches('/')
                    .rsplit_once('/')
                    .map(|(p, _)| format!("{p}/"))
                    .unwrap_or_default();
                Some(Self::Files(folder))
            }
            Self::Source(..) | Self::Canvas(..) => Some(Self::Canvases),
            _ => None,
        }
    }
}
#[derive(Default)]
pub struct Panel {
    sides: side::Sides,
    layouts: layout::Layouts,
    canvas_tabs: Vec<(String, String)>,
    remove_canvas: Option<(String, String)>,
    deleting: bool,
    pub files: files::Workspace,
    query: rune::TextEdit,
    notice: Option<String>,
    page: Option<Page>,
    data: Option<Result<Content>>,
    revision: u64,
}
impl Panel {
    pub fn side_active(&self) -> bool {
        self.page == Some(Page::Side)
    }
    pub fn file_active(&self) -> bool {
        matches!(self.page, Some(Page::Document(..)))
    }
    pub fn expanded(&self) -> bool {
        self.files.expanded_panel
            && self.page.as_ref().is_some_and(|page| {
                page.workspace()
                    || matches!(
                        page,
                        Page::Browser
                            | Page::Canvas(..)
                            | Page::Canvases
                            | Page::Children(_)
                            | Page::Side
                    )
            })
    }
    pub fn details(&self) -> bool {
        self.page == Some(Page::Details)
    }
    pub fn active(&self) -> bool {
        self.page.is_some()
    }
}
enum Content {
    Document(Box<files::Document>),
    List(Vec<Link>),
    Code(Vec<String>),
}
struct Link {
    name: String,
    note: String,
    target: Target,
}
enum Target {
    Thread(String, Box<crate::Thread>),
    Page(Page),
}
fn string(v: &Value, k: &str) -> Result<String> {
    v[k].as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("Missing {k} in gateway response"))
}
fn list(api: &Api, path: &str, query: &[(&str, &str)]) -> Result<Vec<Value>> {
    api.get(path, query)
}
fn read(api: &Api, page: Page, id: String) -> Result<Content> {
    match page {
        Page::Search(..) => unreachable!(),
        Page::Children(_) => unreachable!(),
        Page::Browser | Page::Canvas(..) => unreachable!(),
        Page::Terminals => unreachable!(),
        Page::Details => unreachable!(),
        Page::Files(_) | Page::Changes | Page::Document(..) => unreachable!(),
        Page::Side => unreachable!(),
        Page::Canvases => {
            let mut entries = vec![];
            for v in list(api, "/canvases", &[])? {
                if v["sessionID"] != id {
                    continue;
                }
                let name = string(&v, "title")?;
                entries.push(Link {
                    target: Target::Page(Page::Canvas(string(&v, "id")?, name.clone())),
                    name,
                    note: v["updated"]
                        .as_i64()
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map(|date| {
                            date.with_timezone(&chrono::Local)
                                .format("%-d %b, %H:%M")
                                .to_string()
                        })
                        .unwrap_or_default(),
                });
            }
            Ok(Content::List(entries))
        }
        Page::Source(id, _) => {
            let v: Value = api.get(&format!("/canvases/{id}/files"), &[])?;
            let mut src = String::new();
            for file in v["files"].as_array().ok_or("Missing canvas files")? {
                src.push_str(&format!(
                    "── {} ──\n{}\n\n",
                    string(file, "name")?,
                    string(file, "text")?
                ))
            }
            Ok(Content::Code(lines(&src)?))
        }
    }
}
fn lines(src: &str) -> Result<Vec<String>> {
    if src.lines().take(200001).count() > 200000 {
        return Err("Preview exceeds 200,000 lines".into());
    }
    let mut lines = vec![];
    for line in src.lines() {
        if line.len() > 4096 {
            return Err("Preview contains a line longer than 4 KiB".into());
        }
        lines.push(line.to_owned());
    }
    Ok(lines)
}
impl State {
    pub fn lookup(&mut self, project: bool, tx: &mut rune::Tx) {
        if self.api.is_none() {
            return;
        }
        if project {
            self.new_thread(usize::MAX);
            tx.focus_when_shown("directory", true);
            return;
        }
        self.panel.query = Default::default();
        self.show(Page::Search(String::new(), None));
        tx.focus_when_shown("query", true)
    }
    fn submit_lookup(&mut self) {
        let query = self.panel.query.text.trim().to_owned();
        self.show(Page::Search(query, None));
    }
    fn search(&mut self, query: String, cursor: Option<String>) {
        self.latest(
            |s| &s.panel_read,
            move |api| {
                let mut params = vec![("search", query.as_str())];
                if let Some(c) = &cursor {
                    params.push(("cursor", c))
                }
                let response: Value = api.get("/session-search", &params)?;
                let mut entries = vec![];
                for v in response["sessions"]
                    .as_array()
                    .ok_or("Missing search results")?
                {
                    let project = string(v, "projectID")?;
                    let thread: crate::Thread =
                        serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
                    let name = thread.title.clone();
                    let note = std::path::Path::new(&thread.directory)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    entries.push(Link {
                        name,
                        note,
                        target: Target::Thread(project, Box::new(thread)),
                    });
                }
                if let Some(next) = response["nextCursor"].as_str() {
                    entries.push(Link {
                        name: "Next page".into(),
                        note: "›".into(),
                        target: Target::Page(Page::Search(query, Some(next.into()))),
                    });
                }
                Ok((
                    response["searchNotice"].as_str().map(str::to_owned),
                    Content::List(entries),
                ))
            },
            |s, res| {
                s.panel.data = Some(res.map(|(notice, data)| {
                    s.panel.notice = notice;
                    data
                }))
            },
        )
    }
    pub fn close_panel(&mut self) {
        if self.panel.page.as_ref().is_some_and(Page::workspace) {
            self.stream.files.clear();
            self.panel.files.review = Default::default();
        }
        if self.panel.side_active() {
            self.panel.sides = Default::default();
            self.dismiss_side_controls();
        }
        if matches!(self.panel.page, Some(Page::Children(_) | Page::Side)) {
            self.children.hide();
            self.select_stream()
        }
        if self.panel.page.as_ref().is_some_and(layout::persistent) {
            self.panel.layouts.open = false;
            self.panel.layouts.dirty = true;
        }
        self.panel.remove_canvas = None;
        self.panel.files.video_full = false;
        self.panel.files.read.cancel();
        self.panel.files.raster.cancel();
        if self.panel.details() {
            self.details = Default::default()
        }
        self.panel.notice = None;
        self.edits.hide();
        self.park_browser();
        self.panel_read.cancel();
        self.panel.page = None;
        self.panel.data = None;
    }
    pub fn toggle(&mut self, page: Page) {
        if self.panel.page.as_ref() == Some(&page)
            || matches!(
                (&self.panel.page, &page),
                (Some(Page::Document(_, false)), Page::Files(_))
                    | (Some(Page::Document(_, true)), Page::Changes)
                    | (Some(Page::Canvas(..)), Page::Canvases)
                    | (Some(Page::Children(_)), Page::Children(None))
            )
        {
            self.close_panel()
        } else {
            let page = self.resume_tab(page);
            self.show(page)
        }
    }
    pub fn show(&mut self, page: Page) {
        if page == Page::Terminals {
            return self.toggle_terminal();
        }
        if self.prefs.terminal_right && page != Page::Details {
            self.hide_terminal()
        }
        let in_files = self.panel.page.as_ref().is_some_and(Page::workspace);
        if !in_files || !page.workspace() {
            self.close_panel()
        } else {
            self.edits.hide();
            self.panel_read.cancel();
            self.panel.files.raster.cancel();
            self.panel.data = None;
        }
        self.panel.revision += 1;
        self.panel.layouts.select(&page);
        self.panel.page = Some(page.clone());
        if page == Page::Side {
            self.load_side_plugin();
            return self.refresh_sides();
        }
        if let Page::Children(id) = page {
            self.children.open(id);
            self.select_stream();
            return self.load_children(false);
        }
        if page.workspace() {
            return self.show_workspace(page, !in_files);
        }
        if page == Page::Details {
            self.load_details();
            return;
        }
        if let Page::Search(query, cursor) = page {
            self.search(query, cursor);
            return;
        }
        if page == Page::Browser {
            self.restore_browser();
            return;
        }
        if let Page::Canvas(id, title) = page {
            let tabs = &mut self.panel.canvas_tabs;
            if !tabs.iter().any(|(key, _)| key == &id) {
                if tabs.len() >= 12 {
                    tabs.remove(0);
                }
                tabs.push((id.clone(), title))
            }
            self.latest(
                |s| &s.panel_read,
                move |api| crate::browser::canvas(api, &id),
                |s, result| match result {
                    Ok(content) => {
                        if let Some((_, label)) = s
                            .panel
                            .canvas_tabs
                            .iter_mut()
                            .find(|(id, _)| id == &content.id)
                        {
                            label.clone_from(&content.title)
                        }
                        s.panel.layouts.dirty = true;
                        s.browser = Some(crate::browser::Browser::new(s.headless, Some(content)))
                    }
                    Err(e) => s.panel.data = Some(Err(e)),
                },
            );
            return;
        }
        let id = self.drafts.key.clone();
        self.latest(
            |s| &s.panel_read,
            move |api| read(api, page, id),
            |s, res| s.panel.data = Some(res),
        );
    }
    pub fn reload_file(&mut self) {
        if let Some(page) = self.panel.page.clone() {
            self.show(page)
        }
    }
}
pub fn rail(s: &State, t: Theme) -> El {
    let mut result = col()
        .key("rail")
        .w(44.)
        .h_full()
        .items_center()
        .gap(4.)
        .fill(t.surface)
        .child(
            t.icon("open-folder", "Open project", &glyph::FolderOpen)
                .size(36., 40.)
                .on_press(|s: &mut State, tx: &mut rune::Tx| s.lookup(true, tx)),
        );
    for (key, page, svg) in [
        ("files", Page::Files(String::new()), &glyph::Folder01),
        ("changes", Page::Changes, &glyph::FileEdit),
        ("subagents", Page::Children(None), &glyph::Bot),
        ("side", Page::Side, &glyph::BubbleChatQuestion),
        ("canvases", Page::Canvases, &glyph::DashboardSquare02),
        ("terminals", Page::Terminals, &glyph::CommandLine),
        ("browser", Page::Browser, &glyph::Globe02),
    ] {
        if matches!(page, Page::Details | Page::Side | Page::Canvases) && s.thread.is_none() {
            continue;
        }
        if s.directory().is_none() {
            continue;
        }
        if page == Page::Side && s.chat.info["metadata"]["opencodexSideChat"].is_object() {
            continue;
        }
        let mut button = t
            .button(key, page.title())
            .help(page.title().to_owned())
            .size(36., 36.)
            .px(0.)
            .center();
        if Some(&page) == s.panel.page.as_ref()
            || page == Page::Terminals && s.terminal.visible
            || page == Page::Canvases && matches!(s.panel.page, Some(Page::Canvas(..)))
            || page == Page::Children(None) && matches!(s.panel.page, Some(Page::Children(_)))
        {
            button = button.fill(t.selected)
        }
        result = result.child(
            button
                .child(icon(svg, 18.).color(t.secondary))
                .on_press(move |s: &mut State| s.toggle(page.clone())),
        );
    }
    row()
        .h_full()
        .w(44.)
        .child(rune::el().h_full().w(1.).fill(t.border))
        .child(result.w(43.))
}
fn action(t: Theme, key: &str, name: &str, page: Page) -> El {
    t.button(key, name)
        .child(label(name, 13., 500., t.ink))
        .on_press(move |s: &mut State| s.show(page.clone()))
}
impl State {
    pub fn export_thread(&mut self, format: &'static str, tx: &mut rune::Tx) {
        let Some(thread) = &self.thread else { return };
        Self::export_session(thread, format, tx)
    }
    pub fn export_session(thread: &crate::Thread, format: &'static str, tx: &mut rune::Tx) {
        let id = thread.id.clone();
        let ext = if format == "json" { "json" } else { "md" };
        let mut slug = String::new();
        for c in thread.title.chars().flat_map(char::to_lowercase) {
            if c.is_alphanumeric() || c == '_' || c == '-' {
                slug.push(c)
            } else if !slug.ends_with('-') {
                slug.push('-')
            }
        }
        let name = slug.trim_matches('-').chars().take(80).collect::<String>();
        let name = if name.is_empty() { &id } else { &name };
        tx.save_file(
            rune::FileDialogOptions {
                file_name: Some(format!("{name}.{ext}")),
                ..Default::default()
            },
            move |s: &mut State, result, _| match result {
                Ok(Some(path)) => s.request(
                    move |api| {
                        let bytes = api.export(&id, format)?;
                        std::fs::write(path, bytes).map_err(|e| e.to_string())
                    },
                    |s, r| {
                        if let Err(e) = r {
                            s.chat.failure = Some(e)
                        }
                    },
                ),
                Err(e) => s.chat.failure = Some(e.to_string()),
                Ok(None) => {}
            },
        )
    }
}
fn line(s: &State, n: usize, t: Theme) -> El {
    match &s.panel.data {
        Some(Ok(Content::List(items))) => {
            let link = &items[n];
            t.button(&format!("link-{n}"), &link.name)
                .w_full()
                .h(32.)
                .child(label(&link.name, 13., 450., t.ink).grow(1.))
                .child(label(&link.note, 12., 450., t.muted))
                .on_press(move |s: &mut State| {
                    let Some(Ok(Content::List(items))) = &s.panel.data else {
                        return;
                    };
                    match &items[n].target {
                        Target::Thread(project, thread) => {
                            if let Some(i) =
                                s.sidebar.projects.iter().position(|p| &p.id == project)
                            {
                                s.open(i, thread.as_ref().clone())
                            } else {
                                s.panel.notice =
                                    Some("Open the project folder to load this thread.".into())
                            }
                        }
                        Target::Page(p) => s.show(p.clone()),
                    }
                })
        }
        Some(Ok(Content::Code(lines))) => {
            let line = &lines[n];
            row()
                .w_full()
                .px(6.)
                .gap(8.)
                .child(
                    label(&(n + 1).to_string(), 11., 400., t.muted)
                        .w(34.)
                        .pt(3.),
                )
                .child(
                    text(line.clone())
                        .w(0.)
                        .grow(1.)
                        .font(TextStyle::new(12., 400.).mono().lh(19.))
                        .wrap()
                        .color(t.ink)
                        .selectable(true),
                )
                .min_h(19.)
        }
        _ => col(),
    }
}
pub fn panel(s: &State, t: Theme, width: f32, inset: f32, form_height: f32) -> El {
    let page = s.panel.page.as_ref().unwrap();
    if *page == Page::Side {
        return side::view(s, t, width, inset, form_height);
    }
    if matches!(page, Page::Children(_)) {
        return crate::chat::children::view(s, t, width, inset);
    }
    if page.workspace() {
        return files::view(s, t, width, inset);
    }
    if *page == Page::Browser {
        return crate::browser::panel(s, t, width, inset);
    }
    if matches!(page, Page::Canvases | Page::Canvas(..)) {
        return canvases::view(s, t, width, inset);
    }
    let mut bar = row()
        .w_full()
        .h(40.)
        .pl(inset)
        .gap(6.)
        .center_y()
        .window_drag();
    if let Some(back) = page.back() {
        bar = bar.child(action(t, "back", "‹ Back", back))
    }
    bar = bar.child(label(page.title(), 14., 600., t.ink).grow(1.));
    if !matches!(page, Page::Browser | Page::Search(..)) {
        bar = bar.child(action(t, "reload", "Refresh", page.clone()))
    }
    bar = bar.child(
        t.button("close", "Close")
            .child(label("×", 19., 400., t.secondary))
            .on_press(State::close_panel),
    );
    let mut out = col()
        .key(format!("workbench-{}", s.panel.revision))
        .w(width)
        .h_full()
        .fill(t.surface)
        .border(1., t.border)
        .px(12.)
        .pb(12.)
        .child(bar);
    match page {
        Page::Search(..) => {
            let placeholder = "Search all projects";
            let title = "Search";
            out = out.child(
                row()
                    .w_full()
                    .center_y()
                    .gap(6.)
                    .pb(10.)
                    .child(
                        rune::text_input(&s.panel.query, TextStyle::new(13., 400.))
                            .key("query")
                            .label(placeholder)
                            .placeholder(placeholder, t.muted)
                            .color(t.ink)
                            .fill(t.under)
                            .radius(8.)
                            .px(8.)
                            .h(32.)
                            .w(0.)
                            .grow(1.)
                            .on_edit(|s: &mut State| &mut s.panel.query)
                            .on_submit(|s: &mut State, _| s.submit_lookup()),
                    )
                    .child(
                        t.button("lookup", title)
                            .child(label(title, 13., 500., t.ink))
                            .on_press(State::submit_lookup),
                    ),
            );
            if let Some(notice) = &s.panel.notice {
                out = out.child(label(notice, 12., 450., t.muted).wrap().pb(6.))
            }
        }
        Page::Details => return crate::details::view(s, t).w(width),
        _ => {}
    }
    let (count, height) = match &s.panel.data {
        None => return out.child(label("Loading…", 13., 400., t.muted).padding(10.)),
        Some(Err(e)) => {
            return out.child(
                text(e.clone())
                    .w_full()
                    .wrap()
                    .font(TextStyle::new(13., 400.))
                    .color(t.error)
                    .padding(10.),
            );
        }
        Some(Ok(Content::List(items))) => (items.len(), 32.),
        Some(Ok(Content::Code(items))) => (items.len(), 19.),
        Some(Ok(Content::Document(_))) => unreachable!(),
    };
    if count == 0 {
        return out.child(label("No items", 13., 400., t.muted).padding(10.));
    }
    let rows = col()
        .w_full()
        .key("panel-rows")
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            height,
            |_: &State, i| format!("item-{i}").into(),
            move |s: &State, i| line(s, i, t),
        )
        .virtual_rows_version(s.panel.revision);
    out.child(
        col()
            .key(format!("panel-{}", s.panel.revision))
            .w_full()
            .h(0.)
            .grow(1.)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(rows),
    )
}
