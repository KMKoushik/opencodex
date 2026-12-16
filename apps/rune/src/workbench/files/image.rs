use super::*;
use crate::composer::review::Comment;
use rune::{Cursor, ImageCache, ImageLimits, Key, Live, Phase, Pixels};

const STEPS: [f32; 11] = [0.1, 0.25, 0.5, 0.75, 1., 1.5, 2., 3., 4., 8., 16.];

pub struct Photo {
    source: Arc<[u8]>,
    natural: [f32; 2],
    pixels: Pixels,
}

pub(super) struct Viewport {
    size: [f32; 2],
    scale: Option<f32>,
    pan: Live<[f32; 2]>,
    start: [f32; 2],
    annotate: bool,
}
impl Default for Viewport {
    fn default() -> Self {
        Self {
            size: [0.; 2],
            scale: None,
            pan: Live::new([0.; 2]),
            start: [0.; 2],
            annotate: false,
        }
    }
}

impl Viewport {
    fn fit(&self, [w, h]: [f32; 2]) -> f32 {
        1f32.min((self.size[0] - 32.).max(1.) / w)
            .min((self.size[1] - 32.).max(1.) / h)
    }
    fn shown(&self, dims: [f32; 2]) -> f32 {
        self.scale.unwrap_or_else(|| self.fit(dims))
    }
    fn limits(&self, dims: [f32; 2]) -> [f32; 2] {
        let scale = self.shown(dims);
        std::array::from_fn(|i| ((dims[i] * scale + 32. - self.size[i]) / 2.).max(0.))
    }
    fn pan_to(&self, dims: [f32; 2], delta: [f32; 2]) {
        let limit = self.limits(dims);
        if delta.iter().all(|v| v.is_finite()) {
            self.pan
                .set(std::array::from_fn(|i| delta[i].clamp(-limit[i], limit[i])));
        }
    }
    // Offsets are relative to the centered image. Keep the source pixel under
    // the pointer stationary, even when crossing the fit threshold on one axis.
    fn zoom(&mut self, dims: [f32; 2], next: Option<f32>, at: Option<[f32; 2]>, tx: &mut Tx) {
        let old = self.shown(dims);
        self.scale = next
            .filter(|n| n.is_finite())
            .map(|n| n.clamp(self.fit(dims).min(0.1), 16.));
        let ratio = self.shown(dims) / old;
        let offset = self.pan.get();
        self.pan_to(
            dims,
            std::array::from_fn(|i| {
                let point = at.map_or(0., |p| p[i] - self.size[i] / 2.);
                point + (offset[i] - point) * ratio
            }),
        );
        tx.instant()
    }
    fn step(&mut self, dims: [f32; 2], command: &str, tx: &mut Tx) -> bool {
        let scale = self.shown(dims);
        let next = match command {
            "+" | "=" => Some(
                STEPS
                    .into_iter()
                    .find(|v| *v > scale + 0.001)
                    .unwrap_or(16.),
            ),
            "-" => Some(
                STEPS
                    .into_iter()
                    .rev()
                    .find(|v| *v < scale - 0.001)
                    .unwrap_or(self.fit(dims).min(0.1)),
            ),
            "1" => Some(1.),
            "0" => None,
            _ => return false,
        };
        self.zoom(dims, next, None, tx);
        true
    }
    fn drag(&mut self, dims: [f32; 2], d: &rune::Drag, tx: &mut Tx) {
        match d.phase {
            Phase::Down => {
                tx.focus("image-stage", false);
                self.start = self.pan.get();
            }
            Phase::Move | Phase::Up => {
                let [x, y] = self.start;
                self.pan_to(
                    dims,
                    if d.cancelled() {
                        self.start
                    } else {
                        [x + d.dx, y + d.dy]
                    },
                );
                tx.live_only()
            }
        }
    }
}

impl Photo {
    pub fn decode(source: Arc<[u8]>) -> Result<Self> {
        let cache = ImageCache::new(Arc::new(|| {}));
        let limits = ImageLimits::new()
            .with_max_source_pixels(48_000_000)
            .with_max_source_alloc(192 * 1024 * 1024)
            .with_first_frame_only(true)
            .with_mips(false);
        let handle = cache.load_scaled_with_limits(source.clone(), 2560., 1., limits);
        let size = handle.wait().map_err(|e| e.to_string())?;
        let natural = handle
            .intrinsic_size()
            .unwrap_or_else(|| size.map(|n| n as f32));
        Ok(Self {
            source,
            natural,
            pixels: handle.pixels().clone(),
        })
    }
    pub fn view(&self, s: &State, t: Theme, path: &str, width: f32) -> El {
        let v = &s.panel.files.image;
        let dims = self.natural;
        let [iw, ih] = dims;
        let scale = v.shown(dims);
        let [w, h] = dims.map(|n| n * scale);
        let [vw, vh] = v.size;
        let can_pan = v.limits(dims) != [0.; 2];
        let mut stage = el()
            .key("image-stage")
            .role("region")
            .label(format!(
                "Image preview: {path}. Use + and − to zoom, 0 to fit, 1 for actual size."
            ))
            .focusable(true)
            .w_full()
            .h(0.)
            .grow(1.)
            .fill(t.under)
            .clip_soft(0.)
            .on_layout_tx(move |s: &mut State, [_, _, w, h], tx| {
                let view = &mut s.panel.files.image;
                if view.size != [w, h] {
                    view.size = [w, h];
                    view.pan_to(dims, view.pan.get());
                    tx.instant()
                }
            })
            .on_key_preview(move |s: &mut State, e, tx| {
                if !e.mods.cmd
                    && !e.mods.ctrl
                    && !e.mods.alt
                    && let Key::Text(key) = &e.key
                {
                    return s.panel.files.image.step(dims, key, tx);
                }
                false
            })
            .on_wheel(move |s: &mut State, e, tx| {
                let v = &mut s.panel.files.image;
                if e.cancelled {
                    return true;
                }
                if e.mods.cmd || e.mods.ctrl {
                    let scale = v.shown(dims) * (e.dy.clamp(-100., 100.) * 0.01).exp();
                    v.zoom(dims, Some(scale), Some([e.x, e.y]), tx)
                } else {
                    let [x, y] = v.pan.get();
                    v.pan_to(dims, [x + e.dx, y + e.dy]);
                    tx.live_only()
                }
                true
            })
            .on_magnify(move |s: &mut State, e, tx| {
                let v = &mut s.panel.files.image;
                v.zoom(
                    dims,
                    Some(v.shown(dims) * (1. + e.delta)),
                    Some([e.x, e.y]),
                    tx,
                );
                true
            });
        let (base, relative) = super::target(&s.panel.files.directory, path);
        let target = Comment::file(base, relative, None);
        let mut image = el()
            .absolute((vw - w) / 2., (vh - h) / 2.)
            .size(w, h)
            .pixels(&self.pixels)
            .instant_changes()
            .live_offset(&v.pan);
        if v.annotate {
            let point = target.clone();
            image=image.key("image-point").label("Choose an image point").cursor(Cursor::Crosshair)
                .on_press(move|s:&mut State,tx:&mut Tx|{
                    let Some(pt)=tx.press_point() else{return};
                    let x=(pt.x*100./pt.w).round().clamp(0.,100.);
                    let y=(pt.y*100./pt.h).round().clamp(0.,100.);
                    s.panel.files.image.annotate=false;
                    s.comment(point.clone().quoted(format!("Image point: {x}% from left, {y}% from top. Original dimensions: {iw} × {ih}.")),tx)
                })
        } else {
            stage = stage.on_double_press(move |s: &mut State, tx: &mut Tx| {
                let v = &mut s.panel.files.image;
                let at = tx.press_point().map(|p| [p.x, p.y]);
                v.zoom(dims, v.scale.is_none().then_some(1.), at, tx)
            });
            if can_pan {
                stage = stage
                    .cursor(Cursor::Grab)
                    .on_drag(move |s: &mut State, d, tx| s.panel.files.image.drag(dims, d, tx))
            }
        }
        let kb = (self.source.len() as f64 / 1024. * 10.).round() / 10.;
        let meta = format!("{iw} × {ih} · {kb} KB");
        let toolbar = || {
            row()
                .w_full()
                .h(39.)
                .px(10.)
                .gap(2.)
                .center_y()
                .fill(t.surface)
        };
        let mut bar = toolbar()
            .child(label(&meta, 12., 400., t.muted).shrink())
            .child(spacer());
        for (key, command, title, value, button_width, disabled) in [
            (
                "smaller",
                "-",
                "Zoom out",
                "−".to_owned(),
                28.,
                scale <= 0.1f32.min(v.fit(dims)),
            ),
            (
                "actual",
                "1",
                "Actual size",
                format!("{}%", (scale * 100.).round()),
                56.,
                false,
            ),
            ("larger", "+", "Zoom in", "+".into(), 28., scale >= 16.),
            ("fit", "0", "Fit", "Fit".into(), 35., false),
        ] {
            let mut button = t
                .button(key, title)
                .help(format!("{title} ({command})"))
                .px(0.)
                .size(button_width, 28.)
                .center()
                .disabled(disabled)
                .child(label(
                    &value,
                    if button_width == 28. { 16. } else { 12. },
                    450.,
                    t.secondary,
                ))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.panel.files.image.step(dims, command, tx);
                });
            if command == "0" && v.scale.is_none() {
                button = button.fill(t.selected)
            }
            bar = bar.child(button)
        }
        bar = bar.child(
            t.icon("image-download", "Download image", &glyph::Download04)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    if let Some(Page::Document(path, _)) = &s.panel.page
                        && let Some(Document::Image(photo)) = s.document()
                    {
                        s.draft_file(path.clone(), photo.source.clone(), false, tx)
                    }
                }),
        );
        let mut footer = toolbar();
        if width > 330. {
            footer = footer.child(
                label(
                    if v.annotate {
                        "Click a point on the image"
                    } else {
                        "Pinch to zoom · Drag to pan"
                    },
                    12.,
                    400.,
                    t.muted,
                )
                .shrink(),
            )
        }
        let mut point = t
            .button("annotate-point", "Annotate point")
            .h(28.)
            .child(label("Annotate point", 12., 450., t.secondary))
            .on_press(|s: &mut State| s.panel.files.image.annotate = !s.panel.files.image.annotate);
        if v.annotate {
            point = point.fill(t.selected)
        }
        footer = footer.child(spacer()).child(point).child(
            t.button("image-comment", "Comment")
                .h(28.)
                .child(label("Comment", 12., 450., t.secondary))
                .on_press(move |s: &mut State, tx: &mut Tx| s.comment(target.clone(), tx)),
        );
        col()
            .w_full()
            .h(0.)
            .grow(1.)
            .child(bar)
            .child(stage.child(image))
            .child(footer)
    }
}
