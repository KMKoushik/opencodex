use super::*;
use chrono::{Datelike, Local, Months, NaiveDate, NaiveTime};

pub(super) fn parse(text: &str) -> Option<NaiveDate> {
    let day = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
    (day.year() > 0 && day.to_string() == text).then_some(day)
}
pub(super) fn time(text: &str) -> Option<NaiveTime> {
    let clock = NaiveTime::parse_from_str(text, "%H:%M").ok()?;
    (clock.format("%H:%M").to_string() == text).then_some(clock)
}

impl Form {
    pub(super) fn date_input(&self, i: usize, input: El, t: Theme, scope: Scope) -> El {
        let field = &self.fields[i];
        let date = field.input.text.split('T').next().and_then(parse);
        let mut out = col().w_full().gap(6.).child(
            row().w_full().center_y().child(input.w(0.).grow(1.)).child(
                t.icon("calendar", "Choose date", &glyph::Calendar03)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        let Some(f) = scope.get_mut(s).form.as_mut() else {
                            return;
                        };
                        if f.calendar.take().is_none() {
                            f.calendar = Some(date.unwrap_or_else(|| Local::now().date_naive()));
                            tx.focus_when_shown_in(f.key(), "calendar-grid", true)
                        } else {
                            tx.focus_when_shown_in(f.key(), format!("answer-{i}"), false)
                        }
                    }),
            ),
        );
        let Some(cursor) = self.calendar else {
            return out;
        };
        let first = cursor.with_day(1).unwrap();
        let offset = first.weekday().num_days_from_monday();
        let mut days = col()
            .w_full()
            .max_w(280.)
            .key("calendar-grid")
            .focusable(true)
            .role("grid")
            .label("Choose date")
            .padding(6.)
            .radius(10.)
            .fill(t.elevated)
            .border(1., t.border)
            .on_key_preview(move |s: &mut State, e, tx| {
                let Some(f) = scope.get_mut(s).form.as_mut() else {
                    return false;
                };
                let Some(day) = f.calendar else { return false };
                let step = match e.key {
                    Key::Enter if tx.focused() != Some("calendar-grid") => return false,
                    Key::Left => -1,
                    Key::Right => 1,
                    Key::Up => -7,
                    Key::Down => 7,
                    Key::Enter | Key::Escape => {
                        f.finish_date(i, (e.key == Key::Enter).then_some(day), tx);
                        return true;
                    }
                    _ => return false,
                };
                if let Some(d) = day.checked_add_signed(chrono::Duration::days(step))
                    && (1..=9999).contains(&d.year())
                {
                    f.calendar = Some(d);
                    tx.focus_when_shown_in(f.key(), "calendar-grid", true)
                }
                true
            });
        let month = |next: bool| {
            let day = if next {
                cursor.checked_add_months(Months::new(1))
            } else {
                cursor.checked_sub_months(Months::new(1))
            }
            .filter(|d| (1..=9999).contains(&d.year()));
            let (key, help, icon) = if next {
                ("next-month", "Next month", &glyph::ArrowRight01)
            } else {
                ("prev-month", "Previous month", &glyph::ArrowLeft01)
            };
            t.icon(key, help, icon)
                .disabled(day.is_none())
                .on_press(move |s: &mut State| {
                    if let Some(f) = scope.get_mut(s).form.as_mut() {
                        f.calendar = day
                    }
                })
        };
        days = days.child(
            row()
                .w_full()
                .center_y()
                .child(month(false))
                .child(spacer())
                .child(label(&cursor.format("%B %Y").to_string(), 13., 500., t.ink))
                .child(spacer())
                .child(month(true)),
        );
        let mut week = row().w_full();
        for name in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] {
            week = week.child(
                el().w(0.)
                    .grow(1.)
                    .h(23.)
                    .center()
                    .child(label(name, 11., 400., t.muted)),
            )
        }
        days = days.child(week);
        let length = first
            .checked_add_months(Months::new(1))
            .unwrap()
            .signed_duration_since(first)
            .num_days() as u32;
        for week in 0..(offset + length).div_ceil(7) {
            let mut line = row().w_full();
            for weekday in 0..7 {
                let number = (week * 7 + weekday + 1).saturating_sub(offset);
                let Some(day) = first.with_day(number) else {
                    line = line.child(el().w(0.).grow(1.));
                    continue;
                };
                let selected = day == cursor;
                let mut button = t
                    .button(&format!("day-{number}"), &day.to_string())
                    .w(0.)
                    .grow(1.)
                    .h(28.)
                    .px(0.)
                    .center()
                    .child(label(
                        &number.to_string(),
                        12.,
                        500.,
                        if selected { t.surface } else { t.ink },
                    ))
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        if let Some(f) = scope.get_mut(s).form.as_mut() {
                            f.finish_date(i, Some(day), tx)
                        }
                    });
                if selected {
                    button = button.fill(t.ink).hover_fill(t.ink)
                } else if date == Some(day) {
                    button = button.fill(t.selected)
                }
                line = line.child(button)
            }
            days = days.child(line)
        }
        out = out.child(days);
        out
    }
    fn finish_date(&mut self, i: usize, day: Option<NaiveDate>, tx: &mut Tx) {
        self.calendar = None;
        if let Some(day) = day
            && let Some(f) = self.fields.get_mut(i)
        {
            let with_time = f.spec["format"] == "date-time";
            let mut value = day.to_string();
            if with_time {
                let clock = f
                    .input
                    .text
                    .split_once('T')
                    .and_then(|(_, v)| time(v))
                    .unwrap_or_default();
                value.push_str(&clock.format("T%H:%M").to_string())
            }
            f.input = TextEdit::new(value);
            if with_time {
                f.input.set_selection(11, 16)
            }
            f.update();
            self.error = None;
        }
        tx.focus_when_shown_in(self.key(), format!("answer-{i}"), false)
    }
}
