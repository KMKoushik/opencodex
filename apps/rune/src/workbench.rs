use crate::{
    State,
    api::{Api, Result},
    composer::thread_info,
    theme::*,
};
use rune::{El, GrowthSpec, ScrollSpec, TextStyle, col, icon, row, text};
use serde_json::Value;

#[derive(Clone, PartialEq)]
pub enum Page {
    Actions,
    Project,
    Search(String, Option<String>),
    Children(Option<String>),
    Browser,
    Canvas(String, String),
    Terminals,
    Terminal(String, String),
    Details,
    Files(String),
    Changes,
    Document(String, bool),
    Side,
    Settings,
    Stats(&'static str),
    Limits,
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
            Self::Terminal(_, name) => name,
            Self::Details => "Session details",
            Self::Files(path) if path.is_empty() => "Files",
            Self::Files(path) | Self::Document(path, _) | Self::Source(_, path) => path,
            Self::Changes => "Changes",
            Self::Side => "Side chats",
            Self::Settings => "Settings",
            Self::Stats(_) => "Usage",
            Self::Limits => "Plan limits",
            Self::Canvases => "Canvases",
        }
    }
    fn back(&self) -> Option<Self> {
        match self {
            Self::Children(_) => Some(Self::Details),
            Self::Terminal(..) => Some(Self::Terminals),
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
            Self::Stats(_) | Self::Limits => Some(Self::Settings),
            _ => None,
        }
    }
}
#[derive(Default)]
pub struct Panel {
    query: rune::TextEdit,
    notice: Option<String>,
    page: Option<Page>,
    data: Option<Result<Content>>,
    creating: bool,
    revision: u64,
}
impl Panel {
    pub fn popup(&self) -> bool {
        self.page == Some(Page::Actions)
    }
    pub fn active(&self) -> bool {
        self.page.is_some()
    }
}
enum Content {
    File(Vec<String>, Option<Box<crate::editor::Draft>>),
    List(Vec<Link>),
    Code(Vec<String>, bool),
    Fields(Vec<(String, String)>),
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
fn read(api: &Api, page: Page, dir: String, id: String) -> Result<Content> {
    let directory = ("directory", dir.as_str());
    let mode = ("mode", "working");
    let fields = |rows| Ok(Content::Fields(rows));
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
        Page::Terminals => {
            let mut entries = vec![];
            for v in list(api, "/terminals", &[directory])? {
                let name = string(&v, "title")?;
                entries.push(Link {
                    target: Target::Page(Page::Terminal(string(&v, "id")?, name.clone())),
                    name,
                    note: string(&v, "status")?,
                });
            }
            Ok(Content::List(entries))
        }
        Page::Terminal(..) => unreachable!(),
        Page::Details => {
            let vcs: Value = api.get("/workspace/vcs", &[directory])?;
            let mut rows = vec![
                (
                    "Branch".into(),
                    vcs["info"]["branch"]["current"]
                        .as_str()
                        .unwrap_or("No branch")
                        .into(),
                ),
                (
                    "Changed files".into(),
                    vcs["files"]
                        .as_array()
                        .ok_or("Missing file status")?
                        .len()
                        .to_string(),
                ),
            ];
            let servers = list(api, "/workspace/mcp", &[directory])?;
            rows.push(("MCP servers".into(), servers.len().to_string()));
            for v in servers {
                rows.push((
                    string(&v, "name")?,
                    v["status"]["type"]
                        .as_str()
                        .or_else(|| v["status"].as_str())
                        .unwrap_or("Unknown")
                        .into(),
                ))
            }
            let skills = list(api, "/workspace/skills", &[directory])?;
            rows.push(("Skills".into(), skills.len().to_string()));
            for v in skills {
                rows.push((string(&v, "name")?, String::new()))
            }
            fields(rows)
        }
        Page::Files(path) => {
            let mut entries = vec![];
            let mut params = vec![directory];
            if !path.is_empty() {
                params.push(("path", &path))
            }
            for item in list(api, "/workspace/files", &params)? {
                let path = string(&item, "path")?;
                let name = path
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or(&path)
                    .to_string();
                let folder = item["type"] == "directory";
                entries.push(Link {
                    name,
                    note: if folder {
                        "Folder  ›".into()
                    } else {
                        String::new()
                    },
                    target: Target::Page(if folder {
                        Page::Files(path)
                    } else {
                        Page::Document(path, false)
                    }),
                });
            }
            Ok(Content::List(entries))
        }
        Page::Changes => {
            let mut entries = vec![];
            for v in list(api, "/workspace/diff", &[directory, mode])? {
                let name = string(&v, "file")?;
                entries.push(Link {
                    target: Target::Page(Page::Document(name.clone(), true)),
                    name,
                    note: format!("+{}  −{}", v["additions"], v["deletions"]),
                });
            }
            Ok(Content::List(entries))
        }
        Page::Document(path, diff) => {
            let body: Value = if diff {
                api.get("/workspace/diff", &[directory, mode, ("path", &path)])?
            } else {
                api.get("/workspace/file", &[directory, ("path", &path)])?
            };
            let Some(src) = body[if diff { "patch" } else { "text" }].as_str() else {
                return Err(if diff {
                    "This change is no longer available.".into()
                } else {
                    "Only text files can be previewed here.".into()
                });
            };
            if diff {
                return code(src, true);
            }
            let draft = if src.len() <= 128 * 1024 {
                Some(Box::new(crate::editor::Draft::new(
                    src,
                    string(&body, "version")?,
                )))
            } else {
                None
            };
            Ok(Content::File(lines(src)?, draft))
        }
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
        Page::Settings => fields(vec![]),
        Page::Stats(period) => {
            let v: Value = api.get("/usage/stats", &[("period", period), ("timeZone", "UTC")])?;
            let mut rows = vec![
                ("Sessions".into(), v["sessions"].to_string()),
                ("Prompts".into(), v["prompts"].to_string()),
                ("Tool calls".into(), v["tools"]["calls"].to_string()),
                ("Cost".into(), usd(&v)),
            ];
            for k in ["input", "output", "reasoning"] {
                rows.push((format!("Tokens · {k}"), v["tokens"][k].to_string()))
            }
            for model in v["models"].as_array().ok_or("Missing usage breakdown")? {
                rows.push((
                    string(model, "name")?,
                    if model["priced"] == true {
                        usd(model)
                    } else {
                        "On plan".into()
                    },
                ))
            }
            fields(rows)
        }
        Page::Limits => {
            let v: Value = api.get("/usage/limits", &[])?;
            let mut rows = vec![];
            for provider in v["providers"].as_array().ok_or("Missing usage limits")? {
                let name = string(provider, "name")?;
                if let Some(error) = provider["error"].as_str() {
                    rows.push((name, error.into()));
                    continue;
                }
                for limit in provider["windows"]
                    .as_array()
                    .ok_or("Missing plan windows")?
                {
                    let remaining =
                        100. - limit["usedPercent"].as_f64().ok_or("Missing plan usage")?;
                    rows.push((
                        format!("{name} · {}", string(limit, "label")?),
                        format!("{remaining:.0}% left"),
                    ));
                }
            }
            fields(rows)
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
                    note: "Preview  ›".into(),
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
            code(&src, false)
        }
    }
}
fn usd(v: &Value) -> String {
    v["cost"]
        .as_f64()
        .map_or_else(|| "Unavailable".into(), |cost| format!("${cost:.4}"))
}
fn code(src: &str, diff: bool) -> Result<Content> {
    Ok(Content::Code(lines(src)?, diff))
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
        self.panel.notice = None;
        self.edits.hide();
        self.browser = None;
        self.terminal = None;
        self.panel_read.cancel();
        self.panel.page = None;
        self.panel.data = None;
    }
    pub fn toggle(&mut self, page: Page) {
        if self.panel.page.as_ref() == Some(&page) {
            self.close_panel()
        } else {
            self.show(page)
        }
    }
    pub fn show(&mut self, page: Page) {
        self.close_panel();
        self.panel.revision += 1;
        self.panel.page = Some(page.clone());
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
            self.browser = Some(crate::browser::Browser::new(self.headless, None));
            return;
        }
        if let Page::Canvas(id, _) = page {
            self.latest(
                |s| &s.panel_read,
                move |api| crate::browser::canvas(api, &id),
                |s, result| match result {
                    Ok(content) => {
                        s.browser = Some(crate::browser::Browser::new(s.headless, Some(content)))
                    }
                    Err(e) => s.panel.data = Some(Err(e)),
                },
            );
            return;
        }
        if page == Page::Settings {
            self.panel.data = Some(Ok(Content::Fields(vec![])));
            return;
        }
        let dir = self.directory().unwrap_or_default().to_owned();
        if let Page::Terminal(id, _) = page {
            match crate::terminal::Session::connect(
                self.api.as_ref().unwrap(),
                &dir,
                &id,
                self.wake.clone(),
            ) {
                Ok(session) => self.terminal = Some(session),
                Err(e) => self.panel.data = Some(Err(e.to_string())),
            }
            return;
        }
        let id = self.drafts.key.clone();
        self.latest(
            |s| &s.panel_read,
            move |api| read(api, page, dir, id),
            |s, res| {
                if let Some(Page::Document(path, false)) = &s.panel.page
                    && let Some(dir) = s.directory()
                {
                    s.edits.resume(dir.to_owned(), path.clone());
                }
                s.panel.data = Some(res)
            },
        );
    }
    fn edit_file(&mut self) {
        let Some(Page::Document(path, false)) = &self.panel.page else {
            return;
        };
        let Some(dir) = self.directory().map(str::to_owned) else {
            return;
        };
        if let Some(Ok(Content::File(_, draft))) = &mut self.panel.data
            && let Some(draft) = draft.take()
        {
            self.edits.start(dir, path.clone(), *draft);
        }
    }
    pub fn reload_file(&mut self) {
        if let Some(page) = self.panel.page.clone() {
            self.show(page)
        }
    }
    fn side(&mut self, thread: crate::Thread) {
        self.parent = self.thread.replace(thread);
        self.navigate();
    }
    fn create_terminal(&mut self) {
        if self.panel.creating {
            return;
        }
        let Some(dir) = self.directory() else { return };
        let path = format!("/terminals?{}", crate::terminal::query(dir));
        self.panel.creating = true;
        let revision = self.panel.revision;
        self.request(
            move |api| {
                let v = api.post(&path, serde_json::json!({}))?;
                Ok(Page::Terminal(string(&v, "id")?, string(&v, "title")?))
            },
            move |s, res| {
                s.panel.creating = false;
                if s.panel.revision != revision || s.panel.page != Some(Page::Terminals) {
                    return;
                }
                match res {
                    Ok(page) => s.show(page),
                    Err(e) => s.panel.data = Some(Err(e)),
                }
            },
        )
    }
    fn create_side(&mut self) {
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
                if s.generation != generation || s.panel.page != Some(Page::Side) {
                    return;
                }
                match res {
                    Ok(thread) => s.side(thread),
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
        if page != Page::Settings && s.directory().is_none() {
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
        if Some(&page) == s.panel.page.as_ref() {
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
        let id = th.id.clone();
        out = out.child(
            t.button(format, name)
                .w_full()
                .child(label(name, 13., 400., t.ink))
                .on_press(move |_: &mut State, tx: &mut rune::Tx| {
                    let id = id.clone();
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
                                    } else {
                                        s.close_panel()
                                    }
                                },
                            ),
                            Err(e) => s.panel.notice = Some(e.to_string()),
                            Ok(None) => {}
                        },
                    )
                }),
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
fn field(t: Theme, name: &str, value: &str) -> El {
    row()
        .w_full()
        .min_h(31.)
        .center_y()
        .gap(8.)
        .px(10.)
        .child(label(name, 13., 450., t.secondary).grow(1.))
        .child(label(value, 13., 500., t.ink).help_when_truncated(value.to_owned()))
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
        Some(Ok(Content::Code(lines, _) | Content::File(lines, _))) => {
            let line = &lines[n];
            let diff = matches!(s.panel.data, Some(Ok(Content::Code(_, true))));
            let color = if diff && line.starts_with('+') {
                t.success
            } else if diff && line.starts_with('-') {
                t.error
            } else {
                t.ink
            };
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
                        .color(color)
                        .selectable(true),
                )
                .min_h(19.)
        }
        Some(Ok(Content::Fields(items))) => field(t, &items[n].0, &items[n].1),
        _ => col(),
    }
}
pub fn panel(s: &State, t: Theme, width: f32) -> El {
    let page = s.panel.page.as_ref().unwrap();
    let mut bar = row().w_full().h(40.).gap(6.).center_y();
    if let Some(back) = page.back() {
        bar = bar.child(action(t, "back", "‹ Back", back))
    }
    bar = bar.child(label(page.title(), 14., 600., t.ink).grow(1.));
    if let Page::Canvas(id, name) = page {
        bar = bar.child(action(
            t,
            "source",
            "Source",
            Page::Source(id.clone(), name.clone()),
        ));
    }
    if s.edits.active() {
        bar = bar.child(
            t.button("save-file", "Save file")
                .child(label("Save", 13., 500., t.ink))
                .on_press(State::save_file),
        );
    } else {
        if let Some(Ok(Content::File(_, Some(_)))) = &s.panel.data {
            bar = bar.child(
                t.button("edit", "Edit file")
                    .child(label("Edit", 13., 500., t.ink))
                    .on_press(State::edit_file),
            );
        }
        if !matches!(
            page,
            Page::Browser | Page::Settings | Page::Search(..) | Page::Project
        ) {
            bar = bar.child(action(t, "reload", "Refresh", page.clone()))
        }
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
    if s.edits.active() {
        return out.child(crate::editor::view(s, t));
    }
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
        Page::Browser | Page::Canvas(..) if s.browser.is_some() => {
            return out.child(crate::browser::view(s, t));
        }
        Page::Terminals => {
            out = out.child(
                t.button("new-terminal", "New terminal")
                    .child(label(
                        if s.panel.creating {
                            "Creating…"
                        } else {
                            "+  New terminal"
                        },
                        13.,
                        500.,
                        t.ink,
                    ))
                    .on_press(State::create_terminal),
            )
        }
        Page::Terminal(..) if s.terminal.is_some() => {
            return out.child(crate::terminal::view(s, t));
        }
        Page::Settings => {
            out = out.child(label("Appearance", 12., 550., t.muted).padding(10.));
            let mut modes = row().w_full().gap(6.);
            for (name, value) in [
                ("System", None),
                ("Light", Some(false)),
                ("Dark", Some(true)),
            ] {
                let mut button = t
                    .button(name, name)
                    .child(label(name, 13., 500., t.ink))
                    .on_press(move |s: &mut State| s.dark = value);
                if s.dark == value {
                    button = button.fill(t.selected)
                }
                modes = modes.child(button)
            }
            return out
                .child(modes)
                .child(label("Usage", 12., 550., t.muted).padding(10.))
                .child(action(t, "usage", "Overview  ›", Page::Stats("7d")))
                .child(action(t, "limits", "Plan limits  ›", Page::Limits))
                .child(label("Shortcuts", 12., 550., t.muted).padding(10.))
                .child(field(t, "New thread", "⌘ N"))
                .child(field(t, "Toggle sidebar", "⌘ B"))
                .child(field(t, "Settings", "⌘ ,"))
                .child(field(t, "Close panel", "Esc"));
        }
        Page::Details => {
            let v = &s.chat.info;
            if s.parent.is_none() {
                out = out.child(action(t, "subagents", "Subagents  ›", Page::Children(None)))
            }
            if v.is_object() {
                out = out
                    .child(field(t, "Agent", v["agent"].as_str().unwrap_or("—")))
                    .child(field(
                        t,
                        "Model",
                        v["model"]["id"].as_str().unwrap_or("Default"),
                    ))
                    .child(field(t, "Session cost", &usd(v)));
                for k in ["input", "output", "reasoning"] {
                    out = out.child(field(
                        t,
                        &format!("Tokens · {k}"),
                        &v["tokens"][k].to_string(),
                    ))
                }
            }
        }
        Page::Stats(period) => {
            let mut periods = row().w_full().gap(4.).py(8.);
            for value in ["24h", "7d", "30d", "90d"] {
                let b = action(t, value, value, Page::Stats(value));
                periods = periods.child(if value == *period {
                    b.fill(t.selected)
                } else {
                    b
                })
            }
            out = out.child(periods.child(label("UTC", 12., 500., t.muted)));
        }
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
        Some(Ok(Content::Fields(items))) => (items.len(), 31.),
        Some(Ok(Content::Code(items, _))) => (items.len(), 19.),
        Some(Ok(Content::File(items, _))) => (items.len(), 19.),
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
