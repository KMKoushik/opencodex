use super::*;

struct Line {
    old: Option<usize>,
    new: Option<usize>,
    text: String,
}
impl Line {
    fn header(&self) -> bool {
        self.old.is_none() && self.new.is_none()
    }
    fn context(&self) -> bool {
        self.old.is_some() && self.new.is_some()
    }
}
pub struct Patch {
    lines: Vec<Line>,
    pairs: Vec<(Option<usize>, Option<usize>)>,
    single: bool,
    plus: usize,
    minus: usize,
}
impl Patch {
    /// A tool result is a historical patch, never the current working tree.
    pub fn inline(self: &Arc<Self>, key: String, path: String, t: Theme) -> El {
        let patch = self.clone();
        let title = row()
            .w_full()
            .h(26.)
            .px(8.)
            .gap(6.)
            .center_y()
            .child(label(&path, 12., 500., t.ink).shrink())
            .child(spacer())
            .child(label(&format!("+{}", self.plus), 11., 500., t.success))
            .child(label(&format!("−{}", self.minus), 11., 500., t.error));
        col()
            .w_full()
            .radius(8.)
            .border(1., t.border)
            .child(title)
            .child(
                col()
                    .w_full()
                    .h((self.lines.len() as f32 * 20.).clamp(20., 220.))
                    .key(key.clone())
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(col().w_full().growth(Default::default()).virtual_rows(
                        self.lines.len(),
                        20.,
                        move |_: &State, i| format!("{key}-{i}").into(),
                        move |_: &State, i| {
                            if patch.lines[i].header() {
                                return label(&patch.lines[i].text, 11., 400., t.muted)
                                    .w_full()
                                    .h(20.)
                                    .px(8.)
                                    .fill(t.hover);
                            }
                            patch.row(t, i, false, &path)
                        },
                    )),
            )
    }
    pub fn parse(body: &Value, full: bool) -> Result<Self> {
        let src = body["patch"]
            .as_str()
            .ok_or("No patch available for this file.")?;
        let mut rows = vec![];
        let mut plus = 0;
        let mut minus = 0;
        let mut pos = None;
        for line in lines(src)? {
            if let Some(range) = line.strip_prefix("@@ -") {
                let mut parts = range.split_whitespace();
                let number = |v: Option<&str>| {
                    v?.trim_start_matches('+')
                        .split(',')
                        .next()?
                        .parse::<usize>()
                        .ok()
                };
                let (Some(old), Some(new)) = (number(parts.next()), number(parts.next())) else {
                    return Err("Invalid diff coordinates.".into());
                };
                if !full && (!rows.is_empty() || old > 1 || new > 1) {
                    rows.push(Line {
                        old: None,
                        new: None,
                        text: line,
                    })
                }
                pos = Some((old, new));
                continue;
            }
            let Some((a, b)) = &mut pos else { continue };
            let (old, new) = match line.as_bytes().first() {
                Some(b'+') => {
                    plus += 1;
                    (None, Some(*b))
                }
                Some(b'-') => {
                    minus += 1;
                    (Some(*a), None)
                }
                Some(b' ') => (Some(*a), Some(*b)),
                _ => continue,
            };
            *a += usize::from(old.is_some());
            *b += usize::from(new.is_some());
            rows.push(Line {
                old,
                new,
                text: line[1..].into(),
            })
        }
        let mut pairs = vec![];
        let mut i = 0;
        while i < rows.len() {
            if rows[i].header() || rows[i].context() {
                pairs.push((Some(i), Some(i)));
                i += 1;
                continue;
            }
            let start = i;
            while i < rows.len() && rows[i].old.is_some() && rows[i].new.is_none() {
                i += 1
            }
            let middle = i;
            while i < rows.len() && rows[i].old.is_none() && rows[i].new.is_some() {
                i += 1
            }
            for k in 0..(middle - start).max(i - middle) {
                pairs.push((
                    (start + k < middle).then_some(start + k),
                    (middle + k < i).then_some(middle + k),
                ))
            }
        }
        Ok(Self {
            lines: rows,
            pairs,
            single: matches!(body["status"].as_str(), Some("added" | "deleted")),
            plus,
            minus,
        })
    }
    fn cell(&self, t: Theme, idx: Option<usize>, right: Option<bool>, path: &str) -> El {
        let mut out = row().w(0.).grow(1.).min_h(20.).gap(6.);
        let Some(idx) = idx else {
            return out.fill(t.under);
        };
        let line = &self.lines[idx];
        if line.header() {
            return t
                .button("expand-context", "Expand unchanged lines")
                .w_full()
                .h(20.)
                .fill(t.hover)
                .child(label(&line.text, 11., 400., t.muted).grow(1.))
                .on_press(State::expand_diff);
        }
        let color = if line.context() {
            t.muted
        } else if line.old.is_some() {
            t.error
        } else {
            t.success
        };
        if !line.context() {
            out = out.fill(color.alpha(0.14))
        }
        out = out.child(
            el().w(3.)
                .h_full()
                .fill(if line.context() { t.hover } else { color }),
        );
        for (is_right, no) in [(false, line.old), (true, line.new)] {
            if right.is_some_and(|r| r != is_right) || self.single && no.is_none() {
                continue;
            }
            out = out.child(
                label(
                    &no.map(|n| n.to_string()).unwrap_or_default(),
                    11.,
                    400.,
                    color,
                )
                .w(24.)
                .pt(3.),
            )
        }
        out.child(preview::code_line(path, &line.text, t))
    }
    fn row(&self, t: Theme, i: usize, split: bool, path: &str) -> El {
        let mut strip = row().w_full().min_h(20.);
        if split {
            let (a, b) = self.pairs[i];
            if a.is_some_and(|a| self.lines[a].header()) {
                return self.cell(t, a, None, path);
            }
            strip = strip
                .child(self.cell(t, a, Some(false), path))
                .child(el().w(1.).h_full().fill(t.border))
                .child(self.cell(t, b, Some(true), path))
        } else {
            strip = strip.child(self.cell(t, Some(i), None, path))
        }
        strip
    }
    pub fn view(&self, s: &State, t: Theme, path: &str) -> El {
        let split = s.prefs.diff_split && !self.single;
        let count = if split {
            self.pairs.len()
        } else {
            self.lines.len()
        };
        let mut bar = row()
            .w_full()
            .h(40.)
            .center_y()
            .px(12.)
            .gap(6.)
            .fill(t.hover)
            .child(symbol(&glyph::FileEdit, 15., t.secondary))
            .child(label(path, 12.5, 500., t.ink).w(0.).grow(1.));
        if self.plus > 0 {
            bar = bar.child(label(&format!("+{}", self.plus), 12., 500., t.success))
        }
        if self.minus > 0 {
            bar = bar.child(label(&format!("−{}", self.minus), 12., 500., t.error))
        }
        if !self.single {
            bar = bar.child(
                t.button("context-diff", "Toggle unchanged lines")
                    .h(25.)
                    .child(label(
                        if s.panel.files.full {
                            "Collapse"
                        } else {
                            "Expand"
                        },
                        11.,
                        500.,
                        t.secondary,
                    ))
                    .on_press(State::expand_diff),
            )
        }
        let mut out = col().w_full().h(0.).grow(1.).child(bar);
        if count == 0 {
            return out
                .child(label("No text changes to display.", 13., 400., t.muted).padding(14.));
        }
        out = out.child(preview::list_view(s, count, move |s, i| {
            let (Some(Document::Diff(patch)), Some(page)) = (s.document(), &s.panel.page) else {
                return col();
            };
            patch.row(t, i, split, page.title())
        }));
        out
    }
}
impl State {
    fn expand_diff(&mut self) {
        self.panel.files.full = !self.panel.files.full;
        self.load_document()
    }
}
