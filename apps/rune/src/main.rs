#![forbid(unsafe_code)]

mod api;
mod board;
mod browser;
mod chat;
mod composer;
mod details;
mod editor;
mod events;
mod settings;
mod sidebar;
mod terminal;
mod theme;
mod workbench;

use api::{Api, Result, Sidecar};
use rune::{App, AppSpec, Cx, El, Pixels, Tx, Waker, col, el, row};
use sidebar::{Sidebar, Thread};
use std::sync::mpsc::{self, Receiver, SyncSender};
use theme::*;

type Update = Box<dyn FnOnce(&mut State) + Send>;
struct State {
    settings: settings::Settings,
    last_escape: Option<std::time::Instant>,
    prefs: composer::Preferences,
    store: composer::Persistence,
    pending_link: Option<String>,
    link_read: rune::Latest<Update>,
    details: details::Details,
    board: board::Board,
    hero: Pixels,
    history: Vec<(usize, Option<Thread>)>,
    future: Vec<(usize, Option<Thread>)>,
    edits: editor::Edits,
    browser: Option<browser::Browser>,
    terminal: Option<terminal::Session>,
    panel: workbench::Panel,
    panel_read: rune::Latest<Update>,
    parent: Option<Thread>,
    child_reader: bool,
    chat: chat::Chat,
    drafts: composer::Drafts,
    stream: events::Stream,
    generation: u64,
    snapshot: rune::Latest<Update>,
    models: rune::Latest<Update>,
    api: Option<Api>,
    _child: Option<Sidecar>,
    status: String,
    error: Option<String>,
    sidebar: Sidebar,
    project: usize,
    thread: Option<Thread>,
    hidden: bool,
    logo: Pixels,
    tx: SyncSender<Update>,
    rx: Receiver<Update>,
    wake: Waker,
    headless: bool,
}
impl State {
    fn new() -> Self {
        let (tx, rx) = mpsc::sync_channel(128);
        let (w, h, bytes) =
            rune::image::png_rgba_bytes(include_bytes!("../../web/src/assets/brand/dev-96.png"))
                .unwrap();
        let (hw, hh, hbytes) =
            rune::image::png_rgba_bytes(include_bytes!("../../web/src/assets/brand/dev-384.png"))
                .unwrap();
        let mut s = Self {
            settings: Default::default(),
            last_escape: None,
            prefs: Default::default(),
            store: Default::default(),
            pending_link: std::env::args().find(|v| v.starts_with("opencodex://session/")),
            link_read: Default::default(),
            details: Default::default(),
            board: Default::default(),
            history: vec![],
            future: vec![],
            hero: Pixels::from_rgba(hw, hh, hbytes),
            edits: Default::default(),
            browser: None,
            terminal: None,
            panel: Default::default(),
            panel_read: Default::default(),
            parent: None,
            child_reader: false,
            chat: Default::default(),
            drafts: Default::default(),
            stream: Default::default(),
            generation: 0,
            snapshot: Default::default(),
            models: Default::default(),
            api: None,
            _child: None,
            status: "Connecting…".into(),
            error: None,
            sidebar: Sidebar::default(),
            project: 0,
            thread: None,
            hidden: false,
            logo: Pixels::from_rgba(w, h, bytes),
            tx,
            rx,
            wake: std::sync::Arc::new(|| {}),
            headless: std::env::args()
                .any(|a| matches!(a.as_str(), "--snap" | "--tree" | "--script")),
        };
        // Deterministic offscreen first frame; a real window never waits for I/O.
        if s.headless {
            s.connect()
        }
        s
    }
    fn connect(&mut self) {
        let home = composer::Persistence::home(self.headless);
        let start = self.error.is_some();
        self.error = None;
        self.status = "Connecting…".into();
        self.work(
            move || {
                let (api, child) = Api::connect()?;
                let c: serde_json::Value = if start {
                    api.post("/connection", serde_json::json!({}))?
                } else {
                    api.get("/connection", &[])?
                };
                let version = c["version"]
                    .as_str()
                    .ok_or_else(|| c["message"].as_str().unwrap_or("Not connected").to_owned())?;
                let sidebar = Sidebar::load(&api)?;
                let saved = composer::Persistence::load(home);
                Ok((api, child, format!("OpenCode {version}"), sidebar, saved))
            },
            |s, result| match result {
                Ok((api, child, status, (sidebar, selected), saved)) => {
                    s.restore(saved);
                    s.api = Some(api);
                    s._child = child;
                    s.status = status;
                    s.sidebar = sidebar;
                    if !s.headless {
                        s.listen();
                    }
                    if let Some(thread) = selected {
                        s.open(0, thread)
                    } else {
                        s.new_thread(0)
                    }
                    if let Some(url) = s.pending_link.take() {
                        s.session_link(&url);
                    }
                }
                Err(e) => {
                    s.status = "Disconnected".into();
                    s.error = Some(e)
                }
            },
        );
    }
    fn work<T: Send + 'static>(
        &mut self,
        job: impl FnOnce() -> Result<T> + Send + 'static,
        apply: impl FnOnce(&mut State, Result<T>) + Send + 'static,
    ) {
        if self.headless {
            apply(self, job());
            return;
        }
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let res = job();
            if tx.send(Box::new(move |s| apply(s, res))).is_ok() {
                wake()
            }
        });
    }
    fn request<T: Send + 'static>(
        &mut self,
        job: impl FnOnce(&Api) -> Result<T> + Send + 'static,
        apply: impl FnOnce(&mut State, Result<T>) + Send + 'static,
    ) {
        if let Some(api) = self.api.clone() {
            self.work(move || job(&api), apply)
        }
    }
    // One in-flight worker and the latest pending read per surface. Mutations
    // use request() instead: never replace or implicitly retry a write.
    fn latest<T: Send + 'static>(
        &mut self,
        slot: fn(&State) -> &rune::Latest<Update>,
        job: impl FnOnce(&Api) -> Result<T> + Send + 'static,
        apply: impl FnOnce(&mut State, Result<T>) + Send + 'static,
    ) {
        let Some(api) = self.api.clone() else { return };
        if self.headless {
            apply(self, job(&api));
            return;
        }
        slot(self).set_waker(self.wake.clone());
        slot(self).request(api, move |api| {
            let result = job(&api);
            Box::new(move |s| apply(s, result))
        });
    }
    fn open(&mut self, i: usize, thread: Thread) {
        self.remember();
        self.parent = None;
        self.child_reader = false;
        self.project = i;
        self.thread = Some(thread);
        self.navigate();
    }
    fn new_thread(&mut self, i: usize) {
        self.remember();
        self.parent = None;
        self.child_reader = false;
        self.thread = None;
        self.project = i;
        self.navigate();
    }
    fn remember(&mut self) {
        if self.generation != 0 {
            if self.history.len() == 100 {
                self.history.remove(0);
            }
            self.history.push((self.project, self.thread.clone()));
            self.future.clear();
        }
    }
    fn back(&mut self, forward: bool) {
        if self.settings.active() {
            self.leave_settings();
            return;
        }
        if self.board.title.is_some() {
            self.board = Default::default();
            self.close_panel();
            return;
        }
        let (from, to) = if forward {
            (&mut self.future, &mut self.history)
        } else {
            (&mut self.history, &mut self.future)
        };
        if let Some((project, thread)) = from.pop() {
            to.push((self.project, self.thread.take()));
            self.project = project;
            self.thread = thread;
            self.parent = None;
            self.child_reader = false;
            self.navigate()
        }
    }
    fn navigate(&mut self) {
        self.leave_settings();
        self.link_read.cancel();
        self.board = Default::default();
        self.close_panel();
        self.generation += 1;
        self.snapshot.cancel();
        self.models.cancel();
        let catalog = std::mem::take(&mut self.chat.catalog);
        self.chat = Default::default();
        self.drafts.switch(
            self.thread
                .as_ref()
                .map(|t| t.id.clone())
                .unwrap_or_else(|| format!("new:{}", self.directory().unwrap_or_default())),
        );
        self.select_stream();
        self.load_inbox();
        self.load_permissions();
        if catalog.valid(self.directory()) {
            self.chat.catalog = catalog
        } else {
            self.load_models()
        }
        self.refresh();
    }
    fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut changed = self.terminal.as_mut().is_some_and(terminal::Session::poll);
        if let Some(browser) = &mut self.browser {
            changed |= browser.poll(tx, self.wake.clone())
        }
        for update in [
            self.snapshot.take(),
            self.link_read.take(),
            self.models.take(),
            self.panel_read.take(),
            self.details.cost_read.take(),
            self.chat.permissions.take(),
            self.chat.form_read.take(),
            self.chat.inbox.take(),
            self.board.update(),
            self.settings.read.take(),
            self.drafts.lookup.take(),
        ]
        .into_iter()
        .flatten()
        {
            update(self);
            changed = true;
        }
        for n in 0..64 {
            let Ok(update) = self.rx.try_recv() else {
                break;
            };
            update(self);
            changed = true;
            if n == 63 {
                tx.wake_after(std::time::Duration::ZERO)
            }
        }
        self.poll_stream(tx);
        self.persist(tx);
        self.poll_sign_in(tx);
        self.poll_remote(tx);
        changed |= self.chat.tick(tx);
        changed
    }
}
fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = s.prefs.dark.unwrap_or_else(|| cx.system_dark());
    let t = Theme::resolve(dark, &s.prefs);
    let available = cx.window_size().0;
    let dock = s.panel.active() && !s.panel.popup();
    let hide = !s.settings.active() && (s.hidden || (available < 800. && dock));
    let space = available - if hide { 0. } else { 301. };
    let panel_width = if dock {
        (space * 0.44).clamp(340., 720.)
    } else {
        0.
    };
    let compact = space - panel_width < 400.;
    let mut root = row().w_full().h_full().fill(t.surface);
    let mut bar = row()
        .h(40.)
        .w_full()
        .center_y()
        .gap(10.)
        .px(20.)
        .window_drag();
    if hide {
        bar = bar.pl(84.).child(
            t.button("show-sidebar", "Show sidebar")
                .child(label("◧", 18., 500., t.ink))
                .on_press(|s: &mut State| s.hidden = false),
        );
    } else {
        root = root
            .child(sidebar::view(s, t))
            .child(el().w(1.).h_full().fill(t.border));
    }
    let project = s
        .sidebar
        .projects
        .get(s.project)
        .map(|p| p.title())
        .unwrap_or("OpenCodex");
    let title = s
        .thread
        .as_ref()
        .map(|v| v.title.as_str())
        .unwrap_or("New thread");
    if s.settings.active() {
        return settings::view(s, t, space, cx.window_size().1, root);
    }
    if let Some(page) = s.board.title {
        bar = bar.child(label(page, 13., 500., t.ink));
        root = root.child(
            col()
                .w(0.)
                .grow(1.)
                .h_full()
                .child(bar)
                .child(el().h(1.).w_full().fill(t.border))
                .child(board::view(s, t, space)),
        );
        if s.panel.active() {
            root = root.child(workbench::panel(s, t, panel_width))
        }
        return root;
    }
    if s.api.is_some() {
        bar = bar
            .child(
                row()
                    .center_y()
                    .gap(6.)
                    .child(symbol(&glyph::Folder01, 14., t.secondary))
                    .child(label(project, 13., 400., t.secondary)),
            )
            .child(label("/", 13., 400., t.muted));
    }
    if let Some(parent) = &s.parent {
        let parent = parent.clone();
        bar = bar.child(
            t.button("main-chat", "Return to main chat")
                .child(label("‹  Main chat", 13., 500., t.secondary))
                .on_press(move |s: &mut State| s.open(s.project, parent.clone())),
        );
    }
    bar = bar.child(label(title, 13., 500., t.ink)).child(spacer());
    if s.thread.is_some() {
        bar = bar
            .child(
                t.icon("thread-actions", "Thread actions", &glyph::MoreHorizontal)
                    .on_press(|s: &mut State| s.toggle(workbench::Page::Actions)),
            )
            .child(
                t.icon("details", "Session details", &glyph::InformationCircle)
                    .on_press(|s: &mut State| s.toggle(workbench::Page::Details)),
            )
            .child(el().w(1.).h(14.).fill(t.border))
            .child(
                t.icon(
                    "toggle-panel",
                    "Toggle workspace panel",
                    &glyph::PanelRightOpen,
                )
                .on_press(|s: &mut State| {
                    if s.panel.active() {
                        s.close_panel()
                    } else {
                        s.show(workbench::Page::Files(String::new()))
                    }
                }),
            );
    }
    let mut center = col().w_full().grow(1.).center().gap(12.).px(40.);
    if let Some(error) = &s.error {
        center = center.child(label(error, 14., 450., t.error).wrap()).child(
            t.button("retry", "Retry")
                .fill(t.selected)
                .child(label("Retry", 13., 500., t.ink))
                .on_press(State::connect),
        );
    } else if s.api.is_some() && !s.sidebar.projects.is_empty() {
        let width = space - panel_width - if s.thread.is_some() { 44. } else { 0. };
        center = chat::view(s, t, dark, width);
    } else {
        center = center
            .child(el().size(64., 64.).pixels(&s.logo))
            .child(label(title, 23., 600., t.ink))
            .child(label(
                s.thread
                    .as_ref()
                    .map(|v| v.directory.as_str())
                    .unwrap_or(if s.api.is_some() {
                        "No projects available"
                    } else {
                        "Connecting…"
                    }),
                14.,
                400.,
                t.muted,
            ));
    }
    if !compact || !dock {
        root = root.child(
            col()
                .key("conversation")
                .w(0.)
                .grow(1.)
                .h_full()
                .child(bar)
                .child(el().w_full().h(1.).fill(t.border))
                .child(center),
        );
    }
    if dock {
        root = root.child(workbench::panel(
            s,
            t,
            if compact { space - 44. } else { panel_width },
        ));
    }
    if s.api.is_some() && s.thread.is_some() {
        root = root.child(workbench::rail(s, t))
    }
    if s.panel.popup() {
        let popover = if s.panel.details() {
            details::view(s, t)
                .absolute((available - 344.).max(0.), 48.)
                .w(288.)
                .max_h((cx.window_size().1 - 65.).max(120.))
                .px(12.)
                .radius(12.)
                .fill(t.surface)
        } else {
            workbench::actions(s, t)
                .absolute((available - 390.).max(0.), 38.)
                .w(250.)
                .max_h((cx.window_size().1 - 55.).max(120.))
                .padding(5.)
                .radius(9.)
                .fill(t.elevated)
        };
        root = root
            .child(
                el().absolute(0., 0.)
                    .w_full()
                    .h_full()
                    .on_press(State::close_panel),
            )
            .child(popover.border(1., t.border).shadow(5., 18., t.shadow));
    }
    if s.confirming_access() {
        root = root.child(composer::access_dialog(s, t, cx.window_size().1));
    }
    root
}
fn main() {
    let mut spec = AppSpec::new("OpenCodex", (1280., 800.), State::new, view);
    spec.setup = Some(|s, waker| {
        s.wake = waker;
        if !s.headless {
            s.notifications();
            s.connect()
        }
    });
    spec.poll = Some(State::poll);
    spec.on_key = Some(|s, e, tx| {
        if s.settings.active() {
            return s.settings_key(e, tx);
        }
        if s.form_key(e, tx) {
            return true;
        }
        if s.composer_key(e, tx) {
            return true;
        }
        if tx.key_repeat() {
            return false;
        }
        if s.shortcut(e, tx) {
            return true;
        }
        match e.key {
            rune::Key::Command('[') => s.back(false),
            rune::Key::Command(']') => s.back(true),
            rune::Key::Command('k') => s.lookup(false, tx),
            rune::Key::Escape if s.finding() => s.close_find(),
            rune::Key::Command('s') if s.edits.active() => s.save_file(),
            rune::Key::Escape if s.panel.active() => s.close_panel(),
            rune::Key::Escape if s.board.title.is_some() => s.back(false),
            _ => return false,
        }
        true
    });
    App::new(spec)
        .on_open_url(|s, url, _| {
            s.session_link(url);
        })
        .font_smoothing(rune::FontSmoothing::Off)
        .titlebar(rune::Titlebar::new(40.))
        .chrome(rune::Chrome {
            full_size_content: true,
            traffic_lights: Some((18., 20.)),
            drag_regions: true,
        })
        .ambient_fps(60.)
        .unfocused_fps(30.)
        .run();
}
