use super::*;
const LIMIT: usize = 65_536;

#[derive(Deserialize)]
struct Chunk {
    output: String,
    cursor: u64,
    size: u64,
    truncated: bool,
}

pub(super) struct Reader {
    pub shell: Shell,
    pub needs_status: bool,
    pub read: Latest<Update>,
    pub due: Option<Instant>,
    pub stopping: bool,
    confirm: bool,
    error: Option<String>,
    cursor: Option<u64>,
    truncated: bool,
    log: String,
    lines: Vec<usize>,
    detached: bool,
}
impl Reader {
    pub fn new(shell: Shell) -> Self {
        Self {
            shell,
            needs_status: true,
            read: Default::default(),
            due: None,
            stopping: false,
            confirm: false,
            error: None,
            cursor: None,
            truncated: false,
            log: String::new(),
            lines: vec![],
            detached: false,
        }
    }
    fn append(&mut self, chunk: Chunk, reset: bool) {
        self.cursor = Some(chunk.cursor);
        self.truncated |= chunk.truncated || reset;
        if chunk.output.is_empty() && !reset {
            return;
        }
        if reset {
            self.log.clear()
        }
        self.log.push_str(&chunk.output);
        if self.log.len() > LIMIT {
            let end = self.log.ceil_char_boundary(self.log.len() - LIMIT);
            self.log.drain(..end);
            self.truncated = true
        }
        self.lines.clear();
        self.lines.push(0);
        self.lines
            .extend(self.log.match_indices('\n').map(|(i, _)| i + 1))
    }
}
fn read(api: &Api, path: &str, dir: &str, cursor: Option<u64>) -> Result<Chunk> {
    let mut params = vec![("directory", dir)];
    let offset = cursor.map(|c| c.to_string());
    if let Some(offset) = &offset {
        params.push(("cursor", offset))
    }
    api.get(path, &params)
}
impl State {
    pub(super) fn shell_output(&mut self) {
        let Some(r) = &mut self.chat.activity.reader else {
            return;
        };
        let id = r.shell.id.clone();
        let path = format!("/shells/{id}");
        let cursor = r.cursor;
        let status = std::mem::take(&mut r.needs_status);
        let dir = self.thread.as_ref().unwrap().directory.clone();
        self.latest(
            |s| &s.chat.activity.reader.as_ref().unwrap().read,
            move |api| {
                let shell: Option<Shell> = if status {
                    Some(api.get(&path, &[("directory", &dir)])?)
                } else {
                    None
                };
                let path = format!("{path}/output");
                let mut chunk = read(api, &path, &dir, cursor)?;
                let reset = chunk.size > chunk.cursor;
                if reset {
                    chunk = read(
                        api,
                        &path,
                        &dir,
                        Some(chunk.size.saturating_sub(LIMIT as u64)),
                    )?
                }
                Ok((shell, chunk, reset))
            },
            move |s, res| {
                let Some(r) = &mut s.chat.activity.reader else {
                    return;
                };
                if r.shell.id != id {
                    return;
                }
                match res {
                    Ok((info, chunk, reset)) => {
                        if let Some(v) = info {
                            r.shell = v
                        }
                        r.append(chunk, reset);
                        r.error = None;
                        r.due = if r.needs_status {
                            Some(Instant::now())
                        } else if r.shell.status == "running" {
                            Some(Instant::now() + Duration::from_secs(1))
                        } else {
                            None
                        };
                    }
                    Err(e) => {
                        r.error = Some(e);
                        r.needs_status = true
                    }
                }
            },
        )
    }
    fn stop_shell(&mut self) {
        let Some(r) = &mut self.chat.activity.reader else {
            return;
        };
        if r.stopping || !r.confirm || r.shell.status != "running" {
            return;
        }
        let id = r.shell.id.clone();
        let path = format!(
            "/shells/{id}?{}",
            query(&self.thread.as_ref().unwrap().directory)
        );
        r.stopping = true;
        r.read.cancel();
        r.due = None;
        let generation = self.generation;
        self.request(
            move |api| api.delete(&path),
            move |s, res| {
                if generation != s.generation {
                    return;
                }
                let Some(r) = &mut s.chat.activity.reader else {
                    return;
                };
                if r.shell.id != id {
                    return;
                }
                r.stopping = false;
                match res {
                    Ok(_) => {
                        s.close_shell();
                        s.load_shells()
                    }
                    Err(e) => {
                        r.error = Some(e);
                        r.needs_status = true
                    }
                }
            },
        )
    }
}
fn mono(value: &str, size: f32, color: rune::Color) -> El {
    text(value.to_owned())
        .w_full()
        .wrap_anywhere()
        .selectable(true)
        .font(TextStyle::new(size, 400.).mono().lh(size * 1.5))
        .color(color)
}
pub fn dialog(s: &State, t: Theme, (w, h): (f32, f32)) -> Option<El> {
    let r = s.chat.activity.reader.as_ref()?;
    let shell = &r.shell;
    let status = match shell.status.as_str() {
        "running" => "Running".to_owned(),
        "killed" => "Stopped".to_owned(),
        "timeout" => "Timed out".to_owned(),
        _ => shell.exit.map_or_else(
            || "Exited".into(),
            |code| format!("Exited with code {code}"),
        ),
    };
    let elapsed = timeline::duration(
        shell
            .time
            .completed
            .unwrap_or_else(|| timeline::now() as i64)
            - shell.time.started,
    );
    let mut view = col()
        .w_full()
        .h(0.)
        .grow(1.)
        .padding(12.)
        .border(1., t.border)
        .radius(10.)
        .fill(t.under)
        .child(
            col()
                .key("shell-description")
                .max_h(h * 0.25)
                .w_full()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(mono(&shell.command, 12., t.ink))
                .child(mono(&shell.cwd, 11., t.muted)),
        )
        .child(label(&format!("{status} · {elapsed}"), 12., 400., t.muted));
    if let Some(err) = &r.error {
        view = view.child(
            t.button("retry-shell", "Retry")
                .w_full()
                .child(label(err, 12., 400., t.error).shrink())
                .child(label("Retry", 13., 500., t.ink))
                .on_press(State::shell_output),
        )
    }
    if r.truncated {
        view = view.child(label(
            "Showing recent output. Earlier output is omitted.",
            12.,
            400.,
            t.muted,
        ))
    }
    let mut log = col()
        .key("shell-log")
        .label("Command output")
        .focusable(true)
        .w_full()
        .h(0.)
        .grow(1.)
        .scroll(ScrollSpec {
            stick_bottom: !r.detached,
        })
        .on_scroll_tail_gap_if(32., |s: &mut State, far| {
            s.chat
                .activity
                .reader
                .as_mut()
                .is_some_and(|v| std::mem::replace(&mut v.detached, far) != far)
        });
    if r.lines.is_empty() {
        log = log.child(mono(
            if r.cursor.is_some() {
                "No output yet."
            } else {
                "Loading output…"
            },
            12.,
            t.ink,
        ))
    } else {
        log = log.child(
            col()
                .key("shell-lines")
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    r.lines.len(),
                    18.,
                    |_: &State, i| format!("output-{i}").into(),
                    move |s: &State, i| {
                        let r = s.chat.activity.reader.as_ref().unwrap();
                        let end = r.lines.get(i + 1).copied().unwrap_or(r.log.len());
                        let line = r.log[r.lines[i]..end].trim_end_matches(['\n', '\r']);
                        mono(line, 12., t.ink).min_h(18.)
                    },
                )
                .virtual_rows_version(r.cursor.unwrap_or_default()),
        )
    }
    let mut panel = col()
        .key("shell-output")
        .label("Shell output")
        .modal(true, State::close_shell)
        .w((w - 32.).min(1200.))
        .h((h - 32.).min(900.))
        .padding(20.)
        .gap(12.)
        .radius(14.)
        .border(1., t.border)
        .shadow(6., 20., t.shadow)
        .fill(t.elevated)
        .child(
            row()
                .w_full()
                .center_y()
                .child(label("Shell output", 16., 600., t.ink))
                .child(spacer())
                .child(
                    t.icon("shell-close", "Close", &glyph::Cancel01)
                        .on_press(State::close_shell),
                ),
        )
        .child(view.child(el().h(12.)).child(log));
    if shell.status == "running" {
        let mut bar = row().w_full().center_y().gap(8.).child(spacer());
        if r.confirm {
            bar = bar
                .child(label("Stop this command?", 13., 400., t.secondary))
                .child(
                    t.button("shell-cancel", "Cancel")
                        .child(label("Cancel", 13., 500., t.ink))
                        .on_press(|s: &mut State| {
                            if let Some(r) = &mut s.chat.activity.reader
                                && !r.stopping
                            {
                                r.confirm = false
                            }
                        }),
                )
        }
        let name = if r.stopping {
            "Stopping…"
        } else if r.confirm {
            "Stop command"
        } else {
            "Stop command…"
        };
        panel = panel.child(
            bar.child(
                t.button("shell-stop", name)
                    .fill(t.selected)
                    .px(12.)
                    .child(label(name, 13., 500., t.ink))
                    .on_press(|s: &mut State| {
                        if let Some(r) = &mut s.chat.activity.reader {
                            if r.confirm {
                                s.stop_shell()
                            } else {
                                r.confirm = true
                            }
                        }
                    }),
            ),
        )
    }
    Some(
        col()
            .absolute(0., 0.)
            .w_full()
            .h_full()
            .center()
            .fill(rune::Color::srgb(0).alpha(0.55))
            .child(panel),
    )
}
