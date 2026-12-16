use super::*;
use tungstenite::{
    Error, WebSocket,
    protocol::{WebSocketConfig, frame::coding::CloseCode},
};

// Keep the VT, scrollback and selection alive across socket interruptions.
// Only output is replayed. Keystrokes from a dead connection are never resent.
pub(super) struct Transport<'a> {
    origin: String,
    url: String,
    out: &'a Mailbox,
    wake: &'a Waker,
    socket: Option<WebSocket<TcpStream>>,
    cursor: u64,
    failures: u8,
    deadline: Option<Instant>,
    flush: bool,
    exited: bool,
}
pub(super) enum ReadState {
    Idle,
    More,
    Paint,
}

fn blocked(e: &Error) -> bool {
    matches!(e,Error::Io(err) if err.kind()==std::io::ErrorKind::WouldBlock)
}
impl<'a> Transport<'a> {
    pub fn new(origin: String, url: String, out: &'a Mailbox, wake: &'a Waker) -> Self {
        Self {
            origin,
            url,
            out,
            wake,
            socket: None,
            cursor: 0,
            failures: 0,
            deadline: Some(Instant::now()),
            flush: false,
            exited: false,
        }
    }
    fn status(&self, msg: &str) {
        self.out.lock().unwrap().status = Some(msg.into());
        (self.wake)();
    }
    fn open(&self) -> Result<WebSocket<TcpStream>, Box<dyn std::error::Error>> {
        let mut request = format!("{}&cursor={}", self.url, self.cursor).into_client_request()?;
        request.headers_mut().insert("Origin", self.origin.parse()?);
        let socket = TcpStream::connect(&self.origin[7..])?;
        socket.set_nodelay(true)?;
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        socket.set_write_timeout(Some(Duration::from_secs(5)))?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(4 * 1024 * 1024))
            .max_write_buffer_size(2 * 1024 * 1024);
        let (ws, _) = tungstenite::client::client_with_config(request, socket, Some(config))?;
        ws.get_ref().set_nonblocking(true)?;
        Ok(ws)
    }
    pub fn reconnect(&mut self) {
        if !self.exited && self.socket.is_none() {
            self.failures = 0;
            self.deadline = Some(Instant::now());
            self.status("Connecting…")
        }
    }
    // A completed tab may still have replayable output. Keep draining that
    // connection for selection and copy, but never send input or reconnect.
    pub fn mark_exited(&mut self) {
        self.exited = true;
        if self.socket.is_none() && self.failures > 0 {
            self.deadline = None;
        }
    }
    fn fail(&mut self, reason: &str) {
        self.socket = None;
        self.flush = false;
        if self.exited {
            self.deadline = None;
            self.status("Shell exited");
            return;
        }
        self.failures += 1;
        if self.failures > 3 {
            self.deadline = None;
            self.status(&format!("Disconnected · {reason}"));
        } else {
            self.deadline = Some(Instant::now() + Duration::from_secs(1 << (self.failures - 1)));
            self.status("Reconnecting…");
        }
    }
    pub fn live(&self) -> bool {
        !self.exited && self.socket.is_some() && self.deadline.is_none()
    }
    pub fn send(&mut self, mut data: &str) {
        if !self.live() {
            return;
        }
        let Some(ws) = &mut self.socket else { return };
        while !data.is_empty() {
            let n = data.floor_char_boundary(64 * 1024);
            match ws.send(Message::Text(data[..n].into())) {
                Ok(()) => self.flush = false,
                Err(e) if blocked(&e) => self.flush = true,
                Err(e) => {
                    self.fail(&e.to_string());
                    return;
                }
            }
            data = &data[n..];
        }
    }
    pub fn read(&mut self, vt: &mut Terminal) -> ReadState {
        if self.deadline.is_some_and(|t| Instant::now() >= t) {
            if self.socket.is_some() {
                self.fail("Timed out waiting for terminal replay");
            } else {
                match self.open() {
                    Ok(ws) => {
                        self.socket = Some(ws);
                        self.deadline = Some(Instant::now() + Duration::from_secs(10));
                    }
                    Err(e) => self.fail(&e.to_string()),
                }
            }
        }
        let Some(ws) = &mut self.socket else {
            return ReadState::Idle;
        };
        if self.flush {
            match ws.flush() {
                Ok(()) => self.flush = false,
                Err(e) if blocked(&e) => {}
                Err(e) => {
                    self.fail(&e.to_string());
                    return ReadState::Idle;
                }
            }
        }
        match ws.read() {
            Ok(Message::Text(data)) => {
                // OpenCode advances its PTY cursor by JavaScript string length.
                self.cursor += if data.is_ascii() {
                    data.len()
                } else {
                    data.encode_utf16().count()
                } as u64;
                vt.vt_write(data.as_bytes());
                for ev in vt.events() {
                    if self.live()
                        && let Event::PtyWrite(bytes) = ev
                    {
                        self.send(&String::from_utf8_lossy(&bytes))
                    }
                }
                ReadState::Paint
            }
            Ok(Message::Binary(meta)) if meta.first() == Some(&0) => {
                let Some(cursor) = serde_json::from_slice::<serde_json::Value>(&meta[1..])
                    .ok()
                    .and_then(|v| v["cursor"].as_u64())
                    .filter(|v| *v < 1 << 53)
                else {
                    self.fail("Invalid terminal cursor");
                    return ReadState::Idle;
                };
                self.cursor = cursor;
                self.failures = 0;
                self.deadline = None;
                self.status("");
                ReadState::Paint
            }
            Ok(Message::Close(Some(frame))) if frame.code == CloseCode::Normal => {
                let _ = ws.flush();
                self.socket = None;
                self.deadline = None;
                self.status("Shell exited");
                ReadState::Idle
            }
            Ok(Message::Close(_)) => {
                self.fail("Connection lost");
                ReadState::Idle
            }
            Ok(_) => ReadState::More,
            Err(e) if blocked(&e) => ReadState::Idle,
            Err(e) => {
                self.fail(&e.to_string());
                ReadState::Idle
            }
        }
    }
    pub fn wait(
        &self,
        listener: &mut UnixStream,
        timeout: Option<Duration>,
    ) -> std::io::Result<bool> {
        let timeout = timeout
            .into_iter()
            .chain(
                self.deadline
                    .map(|at| at.saturating_duration_since(Instant::now())),
            )
            .min()
            .and_then(|wait| Timespec::try_from(wait).ok());
        let mut flags = PollFlags::IN;
        if self.flush {
            flags |= PollFlags::OUT
        }
        let mut fds = [
            PollFd::new(&*listener, PollFlags::IN),
            PollFd::new(&*listener, PollFlags::empty()),
        ];
        let count = if let Some(ws) = &self.socket {
            fds[1] = PollFd::new(ws.get_ref(), flags);
            2
        } else {
            1
        };
        match poll(&mut fds[..count], timeout.as_ref()) {
            Err(rustix::io::Errno::INTR) => Ok(true),
            Err(e) => Err(e.into()),
            Ok(_) => Ok(fds[0].revents().is_empty() || listener.read(&mut [0; 256])? != 0),
        }
    }
}
impl Drop for Transport<'_> {
    fn drop(&mut self) {
        if let Some(ws) = &mut self.socket {
            let _ = ws.close(None);
        }
    }
}
