use crate::{State, api::Api, theme::*};
use ghostty_vt::{
    fmt::{Formatter, FormatterOptions},
    terminal::{Event, Options, Terminal},
};
use rune::{El, GrowthSpec, Key, ScrollSpec, TextStyle, Waker, col, text};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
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
// owned by OpenCode, including when returning to the terminal picker.
#[derive(Default)]
struct Frame {
    screen: Option<Vec<String>>,
    status: Option<String>,
}
type Mailbox = Arc<Mutex<Frame>>;
pub struct Session {
    input: SyncSender<String>,
    notify: UnixStream,
    mailbox: Mailbox,
    screen: Vec<String>,
    version: u64,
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
            "ws://{}/api/terminals/{id}/connect?{}&cursor=0",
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
            input,
            notify,
            mailbox,
            screen: Vec::new(),
            version: 0,
            status: "Connecting…".into(),
        })
    }
    pub fn poll(&mut self) -> bool {
        let frame = std::mem::take(&mut *self.mailbox.lock().unwrap());
        let changed = frame.screen.is_some() || frame.status.is_some();
        if let Some(screen) = frame.screen {
            self.version += 1;
            self.screen = screen
        }
        if let Some(status) = frame.status {
            self.status = status
        }
        changed
    }
}
fn run(
    origin: String,
    url: String,
    input: Receiver<String>,
    mut listener: UnixStream,
    out: &Mailbox,
    wake: &Waker,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut request = url.into_client_request()?;
    request.headers_mut().insert("Origin", origin.parse()?);
    let socket = TcpStream::connect(&origin[7..])?;
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (mut ws, _) = tungstenite::client::client_with_config(
        request,
        socket,
        Some(
            tungstenite::protocol::WebSocketConfig::default()
                .max_message_size(Some(4 * 1024 * 1024)),
        ),
    )?;
    ws.get_ref().set_nonblocking(true)?;
    let mut vt = Terminal::new(Options {
        cols: 80,
        rows: 24,
        max_scrollback: 64 * 1024,
    })?;
    let mut replay = true;
    let mut dirty = false;
    let mut last = Instant::now();
    loop {
        loop {
            match input.try_recv() {
                Ok(data) => ws.send(Message::Text(data.into()))?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    return Ok(());
                }
            }
        }
        let mut idle = false;
        match ws.read() {
            Ok(Message::Text(data)) => {
                vt.vt_write(data.as_bytes());
                for ev in vt.events() {
                    if !replay && let Event::PtyWrite(bytes) = ev {
                        ws.send(Message::Text(
                            String::from_utf8_lossy(&bytes).into_owned().into(),
                        ))?;
                    }
                }
                dirty = true;
            }
            Ok(Message::Binary(meta)) if meta.first() == Some(&0) => {
                if !serde_json::from_slice::<serde_json::Value>(&meta[1..])?["cursor"].is_u64() {
                    return Err("Invalid terminal cursor".into());
                }
                replay = false;
                out.lock().unwrap().status = Some("Click the terminal to type".into());
                wake()
            }
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                idle = true
            }
            Err(e) => return Err(e.into()),
        }
        if dirty && last.elapsed() >= Duration::from_millis(16) {
            let mut buf = Vec::new();
            Formatter::new(&vt, FormatterOptions::new().with_trim(true))?.format_to(&mut buf)?;
            let screen = String::from_utf8_lossy(&buf)
                .trim_end()
                .lines()
                .map(str::to_owned)
                .collect();
            out.lock().unwrap().screen = Some(screen);
            wake();
            dirty = false;
            last = Instant::now();
        }
        if idle {
            // Sleep until the PTY, keyboard or pending paint needs work.
            // Closing the panel also closes notify and wakes this reader.
            let mut fds = [
                PollFd::new(ws.get_ref(), PollFlags::IN),
                PollFd::new(&listener, PollFlags::IN),
            ];
            let timeout = dirty.then(|| {
                Timespec::try_from(Duration::from_millis(16).saturating_sub(last.elapsed()))
                    .unwrap()
            });
            match poll(&mut fds, timeout.as_ref()) {
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
                Ok(_) => {}
            }
            if !fds[1].revents().is_empty() && listener.read(&mut [0; 256])? == 0 {
                let _ = ws.close(None);
                return Ok(());
            }
        }
    }
}
pub fn view(s: &State, t: Theme) -> El {
    let session = s.terminal.as_ref().unwrap();
    col()
        .w_full()
        .h(0.)
        .grow(1.)
        .gap(6.)
        .child(
            col()
                .key("terminal")
                .label("Terminal")
                .focusable(true)
                .w_full()
                .h(0.)
                .grow(1.)
                .fill(t.under)
                .padding(8.)
                .scroll(ScrollSpec { stick_bottom: true })
                .on_press(|_: &mut State, tx: &mut rune::Tx| tx.focus("terminal", true))
                .on_key(|s: &mut State, e, _| {
                    let Some(session) = &mut s.terminal else {
                        return false;
                    };
                    let data = match &e.key {
                        Key::Text(txt) if e.mods.ctrl && txt.len() == 1 => {
                            char::from(txt.as_bytes()[0] & 31).to_string()
                        }
                        Key::Text(txt) if !e.mods.cmd => txt.clone(),
                        Key::Enter => "\r".into(),
                        Key::Backspace => "\x7f".into(),
                        Key::Tab => "\t".into(),
                        Key::Up => "\x1b[A".into(),
                        Key::Down => "\x1b[B".into(),
                        Key::Right => "\x1b[C".into(),
                        Key::Left => "\x1b[D".into(),
                        _ => return false,
                    };
                    if session.input.try_send(data).is_err() {
                        session.status = "Terminal input unavailable".into()
                    } else {
                        // A full notification pipe already has a wake pending.
                        let _ = session.notify.write(&[1]);
                    }
                    true
                })
                .child(
                    col()
                        .w_full()
                        .key("screen")
                        .growth(GrowthSpec::default())
                        .virtual_rows(
                            session.screen.len(),
                            18.,
                            |_: &State, i| format!("vt-{i}").into(),
                            move |s: &State, i| {
                                text(s.terminal.as_ref().unwrap().screen[i].clone())
                                    .w_full()
                                    .min_h(18.)
                                    .font(TextStyle::new(12., 400.).mono().lh(18.))
                                    .wrap()
                                    .color(t.ink)
                            },
                        )
                        .virtual_rows_version(session.version),
                ),
        )
        .child(label(&session.status, 12., 450., t.muted).wrap())
}
