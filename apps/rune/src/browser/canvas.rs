//! A canvas is a dedicated, opaque-origin gateway document. Unlike browser
//! tabs it has a message port; neither URLs nor request paths come from JS.
use super::*;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};

const SOURCE: u8 = 1;
const DATA: u8 = 2;
const RUNNING: u8 = 4;
const TASKS: u8 = 8;

const MAX_MESSAGE: usize = 2 * 1024 * 1024 + 4096;
// The runtime uses parent.postMessage. In this top-level sandbox parent is
// window itself, and document.open() clears DOM listeners during init. Keep
// the two directions distinct, in particular for the "reload" message.
const PORT: &str = r#"
(()=>{
 const receive=window.postMessage.bind(window),send=window.ipc.postMessage.bind(window.ipc);
 // At most one write per key may cross the bridge until its CAS completes.
 // An edit queued behind a conflict was made against the losing revision.
 const busy=new Map(),limit=2*1024*1024+4096,encoder=new TextEncoder();
 Object.defineProperty(window,'__ocReceive',{value:message=>{
   if(message.type==='write-result'){
     const next=busy.get(message.key);
     if(next&&!message.conflict){
       busy.set(message.key,null);
       send(next);
       return;
     }else busy.delete(message.key);
     if(message.rollback)receive({...message.rollback,channel:'opencodex-canvas'},'*');
     return;
   }
   receive({...message,channel:'opencodex-canvas'},'*');
 }});
 window.postMessage=(message,...args)=>{
   if(message?.channel!=='opencodex-canvas')return receive(message,...args);
   if(message.type==='set'){
     const key=message.key;
     if(typeof key!=='string'||!/^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/.test(key))throw Error('Invalid canvas data key');
     const raw=JSON.stringify(message);
     if(raw.length>limit||raw.length>limit/3&&encoder.encode(raw).length>limit)throw Error('Canvas value is too large');
     if(busy.has(key))busy.set(key,raw);
     else{
       if(busy.size>=16)throw Error('Too many pending canvas writes');
       busy.set(key,null);
       send(raw);
     }
     return;
   }
   send(JSON.stringify(message));
 };
})();
"#;

enum Command {
    Input(String),
    Running(Value),
    Sync,
    Theme(Value),
    Post(Value),
}
enum Output {
    Deliver(String),
    Failed(String),
    Reload,
    Open(Value),
    Annotation(u64, Value),
    Call(u64, Call),
}
enum Call {
    Function(String, Value),
    StartTask(String, Option<String>),
}
pub struct Canvas {
    pub id: String,
    pub title: String,
    pub path: String,
    frame: String,
    send: SyncSender<Command>,
    receive: Receiver<Output>,
    start: Option<(Receiver<Command>, SyncSender<Output>, Worker)>,
    theme: Option<[u32; 9]>,
    calls: usize,
    realm: u64,
    overflow: Arc<std::sync::atomic::AtomicBool>,
    pending: Arc<AtomicU8>,
}
struct Worker {
    api: Api,
    base: String,
    source: Value,
    values: Value,
    theme: Value,
    scroll: f64,
    review: Option<u64>,
    watching: bool,
    projects: std::collections::HashMap<String, String>,
    ready: bool,
    running: Value,
}
fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn fetch(api: &Api, path: &str) -> Result<Value> {
    let v: Value = api.get(path, &[])?;
    if let Some(error) = v["errors"].as_array().and_then(|a| a.first()) {
        return Err(error.as_str().unwrap_or("Canvas failed to load").into());
    }
    Ok(v)
}
pub fn canvas(api: &Api, id: &str) -> Result<Canvas> {
    if !valid(id) {
        return Err("Invalid canvas ID".into());
    }
    let base = format!("/canvases/{id}");
    let source = fetch(api, &base)?;
    let mut data = fetch(api, &format!("{base}/data"))?;
    if !source["html"].is_string() || !data["values"].is_object() {
        return Err("Missing canvas source or values".into());
    }
    let (send, commands) = mpsc::sync_channel(16);
    let (output, receive) = mpsc::sync_channel(16);
    Ok(Canvas {
        id: id.to_owned(),
        title: source["title"].as_str().unwrap_or(id).into(),
        path: source["path"].as_str().unwrap_or_default().into(),
        frame: format!("{}/api/canvas-runtime/frame.html", api.origin),
        send,
        receive,
        start: Some((
            commands,
            output,
            Worker {
                api: api.clone(),
                base,
                source,
                values: data["values"].take(),
                theme: Value::Null,
                scroll: 0.,
                review: None,
                watching: false,
                projects: Default::default(),
                ready: false,
                running: json!([]),
            },
        )),
        theme: None,
        calls: 0,
        realm: 0,
        overflow: Default::default(),
        pending: Default::default(),
    })
}
impl Canvas {
    fn invalidate(&self, flags: u8) {
        if self.pending.fetch_or(flags, Ordering::AcqRel) == 0
            && self.send.try_send(Command::Sync).is_err()
        {
            self.pending.store(0, Ordering::Release);
            self.overflow.store(true, Ordering::Relaxed)
        }
    }
    fn enqueue(&self, cmd: Command) {
        if self.send.try_send(cmd).is_err() {
            self.overflow
                .store(true, std::sync::atomic::Ordering::Relaxed)
        }
    }
    pub fn start(&self, id: u64, theme: Value) {
        self.enqueue(Command::Post(
            json!({"type":"annotate","theme":theme,"review":id}),
        ))
    }
    pub fn end(&self, action: &str) {
        self.enqueue(Command::Post(
            json!({"type":"annotate-end","action":action}),
        ))
    }
    pub fn theme(&mut self, t: Theme) {
        let colors = [
            t.ink,
            t.surface,
            t.elevated,
            t.secondary,
            t.muted,
            t.accent,
            t.success,
            t.error,
            t.under,
        ]
        .map(|color| {
            let [r, g, b, _] = color.premul_srgb(1.).map(|v| (v * 255.).round() as u8);
            u32::from_be_bytes([0, r, g, b])
        });
        if self.theme == Some(colors) {
            return;
        }
        self.theme = Some(colors);
        let [
            ink,
            surface,
            elevated,
            secondary,
            muted,
            accent,
            success,
            error,
            under,
        ] = colors.map(|c| format!("#{c:06x}"));
        let border = if t.dark { "#37373b" } else { "#dfdfe1" };
        let vars = json!({
            "--text":ink,"--surface":surface,"--elevated":elevated,"--control":elevated,"--text-secondary":secondary,"--text-tertiary":muted,
            "--primary":ink,"--on-primary":surface,"--accent":accent,"--success":success,"--error":error,"--border":border,"--border-heavy":border,
            "--code-bg":under,"--well":under,"--hover":elevated,"--secondary":elevated,"--chip":elevated,"--chip-border":border,
            "--project-gray":muted,"--project-blue":"#568cf0","--project-green":"#36ad72","--project-orange":"#e28d40","--project-pink":"#d9649c","--project-purple":"#9869d9","--on-project":"#fff","--warning":"#dc933e",
            "--font-sans":"-apple-system, BlinkMacSystemFont, sans-serif","--font-mono":"ui-monospace, SFMono-Regular, Menlo, monospace"
        });
        self.enqueue(Command::Theme(
            json!({"scheme":if t.dark{"dark"}else{"light"},"vars":vars}),
        ))
    }
    pub fn builder<'a>(
        &mut self,
        builder: WebViewBuilder<'a>,
        wake: rune::Waker,
    ) -> WebViewBuilder<'a> {
        if let Some((commands, output, mut worker)) = self.start.take() {
            let notify = wake.clone();
            let pending = self.pending.clone();
            std::thread::spawn(move || {
                let emit = |event| {
                    if output.send(event).is_ok() {
                        notify()
                    }
                };
                for cmd in commands {
                    let result = match cmd {
                        Command::Sync => worker.sync(pending.swap(0, Ordering::AcqRel), &emit),
                        _ => worker.process(cmd, &emit),
                    };
                    if let Err(e) = result {
                        emit(Output::Failed(e))
                    }
                }
            });
        }
        let url = self.frame.clone();
        let frame = url.clone();
        let send = self.send.clone();
        let overflow = self.overflow.clone();
        builder
            .with_navigation_handler(move |u| u == url)
            .with_initialization_script(PORT)
            .with_ipc_handler(move |req| {
                if req.uri().to_string() != frame {
                    return;
                }
                if req.body().len() > MAX_MESSAGE
                    || send.try_send(Command::Input(req.into_body())).is_err()
                {
                    overflow.store(true, std::sync::atomic::Ordering::Relaxed);
                    wake()
                }
            })
            .with_url(&self.frame)
    }
}

fn post(message: Value, emit: &impl Fn(Output)) {
    // Parse as JSON, not an object literal (including keys like "__proto__").
    emit(Output::Deliver(format!(
        "window.__ocReceive(JSON.parse({}))",
        json!(message.to_string())
    )))
}
fn reply(call: u64, result: Result<Value>) -> Value {
    match result {
        Ok(value) => json!({"type":"result","call":call,"value":value}),
        Err(error) => json!({"type":"result","call":call,"error":error}),
    }
}
impl Worker {
    fn process(&mut self, cmd: Command, emit: &impl Fn(Output)) -> Result<()> {
        let raw = match cmd {
            Command::Running(names) => {
                if names != self.running {
                    self.running = names;
                    if self.ready {
                        post(json!({"type":"running","names":self.running}), emit)
                    }
                }
                return Ok(());
            }
            Command::Sync => unreachable!(),
            Command::Post(mut msg) => {
                if msg["type"] == "annotate" {
                    self.review = msg["review"].take().as_u64()
                }
                if msg["type"] == "annotate-end" {
                    self.review = None
                }
                post(msg, emit);
                return Ok(());
            }
            Command::Theme(theme) => {
                self.theme = theme;
                if self.ready {
                    post(json!({"type":"theme","theme":self.theme}), emit)
                }
                return Ok(());
            }
            Command::Input(raw) => raw,
        };
        let mut m: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        if m["channel"] != "opencodex-canvas" {
            return Ok(());
        }
        let kind = m["type"].as_str().unwrap_or_default();
        if !self.ready && kind != "ready" {
            return Ok(());
        }
        match kind {
            "ready" if !self.ready => {
                self.ready = true;
                match self.active() {
                    Ok(active) => self.running = active,
                    Err(e) => emit(Output::Failed(e)),
                }
                let data = self
                    .values
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, item)| (k.clone(), item["value"].clone()))
                    .collect::<serde_json::Map<_, _>>();
                post(
                    json!({"type":"init","html":self.source["html"],"data":data,"running":self.running,"theme":self.theme,"scroll":self.scroll}),
                    emit,
                );
            }
            "reload" => {
                self.ready = false;
                self.scroll = m["scroll"].as_f64().unwrap_or_default();
                self.review = None;
                self.watching = false;
                self.projects.clear();
                emit(Output::Reload)
            }
            "error" => {
                if let Some(error) = m["message"].as_str() {
                    emit(Output::Failed(error.chars().take(2000).collect()))
                }
            }
            "open" => emit(Output::Open(m["target"].take())),
            "annotation" => {
                if let Some(id) = self.review.take() {
                    emit(Output::Annotation(
                        id,
                        if raw.len() <= 131072 {
                            m["result"].take()
                        } else {
                            Value::Null
                        },
                    ))
                }
            }
            "set" => {
                let key = m["key"]
                    .as_str()
                    .filter(|k| {
                        valid(k) && k.len() <= 64 && k.as_bytes()[0].is_ascii_alphanumeric()
                    })
                    .ok_or("Invalid canvas data key")?;
                let path = format!("{}/data/{key}", self.base);
                let body = json!({"value":m["value"],"rev":self.values[key]["rev"]});
                let mut ack = json!({"type":"write-result","key":key});
                match self.api.write_canvas(&path, body) {
                    Ok((true, v)) => self.values[key] = json!({"value":m["value"],"rev":v["rev"]}),
                    Ok((false, v)) => {
                        ack["conflict"] = Value::Bool(true);
                        self.adopt(key, v, emit)
                    }
                    Err(e) => {
                        let mut rollback = json!({"type":"data","key":key});
                        if !self.values[key]["rev"].is_null() {
                            rollback["value"] = self.values[key]["value"].clone()
                        }
                        ack["rollback"] = rollback;
                        emit(Output::Failed(e))
                    }
                }
                post(ack, emit);
            }
            "call" => {
                let call = m["call"].as_u64().ok_or("Missing call number")?;
                let Some(name) = m["name"].as_str().filter(|s| valid(s)) else {
                    post(reply(call, Err("Invalid function name".into())), emit);
                    return Ok(());
                };
                emit(Output::Call(
                    call,
                    Call::Function(format!("{}/functions/{name}", self.base), m["args"].take()),
                ))
            }
            "tasks-watch" => {
                self.watching = true;
                self.tasks(emit)
            }
            "task" => {
                let call = m["call"].as_u64().ok_or("Missing task call number")?;
                if m["op"] == "start"
                    && let Some(id) = m["id"].as_str().filter(|id| valid(id))
                {
                    emit(Output::Call(
                        call,
                        Call::StartTask(id.to_owned(), self.projects.get(id).cloned()),
                    ));
                    return Ok(());
                }
                post(reply(call, self.task(&m)), emit);
                if self.watching {
                    self.tasks(emit)
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn task(&self, m: &Value) -> Result<Value> {
        if m["op"] == "add" {
            return self.api.post("/tasks", m["input"].clone());
        }
        let id = m["id"]
            .as_str()
            .filter(|s| valid(s))
            .ok_or("Invalid task ID")?;
        let path = format!("/tasks/{id}");
        match m["op"].as_str() {
            Some("remove") => self.api.delete(&path),
            Some("update") => self.api.patch(&path, m["input"].clone()),
            _ => Err("Invalid task operation".into()),
        }
    }
    fn tasks(&mut self, emit: &impl Fn(Output)) {
        post(
            match self.api.get::<Value>("/tasks", &[]) {
                Ok(tasks) => {
                    // Use only directories returned by the gateway, never page-supplied paths.
                    self.projects = tasks
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|task| {
                            Some((
                                task["id"].as_str()?.to_owned(),
                                task["project"]["directory"].as_str()?.to_owned(),
                            ))
                        })
                        .collect();
                    json!({"type":"tasks","tasks":tasks})
                }
                Err(error) => json!({"type":"tasks","error":error}),
            },
            emit,
        )
    }
    fn adopt(&mut self, key: &str, item: Value, emit: &impl Fn(Output)) {
        let mut msg = json!({"type":"data","key":key});
        if item["rev"].is_null() {
            self.values.as_object_mut().unwrap().remove(key);
        } else {
            msg["value"] = item["value"].clone();
            self.values[key] = item;
        }
        if self.ready {
            post(msg, emit)
        }
    }
    fn active(&self) -> Result<Value> {
        if self.source["server"] != true {
            return Ok(json!([]));
        }
        let apps: Vec<Value> = self.api.get("/apps", &[])?;
        Ok(apps
            .into_iter()
            .find(|app| app["id"] == self.source["id"])
            .map(|mut app| app["running"].take())
            .unwrap_or(json!([])))
    }
    fn sync(&mut self, flags: u8, emit: &impl Fn(Output)) -> Result<()> {
        if flags & SOURCE != 0 {
            let source = fetch(&self.api, &self.base)?;
            let reload = source["version"] != self.source["version"];
            if reload {
                self.refresh_values(true, emit)?;
                self.source = source;
                if self.ready {
                    post(json!({"type":"reload"}), emit)
                }
                return Ok(());
            }
            self.source = source;
        }
        if flags & DATA != 0 {
            self.refresh_values(false, emit)?
        }
        if flags & RUNNING != 0 {
            let active = self.active()?;
            if self.ready && active != self.running {
                post(json!({"type":"running","names":active}), emit)
            }
            self.running = active;
        }
        if flags & TASKS != 0 && self.watching {
            self.tasks(emit)
        }
        Ok(())
    }
    fn refresh_values(&mut self, reload: bool, emit: &impl Fn(Output)) -> Result<()> {
        let mut data = fetch(&self.api, &format!("{}/data", self.base))?;
        if !data["values"].is_object() {
            return Err("Missing canvas values".into());
        }
        if reload {
            self.values = data["values"].take();
            return Ok(());
        }
        let values = &data["values"];
        let keys: std::collections::BTreeSet<_> = self
            .values
            .as_object()
            .unwrap()
            .keys()
            .chain(values.as_object().unwrap().keys())
            .cloned()
            .collect();
        for key in keys {
            if values[&key]["rev"] != self.values[&key]["rev"] {
                self.adopt(&key, values[&key].clone(), emit)
            }
        }
        Ok(())
    }
}
impl Browser {
    pub fn running(&self, apps: &[Value]) {
        if let Some(c) = &self.canvas
            && let Some(app) = apps.iter().find(|a| a["id"] == c.id)
        {
            c.enqueue(Command::Running(app["running"].clone()))
        }
    }
}
impl State {
    pub fn showing_canvas(&self, id: &str) -> bool {
        self.browser
            .as_ref()
            .and_then(|b| b.canvas.as_ref())
            .is_some_and(|c| c.id == id)
    }
    pub fn sync_canvas(&self, source: bool, data: bool, tasks: bool) {
        let flags =
            (SOURCE * u8::from(source)) | (DATA * u8::from(data)) | (TASKS * u8::from(tasks));
        if flags != 0
            && let Some(c) = self.browser.as_ref().and_then(|b| b.canvas.as_ref())
        {
            c.invalidate(flags)
        }
    }
    pub(super) fn poll_canvas(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        for _ in 0..16 {
            let Some(b) = &mut self.browser else { break };
            let Some(c) = &mut b.canvas else { break };
            if c.overflow.swap(false, std::sync::atomic::Ordering::Relaxed) {
                b.error = Some("Canvas message limit exceeded. Reload to retry.".into());
                changed = true;
            }
            let Ok(event) = c.receive.try_recv() else {
                break;
            };
            changed = true;
            match event {
                Output::Deliver(script) => {
                    if let Some(web) = &b.web
                        && let Err(e) = web.evaluate_script(&script)
                    {
                        b.error = Some(e.to_string())
                    }
                }
                Output::Failed(e) => b.error = Some(e),
                Output::Reload => {
                    c.realm += 1;
                    b.capture = None;
                    b.review_id += 1;
                    b.annotating = false;
                    b.error = None;
                    if let Some(web) = &b.web
                        && let Err(e) = web.reload()
                    {
                        b.error = Some(e.to_string())
                    }
                }
                Output::Annotation(id, result) => {
                    b.updates.lock().unwrap().comment = Some((id, result))
                }
                Output::Open(target) => {
                    if let Some(link) = target
                        .as_str()
                        .filter(|url| url.len() <= 8192 && allowed(url))
                    {
                        if !self.headless
                            && let Err(e) = tx.open_url(link)
                        {
                            b.error = Some(e.to_string())
                        }
                    } else if let Some(session) = target["session"].as_str().filter(|s| valid(s)) {
                        self.session_link(&format!("opencodex://session/{session}"));
                    }
                }
                Output::Call(call, request) => {
                    if c.calls >= 8 {
                        c.enqueue(Command::Post(reply(
                            call,
                            Err("Too many concurrent calls".into()),
                        )));
                        continue;
                    }
                    c.calls += 1;
                    let realm = c.realm;
                    let owner = Arc::downgrade(&b.updates);
                    let (path, body, starting) = match request {
                        Call::StartTask(id, dir) => (
                            format!("/tasks/{id}/start"),
                            self.task_input(dir.as_deref()),
                            true,
                        ),
                        Call::Function(path, args) => (path, json!({"args":args}), false),
                    };
                    self.request(
                        move |api| {
                            if starting {
                                api.post(&path, body)
                            } else {
                                api.canvas_call(&path, body).map(|mut v| v["value"].take())
                            }
                        },
                        move |s, result| {
                            if starting {
                                s.sidebar_due();
                                s.tasks_changed()
                            }
                            if let Some(b) = &mut s.browser
                                && owner.ptr_eq(&Arc::downgrade(&b.updates))
                                && let Some(c) = &mut b.canvas
                            {
                                c.calls -= 1;
                                if c.realm == realm {
                                    c.enqueue(Command::Post(reply(call, result)))
                                }
                                if s.headless && !starting {
                                    c.invalidate(DATA | RUNNING)
                                }
                            }
                        },
                    )
                }
            }
        }
        changed
    }
}
