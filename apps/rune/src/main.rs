#![forbid(unsafe_code)]

mod api;
mod chat;
mod composer;
mod events;
mod sidebar;
mod theme;

use api::{Api, Result, Sidecar};
use rune::{App, AppSpec, Cx, El, Pixels, Tx, Waker, col, el, row};
use sidebar::{Sidebar, Thread};
use std::sync::mpsc::{self, Receiver, SyncSender};
use theme::*;

type Update = Box<dyn FnOnce(&mut State) + Send>;
struct State {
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
            rune::image::png_rgba_bytes(include_bytes!("../../web/src/assets/brand/calico-96.png"))
                .unwrap();
        let mut s = Self {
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
                Ok((api, child, format!("OpenCode {version}"), sidebar))
            },
            |s, result| match result {
                Ok((api, child, status, (sidebar, selected))) => {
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
        self.project = i;
        self.thread = Some(thread);
        self.navigate();
    }
    fn new_thread(&mut self, i: usize) {
        self.thread = None;
        self.project = i;
        self.navigate();
    }
    fn navigate(&mut self) {
        self.generation += 1;
        self.snapshot.cancel();
        self.models.cancel();
        let catalog = std::mem::take(&mut self.chat.catalog);
        self.chat = Default::default();
        self.drafts.switch(
            self.thread
                .as_ref()
                .map(|t| t.id.clone())
                .unwrap_or_else(|| format!("new:{}", self.project)),
        );
        self.select_stream();
        if catalog.valid(self.directory()) {
            self.chat.catalog = catalog
        } else {
            self.load_models()
        }
        self.refresh();
    }
    fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        for update in [self.snapshot.take(), self.models.take()]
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
        changed
    }
}
fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let t = Theme::new(dark);
    let mut root = row().w_full().h_full().fill(t.surface);
    let mut bar = row()
        .h(40.)
        .w_full()
        .center_y()
        .gap(12.)
        .px(20.)
        .window_drag();
    if s.hidden {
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
        .unwrap_or(project);
    bar = bar.child(label(title, 14., 600., t.ink)).child(spacer());
    let mut center = col().w_full().grow(1.).center().gap(12.).px(40.);
    if let Some(error) = &s.error {
        center = center.child(label(error, 14., 450., t.error).wrap()).child(
            t.button("retry", "Retry")
                .fill(t.selected)
                .child(label("Retry", 13., 500., t.ink))
                .on_press(State::connect),
        );
    } else if s.api.is_some() && !s.sidebar.projects.is_empty() {
        let width = (cx.window_size().0 - if s.hidden { 0. } else { 301. } - 48.).clamp(160., 768.);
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
    root.child(col().w(0.).grow(1.).h_full().child(bar).child(center))
}
fn main() {
    let mut spec = AppSpec::new("OpenCodex", (1280., 800.), State::new, view);
    spec.setup = Some(|s, waker| {
        s.wake = waker;
        if !s.headless {
            s.connect()
        }
    });
    spec.poll = Some(State::poll);
    App::new(spec)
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
