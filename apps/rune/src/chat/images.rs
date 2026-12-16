//! Session-relative Markdown images. Only mounted, intersecting blocks start
//! a request; decoding and network I/O never run in the interactive renderer.
use super::*;
use base64::prelude::*;
use rune::{Image, ImageCache, ImageLimits, IntersectionSpec, Tx};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};
use url::Url;
mod nested;
pub(super) use nested::Inline;
pub(crate) use nested::{Layout, Nested};

const MIB: usize = 1024 * 1024;
const INPUT: usize = 16 * MIB;
const CACHE: usize = 48 * MIB;

#[derive(Clone, Hash, PartialEq, Eq)]
struct Source {
    session: Arc<str>,
    address: Arc<str>,
}
struct Entry {
    image: Result<Image>,
    touched: Instant,
    size: usize,
}
#[derive(Default)]
pub(crate) struct Pictures {
    ready: Rc<RefCell<HashMap<Source, Entry>>>,
    pending: HashSet<Source>,
    queue: VecDeque<Source>,
    running: usize,
    bytes: usize,
    pub(super) version: u64,
}

fn file(dir: &Path, src: &str) -> Option<PathBuf> {
    if src.is_empty() || src.starts_with("//") || src.contains('\\') {
        return None;
    }
    let target = Url::from_directory_path(dir).ok()?.join(src).ok()?;
    if target.scheme() != "file" || target.host().is_some() {
        return None;
    }
    let path = target.to_file_path().ok()?;
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                clean.pop();
            }
            _ => clean.push(part),
        }
    }
    let raw = clean.to_str()?;
    (!raw.contains(['\0', '\\']) && raw.encode_utf16().count() <= 4096).then_some(clean)
}

fn document_key(dir: &str, path: &Path) -> Option<String> {
    path.file_name()?;
    let key = path
        .strip_prefix(dir)
        .ok()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(path);
    Some(key.to_str()?.to_owned())
}

pub(crate) fn document_link(dir: &str, base: &Path, src: &str) -> Option<String> {
    document_key(dir, &file(base, src)?)
}

impl Source {
    fn bytes(&self, api: &Api) -> Result<Vec<u8>> {
        let src = &*self.address;
        if let Some(data) = src.strip_prefix("data:image/") {
            let (meta, value) = data.split_once(',').ok_or("Invalid image")?;
            if meta.ends_with(";base64") {
                return BASE64_STANDARD.decode(value).map_err(|e| e.to_string());
            }
            return Ok(percent_encoding::percent_decode_str(value).collect());
        }
        let url = Url::parse(src).map_err(|e| e.to_string())?;
        if url.scheme() == "file" {
            return api.session_image(&self.session, src, INPUT as u64);
        }
        let response = {
            if !matches!(url.scheme(), "https" | "http")
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err("Invalid image address".into());
            }
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(10)))
                .max_redirects(3)
                .build()
                .into();
            agent.get(url.as_str()).header("Accept", "image/*").call()
        };
        let mut response = response.map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(response.status().to_string());
        }
        response
            .body_mut()
            .with_config()
            .limit(INPUT as u64)
            .read_to_vec()
            .map_err(|e| e.to_string())
    }
    fn load(&self, api: &Api) -> Result<Image> {
        let bytes = self.bytes(api)?;
        let limits = ImageLimits::new()
            .with_max_encoded_bytes(INPUT as u64)
            .with_max_source_pixels(24_000_000)
            .with_max_source_alloc(96 * MIB as u64)
            .with_mips(false)
            .with_first_frame_only(true);
        let cache = ImageCache::new(Arc::new(|| {}));
        let image = cache.load_scaled_with_limits(bytes, 1440., 1., limits);
        image.wait().map_err(|e| e.to_string())?;
        Ok(image)
    }
}
impl State {
    fn fetch_picture(&mut self, src: Source, retry: bool) {
        let images = &mut self.pictures;
        if images.pending.contains(&src)
            || images.pending.len() >= 32
            || images
                .pending
                .iter()
                .map(|v| v.address.len())
                .sum::<usize>()
                + src.address.len()
                > 24 * MIB
        {
            return;
        }
        if !retry && images.ready.borrow().contains_key(&src) {
            return;
        }
        images.pending.insert(src.clone());
        images.queue.push_back(src);
        self.start_pictures()
    }
    fn start_pictures(&mut self) {
        while self.pictures.running < 3 {
            let Some(src) = self.pictures.queue.pop_front() else {
                return;
            };
            self.pictures.running += 1;
            let read = src.clone();
            let generation = self.generation;
            self.request(
                move |api| read.load(api),
                move |s, image| {
                    let p = &mut s.pictures;
                    p.running -= 1;
                    if generation == s.generation {
                        p.pending.remove(&src);
                        let size =
                            src.address.len() + image.as_ref().map_or(0, Image::decoded_bytes);
                        let mut ready = p.ready.borrow_mut();
                        let touched = Instant::now();
                        if let Some(old) = ready.insert(
                            src,
                            Entry {
                                image,
                                touched,
                                size,
                            },
                        ) {
                            p.bytes -= old.size
                        }
                        p.bytes += size;
                        while ready.len() > 64 || p.bytes > CACHE {
                            let Some(old) = ready
                                .iter()
                                .min_by_key(|(_, v)| v.touched)
                                .map(|(k, _)| k.clone())
                            else {
                                break;
                            };
                            p.bytes -= ready.remove(&old).unwrap().size;
                        }
                        p.version += 1;
                    }
                    if !s.headless {
                        s.start_pictures()
                    }
                },
            )
        }
    }
}
impl Pictures {
    pub fn reset(&mut self) {
        *self = Self {
            running: self.running,
            ..Default::default()
        }
    }
}

#[derive(Clone)]
struct Frames {
    session: Arc<str>,
    base: PathBuf,
    ready: Rc<RefCell<HashMap<Source, Entry>>>,
    document: bool,
    width: f32,
    t: Theme,
}
pub(crate) fn attach(
    s: &State,
    md: Markdown,
    session: &str,
    base: &Path,
    context: Context<'_>,
    width: f32,
    t: Theme,
) -> Markdown {
    let document = matches!(context, Context::Document(_));
    let frames = Frames {
        session: session.into(),
        base: base.to_owned(),
        ready: s.pictures.ready.clone(),
        document,
        width,
        t,
    };
    let nested = match context {
        Context::Document(v) | Context::Chat(v) => v,
    };
    let (md, inline) = if let Some(nested) = nested {
        (
            md.input_transform(nested.transform()),
            Some(Inline::new(frames.clone(), nested.clone())),
        )
    } else {
        (md, None)
    };
    let md = super::cards::attach(s, md, width, t, !document, inline);
    // Rune Kit calls the frame builder only with a ready handle. Use a
    // transparent pixel for the intersection target and failed-image UI.
    thread_local! {
        static PIXEL: Image = ImageCache::new(Arc::new(|| {})).rgba(1, 1, [0u8; 4]);
    }
    let pixel = PIXEL.with(Clone::clone);
    md.images(move |_| Some(pixel.clone()))
        .image_frame(move |_, frame| frames.view(frame.src, frame.alt, width).0)
}
pub(crate) enum Context<'a> {
    Chat(Option<&'a Nested>),
    Document(Option<&'a Nested>),
}
impl Frames {
    fn view(&self, src: &str, alt: &str, width: f32) -> (El, [f32; 2]) {
        let t = self.t;
        let document = self.document;
        let name = if alt.is_empty() { "Image" } else { alt };
        let fallback = [width, 44.];
        if src.len() > INPUT || (!src.starts_with("data:image/") && src.len() > 16384) {
            return (
                label(&format!("Image unavailable: {name}"), 13., 400., t.muted),
                fallback,
            );
        }
        let local = if src.starts_with("data:") {
            None
        } else {
            file(&self.base, src)
        };
        let address = if let Some(path) = &local {
            Url::from_file_path(path).ok().map(|u| u.to_string())
        } else if src.starts_with("//") {
            Some(format!("http:{src}"))
        } else {
            None
        };
        let key = Source {
            session: self.session.clone(),
            address: address.as_deref().unwrap_or(src).into(),
        };
        let mut cache = self.ready.borrow_mut();
        let Some(entry) = cache.get_mut(&key) else {
            return (
                row()
                    .w_full()
                    .h(44.)
                    .center_y()
                    .child(label(name, 13., 400., t.muted))
                    .on_intersection(IntersectionSpec::new(), move |s: &mut State, event, _| {
                        if event.is_intersecting {
                            s.fetch_picture(key.clone(), false)
                        }
                    }),
                fallback,
            );
        };
        entry.touched = Instant::now();
        let Ok(image) = &entry.image else {
            return (
                row()
                    .w_full()
                    .center_y()
                    .gap(8.)
                    .child(label(
                        &format!("Could not load image: {name}"),
                        13.,
                        400.,
                        t.muted,
                    ))
                    .child(
                        row()
                            .role("button")
                            .label("Retry")
                            .focusable(true)
                            .px(8.)
                            .h(44.)
                            .center()
                            .child(label("Retry", 13., 400., t.ink))
                            .on_press(move |s: &mut State| s.fetch_picture(key.clone(), true)),
                    ),
                fallback,
            );
        };
        let [w, h] = image.intrinsic_size().unwrap_or([1., 1.]);
        let scale = (width / w)
            .min(1.)
            .min(if document { 1. } else { 560. / h });
        let pixels = image.pixels().clone();
        let name = name.to_owned();
        (
            el().w(w * scale)
                .h(h * scale)
                .role("button")
                .focusable(true)
                .label(format!("Preview {name}"))
                .pixels_fit(&pixels, rune::SurfaceFit::Fit)
                .radius(8.)
                .cursor(rune::Cursor::ZoomIn)
                .on_press(move |s: &mut State, _: &mut Tx| {
                    if let Some(path) = &local
                        && let Some(dir) = s.directory()
                        && let Some(path) = document_key(dir, path)
                    {
                        return s.linked_document(path, !document);
                    }
                    s.preview_picture(name.clone(), pixels.clone())
                }),
            [w * scale, h * scale],
        )
    }
}
