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
                            patch.row(t, i, &path)
                        },
                    )),
            )
    }
    pub fn parse(body: &Value) -> Result<Self> {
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
                if !rows.is_empty() || old > 1 || new > 1 {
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
        Ok(Self {
            lines: rows,
            single: matches!(body["status"].as_str(), Some("added" | "deleted")),
            plus,
            minus,
        })
    }
    fn row(&self, t: Theme, idx: usize, path: &str) -> El {
        let mut out = row().w_full().min_h(20.).gap(6.);
        let line = &self.lines[idx];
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
        for no in [line.old, line.new] {
            if self.single && no.is_none() {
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
}
