use super::*;
use rune::Pixels;

enum Pair {
    Loading,
    Code {
        code: String,
        pixels: Pixels,
        issued: i64,
        expires: i64,
        seconds: i64,
    },
    Done(String),
    Failed(String),
}

fn remaining(expires: i64) -> i64 {
    (expires - chrono::Utc::now().timestamp_millis()).max(0) / 1000
}

#[derive(Default)]
pub(super) struct Remote {
    status: Value,
    host: TextEdit,
    port: TextEdit,
    token: TextEdit,
    external: bool,
    dirty: bool,
    pair: Option<Pair>,
    read_error: Option<String>,
    revision: u64,
    next: Option<Instant>,
}
impl Remote {
    pub fn dismiss(&mut self) -> bool {
        self.pair.take().is_some()
    }
    fn edit(&mut self) {
        self.dirty = true;
        self.revision += 1;
    }
    fn reset(&mut self) {
        self.host = TextEdit::new(self.status["hostname"].as_str().unwrap_or_default());
        self.port = TextEdit::new(self.status["port"].to_string());
        self.external = self.status["tunnel"] == "external";
        self.token = Default::default();
        self.dirty = false;
    }
    fn accept(&mut self, v: Value, reset: bool) {
        self.read_error = None;
        if v["enabled"] != true || v["hostname"] != self.status["hostname"] {
            self.pair = None
        } else if let Some(Pair::Code { issued, .. }) = &self.pair
            && let Some(device) = v["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|d| d["created"].as_i64().is_some_and(|at| at >= *issued))
        {
            self.pair = Some(Pair::Done(
                device["name"].as_str().unwrap_or("Device").into(),
            ))
        }
        let stable = v["tunnel"] == "external" || v["connector"]["state"] == "connected";
        let seconds = if stable && self.pair.is_none() { 10 } else { 2 };
        self.next = (v["enabled"] == true).then(|| Instant::now() + Duration::from_secs(seconds));
        let changed = self.status["hostname"] != v["hostname"]
            || self.status["port"] != v["port"]
            || self.status["tunnel"] != v["tunnel"];
        self.status = v;
        if reset || (changed && !self.dirty) {
            self.reset()
        }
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
                    Err(e) => {
                        remote.read_error = Some(e);
                        remote.next = Some(Instant::now() + Duration::from_secs(10))
                    }
                    Ok(v) => remote.accept(v, false),
                }
            },
        )
    }
    pub fn poll_remote(&mut self, tx: &mut Tx) -> bool {
        if self.settings.section != "remote" || self.settings.busy {
            return false;
        }
        let mut changed = false;
        if let Some(Pair::Code {
            expires, seconds, ..
        }) = &mut self.settings.remote.pair
        {
            let next = remaining(*expires);
            changed = std::mem::replace(seconds, next) != next;
            if next > 0 {
                tx.wake_after(Duration::from_secs(1))
            }
        }
        if let Some(at) = self.settings.remote.next {
            if at <= Instant::now() {
                self.settings.remote.next = None;
                self.load_remote();
                changed = true
            } else {
                tx.wake_after(at.saturating_duration_since(Instant::now()))
            }
        }
        changed
    }
    fn configure(&mut self, enabled: bool, revoke: Option<String>) {
        if self.settings.busy {
            return;
        }
        let remote = &self.settings.remote;
        let revision = remote.revision;
        let saving = revoke.is_none();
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
                    Ok(v) => s
                        .settings
                        .remote
                        .accept(v, saving && revision == s.settings.remote.revision),
                    Err(e) => {
                        s.settings.error = Some(e);
                        if s.settings.remote.status["enabled"] == true {
                            s.settings.remote.next = Some(Instant::now() + Duration::from_secs(2))
                        }
                    }
                }
            },
        )
    }
    fn pair_device(&mut self) {
        if self.settings.busy {
            return;
        }
        self.settings.read.cancel();
        self.settings.remote.pair = Some(Pair::Loading);
        self.settings.busy = true;
        let issued = chrono::Utc::now().timestamp_millis();
        let version = self.settings.version;
        self.request(
            |api| {
                let v = api.post("/remote/codes", json!({}))?;
                let code = qrcode::QrCode::new(v["url"].as_str().ok_or("Missing pairing address")?)
                    .map_err(|e| e.to_string())?;
                let dim = code.width() + 4;
                let scale = (420 / dim).max(1);
                let size = dim * scale;
                let mut bytes = vec![255; size * size * 4];
                for y in 0..code.width() {
                    for x in 0..code.width() {
                        if code[(x, y)] == qrcode::Color::Dark {
                            for j in 0..scale {
                                for i in 0..scale {
                                    let n =
                                        (((y + 2) * scale + j) * size + (x + 2) * scale + i) * 4;
                                    bytes[n..n + 3].fill(0)
                                }
                            }
                        }
                    }
                }
                let raw = v["code"].as_str().ok_or("Missing pairing code")?.to_owned();
                let expires = v["expires"].as_i64().ok_or("Missing pairing expiry")?;
                Ok((raw, expires, size as u32, bytes))
            },
            move |s, r| {
                if s.settings.version != version {
                    return;
                }
                s.settings.busy = false;
                let remote = &mut s.settings.remote;
                remote.next = Some(Instant::now() + Duration::from_secs(2));
                if !matches!(remote.pair, Some(Pair::Loading)) {
                    return;
                }
                remote.pair = Some(match r {
                    Ok((code, expires, n, bytes)) => Pair::Code {
                        code,
                        expires,
                        issued,
                        seconds: remaining(expires),
                        pixels: Pixels::from_rgba(n, n, bytes),
                    },
                    Err(e) => Pair::Failed(e),
                })
            },
        )
    }
}
fn primary(t: Theme, key: &str, name: &str) -> El {
    t.button(key, name)
        .fill(t.ink)
        .hover_fill(t.ink.mix(t.surface, 0.1))
        .px(12.)
        .child(label(name, 13., 500., t.surface))
}
pub(super) fn overlay(s: &State, t: Theme, h: f32) -> Option<El> {
    let remote = &s.settings.remote;
    let pair = remote.pair.as_ref()?;
    let close = |s: &mut State| {
        s.settings.remote.dismiss();
    };
    let mut d = col()
        .key("pair-dialog")
        .w(440.)
        .padding(20.)
        .gap(12.)
        .radius(14.)
        .fill(t.elevated)
        .border(1., t.border)
        .shadow(8., 30., t.shadow)
        .items_center()
        .modal(true, close)
        .child(
            row()
                .w_full()
                .center_y()
                .pb(8.)
                .child(label("Add a device", 16., 600., t.ink))
                .child(spacer())
                .child(
                    t.icon("close-pair", "Close", &glyph::Cancel01)
                        .on_press(close),
                ),
        );
    let retry = || primary(t, "new-code", "New code").on_press(State::pair_device);
    d = match pair {
        Pair::Loading => d.child(label("Making a code…", 13., 400., t.secondary)),
        Pair::Failed(e) => d.child(note(t, e).color(t.error)).child(retry()),
        Pair::Done(name) => d
            .child(label(&format!("{name} is paired."), 13., 500., t.ink))
            .child(primary(t, "pair-done", "Done").on_press(close)),
        Pair::Code { seconds: 0, .. } => d
            .child(label("This code expired.", 13., 400., t.secondary))
            .child(retry()),
        Pair::Code {
            code,
            pixels,
            seconds,
            ..
        } => {
            let side = (h - 260.).clamp(92., 216.);
            let host = remote.status["hostname"].as_str()?;
            d.child(
                el().size(side, side)
                    .clip_rounded(8.)
                    .pixels(pixels)
                    .role("img")
                    .label("Pairing QR code"),
            )
            .child(
                col()
                    .w_full()
                    .items_center()
                    .gap(3.)
                    .child(label(
                        "Scan with the device’s camera, or open",
                        13.,
                        400.,
                        t.secondary,
                    ))
                    .child(
                        label(&format!("{host} on it and enter:"), 13., 500., t.ink)
                            .truncate()
                            .help(host.to_owned()),
                    ),
            )
            .child(
                text(code.clone())
                    .font(TextStyle::new(20., 400.).mono().lh(30.))
                    .color(t.ink)
                    .selectable(true),
            )
            .child(label(
                &format!(
                    "Works once. Expires in {}:{:02}.",
                    seconds / 60,
                    seconds % 60
                ),
                13.,
                400.,
                t.secondary,
            ))
        }
    };
    Some(d)
}
fn describe(t: Theme, data: &Value) -> (String, rune::Color) {
    let host = data["hostname"].as_str().unwrap_or_default();
    let listener = &data["listener"];
    let connector = &data["connector"];
    if data["enabled"] != true {
        return (
            "Off. Only this computer can use OpenCodex.".into(),
            t.secondary,
        );
    }
    if listener["state"] == "failed" {
        return (
            listener["message"]
                .as_str()
                .unwrap_or("Remote access couldn’t start.")
                .into(),
            t.error,
        );
    }
    if listener["state"] != "listening" {
        return ("Starting…".into(), t.secondary);
    }
    if data["served"] != true {
        return ("This development gateway serves only the API, so remote devices can’t load the app. Use a built OpenCodex to add devices.".into(),t.error);
    }
    if data["tunnel"] == "external" {
        return (
            format!("Listening on 127.0.0.1:{} for {host}.", data["port"]),
            t.secondary,
        );
    }
    let message = connector["message"].as_str();
    match connector["state"].as_str() {
        Some("connected") => (format!("Connected to Cloudflare at {host}."), t.success),
        Some("failed" | "missing") => (message.unwrap_or("cloudflared stopped.").into(), t.error),
        _ => (
            format!("Connecting to Cloudflare… {}", message.unwrap_or_default()),
            t.secondary,
        ),
    }
}
pub(super) fn view(s: &State, t: Theme, mut out: El) -> El {
    let r = &s.settings.remote;
    let data = &r.status;
    if let Some(error) = &r.read_error {
        out = out.child(note(t, error).color(t.error).key("read-error"))
    }
    if data.is_null() {
        return out.child(if r.read_error.is_some() {
            button(t, "remote-reload", "Check status").on_press(State::load_remote)
        } else {
            section(t, "Remote access").child(field(t, "Status", "Checking…"))
        });
    }
    let enabled = data["enabled"] == true;
    let port = if r.port.text.is_empty() {
        "4317"
    } else {
        &r.port.text
    };
    let ready = enabled
        && data["served"] == true
        && data["listener"]["state"] == "listening"
        && data["hostname"].is_string();
    let (state, tone) = describe(t, data);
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
            .on_input_change(|s: &mut State, _| s.settings.remote.edit());
        if n == 1 { b.secure() } else { b }
    };
    let mut g = group(t)
        .key("remote-config")
        .child(
            heading(t, "Remote access").child(
                if enabled {
                    button(t, "enable-remote", "Turn off")
                } else {
                    primary(t, "enable-remote", "Turn on")
                }
                .on_press(move |s: &mut State| s.configure(!enabled, None)),
            ),
        )
        .child(tinted_setting(t, "Status", &state, tone, el()))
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
                "You run cloudflared yourself."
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
                    s.settings.remote.edit()
                },
            ),
        ));
    if !r.external {
        let instructions = format!(
            "In Cloudflare Zero Trust, give your tunnel a public hostname whose service is http://127.0.0.1:{port}, then copy its token. For a tunnel made with the CLI, run cloudflared tunnel token NAME."
        );
        let placeholder = if data["tokenSet"] == true {
            "Saved"
        } else {
            "Paste the token"
        };
        g = g.child(
            setting(
                t,
                "Tunnel token",
                &instructions,
                input(1, &r.token, "tunnel-token", placeholder),
            )
            .key("token-row"),
        )
    }
    let target = format!("Point your tunnel’s service at http://127.0.0.1:{port}.");
    g = g.child(
        setting(
            t,
            "Port",
            if r.external {
                &target
            } else {
                "Remote requests arrive on this local port."
            },
            input(2, &r.port, "remote-port", "4317"),
        )
        .key("port-row"),
    );
    if r.dirty {
        g = g.child(
            row()
                .w_full()
                .px(16.)
                .h(52.)
                .center_y()
                .key("actions")
                .gap(8.)
                .child(
                    t.button("cancel-remote", "Cancel")
                        .child(label("Cancel", 13., 500., t.ink))
                        .on_press(|s: &mut State| {
                            if !s.settings.busy {
                                s.settings.remote.reset();
                                s.settings.error = None
                            }
                        }),
                )
                .child(spacer())
                .child(
                    primary(
                        t,
                        "save-remote",
                        if s.settings.busy { "Saving…" } else { "Save" },
                    )
                    .on_press(move |s: &mut State| s.configure(enabled, None)),
                ),
        )
    }
    out = out.child(g);
    let mut add = button(t, "pair", "Add device");
    if ready {
        add = add.on_press(State::pair_device)
    } else {
        add = add.opacity(0.4).inert()
    }
    let mut devices = group(t)
        .key("devices")
        .child(heading(t, "Devices").child(add));
    if let Some(items) = data["devices"].as_array() {
        if items.is_empty() {
            devices = devices.child(
                field(
                    t,
                    "No devices",
                    "Paired phones and computers appear here. Revoking one signs it out at once.",
                )
                .key("empty"),
            )
        }
        for item in items {
            let Some(id) = item["id"].as_str().map(str::to_owned) else {
                continue;
            };
            let mut detail = item["created"]
                .as_i64()
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("Paired %-d %b")
                        .to_string()
                })
                .unwrap_or_default();
            if let Some(seen) = item["seen"].as_i64() {
                detail.push_str(&format!(" · Active {}", crate::apps::ago(seen)))
            }
            let key = format!("device-{id}");
            devices = devices.child(
                setting(
                    t,
                    item["name"].as_str().unwrap_or("Device"),
                    &detail,
                    button(t, &format!("revoke-{id}"), "Revoke")
                        .on_press(move |s: &mut State| s.configure(enabled, Some(id.clone()))),
                )
                .key(key),
            )
        }
    }
    out.child(devices)
}
