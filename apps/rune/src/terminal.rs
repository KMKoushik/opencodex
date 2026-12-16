use crate::{State, api::Api, theme::*};
use ghostty_vt::{
    key,
    terminal::{Event, Mode, Options, ScrollViewport, Terminal},
};
use rune::{El, Key, ScrollSpec, TextStyle, Tx, Waker, col, el, row, text};
mod graphics;
mod pointer;
mod screen;
mod transport;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use screen::{CH, CW, Screen};
use std::{
    io::{Read, Write},
    net::TcpStream,
    os::unix::net::UnixStream,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    time::{Duration, Instant},
};
use tungstenite::{Message, client::IntoClientRequest};

pub fn query(dir: &str) -> String {
    form_urlencoded::Serializer::new(String::new())
        .append_pair("directory", dir)
        .finish()
}
// Output always reflects a complete VT screen; only the latest unpainted
// snapshot is retained. Dropping the input sender detaches, leaving the PTY
// owned by OpenCode, including when switching tabs.
#[derive(Default)]
struct Frame {
    screen: Option<Screen>,
    status: Option<String>,
    copy: Option<ghostty_vt::error::Result<Option<String>>>,
}
type Mailbox = Arc<Mutex<Frame>>;
type ByteCount = Arc<std::sync::atomic::AtomicUsize>;
struct Paste {
    bytes: Vec<u8>,
    queued: ByteCount,
}
impl Drop for Paste {
    fn drop(&mut self) {
        self.queued
            .fetch_sub(self.bytes.len(), std::sync::atomic::Ordering::Relaxed);
    }
}
enum Input {
    Reconnect,
    Exited,
    Select(pointer::Select),
    Copy,
    Pointer(pointer::Report),
    Commit(String),
    Key(key::Key, key::Mods, Option<(char, String)>),
    Paste(Paste),
    Resize(u16, u16),
    Scroll(usize),
}
pub struct Session {
    pointer: pointer::Pointer,
    input: SyncSender<Input>,
    queued_paste: ByteCount,
    warning: Option<&'static str>,
    notify: UnixStream,
    mailbox: Mailbox,
    screen: Screen,
    size: (u16, u16),
    wanted: (u16, u16),
    resizing: bool,
    scroll: Arc<std::sync::atomic::AtomicUsize>,
    distance: usize,
    status: String,
}
impl Session {
    pub fn connect(api: &Api, dir: &str, id: &str, wake: Waker) -> std::io::Result<Self> {
        let (notify, listener) = UnixStream::pair()?;
        notify.set_nonblocking(true)?;
        let (input, rx) = mpsc::sync_channel(256);
        let mailbox = Mailbox::default();
        let out = mailbox.clone();
        let origin = api.origin.clone();
        let url = format!(
            "ws://{}/api/terminals/{id}/connect?{}",
            &origin[7..],
            query(dir)
        );
        std::thread::spawn(move || {
            let result = run(origin, url, rx, listener, &out, &wake);
            let status = match result {
                Ok(()) => "Disconnected".into(),
                Err(e) => format!("Disconnected · {e}"),
            };
            out.lock().unwrap().status = Some(status);
            wake()
        });
        Ok(Self {
            pointer: Default::default(),
            input,
            queued_paste: Default::default(),
            warning: None,
            notify,
            mailbox,
            screen: Default::default(),
            size: (0, 0),
            wanted: (0, 0),
            resizing: false,
            scroll: Default::default(),
            distance: 0,
            status: "Connecting…".into(),
        })
    }
    pub fn poll(&mut self, tx: &mut Tx) -> bool {
        let frame = std::mem::take(&mut *self.mailbox.lock().unwrap());
        let changed = frame.screen.is_some() || frame.status.is_some() || frame.copy.is_some();
        match frame.copy {
            Some(Ok(Some(text))) => {
                self.warning = None;
                tx.copy(text)
            }
            Some(Err(_)) => self.warning = Some("Cannot copy selection · try a smaller range"),
            _ => {}
        }
        if let Some(screen) = frame.screen {
            if screen.pointer != self.screen.pointer {
                self.pointer = Default::default()
            }
            self.screen = screen
        }
        if let Some(status) = frame.status {
            self.status = status
        }
        self.edge_scroll(tx);
        changed
    }
    fn send(&mut self, input: Input) {
        if self.input.try_send(input).is_err() {
            self.warning = Some("Terminal input unavailable")
        } else {
            self.warning = None;
            let _ = self.notify.write(&[1]);
        }
    }
}
fn run(
    origin: String,
    url: String,
    input: Receiver<Input>,
    mut listener: UnixStream,
    out: &Mailbox,
    wake: &Waker,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut link = transport::Transport::new(origin, url, out, wake);
    let mut vt = Terminal::new(Options {
        cols: 80,
        rows: 24,
        max_scrollback: 5000,
    })?;
    vt.set_scrollback_max_lines(Some(5000))?;
    let mut images = graphics::Images::new(&mut vt)?;
    let epoch = Instant::now();
    let mut animate = None;
    let mut render = screen::Render::new()?;
    let mut encoder = key::Encoder::new()?;
    let mut event = key::Event::new()?;
    let mut mouse = pointer::Encoder::new()?;
    let mut distance = 0;
    let mut dirty = false;
    let mut last = Instant::now();
    let mut first = true;
    loop {
        loop {
            match input.try_recv() {
                Ok(input) => {
                    let data = match input {
                        Input::Reconnect => {
                            link.reconnect();
                            continue;
                        }
                        Input::Exited => {
                            link.mark_exited();
                            continue;
                        }
                        Input::Select(op) => {
                            // A stale cell can leave the grid during resize.
                            if op.apply(&vt).is_ok() {
                                dirty = true;
                                first = true;
                            }
                            continue;
                        }
                        Input::Copy => {
                            let result = pointer::copy(&vt);
                            out.lock().unwrap().copy = Some(result);
                            wake();
                            continue;
                        }
                        Input::Resize(cols, rows) => {
                            vt.resize(cols, rows, CW.round() as u32, CH as u32)?;
                            mouse.resize(cols, rows);
                            dirty = true;
                            first = true;
                            continue;
                        }
                        Input::Scroll(n) => {
                            distance = n;
                            dirty = true;
                            first = true;
                            continue;
                        }
                        _ if !link.live() => continue,
                        Input::Pointer(report) => {
                            let data = mouse.encode(&vt, report)?;
                            link.send(&data);
                            continue;
                        }
                        Input::Paste(mut paste) => {
                            let mut buf = vec![0; paste.bytes.len() + 16];
                            let len = ghostty_vt::paste::encode(
                                &mut paste.bytes,
                                vt.mode(Mode::BRACKETED_PASTE)?,
                                &mut buf,
                            )?;
                            buf.truncate(len);
                            String::from_utf8(buf)?
                        }
                        Input::Commit(text) => text,
                        Input::Key(k, mods, typed) => {
                            let (base, text) =
                                typed.map_or(('\0', None), |(base, s)| (base, Some(s)));
                            let consumed = if text.is_some() {
                                mods & key::Mods::SHIFT
                            } else {
                                key::Mods::empty()
                            };
                            event
                                .set_action(key::Action::Press)
                                .set_key(k)
                                .set_utf8(text)
                                .set_unshifted_codepoint(base)
                                .set_consumed_mods(consumed)
                                .set_mods(mods);
                            let mut buf = Vec::with_capacity(32);
                            encoder
                                .set_options_from_terminal(&vt)
                                .encode_to_vec(&event, &mut buf)?;
                            String::from_utf8(buf)?
                        }
                    };
                    if !data.is_empty() {
                        if vt.selection()?.is_some() {
                            vt.set_selection(None)?;
                            dirty = true;
                        }
                        link.send(&data)
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        let read = link.read(&mut vt);
        dirty |= matches!(read, transport::ReadState::Paint);
        dirty |= animate.is_some_and(|at| Instant::now() >= at);
        if dirty && (first && link.live() || last.elapsed() >= Duration::from_millis(16)) {
            first = !link.live();
            let history = vt.scrollback_rows()?;
            vt.scroll_viewport(if distance == 0 {
                ScrollViewport::Bottom
            } else {
                ScrollViewport::Row(history.saturating_sub(distance))
            });
            let mut screen = render.draw(&vt, history, distance)?;
            if let Some(images) = &mut images {
                animate = vt
                    .tick_kitty_animations(epoch.elapsed().as_millis() as u64)?
                    .and_then(|at| epoch.checked_add(Duration::from_millis(at)))
                    .map(|at| at.max(Instant::now() + Duration::from_millis(16)));
                screen.images = images.visible(&vt)?;
            }
            out.lock().unwrap().screen = Some(screen);
            wake();
            dirty = false;
            last = Instant::now();
        }
        if matches!(read, transport::ReadState::Idle) {
            // Sleep until the PTY, keyboard or pending paint needs work.
            // Closing the panel also closes notify and wakes this reader.
            let timeout = if dirty {
                Some(Duration::from_millis(16).saturating_sub(last.elapsed()))
            } else {
                animate.map(|at| at.saturating_duration_since(Instant::now()))
            };
            if !link.wait(&mut listener, timeout)? {
                return Ok(());
            }
        }
    }
}
#[derive(serde::Deserialize)]
struct Tab {
    id: String,
    cwd: String,
    status: String,
    #[serde(rename = "exitCode")]
    exit_code: Option<i32>,
}
#[derive(Default)]
pub struct Drawer {
    due: Option<Instant>,
    offline_due: Option<Instant>,
    grid: (u16, u16),
    pub directory: String,
    pub visible: bool,
    pub read: rune::Latest<crate::Update>,
    tabs: Vec<Tab>,
    active: usize,
    session: Option<Session>,
    revision: u64,
    focus: bool,
    busy: bool,
    opening: bool,
    list_error: Option<String>,
    error: Option<String>,
}
impl Drawer {
    pub fn focused(&self, tx: &Tx) -> bool {
        self.visible
            && tx
                .focused()
                .is_some_and(|k| k == "terminal" || k.starts_with("terminal-tab-"))
    }
}
impl State {
    // Rune routes non-field pastes to the window root, not to a focused
    // descendant. Recheck focus when the asynchronous clipboard read lands.
    pub fn paste_terminal(&mut self, v: &str, tx: &mut Tx) {
        if v.is_empty() || tx.focused() != Some("terminal") {
            return;
        }
        let Some(session) = &mut self.terminal.session else {
            return;
        };
        if !session.status.is_empty() {
            return;
        }
        let queued = session.queued_paste.clone();
        if v.len()
            .saturating_add(queued.load(std::sync::atomic::Ordering::Relaxed))
            > 1024 * 1024
        {
            session.warning = Some("Paste up to 1 MiB at a time.");
            return;
        }
        let bytes = if v.contains("\r\n") {
            v.replace("\r\n", "\n").into_bytes()
        } else {
            v.as_bytes().to_vec()
        };
        queued.fetch_add(bytes.len(), std::sync::atomic::Ordering::Relaxed);
        session.send(Input::Paste(Paste { bytes, queued }));
        tx.scroll_to_bottom_instant("terminal")
    }
    pub fn hide_terminal(&mut self) {
        let d = &mut self.terminal;
        d.due = None;
        d.offline_due = None;
        d.read.cancel();
        d.visible = false;
        d.session = None;
        d.revision += 1;
        d.busy = false;
        d.focus = false
    }
    pub fn toggle_terminal(&mut self) {
        if self.terminal.visible {
            return self.hide_terminal();
        }
        let Some(dir) = self.directory().map(str::to_owned) else {
            return;
        };
        if self.prefs.terminal_right {
            self.close_panel()
        }
        self.board = Default::default();
        let d = &mut self.terminal;
        if d.directory != dir {
            d.active = 0;
            d.tabs.clear()
        }
        d.directory = dir;
        d.visible = true;
        d.opening = true;
        d.error = None;
        d.list_error = None;
        self.load_terminals()
    }
    fn load_terminals(&mut self) {
        let d = &mut self.terminal;
        if d.busy || !d.visible {
            return;
        }
        let dir = d.directory.clone();
        d.due = None;
        d.busy = d.opening;
        self.latest(
            |s| &s.terminal.read,
            move |api| api.get::<Vec<Tab>>("/terminals", &[("directory", &dir)]),
            |s, r| {
                let d = &mut s.terminal;
                d.busy = false;
                let tabs = match r {
                    Ok(tabs) => tabs,
                    Err(e) => {
                        d.list_error = Some(e);
                        return;
                    }
                };
                d.list_error = None;
                let opening = std::mem::take(&mut d.opening);
                let current = d
                    .tabs
                    .get(d.active)
                    .and_then(|t| tabs.iter().position(|v| v.id == t.id));
                let was_running = d
                    .tabs
                    .get(d.active)
                    .is_some_and(|tab| tab.status != "exited");
                d.tabs = tabs;
                if d.tabs.is_empty() {
                    d.session = None;
                    d.active = 0;
                    if opening {
                        s.create_terminal()
                    }
                } else if let Some(i) = current
                    && let Some(session) = &mut d.session
                {
                    if was_running && d.tabs[i].status == "exited" {
                        session.send(Input::Exited)
                    }
                    d.active = i
                } else {
                    let index = current.unwrap_or_else(|| d.active.min(d.tabs.len() - 1));
                    s.select_terminal(index)
                }
            },
        )
    }
    fn focus_terminal_tab(&mut self, index: usize, tx: &mut Tx) {
        if index != self.terminal.active {
            self.select_terminal(index);
        }
        self.terminal.focus = false;
        let key = format!("terminal-tab-{index}");
        tx.scroll_into_view(key.clone());
        tx.focus_when_shown(key, false);
    }
    pub fn terminal_tab_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        let d = &self.terminal;
        let len = d.tabs.len();
        if !d.visible
            || len == 0
            || e.mods.cmd
            || !tx.focused().is_some_and(|k| k.starts_with("terminal-tab-"))
        {
            return false;
        }
        let next = match e.key {
            Key::Left => (d.active + len - 1) % len,
            Key::Right => (d.active + 1) % len,
            Key::Home => 0,
            Key::End => len - 1,
            Key::Enter if d.session.is_some() => {
                tx.focus("terminal", false);
                return true;
            }
            _ => return false,
        };
        self.focus_terminal_tab(next, tx);
        true
    }
    fn select_terminal(&mut self, index: usize) {
        let d = &mut self.terminal;
        let Some(tab) = d.tabs.get(index) else { return };
        d.active = index;
        d.focus = false;
        d.session = None;
        d.error = None;
        match Session::connect(
            self.api.as_ref().unwrap(),
            &d.directory,
            &tab.id,
            self.wake.clone(),
        ) {
            Ok(mut session) => {
                session.wanted = d.grid;
                if tab.status == "exited" {
                    session.send(Input::Exited)
                }
                d.session = Some(session);
                d.focus = true
            }
            Err(e) => d.error = Some(e.to_string()),
        }
    }
    fn create_terminal(&mut self) {
        let d = &mut self.terminal;
        if d.busy {
            return;
        }
        let path = format!("/terminals?{}", query(&d.directory));
        d.read.cancel();
        d.opening = false;
        let revision = d.revision;
        d.busy = true;
        self.request(
            move |api| {
                serde_json::from_value(api.post(&path, serde_json::json!({}))?)
                    .map_err(|e| e.to_string())
            },
            move |s, r| {
                let d = &mut s.terminal;
                if d.revision != revision {
                    return;
                }
                d.busy = false;
                match r {
                    Ok(tab) => {
                        d.list_error = None;
                        d.error = None;
                        let i = d.tabs.len();
                        d.tabs.push(tab);
                        s.select_terminal(i)
                    }
                    Err(e) => d.error = Some(e),
                }
            },
        )
    }
    pub fn close_terminal(&mut self) {
        self.end_terminal(self.terminal.active)
    }
    fn end_terminal(&mut self, index: usize) {
        let d = &mut self.terminal;
        if d.busy {
            return;
        }
        let Some(tab) = d.tabs.get(index) else { return };
        let path = format!("/terminals/{}?{}", tab.id, query(&d.directory));
        d.read.cancel();
        let revision = d.revision;
        d.busy = true;
        self.request(
            move |api| api.delete(&path),
            move |s, r| {
                let d = &mut s.terminal;
                if d.revision != revision {
                    return;
                }
                d.busy = false;
                if let Err(e) = r {
                    d.error = Some(e);
                    return;
                }
                d.tabs.remove(index);
                if d.tabs.is_empty() {
                    d.session = None;
                    d.active = 0
                } else if index == d.active {
                    let next = index.min(d.tabs.len() - 1);
                    s.select_terminal(next)
                } else if index < d.active {
                    d.active -= 1
                }
            },
        )
    }
    pub fn terminals_changed(&mut self, dir: Option<&str>) {
        let d = &mut self.terminal;
        if d.visible && dir.is_none_or(|path| path == d.directory) {
            d.due
                .get_or_insert_with(|| Instant::now() + Duration::from_millis(180));
        }
    }
    // PTY updates include resize acknowledgments. Keep the attached VT
    // and its scrollback intact when a tab has only moved or changed title.
    fn sync_terminals(&mut self, tx: &mut Tx) -> bool {
        let d = &mut self.terminal;
        if !d.visible {
            return false;
        }
        if self.stream.offline {
            let now = Instant::now();
            let due = d.offline_due.get_or_insert(now + Duration::from_secs(5));
            if *due <= now {
                *due = now + Duration::from_secs(5);
                if !d.busy && !d.read.is_pending() {
                    d.due = Some(now)
                }
            }
            tx.wake_after(due.saturating_duration_since(now));
        } else {
            d.offline_due = None
        }
        let Some(due) = d.due else { return false };
        let remaining = due.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            tx.wake_after(remaining);
            return false;
        }
        if d.busy || d.read.is_pending() {
            return false;
        }
        self.load_terminals();
        self.headless
    }
    pub fn poll_terminal(&mut self, tx: &mut Tx) -> bool {
        let refreshed = self.sync_terminals(tx);
        let d = &mut self.terminal;
        let Some(session) = &mut d.session else {
            return refreshed;
        };
        if std::mem::take(&mut d.focus) {
            tx.scroll_into_view(format!("terminal-tab-{}", d.active));
            tx.focus_when_shown("terminal", false)
        }
        let was_live = session.status.is_empty();
        let changed = session.poll(tx) || refreshed;
        if was_live && !session.status.is_empty() {
            d.due
                .get_or_insert_with(|| Instant::now() + Duration::from_millis(180));
            tx.wake_after(Duration::from_millis(180))
        }
        let distance = session.scroll.load(std::sync::atomic::Ordering::Relaxed);
        if distance != session.distance {
            session.distance = distance;
            session.send(Input::Scroll(distance))
        }
        if !session.resizing && session.wanted != session.size {
            let (cols, rows) = session.wanted;
            session.size = session.wanted;
            session.send(Input::Resize(cols, rows));
            let tab = &d.tabs[d.active];
            if tab.status == "exited" {
                return changed;
            }
            session.resizing = true;
            let path = format!("/terminals/{}?{}", tab.id, query(&d.directory));
            let handle = session.scroll.clone();
            self.request(
                move |api| api.patch(&path, serde_json::json!({"size":{"cols":cols,"rows":rows}})),
                move |s, r| {
                    if let Some(session) = &mut s.terminal.session
                        && Arc::ptr_eq(&session.scroll, &handle)
                    {
                        session.resizing = false;
                        if let Err(e) = r {
                            s.terminal.error = Some(format!("Terminal resize failed: {e}"))
                        }
                    }
                },
            )
        }
        changed
    }
    pub fn terminal_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        use key::Key as K;
        let Some(session) = &mut self.terminal.session else {
            return false;
        };
        if e.mods.cmd {
            let input = match e.key {
                Key::Command('c') => Input::Copy,
                Key::Command('a') => Input::Select(pointer::Select::All),
                _ => return false,
            };
            if !tx.key_repeat() {
                session.send(input)
            }
            return true;
        }
        if e.mods.shift && matches!(e.key, Key::PageUp | Key::PageDown) {
            tx.scroll_page("terminal", if e.key == Key::PageUp { -1 } else { 1 });
            return true;
        }
        let mut mods = key::Mods::empty();
        mods.set(key::Mods::SHIFT, e.mods.shift);
        mods.set(key::Mods::CTRL, e.mods.ctrl);
        mods.set(key::Mods::ALT, e.mods.alt);
        let input = match &e.key {
            Key::Text(s) if s.is_ascii() && s.len() == 1 => {
                let base = tx
                    .key_base()
                    .unwrap_or(s.as_bytes()[0] as char)
                    .to_ascii_lowercase();
                Input::Key(printable(base), mods, Some((base, s.clone())))
            }
            // Preserve composed input and IME commits as a single string.
            Key::Text(s) => Input::Commit(s.clone()),
            key => Input::Key(
                match key {
                    Key::Enter => K::Enter,
                    Key::Backspace => K::Backspace,
                    Key::Tab => K::Tab,
                    Key::Up => K::ArrowUp,
                    Key::Down => K::ArrowDown,
                    Key::Left => K::ArrowLeft,
                    Key::Right => K::ArrowRight,
                    Key::Home => K::Home,
                    Key::End => K::End,
                    Key::Insert => K::Insert,
                    Key::Delete => K::Delete,
                    Key::Escape => K::Escape,
                    Key::PageUp => K::PageUp,
                    Key::PageDown => K::PageDown,
                    Key::Function(n @ 1..=24) => [
                        K::F1,
                        K::F2,
                        K::F3,
                        K::F4,
                        K::F5,
                        K::F6,
                        K::F7,
                        K::F8,
                        K::F9,
                        K::F10,
                        K::F11,
                        K::F12,
                        K::F13,
                        K::F14,
                        K::F15,
                        K::F16,
                        K::F17,
                        K::F18,
                        K::F19,
                        K::F20,
                        K::F21,
                        K::F22,
                        K::F23,
                        K::F24,
                    ][*n as usize - 1],
                    _ => return false,
                },
                mods,
                None,
            ),
        };
        if session.distance != 0 {
            tx.scroll_to_bottom_instant("terminal")
        }
        session.send(input);
        true
    }
}
fn printable(c: char) -> key::Key {
    use key::Key::*;
    match c {
        'a'..='z' => [
            A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
        ][(c as u8 - b'a') as usize],
        '0'..='9' => [
            Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
        ][(c as u8 - b'0') as usize],
        ' ' => Space,
        '`' => Backquote,
        '-' => Minus,
        '=' => Equal,
        '\\' => Backslash,
        '[' => BracketLeft,
        ']' => BracketRight,
        ';' => Semicolon,
        '\'' => Quote,
        ',' => Comma,
        '.' => Period,
        '/' => Slash,
        _ => Unidentified,
    }
}
pub fn view(s: &State, t: Theme, inset: f32) -> El {
    let d = &s.terminal;
    let mut tabs = row().center_y().gap(4.);
    for (n, tab) in d.tabs.iter().enumerate() {
        let name = format!("Terminal {}", n + 1);
        let mut item = row().h(28.).center_y().radius(8.).gap(2.).pr(4.);
        if n == d.active {
            item = item.fill(t.glaze).shadow(1., 3., t.shadow)
        }
        let tone = if n == d.active { t.ink } else { t.muted };
        let mut tab_button = t
            .button(&format!("terminal-tab-{n}"), &name)
            .role("tab")
            .h(28.)
            .pl(10.)
            .pr(6.)
            .gap(7.)
            .child(symbol(&glyph::CommandLine, 14., tone))
            .child(label(&name, 12.5, 400., tone));
        if tab.status == "exited" {
            tab_button = tab_button.child(label("Exited", 10., 400., t.muted))
        }
        tabs = tabs.child(
            item.child(
                tab_button.on_press(move |s: &mut State, tx: &mut Tx| s.focus_terminal_tab(n, tx)),
            )
            .child(
                t.button(&format!("end-{n}"), &format!("Close {name}"))
                    .help("Close terminal and end shell")
                    .size(18., 18.)
                    .px(0.)
                    .center()
                    .radius(5.)
                    .disabled(d.busy)
                    .child(symbol(&glyph::Cancel01, 12., t.muted))
                    .on_press(move |s: &mut State| s.end_terminal(n)),
            )
            .key(format!("tab-{}", tab.id)),
        )
    }
    let mut out = col()
        .key("terminal-drawer")
        .fill(t.surface)
        .border(1., t.hover)
        .child(
            row()
                .w_full()
                .h(40.)
                .px(10.)
                .pl(inset + 10.)
                .gap(8.)
                .center_y()
                .child(
                    el().key("terminal-tabs")
                        .role("tablist")
                        .label("Terminals")
                        .scroll_x()
                        .w(0.)
                        .grow(1.)
                        .child(tabs),
                )
                .child(
                    t.icon("new-terminal", "New terminal", &glyph::Add01)
                        .disabled(d.busy)
                        .on_press(State::create_terminal),
                )
                .child(
                    t.icon("hide-terminal", "Hide terminal", &glyph::Cancel01)
                        .on_press(State::hide_terminal),
                ),
        )
        .child(el().w_full().h(1.).fill(t.hover));
    if let Some(error) = &d.list_error {
        out = out.child(
            row()
                .key("terminal-list-error")
                .w_full()
                .center_y()
                .role("alert")
                .gap(3.)
                .px(12.)
                .py(8.)
                .child(label(error, 11., 400., t.error).wrap_anywhere())
                .child(
                    t.button("retry-terminals", "Retry")
                        .h(28.)
                        .disabled(d.busy || d.read.is_pending())
                        .child(label("Retry", 12., 500., t.secondary))
                        .on_press(State::load_terminals),
                ),
        )
    } else if let Some(error) = &d.error {
        out = out.child(
            label(error, 12., 400., t.error)
                .key("terminal-error")
                .wrap_anywhere()
                .padding(6.),
        )
    }
    let Some(session) = &d.session else {
        if let Some(tab) = d.tabs.get(d.active).filter(|tab| tab.status == "exited") {
            return out.child(toolbar(t, tab, ""));
        }
        return out.child(
            col()
                .key("terminal-empty")
                .w_full()
                .h(0.)
                .grow(1.)
                .center()
                .px(12.)
                .child(symbol(&glyph::CommandLine, 28., t.muted))
                .child(el().h(16.))
                .child(label(
                    if d.busy {
                        "Loading terminals…"
                    } else {
                        "Your project terminal"
                    },
                    14.,
                    500.,
                    t.ink,
                ))
                .child(el().h(8.))
                .child(
                    label(
                        "Open a shell in this project. Add tabs to run commands side by side.",
                        12.,
                        400.,
                        t.secondary,
                    )
                    .wrap(),
                )
                .child(el().h(12.))
                .child(
                    t.button("start-terminal", "New terminal")
                        .h(32.)
                        .px(14.)
                        .fill(t.glaze)
                        .border(1., t.border)
                        .disabled(d.busy)
                        .child(label("New terminal", 13., 500., t.ink))
                        .on_press(State::create_terminal),
                ),
        );
    };
    let tab = &d.tabs[d.active];
    let status = &session.status;
    let disconnected = tab.status != "exited" && status.starts_with("Disconnected");
    out = out.child(toolbar(
        t,
        tab,
        if disconnected { "Disconnected" } else { status },
    ));
    if let Some(message) = session.warning {
        out = out.child(
            label(message, 12., 400., t.error)
                .key("terminal-warning")
                .px(12.)
                .py(8.),
        )
    }
    if disconnected {
        out = out.child(
            row()
                .key("terminal-disconnected")
                .w_full()
                .h(44.)
                .px(12.)
                .gap(8.)
                .center_y()
                .child(
                    label(
                        "Terminal connection lost. Reconnect to continue.",
                        13.,
                        400.,
                        t.error,
                    )
                    .help(status.clone()),
                )
                .child(
                    t.button("reconnect", "Reconnect")
                        .child(label("Reconnect", 12., 500., t.ink))
                        .on_press(|s: &mut State| {
                            if let Some(session) = &mut s.terminal.session
                                && session.input.try_send(Input::Reconnect).is_ok()
                            {
                                let _ = session.notify.write(&[1]);
                                s.terminal.focus = true
                            } else {
                                s.select_terminal(s.terminal.active)
                            }
                        }),
                ),
        )
    }
    let scroll = session.scroll.clone();
    let wake = s.wake.clone();
    let viewport = col()
        .key("terminal")
        .label("Terminal")
        .focusable(true)
        .w_full()
        .h(0.)
        .grow(1.)
        .on_layout_tx(|s: &mut State, [_, _, w, h], tx| {
            if let Some(session) = &mut s.terminal.session {
                let size = (
                    (w / CW).floor().clamp(2., 1000.) as u16,
                    (h / CH).floor().clamp(1., 500.) as u16,
                );
                if size != session.wanted {
                    s.terminal.grid = size;
                    session.wanted = size;
                    tx.wake_after(Duration::ZERO)
                }
            }
        })
        .scroll(ScrollSpec {
            stick_bottom: session.distance == 0,
        })
        .on_scroll_offset(move |pos| {
            let n = ((pos.max[1] - pos.offset[1]) / CH).round().max(0.) as usize;
            if scroll.swap(n, std::sync::atomic::Ordering::Relaxed) != n {
                wake()
            }
        })
        .on_press(|_: &mut State, tx: &mut Tx| tx.focus("terminal", false))
        .on_key(State::terminal_key)
        .child(session.screen.view(t));
    let viewport = pointer::handlers(viewport, session.screen.pointer);
    out.child(
        col()
            .key(format!("viewport-{}", d.tabs[d.active].id))
            .w_full()
            .h(0.)
            .grow(1.)
            .px(10.)
            .pt(3.)
            .pb(9.)
            .child(viewport),
    )
}
fn toolbar(t: Theme, tab: &Tab, status: &str) -> El {
    let exit;
    let status = if tab.status == "exited" {
        exit = tab
            .exit_code
            .map_or_else(|| "Exited".to_string(), |n| format!("Exited ({n})"));
        &exit
    } else {
        status
    };
    row()
        .key("terminal-toolbar")
        .h(34.)
        .w_full()
        .center_y()
        .px(12.)
        .gap(12.)
        .child(label(&tab.cwd, 11., 400., t.muted).grow(1.))
        .child(label(status, 11., 400., t.muted).role("status"))
}
