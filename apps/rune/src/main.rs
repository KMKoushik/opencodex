#![forbid(unsafe_code)]

mod api;
mod apps;
mod board;
mod browser;
mod chat;
mod composer;
mod details;
mod docx;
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
    apps: apps::Apps,
    hero: Pixels,
    history: Vec<(usize, Option<Thread>)>,
    future: Vec<(usize, Option<Thread>)>,
    edits: editor::Edits,
    browser: Option<browser::Browser>,
    pages: browser::Pages,
    launcher: workbench::launcher::Launcher,
    terminal: terminal::Drawer,
    panel: workbench::Panel,
    panel_read: rune::Latest<Update>,
    child_reader: bool,
    children: chat::children::Children,
    chat: chat::Chat,
    pictures: chat::images::Pictures,
    cards: chat::cards::Cards,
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
    show_chrome: bool,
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
            apps: Default::default(),
            history: vec![],
            future: vec![],
            hero: Pixels::from_rgba(hw, hh, hbytes),
            edits: Default::default(),
            browser: None,
            pages: Default::default(),
            launcher: Default::default(),
            terminal: Default::default(),
            panel: Default::default(),
            panel_read: Default::default(),
            child_reader: false,
            children: Default::default(),
            chat: Default::default(),
            pictures: Default::default(),
            cards: Default::default(),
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
            show_chrome: std::env::args().any(|a| a == "--chrome"),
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
                    let focused = s.sidebar.focused;
                    s.sidebar = sidebar;
                    s.refresh_apps();
                    let current = s.sidebar.restore(&s.prefs);
                    s.sidebar.focused = focused;
                    s.sync_sidebar();
                    if !s.headless
                        || std::env::var("OPENCODEX_RUNE_LIVE_SNAP").as_deref() == Ok("1")
                    {
                        s.listen();
                    }
                    if let Some((index, thread)) = selected {
                        s.open(index, thread)
                    } else {
                        s.new_thread(current)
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
        self.child_reader = false;
        self.project = i;
        self.thread = Some(thread);
        self.navigate();
    }
    fn new_thread(&mut self, i: usize) {
        self.remember();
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
            if self.board.title == Some("Apps") && self.apps.detail.is_some() {
                return self.board("Apps");
            }
            self.board = Default::default();
            self.close_panel();
            self.resume_workspace();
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
            self.child_reader = false;
            self.navigate()
        }
    }
    fn navigate(&mut self) {
        self.launcher.dismiss();
        if self.thread.is_some() && (!self.headless || self.show_chrome) {
            self.discover_apps()
        }
        self.last_escape = None;
        self.select_folder();
        self.sidebar.dismiss();
        self.sidebar.seen = Default::default();
        if self.directory() != Some(&self.terminal.directory) {
            self.hide_terminal()
        }
        self.leave_workspace();
        self.children = Default::default();
        self.leave_settings();
        self.link_read.cancel();
        self.board = Default::default();
        self.apps.reset();
        self.generation += 1;
        self.snapshot.cancel();
        self.models.cancel();
        let catalog = std::mem::take(&mut self.chat.catalog);
        self.chat = Default::default();
        self.pictures.reset();
        self.cards.reset();
        self.drafts.switch(
            self.thread
                .as_ref()
                .map(|t| t.id.clone())
                .unwrap_or_else(|| format!("new:{}", self.directory().unwrap_or_default())),
        );
        self.select_stream();
        self.thumbnails();
        self.check_checkout();
        self.load_inbox();
        self.load_shells();
        self.running_agents();
        self.load_permissions();
        if catalog.valid(self.directory()) {
            self.chat.catalog = catalog
        } else {
            self.load_models()
        }
        self.refresh();
        self.enter_workspace();
    }
    fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut changed = self.poll_terminal(tx);
        changed |= self.poll_browser(tx);
        // Applying a result can navigate, replace a panel or cancel another
        // read. Take each result only after the previous callback has run.
        macro_rules! apply_reads {
            ($($read:expr),* $(,)?) => {
                $(if let Some(update) = $read {
                    update(self);
                    changed = true;
                })*
            };
        }
        apply_reads!(
            self.sidebar.picker.read.take(),
            self.sidebar.catalog_read.take(),
            self.chat.image_read.take(),
            self.drafts.thumbs.take(),
            self.drafts.side_thumbs.take(),
            self.apps.read.take(),
            self.apps.detail_read.take(),
            self.apps.preview.take(),
            self.apps.logs.take(),
            self.snapshot.take(),
            self.sidebar.live_read.take(),
            self.sidebar.focus_read.take(),
            self.sidebar.pin_read.take(),
            self.sidebar.attention_read.take(),
            self.link_read.take(),
            self.models.take(),
            self.panel_read.take(),
            self.panel.files.read.take(),
            self.panel.files.steps.take(),
            self.panel.files.raster.take(),
            self.terminal.read.take(),
            self.details.cost_read.take(),
            self.chat.permissions.take(),
            self.chat.form_read.take(),
            self.chat.inbox.take(),
            self.board.update(),
            self.settings.read.take(),
            self.drafts.lookup.take(),
            self.drafts.checkout.read.take(),
            self.drafts.checkout.branches.take(),
        );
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
        changed |= self.poll_stream(tx);
        changed |= self.poll_suggestions(tx);
        changed |= self.poll_side(tx);
        changed |= self.poll_files(tx);
        changed |= self.refresh_file_find();
        changed |= self.poll_children(tx);
        self.sync_access();
        changed |= self.poll_sidebar(tx);
        changed |= self.poll_activity(tx);
        changed |= self.poll_board(tx);
        self.persist(tx);
        changed |= self.poll_sign_in(tx);
        changed |= self.poll_remote(tx);
        changed |= self.poll_usage(tx);
        changed |= self.chat.tick(tx);
        changed
    }
}
fn view(s: &State, cx: &mut Cx<State>) -> El {
    let focused = cx.window_focused();
    // Like OpenCode's app, changes land at once: Rune otherwise springs every layout change,
    // fade and entrance, which reads as slow. Hover colours keep their short fades.
    let frame = content(s, cx).instant_changes();
    if s.sidebar.focused == focused {
        return frame;
    }
    frame.on_layout_tx(move |s: &mut State, _, _| {
        s.sidebar.focused = focused;
        if focused {
            if !s.headless && rune_notify::available() {
                rune_notify::remove_group("opencodex-chats");
            }
            s.acknowledge()
        } else {
            s.last_escape = None;
            s.sidebar.show_hints(false);
            s.sidebar.dismiss()
        }
    })
}
const TITLEBAR: rune::Titlebar = rune::Titlebar::new(40.).traffic_lights(16., 13.);
fn content(s: &State, cx: &mut Cx<State>) -> El {
    let dark = s.prefs.dark.unwrap_or_else(|| cx.system_dark());
    let t = Theme::resolve(dark, &s.prefs);
    let available = cx.window_size().0;
    let player = s.full_video(t, available);
    cx.set_titlebar(TITLEBAR.controls(player.is_none()));
    if let Some(player) = player {
        return player;
    }
    let leading = if cx.is_full_screen() || (s.headless && !s.show_chrome) {
        0.
    } else {
        cx.chrome_insets().leading
    };
    let term = s.terminal.visible && !s.settings.active() && s.board.title.is_none();
    let right = term && s.prefs.terminal_right;
    let dock = s.panel.active() && !s.panel.details() || right;
    let hide = !s.settings.active() && (s.hidden || (available < 800. && dock));
    let space = available - if hide { 0. } else { 301. };
    let panel_width = if dock {
        let preferred = if s.prefs.panel_width > 0 {
            s.prefs.panel_width as f32
        } else {
            820.
        };
        preferred.clamp(340., (space - 320.).max(340.))
    } else {
        0.
    };
    let compact = space - panel_width < 320. || s.panel.expanded();
    let mut root = row().w_full().h_full().fill(t.surface);
    if term {
        root = root.on_paste(State::paste_terminal)
    }
    let mut bar = row()
        .h(40.)
        .w_full()
        .center_y()
        .gap(10.)
        .px(20.)
        .window_drag();
    if hide {
        if space - panel_width >= 500. {
            bar = bar.child(sidebar::brand(s, t, false))
        }
        bar = bar.pl(leading + 20.).child(
            t.icon("show-sidebar", "Show sidebar", &glyph::PanelLeft)
                .on_press(|s: &mut State| s.hidden = false),
        );
    } else {
        root = root
            .child(sidebar::view(s, t, leading))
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
        .unwrap_or(if s.directory().is_some() {
            "New thread"
        } else {
            "OpenCodex Dev"
        });
    if s.settings.active() {
        let root = sidebar::overlay(
            s,
            t,
            cx,
            settings::view(s, t, space, cx.window_size().1, root),
        );
        return sidebar::projects::overlay(s, t, cx, root);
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
            root = root.child(workbench::panel(s, t, panel_width, 0., cx.window_size().1))
        }
        if page == "Apps"
            && let Some(dialog) = apps::dialog(s, t, cx.window_size())
        {
            return root.child(dialog);
        }
        return sidebar::overlay(s, t, cx, root);
    }
    if s.api.is_some() && s.directory().is_some() {
        if space - panel_width < 460. {
            bar = bar
                .gap(4.)
                .pr(10.)
                .pl(if hide { leading + 12. } else { 10. })
        }
        bar = bar
            .child(
                row()
                    .max_w(if space - panel_width < 460. {
                        54.
                    } else {
                        220.
                    })
                    .shrink()
                    .min_w(0.)
                    .center_y()
                    .gap(6.)
                    .child(symbol(&glyph::Folder01, 14., t.secondary))
                    .child(label(project, 13., 400., t.secondary)),
            )
            .child(label("/", 13., 400., t.muted));
    }
    bar = bar.child(chat::title::view(s, t, title)).child(spacer());
    if s.stream.offline && space - panel_width > 550. {
        bar = bar.child(label("Live updates paused", 12., 400., t.muted).key("live-paused"))
    }
    if s.thread.is_some() {
        let tools = row()
            .center_y()
            .child(sidebar::thread_actions(s, t))
            .child(el().w(8.))
            .child(
                t.icon("details", "Session details", &glyph::InformationCircle)
                    .on_press(|s: &mut State| s.toggle(workbench::Page::Details)),
            )
            .child(el().w(12.).center().child(el().w(1.).h(12.).fill(t.border)))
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
                        s.reopen_workspace()
                    }
                }),
            );
        bar = bar.child(tools);
    }
    let height = cx.window_size().1;
    let terminal_height = if term && !right {
        let requested = match s.prefs.terminal_height {
            0 => 280.,
            n => n as f32,
        };
        requested.clamp(140., (height * 0.6).max(140.))
    } else {
        0.
    };
    let form_height = (height * 0.55).min(height - terminal_height - 200.);
    let mut center = col().w_full().grow(1.).center().gap(12.).px(40.);
    if let Some(error) = &s.error {
        center = center.child(label(error, 14., 450., t.error).wrap()).child(
            t.button("retry", "Retry")
                .fill(t.selected)
                .child(label("Retry", 13., 500., t.ink))
                .on_press(State::connect),
        );
    } else if s.api.is_some() && s.directory().is_none() {
        center = sidebar::projects::welcome(s, t);
    } else if s.api.is_some() {
        let width = space - panel_width - if s.thread.is_some() { 44. } else { 0. };
        center = chat::view(s, t, width, form_height);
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
    let mut body = row().w_full().h(0.).grow(1.);
    if !compact || !dock {
        body = body.child(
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
        let width = if compact { space - 44. } else { panel_width };
        let inset = if hide && compact { leading } else { 0. };
        body = body.child(if right {
            terminal::view(s, t, inset).w(width).h_full()
        } else {
            workbench::panel(s, t, width, inset, form_height)
        });
        if !compact {
            body = body.child(
                el().absolute(space - width - 48., 0.)
                    .w(8.)
                    .h_full()
                    .key("resize-panel")
                    .cursor(rune::Cursor::ResizeColumn)
                    .label("Resize workspace")
                    .on_drag(move |s: &mut State, d, _| {
                        if d.data == 0. {
                            d.data = width
                        }
                        s.prefs.panel_width =
                            (d.data - d.dx).clamp(340., (space - 320.).max(340.)) as u16
                    }),
            )
        }
    }
    if s.api.is_some() && s.thread.is_some() {
        body = body.child(workbench::rail(s, t).key("workbench-rail"))
    }
    let mut workspace = col().h_full().w(0.).grow(1.).child(body);
    if term && !right {
        let max = (cx.window_size().1 * 0.6).max(140.);
        let h = terminal_height;
        workspace = workspace.child(
            terminal::view(s, t, 0.).w_full().h(h).child(
                el().absolute(0., -4.)
                    .w_full()
                    .h(8.)
                    .key("resize-terminal")
                    .cursor(rune::Cursor::ResizeRow)
                    .label("Resize terminal")
                    .on_drag(move |s: &mut State, d, _| {
                        if d.data == 0. {
                            d.data = h
                        }
                        s.prefs.terminal_height = (d.data - d.dy).clamp(140., max) as u16
                    }),
            ),
        );
    }
    root = root.child(workspace);
    if s.launcher.open() {
        return workbench::launcher::overlay(s, t, root, cx.window_size().1);
    }
    root = chat::title::error(s, t, cx, root);
    if s.panel.details() {
        let popover = details::view(s, t)
            .absolute((available - 344.).max(0.), 48.)
            .w(288.)
            .max_h((cx.window_size().1 - 65.).max(120.))
            .px(12.)
            .radius(12.)
            .fill(t.surface);
        root = root
            .child(
                el().absolute(0., 0.)
                    .w_full()
                    .h_full()
                    .on_press(State::close_panel),
            )
            .child(popover.border(1., t.border).shadow(5., 18., t.shadow));
    }
    if let Some(dialog) = composer::fork::view(s, t, cx.window_size().1) {
        return root.child(dialog);
    }
    if s.confirming_access() {
        root = root.child(composer::access_dialog(s, t, cx.window_size().1));
    }
    if let Some(dialog) = chat::activity::dialog(s, t, cx.window_size()) {
        return root.child(dialog);
    }
    if let Some(dialog) = workbench::delete_dialog(s, t)
        .or_else(|| workbench::side_dialog(s, t))
        .or_else(|| editor::discard_dialog(s, t))
    {
        return root.child(dialog);
    }
    let root = composer::checkout::overlay(s, t, root);
    if let Some(preview) = chat::prompt::overlay(s, t, cx.window_size()) {
        return root.child(preview);
    }
    sidebar::projects::overlay(
        s,
        t,
        cx,
        sidebar::overlay(s, t, cx, composer::review::overlay(s, t, cx, root)),
    )
}
fn main() {
    let mut spec = AppSpec::new("OpenCodex", (1280., 800.), State::new, view);
    spec.families = ("System Font, Inter", "ui-monospace");
    spec.setup = Some(|s, waker| {
        s.wake = waker;
        if !s.headless {
            s.notifications();
            s.connect()
        }
    });
    spec.poll = Some(State::poll);
    spec.on_key = Some(|s, e, tx| {
        if s.confirming_access() {
            if e.key == rune::Key::Escape {
                s.dismiss_access();
                return true;
            }
            return false;
        }
        if e.key == rune::Key::Escape && composer::context::dismiss(s) {
            return true;
        }
        if e.key != rune::Key::Escape || tx.key_repeat() {
            s.last_escape = None;
        }
        if e.mods.cmd && e.mods.ctrl && matches!(e.key, rune::Key::Command('f')) {
            if !tx.key_repeat() {
                tx.toggle_full_screen()
            }
            return true;
        }
        if s.launcher_key(e, tx)
            || s.fork_key(e, tx)
            || s.project_key(e, tx)
            || s.activity_key(e, tx)
        {
            return true;
        }
        if s.word_key(e, tx) {
            return true;
        }
        if s.preview_open() {
            if e.key == rune::Key::Escape {
                s.dismiss_preview()
            }
            return true;
        }
        if s.review_group_open() {
            return s.review_group_key(e, tx);
        }
        if s.app_key(e) {
            return true;
        }
        if s.task_key(e) {
            return true;
        }
        if s.side_key(e, tx) || s.browser_key(e, tx) || s.canvas_key(e, tx) {
            return true;
        }
        if s.sidebar_key(e, tx) {
            return true;
        }
        if s.video_key(e) {
            return true;
        }
        if s.settings.active() {
            return s.settings_key(e, tx);
        }
        if s.terminal_tab_key(e, tx) {
            return true;
        }
        if tx.focused() == Some("terminal")
            && (!e.mods.cmd || matches!(e.key, rune::Key::Command('c' | 'a')))
        {
            return s.terminal_key(e, tx);
        }
        if s.form_key(e, tx) {
            return true;
        }
        if s.editor_key(e, tx) {
            return true;
        }
        if s.folder_key(e, tx) || s.composer_key(e, tx) {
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
            rune::Key::Escape if s.panel.expanded() => s.panel.files.expanded_panel = false,
            rune::Key::Escape if s.panel.active() => s.close_panel(),
            rune::Key::Escape if s.board.title.is_some() => s.back(false),
            _ => return false,
        }
        true
    });
    App::new(spec)
        .on_modifiers(|s, mods, _| s.sidebar.show_hints(mods.cmd && !mods.alt && !mods.shift))
        .on_open_url(|s, url, _| {
            s.session_link(url);
        })
        .font_smoothing(rune::FontSmoothing::Off)
        // Linear compositing preserves sRGB image samples on the pinned Metal renderer.
        .srgb_blend(false)
        .titlebar(TITLEBAR)
        .ambient_fps(60.)
        .unfocused_fps(30.)
        .run();
}
