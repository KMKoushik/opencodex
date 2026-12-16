//! Local HTML gets a random, per-tab WebKit origin. The gateway validates the
//! initial file and serves all resources within its canonical parent folder.
//! Neither a file: URL nor a gateway URL is handed to the renderer.
use super::*;
use std::{
    collections::VecDeque,
    path::{Component, Path},
    sync::{OnceLock, mpsc},
};
use url::Url;
use wry::{RequestAsyncResponder, http::Response};
const SCHEME: &str = "oc-local";

fn html(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("html") || s.eq_ignore_ascii_case("htm"))
}
fn path(url: &Url) -> Option<std::path::PathBuf> {
    if url.scheme() != "file" || url.host_str().is_some() {
        return None;
    }
    let p = url.to_file_path().ok()?;
    let raw = p.to_str()?;
    (html(&p) && !raw.contains(['\0', '\\']) && !raw.starts_with("//")).then_some(p)
}
pub(super) fn is_file(url: &str) -> bool {
    url.starts_with("file:") && Url::parse(url).is_ok_and(|url| path(&url).is_some())
}
pub fn html_link(dir: &str, href: &str) -> Option<String> {
    if href.starts_with(['#', '?']) || href.starts_with("//") || href.contains('\\') {
        return None;
    }
    let url = Url::from_directory_path(dir).ok()?.join(href).ok()?;
    path(&url)?;
    Some(url.into())
}
struct Grant {
    host: String,
    dir: String,
}
impl Grant {
    fn resolve(&self, url: &Url) -> Option<String> {
        if url.scheme() != SCHEME
            || url.host_str() != Some(&self.host)
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        let mut local = Url::parse("file:///").ok()?;
        local.set_path(url.path());
        let decoded = local.to_file_path().ok()?;
        let p = decoded.strip_prefix("/").ok()?;
        let text = p.to_str()?;
        (!text.is_empty()
            && !text.contains(['\0', '\\'])
            && p.components().all(|c| matches!(c, Component::Normal(_))))
        .then(|| text.into())
    }
}
#[derive(Default, Clone)]
pub(super) struct Grants(Arc<Mutex<VecDeque<Grant>>>);
impl Grants {
    fn lookup(&self, url: &Url) -> Option<(String, String)> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .find_map(|g| Some((g.dir.clone(), g.resolve(url)?)))
    }
}
fn suffix(mut url: Url, original: &Url) -> String {
    url.set_query(original.query());
    url.set_fragment(original.fragment());
    url.into()
}
pub(super) fn display(grants: &Grants, raw: &str) -> Option<String> {
    if raw.len() > 8192 {
        return None;
    }
    if allowed(raw) {
        return Some(raw.into());
    }
    let url = Url::parse(raw).ok()?;
    let (dir, relative) = grants.lookup(&url)?;
    let p = Path::new(&dir).join(relative);
    if !html(&p) {
        return None;
    }
    Some(suffix(Url::from_file_path(p).ok()?, &url))
}
struct Page {
    dir: String,
    name: String,
    file: Url,
    token: String,
}
fn validate(api: Api, raw: String) -> Result<Page> {
    let invalid = "Choose a local HTML file.";
    let input = Url::parse(&raw).map_err(|_| invalid)?;
    let p = path(&input).ok_or(invalid)?;
    let dir = p.parent().and_then(Path::to_str).ok_or(invalid)?;
    let name = p.file_name().and_then(|v| v.to_str()).ok_or(invalid)?;
    let location: Value = api.get(
        "/workspace/file-location",
        &[("directory", dir), ("path", name)],
    )?;
    let canonical = Path::new(location["path"].as_str().ok_or(invalid)?);
    if !canonical.is_absolute() || !html(canonical) {
        return Err(invalid.into());
    }
    let dir = canonical
        .parent()
        .and_then(Path::to_str)
        .ok_or(invalid)?
        .into();
    let name = canonical
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(invalid)?
        .into();
    let mut file = Url::from_file_path(canonical).map_err(|_| invalid)?;
    file.set_query(input.query());
    file.set_fragment(input.fragment());
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    let token = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(Page {
        dir,
        name,
        file,
        token,
    })
}
struct Resource {
    api: Api,
    dir: String,
    path: String,
    reply: RequestAsyncResponder,
}
fn fail(reply: RequestAsyncResponder) {
    reply.respond(
        Response::builder()
            .status(404)
            .header("Content-Type", "text/plain")
            .body("The local preview file could not be loaded.".as_bytes())
            .unwrap(),
    )
}
fn resources() -> &'static mpsc::SyncSender<Resource> {
    static QUEUE: OnceLock<mpsc::SyncSender<Resource>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Resource>(64);
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..3 {
            let rx = rx.clone();
            std::thread::spawn(move || {
                loop {
                    let Ok(job) = rx.lock().unwrap().recv() else {
                        break;
                    };
                    let Ok((mime, data)) = job.api.page(&job.dir, &job.path) else {
                        fail(job.reply);
                        continue;
                    };
                    let response = Response::builder()
                        .header("Content-Type", mime)
                        .header("Cache-Control", "no-store")
                        .header("Referrer-Policy", "no-referrer")
                        .header("X-Content-Type-Options", "nosniff")
                        .header(
                            "Content-Security-Policy",
                            "base-uri 'self'; object-src 'none'; frame-ancestors 'none'",
                        )
                        .body(data);
                    match response {
                        Ok(res) => job.reply.respond(res),
                        Err(_) => fail(job.reply),
                    }
                }
            });
        }
        tx
    })
}
#[derive(Default)]
pub(super) struct Local {
    grants: Grants,
    read: rune::Latest<Result<Page>>,
    pending: bool,
    pub(super) target: Option<String>,
}
impl Local {
    pub fn waiting(&self, url: &str) -> bool {
        url.starts_with("file:") && self.target.is_none()
    }
    pub fn clone_grants(&self) -> Grants {
        self.grants.clone()
    }
    pub fn destination<'a>(&'a self, raw: &'a str) -> Option<&'a str> {
        if allowed(raw) {
            Some(raw)
        } else {
            self.target.as_deref()
        }
    }
    pub fn reset(&mut self) {
        self.read.cancel();
        self.pending = false;
        self.target = None
    }
    pub fn protocol<'a>(&self, builder: WebViewBuilder<'a>, api: Api) -> WebViewBuilder<'a> {
        let grants = self.grants.clone();
        builder.with_asynchronous_custom_protocol(SCHEME.into(), move |_, request, reply| {
            let raw = request.uri().to_string();
            if request.method() != "GET" || raw.len() > 8192 {
                return fail(reply);
            }
            let Some((dir, path)) = Url::parse(&raw).ok().and_then(|v| grants.lookup(&v)) else {
                return fail(reply);
            };
            if let Err(e) = resources().try_send(Resource {
                api: api.clone(),
                dir,
                path,
                reply,
            }) {
                let (mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job)) = e;
                fail(job.reply)
            }
        })
    }
}
impl Browser {
    pub(super) fn poll_local(&mut self, api: &Api, wake: &rune::Waker) -> bool {
        if !self.url.starts_with("file:") || self.files.target.is_some() || self.error.is_some() {
            return false;
        }
        if !self.files.pending {
            self.files.pending = true;
            self.loading = true;
            self.files.read.set_waker(wake.clone());
            self.files
                .read
                .request((api.clone(), self.url.clone()), |(api, url)| {
                    validate(api, url)
                });
        }
        let Some(result) = self.files.read.take() else {
            return false;
        };
        self.files.pending = false;
        self.loading = false;
        match result {
            Err(e) => self.error = Some(e),
            Ok(page) => {
                let mut grants = self.files.grants.0.lock().unwrap();
                let token = if let Some(i) = grants.iter().position(|g| g.dir == page.dir) {
                    grants.remove(i).unwrap().host
                } else {
                    page.token
                };
                let mut url = Url::parse(&format!("{SCHEME}://{token}/")).unwrap();
                url.path_segments_mut().unwrap().push(&page.name);
                let dest = suffix(url, &page.file);
                grants.push_front(Grant {
                    host: token,
                    dir: page.dir,
                });
                grants.truncate(12);
                drop(grants);
                self.url = page.file.into();
                self.address = TextEdit::new(&self.url);
                self.files.target = Some(dest.clone());
                if let Some(web) = &self.web {
                    self.error = web.load_url(&dest).err().map(|e| e.to_string())
                }
            }
        }
        true
    }
}
