use super::*;
use rune::{IntersectionSpec, PdfPreview, Pixels, SurfaceFit};

// Page images are much larger than the PDF. Keep only a window around the
// viewport, with a single raster job in flight even across long scrolls.
const LIMIT: usize = 48 * 1024 * 1024;
const GAP: f32 = 6.;
struct PageImage {
    pixels: Result<Pixels>,
    bytes: usize,
}
impl PageImage {
    fn new(pixels: Result<Pixels>) -> Self {
        let bytes = pixels.as_ref().map_or(0, |p| {
            let (w, h) = p.size();
            w as usize * h as usize * 4
        });
        Self { pixels, bytes }
    }
}
pub struct Book {
    pdf: Arc<PdfPreview>,
    source: Arc<[u8]>,
    size: String,
    first_ratio: f32,
    pages: BTreeMap<usize, PageImage>,
    visible: BTreeMap<usize, f32>,
    active: usize,
    number: TextEdit,
    zoom: f32,
    rotation: u8,
    version: u64,
    rendering: bool,
}
fn raster(pdf: &PdfPreview, i: usize, edge: u32) -> Result<Pixels> {
    let page = pdf.rasterize(i, edge).map_err(|e| e.to_string())?;
    Ok(Pixels::from_rgba(page.width, page.height, page.rgba))
}
impl Book {
    pub fn open(bytes: Arc<[u8]>) -> Result<Box<Self>> {
        let mb = bytes.len() as f64 / 1048576.;
        let size = format!("{} MiB · PDF", format!("{mb:.1}").trim_end_matches(".0"));
        let pdf = Arc::new(PdfPreview::open(bytes.clone()).map_err(|e| e.to_string())?);
        let page = raster(&pdf, 0, 1600)?;
        let (w, h) = page.size();
        Ok(Box::new(Self {
            pdf,
            source: bytes,
            size,
            first_ratio: h as f32 / w as f32,
            pages: BTreeMap::from([(0, PageImage::new(Ok(page)))]),
            visible: Default::default(),
            active: 0,
            number: TextEdit::new("1"),
            zoom: 1.,
            rotation: 0,
            version: 0,
            rendering: false,
        }))
    }
    fn trim(&mut self) {
        let mut bytes: usize = self.pages.values().map(|p| p.bytes).sum();
        while bytes > LIMIT || self.pages.len() > 24 {
            let Some(&key) = self
                .pages
                .keys()
                .filter(|i| !self.visible.contains_key(i))
                .max_by_key(|i| i.abs_diff(self.active))
            else {
                break;
            };
            bytes -= self.pages.remove(&key).unwrap().bytes;
        }
    }
    fn go(&mut self, delta: isize, tx: &mut Tx) {
        self.active = self
            .active
            .saturating_add_signed(delta)
            .min(self.pdf.page_count() - 1);
        self.number = TextEdit::new((self.active + 1).to_string());
        tx.scroll_center_in_instant("pdf-scroll", format!("pdf-page-{}", self.active));
    }
    fn observe(&mut self, i: usize, entry: rune::IntersectionEntry, tx: &mut Tx) {
        if entry.is_intersecting {
            // A distant jump may unmount virtual rows without an exit event.
            let distance = (entry.root_rect[3] / (76. + GAP)).ceil() as usize + 1;
            self.visible.retain(|n, _| n.abs_diff(i) <= distance);
            self.visible.insert(i, entry.intersection_rect[3]);
        } else {
            self.visible.remove(&i);
        }
        if let Some((&next, &height)) = self
            .visible
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0)))
            && self
                .visible
                .get(&self.active)
                .is_none_or(|v| *v + 1. < height)
        {
            self.active = next;
            if tx.focused() != Some("pdf-number") {
                self.number = TextEdit::new((next + 1).to_string())
            }
        }
        self.trim();
    }
    fn shape(&self, w: f32, ratio: f32) -> [f32; 2] {
        let r = if self.rotation % 2 == 1 {
            1. / ratio
        } else {
            ratio
        };
        [w, (w * r).clamp(76., 16384.)]
    }
    pub fn view(&self, t: Theme, width: f32, revision: u64) -> El {
        let zoom = self.zoom;
        let w = ((width - 18.) * zoom).max(40.);
        let count = self.pdf.page_count();
        let mut bar = row()
            .w_full()
            .h(56.)
            .center_y()
            .px(8.)
            .gap(4.)
            .fill(t.glaze)
            .child(
                t.icon("prev-page", "Previous page", &glyph::ArrowLeft02)
                    .size(26., 26.)
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        if let Some(b) = s.pdf_mut() {
                            b.go(-1, tx)
                        }
                    }),
            )
            .child(
                text_input(&self.number, TextStyle::new(12., 500.))
                    .key("pdf-number")
                    .label("Page number")
                    .w(16. + count.to_string().len() as f32 * 8.)
                    .h(22.)
                    .px(7.)
                    .color(t.ink)
                    .fill(t.under)
                    .radius(3.)
                    .on_edit(|s: &mut State| &mut s.pdf_mut().unwrap().number)
                    .on_submit(|s: &mut State, tx: &mut Tx| {
                        if let Some(b) = s.pdf_mut() {
                            if let Ok(page) = b.number.text.trim().parse::<usize>() {
                                b.active = page.saturating_sub(1).min(b.pdf.page_count() - 1)
                            }
                            b.go(0, tx);
                            tx.focus("pdf-scroll", false)
                        }
                    })
                    .on_focus_within_change(|s: &mut State, focused, _| {
                        if !focused && let Some(b) = s.pdf_mut() {
                            b.number = TextEdit::new((b.active + 1).to_string())
                        }
                    }),
            )
            .child(label(&format!("/ {count}"), 12., 400., t.ink))
            .child(
                t.icon("next-page", "Next page", &glyph::ArrowRight02)
                    .size(26., 26.)
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        if let Some(b) = s.pdf_mut() {
                            b.go(1, tx)
                        }
                    }),
            )
            .child(spacer());
        for (key, title, value, change) in [
            ("smaller", "Zoom out", "−".to_string(), -0.25),
            (
                "fit",
                "Fit to width",
                format!("{}%", (zoom * 100.) as u32),
                0.,
            ),
            ("larger", "Zoom in", "+".into(), 0.25),
        ] {
            bar = bar.child(
                t.button(key, title)
                    .px(5.)
                    .help(title)
                    .child(label(
                        &value,
                        if change == 0. { 12. } else { 16. },
                        450.,
                        t.ink,
                    ))
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        if let Some(b) = s.pdf_mut() {
                            b.zoom = if change == 0. {
                                1.
                            } else {
                                (b.zoom + change).clamp(0.25, 4.)
                            };
                            b.go(0, tx)
                        }
                    }),
            )
        }
        if width > 285. {
            bar = bar.child(
                t.icon("pdf-rotate", "Rotate clockwise", &glyph::Refresh)
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        if let Some(b) = s.pdf_mut() {
                            b.rotation = (b.rotation + 1) % 4;
                            b.go(0, tx)
                        }
                    }),
            )
        }
        if width > 330. {
            bar = bar.child(
                t.icon("pdf-download", "Download PDF", &glyph::Download04)
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        if let Some(Page::Document(path, _)) = &s.panel.page
                            && let Some(Document::Pdf(book)) = s.document()
                        {
                            s.draft_file(path.clone(), book.source.clone(), false, tx)
                        }
                    }),
            )
        }
        let scroll = col()
            .key("pdf-scroll")
            .focusable(true)
            .on_key(|s: &mut State, e, tx| {
                let Some(b) = s.pdf_mut() else { return false };
                match e.key {
                    rune::Key::PageUp | rune::Key::Left => b.go(-1, tx),
                    rune::Key::PageDown | rune::Key::Right => b.go(1, tx),
                    rune::Key::Home => b.go(isize::MIN, tx),
                    rune::Key::End => b.go(isize::MAX, tx),
                    _ => return false,
                }
                true
            })
            .w(w.max(width - 18.))
            .h_full()
            .items_center()
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                col()
                    .w(w)
                    .growth(Default::default())
                    .virtual_rows(
                        count,
                        self.shape(w, self.first_ratio)[1] + GAP,
                        |_: &State, i| format!("pdf-page-{i}").into(),
                        move |s: &State, i| {
                            let Some(Document::Pdf(b)) = s.document() else {
                                return col();
                            };
                            let image = b.pages.get(&i).map(|p| &p.pixels);
                            let ratio = if let Some(Ok(p)) = image {
                                let (pw, ph) = p.size();
                                ph as f32 / pw as f32
                            } else {
                                b.first_ratio
                            };
                            let [w, h] = b.shape(w, ratio);
                            let body = match image {
                                Some(Ok(p)) => {
                                    let picture = if b.rotation % 2 == 0 {
                                        el().size(w, h)
                                    } else {
                                        el().size(h, w)
                                    };
                                    picture
                                        .pixels_fit(p, SurfaceFit::Fit)
                                        .rotate(b.rotation as f32 * std::f32::consts::FRAC_PI_2)
                                }
                                Some(Err(e)) => t
                                    .button(&format!("retry-page-{i}"), "Retry page")
                                    .help(e.clone())
                                    .child(label("Retry page", 12., 400., t.error))
                                    .on_press(move |s: &mut State| {
                                        if let Some(b) = s.pdf_mut() {
                                            b.pages.remove(&i);
                                            s.fill_pdf()
                                        }
                                    }),
                                None => label(&format!("Page {}", i + 1), 12., 400., t.muted),
                            };
                            col()
                                .w(w)
                                .h(h + GAP)
                                .pb(GAP)
                                .center()
                                .child(body)
                                .on_intersection(
                                    IntersectionSpec::new()
                                        .root("pdf-scroll")
                                        .thresholds(&[0., 0.25, 0.5, 0.75, 1.]),
                                    move |s: &mut State, entry, tx| {
                                        if s.panel.revision != revision {
                                            return;
                                        }
                                        let Some(book) = s.pdf_mut() else { return };
                                        book.observe(i, entry, tx);
                                        s.fill_pdf()
                                    },
                                )
                        },
                    )
                    .virtual_rows_version((revision, self.version, w.to_bits(), self.rotation)),
            );
        col()
            .w_full()
            .h(0.)
            .grow(1.)
            .fill(t.under)
            .child(
                row()
                    .w_full()
                    .h(29.)
                    .px(16.)
                    .center_y()
                    .fill(t.surface)
                    .child(label(&self.size, 12., 400., t.secondary)),
            )
            .child(bar)
            .child(
                row()
                    .key("pdf-x")
                    .w_full()
                    .h(0.)
                    .grow(1.)
                    .px(9.)
                    .scroll_x()
                    .child(scroll),
            )
    }
}
impl State {
    fn pdf_mut(&mut self) -> Option<&mut Book> {
        if let Some(Ok(Content::Document(doc))) = &mut self.panel.data
            && let Document::Pdf(b) = doc.as_mut()
        {
            Some(b)
        } else {
            None
        }
    }
    fn fill_pdf(&mut self) {
        let Some(b) = self.pdf_mut() else { return };
        if b.rendering {
            return;
        }
        let Some(&i) = b
            .visible
            .keys()
            .filter(|i| !b.pages.contains_key(i))
            .min_by_key(|n| n.abs_diff(b.active))
        else {
            return;
        };
        let pdf = b.pdf.clone();
        b.rendering = true;
        let used: usize = b
            .visible
            .keys()
            .filter_map(|k| b.pages.get(k))
            .map(|p| p.bytes)
            .sum();
        let available = LIMIT.saturating_sub(used);
        let share = available / (b.visible.len().max(4) * 4);
        let edge = ((1600. * b.zoom).clamp(400., 1800.) as u32)
            .min((share as f64).sqrt() as u32)
            .max(128);
        self.latest(
            |s| &s.panel.files.raster,
            move |_| raster(&pdf, i, edge),
            move |s, result| {
                let Some(b) = s.pdf_mut() else { return };
                b.rendering = false;
                b.pages.insert(i, PageImage::new(result));
                b.trim();
                b.version += 1;
                s.fill_pdf()
            },
        )
    }
}
