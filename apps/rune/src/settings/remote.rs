use super::*;
use rune::Pixels;
#[derive(Default)]
pub(super) struct Remote {
    status: Value,
    host: TextEdit,
    port: TextEdit,
    token: TextEdit,
    external: bool,
    dirty: bool,
    pair: Option<(Value, Pixels)>,
    next: Option<Instant>,
}
impl Remote {
    pub fn dismiss(&mut self) -> bool {
        self.pair.take().is_some()
    }
    fn accept(&mut self, v: Value, reset: bool) {
        if reset {
            self.host = TextEdit::new(v["hostname"].as_str().unwrap_or_default());
            self.port = TextEdit::new(v["port"].to_string());
            self.external = v["tunnel"] == "external";
            self.token = Default::default();
            self.dirty = false;
        }
        if self.pair.is_some()
            && v["devices"]
                .as_array()
                .is_some_and(|a| a.len() > self.status["devices"].as_array().map_or(0, Vec::len))
        {
            self.pair = None
        }
        self.next = (v["enabled"] == true).then(|| Instant::now() + Duration::from_secs(2));
        self.status = v
    }
}
impl State {
    pub(super) fn load_remote(&mut self) {
        self.latest(
            |s| &s.settings.read,
            |api| api.get("/remote", &[]),
            |s, r| {
                let remote = &mut s.settings.remote;
                match r {
                    Err(e) => s.settings.error = Some(e),
                    Ok(v) => remote.accept(v, remote.status.is_null()),
                }
            },
        )
    }
    pub fn poll_remote(&mut self, tx: &mut Tx) {
        if self.settings.busy {
            return;
        }
        if let Some(at) = self.settings.remote.next {
            if at <= Instant::now() {
                self.settings.remote.next = None;
                self.load_remote()
            } else {
                tx.wake_after(at.saturating_duration_since(Instant::now()))
            }
        }
    }
    fn configure(&mut self, enabled: bool, revoke: Option<String>) {
        if self.settings.busy {
            return;
        }
        let remote = &self.settings.remote;
        let host = remote.host.text.trim();
        let input = json!({"enabled":enabled,"hostname":(!host.is_empty()).then_some(host),"token":remote.token.text.trim(),"tunnel":if remote.external{"external"}else{"token"},"port":remote.port.text.parse::<u16>().unwrap_or_default()});
        self.settings.read.cancel();
        self.settings.busy = true;
        self.settings.error = None;
        let version = self.settings.version;
        self.request(
            move |api| {
                if let Some(id) = revoke {
                    api.delete(&format!(
                        "/remote/devices/{}",
                        form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>()
                    ))?;
                    api.get("/remote", &[])
                } else {
                    api.put("/remote", input)
                }
            },
            move |s, r| {
                if s.settings.version != version {
                    return;
                }
                s.settings.busy = false;
                match r {
                    Ok(v) => s.settings.remote.accept(v, true),
                    Err(e) => s.settings.error = Some(e),
                }
            },
        )
    }
    fn pair_device(&mut self) {
        if self.settings.busy {
            return;
        }
        self.settings.busy = true;
        let version = self.settings.version;
        self.request(
            |api| {
                let v = api.post("/remote/codes", json!({}))?;
                let code = qrcode::QrCode::new(v["url"].as_str().ok_or("Missing pairing address")?)
                    .map_err(|e| e.to_string())?;
                let dim = code.width() + 8;
                let scale = (420 / dim).max(1);
                let size = dim * scale;
                let mut bytes = vec![255; size * size * 4];
                for y in 0..code.width() {
                    for x in 0..code.width() {
                        if code[(x, y)] == qrcode::Color::Dark {
                            for j in 0..scale {
                                for i in 0..scale {
                                    let n =
                                        (((y + 4) * scale + j) * size + (x + 4) * scale + i) * 4;
                                    bytes[n..n + 3].fill(0)
                                }
                            }
                        }
                    }
                }
                Ok((v, size as u32, bytes))
            },
            move |s, r| {
                if s.settings.version != version {
                    return;
                }
                s.settings.busy = false;
                match r {
                    Ok((v, n, bytes)) => {
                        s.settings.remote.pair = Some((v, Pixels::from_rgba(n, n, bytes)))
                    }
                    Err(e) => s.settings.error = Some(e),
                }
            },
        )
    }
}
pub(super) fn overlay(s: &State, t: Theme, h: f32) -> Option<El> {
    let (p, pixels) = s.settings.remote.pair.as_ref()?;
    let expired =
        p["expires"].as_i64().unwrap_or_default() <= chrono::Utc::now().timestamp_millis();
    let mut d = dialog(t, "Add device", h).items_center();
    if expired {
        d = d.child(button(t, "new-code", "New code").on_press(State::pair_device))
    } else {
        d = d.child(el().size(222., 222.).pixels(pixels)).child(label(
            p["code"].as_str()?,
            24.,
            600.,
            t.ink,
        ))
    }
    Some(d.child(
        button(t, "close-pair", "Close").on_press(|s: &mut State| s.settings.remote.pair = None),
    ))
}
pub(super) fn view(s: &State, t: Theme, mut out: El) -> El {
    let r = &s.settings.remote;
    let data = &r.status;
    if data.is_null() {
        return out.child(button(t, "remote-reload", "Check status").on_press(State::load_remote));
    }
    let enabled = data["enabled"] == true;
    let port = &r.port.text;
    let ready = enabled && data["listener"]["state"] == "listening" && data["hostname"].is_string();
    let state = if !enabled {
        "Off. Only this computer can use OpenCodex.".into()
    } else if let Some(e) = data["listener"]["message"]
        .as_str()
        .or(data["connector"]["message"].as_str())
    {
        e.to_owned()
    } else {
        format!(
            "{} · {}",
            data["listener"]["state"].as_str().unwrap_or_default(),
            data["connector"]["state"].as_str().unwrap_or_default()
        )
    };
    let input = |n: usize, edit: &TextEdit, key: &str, hint: &str| {
        let b = text_input(edit, TextStyle::new(13., 400.))
            .key(key.to_owned())
            .label(key.to_owned())
            .placeholder(hint.to_owned(), t.muted)
            .color(t.ink)
            .h(32.)
            .w(if n == 2 { 96. } else { 240. })
            .px(10.)
            .fill(t.hover)
            .radius(8.)
            .border(1., t.border)
            .on_edit(move |s: &mut State| {
                let r = &mut s.settings.remote;
                match n {
                    0 => &mut r.host,
                    1 => &mut r.token,
                    _ => &mut r.port,
                }
            })
            .on_input_change(|s: &mut State, _| s.settings.remote.dirty = true);
        if n == 1 { b.secure() } else { b }
    };
    let mut g = group(t)
        .child(
            heading(t, "Remote access").child(
                button(
                    t,
                    "enable-remote",
                    if enabled { "Turn off" } else { "Turn on" },
                )
                .on_press(move |s: &mut State| s.configure(!enabled, None)),
            ),
        )
        .child(field(t, "Status", &state))
        .child(setting(
            t,
            "Hostname",
            "The public address your Cloudflare tunnel serves.",
            input(0, &r.host, "hostname", "opencodex.example.com"),
        ))
        .child(setting(
            t,
            "Tunnel",
            if r.external {
                "Run your own connector to the local port."
            } else {
                "OpenCodex runs cloudflared while the app is open."
            },
            segment(
                t,
                "tunnel",
                &["Token", "My own"],
                r.external as usize,
                |s, n| {
                    s.settings.remote.external = n == 1;
                    s.settings.remote.dirty = true
                },
            ),
        ));
    if !r.external {
        g=g.child(setting(t,"Tunnel token",&format!("In Cloudflare Zero Trust, give your tunnel a public hostname whose service is http://127.0.0.1:{port}, then copy its token. For a tunnel made with the CLI, run cloudflared tunnel token NAME."),input(1,&r.token,"tunnel-token",if data["tokenSet"]==true{"Token saved"}else{"Paste the token"})))
    }
    g = g.child(setting(
        t,
        "Port",
        "Remote requests arrive on this local port.",
        input(2, &r.port, "remote-port", "4317"),
    ));
    if r.dirty {
        g = g.child(
            heading(t, "").child(
                button(t, "save-remote", "Save")
                    .on_press(move |s: &mut State| s.configure(enabled, None)),
            ),
        )
    }
    out = out.child(g);
    let mut add = button(t, "pair", "Add device");
    if ready {
        add = add.on_press(State::pair_device)
    } else {
        add = add.opacity(0.4)
    }
    let mut devices = group(t).child(heading(t, "Devices").child(add));
    if let Some(items) = data["devices"].as_array() {
        if items.is_empty() {
            devices = devices.child(field(
                t,
                "No devices",
                "Paired phones and computers appear here. Revoking one signs it out at once.",
            ))
        }
        for item in items {
            let Some(id) = item["id"].as_str().map(str::to_owned) else {
                continue;
            };
            devices = devices.child(setting(
                t,
                item["name"].as_str().unwrap_or("Device"),
                "",
                button(t, &format!("revoke-{id}"), "Revoke")
                    .on_press(move |s: &mut State| s.configure(enabled, Some(id.clone()))),
            ))
        }
    }
    out.child(devices)
}
