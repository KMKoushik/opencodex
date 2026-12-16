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
pub use canvases::delete_dialog;
pub use files::diff::Patch;
pub use files::preview::code_line;
pub use layout::Layout;

#[derive(Clone, PartialEq)]
pub enum Page {
    Actions,
    Project,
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
            Self::Actions => "Thread actions",
            Self::Project => "Open project",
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
            Self::Children(_) => Some(Self::Details),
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
    layouts: layout::Layouts,
    canvas_tabs: Vec<(String, String)>,
    remove_canvas: Option<(String, String)>,
    deleting: bool,
    pub files: files::Workspace,
    query: rune::TextEdit,
    notice: Option<String>,
    page: Option<Page>,
    data: Option<Result<Content>>,
    creating: bool,
    revision: u64,
}
impl Panel {
    pub fn file_active(&self) -> bool {
        matches!(self.page, Some(Page::Document(..)))
    }
    pub fn expanded(&self) -> bool {
        self.files.expanded_panel
            && self.page.as_ref().is_some_and(|page| {
                page.workspace()
                    || matches!(page, Page::Browser | Page::Canvas(..) | Page::Canvases)
            })
    }
    pub fn popup(&self) -> bool {
        self.page == Some(Page::Actions) || self.details()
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
    Thread(String, crate::Thread),
    Page(Page),
    Side(crate::Thread),
    Child(crate::Thread),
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
        Page::Search(..) | Page::Project | Page::Actions => unreachable!(),
        Page::Children(cursor) => {
            let query = cursor.as_deref().map(|c| [("cursor", c)]);
            let v: Value = api.get(
                &format!("/sessions/{id}/subagents"),
                query.as_ref().map_or(&[], |q| q.as_slice()),
            )?;
            let mut entries = vec![];
            for child in v["data"].as_array().ok_or("Missing subagents")? {
                let thread = thread_info(child.clone())?;
                entries.push(Link {
                    name: thread.title.clone(),
                    note: "View  ›".into(),
                    target: Target::Child(thread),
                });
            }
            if let Some(next) = v["cursor"]["next"].as_str() {
                entries.push(Link {
                    name: "More subagents".into(),
                    note: "›".into(),
                    target: Target::Page(Page::Children(Some(next.into()))),
                });
            }
            Ok(Content::List(entries))
        }
        Page::Browser | Page::Canvas(..) => unreachable!(),
        Page::Terminals => unreachable!(),
        Page::Details => unreachable!(),
        Page::Files(_) | Page::Changes | Page::Document(..) => unreachable!(),
        Page::Side => {
            let mut entries = vec![];
            for v in list(api, &format!("/sessions/{id}/side-chats"), &[])? {
                let thread = thread_info(v)?;
                entries.push(Link {
                    name: thread.title.clone(),
                    note: "›".into(),
                    target: Target::Side(thread),
                });
            }
            Ok(Content::List(entries))
        }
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
        self.panel.query = Default::default();
        self.show(if project {
            Page::Project
        } else {
            Page::Search(String::new(), None)
        });
        tx.focus_when_shown("query", true)
    }
    fn submit_lookup(&mut self) {
        let query = self.panel.query.text.trim().to_owned();
        if self.panel.page != Some(Page::Project) {
            self.show(Page::Search(query, None));
            return;
        }
        if self.panel.creating || query.is_empty() {
            return;
        }
        self.panel.creating = true;
        let revision = self.panel.revision;
        self.request(
            move |api| {
                let result = api.post("/projects", serde_json::json!({"directory":query}))?;
                serde_json::from_value::<crate::sidebar::Project>(result).map_err(|e| e.to_string())
            },
            move |s, res| {
                s.panel.creating = false;
                let active = s.panel.revision == revision && s.panel.page == Some(Page::Project);
                match res {
                    Ok(project) => {
                        let i = s.register_project(project);
                        if active {
                            s.new_thread(i);
                            s.refresh_threads()
                        }
                    }
                    Err(e) if active => s.panel.data = Some(Err(e)),
                    _ => {}
                }
            },
        )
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
                        target: Target::Thread(project, thread),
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
        if self.panel.page.as_ref().is_some_and(layout::persistent) {
            self.panel.layouts.open = false;
            self.panel.layouts.dirty = true;
        }
        self.panel.remove_canvas = None;
        self.panel.files.video_full = false;
        self.panel.files.read.cancel();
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
        if self.prefs.terminal_right && !matches!(page, Page::Actions | Page::Details) {
            self.hide_terminal()
        }
        let in_files = self.panel.page.as_ref().is_some_and(Page::workspace);
        if !in_files || !page.workspace() {
            self.close_panel()
        } else {
            self.edits.hide();
            self.panel_read.cancel();
            self.panel.data = None;
        }
        self.panel.revision += 1;
        self.panel.layouts.select(&page);
        self.panel.page = Some(page.clone());
        if page.workspace() {
            return self.show_workspace(page, !in_files);
        }
        if page == Page::Details {
            self.load_details();
            return;
        }
        if page == Page::Actions {
            self.panel.query = rune::TextEdit::new(self.thread.as_ref().map_or("", |t| &t.title));
            return;
        }
        if let Page::Search(query, cursor) = page {
            self.search(query, cursor);
            return;
        }
        if page == Page::Project {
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
    pub fn side(&mut self, thread: crate::Thread) {
        self.parent = self.thread.replace(thread);
        self.navigate();
    }
    fn create_side(&mut self) {
        self.ask_side(None)
    }
    pub fn ask_side(&mut self, quote: Option<String>) {
        if self.panel.creating {
            return;
        }
        self.panel.creating = true;
        let generation = self.generation;
        let path = format!("/sessions/{}/side-chats", self.drafts.key);
        self.request(
            move |api| thread_info(api.post(&path, serde_json::json!({}))?),
            move |s, res| {
                s.panel.creating = false;
                if s.generation != generation || quote.is_none() && s.panel.page != Some(Page::Side)
                {
                    return;
                }
                match res {
                    Ok(thread) => {
                        s.side(thread);
                        if let Some(text) = quote {
                            s.side_quote(text)
                        }
                    }
                    Err(e) if quote.is_some() => s.chat.failure = Some(e),
                    Err(e) => s.panel.data = Some(Err(e)),
                }
            },
        )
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
        if page == Page::Side && s.parent.is_some() {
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
    pub fn session_action(&mut self, route: &str, input: Value) {
        let Some(thread) = &self.thread else { return };
        if self.panel.creating || self.child_reader {
            return;
        }
        let path = format!("/sessions/{}/{route}", thread.id);
        let fork = input["action"] == "fork";
        let generation = self.generation;
        self.panel.creating = true;
        self.request(
            move |api| api.post(&path, input),
            move |s, r| {
                s.panel.creating = false;
                if generation != s.generation {
                    return;
                }
                match r {
                    Ok(v) if fork => match thread_info(v) {
                        Ok(thread) => {
                            s.sidebar.upsert(s.project, thread.clone());
                            s.open(s.project, thread)
                        }
                        Err(e) => s.chat.failure = Some(e),
                    },
                    Ok(_) => {
                        s.close_panel();
                        s.refresh();
                        s.refresh_threads()
                    }
                    Err(e) => {
                        s.panel.notice = Some(e.clone());
                        s.chat.failure = Some(e)
                    }
                }
            },
        )
    }
    fn rename(&mut self) {
        let title = self.panel.query.text.trim();
        if !title.is_empty() {
            self.session_action(
                "action",
                serde_json::json!({"action":"rename","title":title}),
            )
        }
    }
    pub fn export_thread(&mut self, format: &'static str, tx: &mut rune::Tx) {
        let Some(thread) = &self.thread else { return };
        self.export_session(thread.id.clone(), format, tx)
    }
    pub fn export_session(&mut self, id: String, format: &'static str, tx: &mut rune::Tx) {
        let ext = if format == "json" { "json" } else { "md" };
        tx.save_file(
            rune::FileDialogOptions {
                file_name: Some(format!("{id}.{ext}")),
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
                        } else if s.panel.popup() {
                            s.close_panel()
                        }
                    },
                ),
                Err(e) => s.chat.failure = Some(e.to_string()),
                Ok(None) => {}
            },
        )
    }
}
pub fn actions(s: &State, t: Theme) -> El {
    use serde_json::json;
    let Some(th) = &s.thread else { return col() };
    let mut out = col().key("thread-menu").gap(2.).scroll(ScrollSpec {
        stick_bottom: false,
    });
    if let Some(err) = &s.panel.notice {
        out = out.child(label(err, 13., 400., t.error).wrap())
    }
    let link = format!("opencodex://session/{}", th.id);
    out = out.child(
        t.button("copy-link", "Copy link")
            .w_full()
            .child(label("Copy link", 13., 400., t.ink))
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                tx.copy(link.clone());
                s.close_panel()
            }),
    );
    for format in ["markdown", "json"] {
        let name = if format == "json" {
            "Export JSON"
        } else {
            "Export Markdown"
        };
        out = out.child(
            t.button(format, name)
                .w_full()
                .child(label(name, 13., 400., t.ink))
                .on_press(move |s: &mut State, tx: &mut rune::Tx| s.export_thread(format, tx)),
        )
    }
    if s.child_reader {
        return out;
    }
    out = out.child(
        row()
            .w_full()
            .gap(6.)
            .center_y()
            .child(
                rune::text_input(&s.panel.query, TextStyle::new(14., 400.))
                    .key("rename")
                    .label("Thread title")
                    .w(0.)
                    .grow(1.)
                    .color(t.ink)
                    .on_edit(|s: &mut State| &mut s.panel.query)
                    .on_submit(|s: &mut State, _| s.rename()),
            )
            .child(
                t.button("rename-submit", "Rename")
                    .child(label("Rename", 13., 500., t.secondary))
                    .on_press(State::rename),
            ),
    );
    let mut list = vec![
        (
            "Regenerate title",
            "action",
            json!({"action":"regenerate-title"}),
        ),
        ("Fork thread", "action", json!({"action":"fork"})),
        ("Compact", "action", json!({"action":"compact"})),
        (
            if th.pinned.is_some() { "Unpin" } else { "Pin" },
            "focus",
            json!({"action":if th.pinned.is_some(){"unpin"}else{"pin"}}),
        ),
        (
            if th.done.is_some() {
                "Mark as not done"
            } else {
                "Mark as done"
            },
            "focus",
            json!({"action":if th.done.is_some(){"undone"}else{"done"}}),
        ),
        (
            if th.muted { "Unmute" } else { "Mute" },
            "mute",
            json!({"muted":!th.muted}),
        ),
        ("Mark as unread", "unread", json!({"action":"mark"})),
    ];
    if let Some(id) = s.chat.last_prompt() {
        list.push((
            "Undo last prompt",
            "action",
            json!({"action":"undo","messageID":id}),
        ))
    }
    if s.chat.info["revert"].is_object() {
        list.push(("Redo", "action", json!({"action":"redo"})))
    }
    for (name, route, input) in list {
        out = out.child(
            t.button(name, name)
                .w_full()
                .child(label(name, 13., 400., t.ink))
                .on_press(move |s: &mut State| s.session_action(route, input.clone())),
        )
    }
    out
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
                                s.open(i, thread.clone())
                            } else {
                                s.panel.notice =
                                    Some("Open the project folder to load this thread.".into())
                            }
                        }
                        Target::Page(p) => s.show(p.clone()),
                        Target::Side(thread) => s.side(thread.clone()),
                        Target::Child(thread) => {
                            let thread = thread.clone();
                            s.child_reader = true;
                            s.side(thread)
                        }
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
pub fn panel(s: &State, t: Theme, width: f32) -> El {
    let page = s.panel.page.as_ref().unwrap();
    if page.workspace() {
        return files::view(s, t, width);
    }
    if *page == Page::Browser {
        return crate::browser::panel(s, t, width);
    }
    if matches!(page, Page::Canvases | Page::Canvas(..)) {
        return canvases::view(s, t, width);
    }
    let mut bar = row().w_full().h(40.).gap(6.).center_y();
    if let Some(back) = page.back() {
        bar = bar.child(action(t, "back", "‹ Back", back))
    }
    bar = bar.child(label(page.title(), 14., 600., t.ink).grow(1.));
    if !matches!(page, Page::Browser | Page::Search(..) | Page::Project) {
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
        Page::Actions => return out.child(actions(s, t)),
        Page::Project | Page::Search(..) => {
            let project = *page == Page::Project;
            let placeholder = if project {
                "Absolute folder path or ~/…"
            } else {
                "Search all projects"
            };
            let title = if project {
                if s.panel.creating {
                    "Opening…"
                } else {
                    "Open"
                }
            } else {
                "Search"
            };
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
            if project && s.panel.data.is_none() {
                return out;
            }
            if let Some(notice) = &s.panel.notice {
                out = out.child(label(notice, 12., 450., t.muted).wrap().pb(6.))
            }
        }
        Page::Details => return crate::details::view(s, t).w(width),
        Page::Side => {
            out = out.child(
                t.button("new-side", "New side chat")
                    .child(label(
                        if s.panel.creating {
                            "Creating…"
                        } else {
                            "+  New side chat"
                        },
                        13.,
                        500.,
                        t.ink,
                    ))
                    .on_press(State::create_side),
            )
        }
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
