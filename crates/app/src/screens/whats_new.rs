//! "What's new": the release notes after an update (`crate::whats_new`), in a panel over the
//! page. The text is wrapped to the panel word by word (bold runs measured in bold; a word wider
//! than a line is broken across lines), so nothing is cut off; when it is taller than the panel,
//! Up / Down, the wheel and the pointer's edges scroll it, a bar shows where, and the edges fade.
//! OK or BACK closes it.

use crate::host::YtHost;
use crate::ui;
use plx_machine::machine::{Canon, Cx, Edge, Effects, EntryId, FocusKey, Fx, GroupId, Handled, InputEvent, InputKind, Key, LogicalState, Machine, NavOp, ScreenEvent};
use plx_ui::frame::Budget;
use plx_ui::screen::{At, Dir, DrawFrame, Focusable, GroupSpec, Placed, RenderStrategy, Screen, Step};
use plx_ui::Rect;
use std::borrow::Cow;
use std::ffi::CString;

/// The panel: this wide, as tall as its text needs up to [`MAX_H`], centred on the screen.
const PANEL_X: f32 = 210.0;
const PANEL_W: f32 = 1500.0;
const MAX_H: f32 = 940.0;
const PAD: f32 = 60.0;
const TEXT_X: f32 = PANEL_X + PAD;
const TEXT_W: f32 = PANEL_W - 2.0 * PAD - 24.0; // room for the scroll bar
/// From the panel's top to the text, and from the text to the panel's bottom (the hint).
const HEAD_H: f32 = 168.0;
const FOOT_H: f32 = 110.0;
/// The most text shown at once.
const MAX_BODY: f32 = MAX_H - HEAD_H - FOOT_H;
const SIZE: i32 = 27;
const LINE_H: f32 = 40.0;
/// Space before a bullet or paragraph, and before a version's heading.
const PARA_GAP: f32 = 14.0;
const HEAD_GAP: f32 = 30.0;
const BULLET_INDENT: f32 = 36.0;
/// Lines moved by one key press / one wheel notch.
const KEY_LINES: usize = 3;
const WHEEL_LINES: usize = 2;

/// One laid-out line: where it sits (from the top of the text) and its runs of (text, bold).
struct Line {
    y: f32,
    x: f32,
    bullet: bool,
    heading: bool,
    runs: Vec<(String, bool)>,
}

struct State;
impl LogicalState for State {
    fn write(&self, c: &mut Canon) {
        c.u32(45);
    }
    fn probe(&self, out: &mut String) {
        out.push_str("whats_new");
    }
}

pub struct WhatsNewScreen {
    entry: EntryId,
    /// The laid-out text and the notes generation it was made from.
    lines: Option<(u32, Vec<Line>)>,
    /// First line shown.
    first: usize,
    /// The versions the notes cover (newest first), for the title.
    versions: Vec<String>,
}

impl WhatsNewScreen {
    pub fn new(entry: EntryId) -> Self {
        WhatsNewScreen { entry, lines: None, first: 0, versions: Vec::new() }
    }

    /// The first line from which the rest fits in the body (the most it scrolls).
    fn max_first(&self) -> usize {
        let Some((_, lines)) = &self.lines else { return 0 };
        let Some(last) = lines.last() else { return 0 };
        let end = last.y + LINE_H;
        lines.iter().position(|l| end - l.y <= MAX_BODY).unwrap_or(0)
    }

    fn scroll(&mut self, down: bool, n: usize, fx: &mut Effects<'_, YtHost>) {
        self.first = if down { (self.first + n).min(self.max_first()) } else { self.first.saturating_sub(n) };
        fx.invalidate(plx_machine::present::Provenance::Input);
    }

    fn layout(&mut self, m: &dyn plx_machine::machine::Measure) {
        let gen = crate::whats_new::generation();
        if self.lines.as_ref().is_some_and(|(g, _)| *g == gen) {
            return;
        }
        let notes = crate::whats_new::notes();
        self.versions = notes.iter().map(|(v, _)| v.clone()).collect();
        let several = notes.len() > 1;
        let mut lines = Vec::new();
        let mut y = 0.0;
        for (i, (version, md)) in notes.iter().enumerate() {
            if several {
                // Each version under its own heading.
                if i > 0 {
                    y += HEAD_GAP;
                }
                let head = crate::i18n::tr("Version {}").replace("{}", version);
                lines.push(Line { y, x: 0.0, bullet: false, heading: true, runs: vec![(head, true)] });
                y += LINE_H + 4.0;
            }
            for (j, para) in crate::whats_new::parse(md).into_iter().enumerate() {
                if j > 0 || several {
                    y += PARA_GAP;
                }
                let indent = if para.bullet { BULLET_INDENT } else { 0.0 };
                let runs = if para.heading { para.runs.into_iter().map(|(t, _)| (t, true)).collect() } else { para.runs };
                for (k, l) in wrap_runs(m, &runs, TEXT_W - indent, SIZE).into_iter().enumerate() {
                    lines.push(Line { y, x: indent, bullet: para.bullet && k == 0, heading: false, runs: l });
                    y += LINE_H;
                }
            }
        }
        if lines.is_empty() {
            lines.push(Line { y: 0.0, x: 0.0, bullet: false, heading: false, runs: vec![(crate::i18n::tr("No release notes for this version").to_string(), false)] });
        }
        self.lines = Some((gen, lines));
        self.first = self.first.min(self.max_first());
    }
}

fn width(m: &dyn plx_machine::machine::Measure, s: &str, bold: bool) -> f32 {
    CString::new(s).map_or(0.0, |c| m.width(&c, SIZE, bold))
}

/// Runs of (text, bold) wrapped to `w` px: whole words where they fit, a word wider than a line
/// broken where it must. Spaces at the start and end of a line are dropped.
fn wrap_runs(m: &dyn plx_machine::machine::Measure, runs: &[(String, bool)], w: f32, size: i32) -> Vec<Vec<(String, bool)>> {
    fn push(line: &mut Vec<(String, bool)>, word: &str, bold: bool) {
        match line.last_mut() {
            Some((t, b)) if *b == bold => t.push_str(word),
            _ => line.push((word.to_string(), bold)),
        }
    }
    let mut out: Vec<Vec<(String, bool)>> = Vec::new();
    let mut line: Vec<(String, bool)> = Vec::new();
    let mut used = 0.0; // the line's width, with the space after its last word
    for (t, bold) in runs {
        let bold = *bold;
        for word in t.split_inclusive(' ') {
            let mut word = if line.is_empty() { word.trim_start() } else { word };
            if word.is_empty() {
                continue;
            }
            if !line.is_empty() && used + width(m, word.trim_end(), bold) > w {
                out.push(std::mem::take(&mut line));
                used = 0.0;
                word = word.trim_start();
                if word.is_empty() {
                    continue;
                }
            }
            // A word wider than a whole line (a long link): as much as fits on each line.
            while line.is_empty() && width(m, word.trim_end(), bold) > w {
                let n = ui::fit_prefix(m, word, w, size, bold).max(word.chars().next().map_or(1, char::len_utf8));
                out.push(vec![(word[..n].to_string(), bold)]);
                word = &word[n..];
            }
            // A space alone (between a bold run and the next) is kept inside a line.
            if word.is_empty() || (line.is_empty() && word.trim().is_empty()) {
                continue;
            }
            push(&mut line, word, bold);
            used += width(m, word, bold);
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    for l in &mut out {
        if let Some((t, _)) = l.last_mut() {
            let n = t.trim_end().len();
            t.truncate(n);
        }
    }
    out
}

impl Machine<YtHost> for WhatsNewScreen {
    type Ev = ScreenEvent<YtHost>;
    fn step(&mut self, ev: &Self::Ev, _cx: &Cx<'_, YtHost>, fx: &mut Effects<'_, YtHost>) -> Handled {
        match ev {
            ScreenEvent::Input(InputEvent { kind: InputKind::Key { key: k @ (Key::Up | Key::Down), edge: Edge::Down | Edge::Repeat, .. }, .. }) => {
                self.scroll(*k == Key::Down, KEY_LINES, fx);
                Handled::Yes
            }
            ScreenEvent::Input(InputEvent { kind: InputKind::Wheel { dy }, .. }) => {
                self.scroll(*dy < 0.0, WHEEL_LINES, fx);
                Handled::Yes
            }
            // OK (on its release, so it doesn't reach the page under) closes it.
            ScreenEvent::Input(InputEvent { kind: InputKind::Key { key: Key::Ok, edge, .. }, .. }) => {
                if *edge == Edge::Up {
                    fx.push(Fx::Nav(NavOp::Pop));
                }
                Handled::Yes
            }
            ScreenEvent::Input(InputEvent { kind: InputKind::Click { .. }, .. }) => {
                fx.push(Fx::Nav(NavOp::Pop));
                Handled::Yes
            }
            // Left / Right: nothing under the window moves.
            ScreenEvent::Input(InputEvent { kind: InputKind::Key { key: Key::Left | Key::Right, .. }, .. }) => Handled::Yes,
            ScreenEvent::Input(_) => Handled::No,
            _ => Handled::Yes,
        }
    }
}

impl Focusable<YtHost> for WhatsNewScreen {
    fn groups(&self, _cx: &Cx<'_, YtHost>, _out: &mut Vec<GroupSpec>) {}
    fn group_of(&self, _key: &u32, _cx: &Cx<'_, YtHost>) -> Option<GroupId> {
        None
    }
    fn neighbour(&self, _key: FocusKey<u32>, _dir: Dir, _cx: &Cx<'_, YtHost>) -> Step<u32> {
        Step::Edge
    }
    fn place(&self, _key: &u32, _cx: &Cx<'_, YtHost>, _at: At) -> Option<Placed> {
        None
    }
    fn reconcile(&self, want: FocusKey<u32>, _cx: &Cx<'_, YtHost>) -> FocusKey<u32> {
        want
    }
    fn seat(&self, _g: GroupId, _from: Placed, _cx: &Cx<'_, YtHost>) -> FocusKey<u32> {
        FocusKey { entry: self.entry, elem: 0 }
    }
}

impl Screen<YtHost> for WhatsNewScreen {
    fn name(&self) -> &'static str {
        "whats_new"
    }
    fn state(&self) -> &dyn LogicalState {
        &State
    }
    fn crumb(&self, _cx: &Cx<'_, YtHost>) -> Option<Cow<'_, str>> {
        None
    }
    fn prepare(&mut self, _b: &mut Budget, _cx: &Cx<'_, YtHost>) {}
    fn draw(&mut self, f: &mut DrawFrame<'_, '_, YtHost>) {
        let p = f.painter;
        let m = f.measure;
        self.layout(m);
        let Some((_, lines)) = &self.lines else { return };
        let total = lines.last().map_or(LINE_H, |l| l.y + LINE_H);
        let room = total.min(MAX_BODY);
        let panel = Rect::new(PANEL_X, ((1080.0 - (HEAD_H + room + FOOT_H)) / 2.0).round(), PANEL_W, HEAD_H + room + FOOT_H);
        let body_top = panel.y + HEAD_H;
        let bg = [0.11, 0.11, 0.12];
        ui::fill(p, Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, [0.0, 0.0, 0.0, 0.7]);
        ui::fill(p, panel, 24.0, [bg[0], bg[1], bg[2], 1.0]);
        ui::text(p, "What's new", TEXT_X, panel.y + 48.0, 44, ui::WHITE, ui::ALIGN_LEFT, true);
        // The versions it covers: "0.2.97" or "0.2.95 – 0.2.97".
        let span = match (self.versions.last(), self.versions.first()) {
            (Some(old), Some(new)) if old != new => format!("ytnative {old} \u{2013} {new}"),
            (_, Some(v)) => format!("ytnative {v}"),
            _ => String::new(),
        };
        ui::text_raw(p, &span, TEXT_X, panel.y + 104.0, 26, ui::DIM, ui::ALIGN_LEFT, false);
        let first = self.first.min(lines.len().saturating_sub(1));
        let top = lines[first].y;
        for l in lines.iter().skip(first).take_while(|l| l.y - top + LINE_H <= room + 0.5) {
            let y = body_top + l.y - top;
            if l.bullet {
                ui::text_raw(p, "\u{2022}", TEXT_X + 8.0, y, SIZE, ui::accent(), ui::ALIGN_LEFT, true);
            }
            let mut x = TEXT_X + l.x;
            for (t, bold) in &l.runs {
                let col = if l.heading { ui::accent() } else { ui::WHITE };
                ui::text_raw(p, t, x, y, SIZE, col, ui::ALIGN_LEFT, *bold || l.heading);
                x += width(m, t, *bold || l.heading);
            }
        }
        let max = self.max_first();
        if max > 0 {
            // The scroll bar, and a fade where more text is above or below.
            let track = Rect::new(panel.x + panel.w - PAD + 8.0, body_top, 6.0, room);
            ui::fill(p, track, 3.0, [1.0, 1.0, 1.0, 0.12]);
            let h = (track.h * room / total).clamp(40.0, track.h);
            let y = track.y + (track.h - h) * (first as f32 / max as f32);
            ui::fill(p, Rect::new(track.x, y, track.w, h), 3.0, ui::WHITE);
            if first > 0 {
                p.rect(Rect::new(panel.x, body_top - 6.0, panel.w - PAD, 36.0), 0.0, [bg[0], bg[1], bg[2], 1.0], [bg[0], bg[1], bg[2], 0.0], 0.0);
            }
            if first < max {
                p.rect(Rect::new(panel.x, body_top + room - 40.0, panel.w - PAD, 44.0), 0.0, [bg[0], bg[1], bg[2], 0.0], [bg[0], bg[1], bg[2], 1.0], 0.0);
            }
        }
        let hint = if max > 0 { "Up / Down scrolls. OK or BACK closes." } else { "OK or BACK closes." };
        ui::text(p, hint, TEXT_X, panel.y + panel.h - 62.0, 24, ui::FAINT, ui::ALIGN_LEFT, false);
    }
    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    /// 10 px a character, 12 in bold.
    struct Fixed;
    impl plx_machine::machine::Measure for Fixed {
        fn width(&self, s: &CStr, _sz: i32, bold: bool) -> f32 {
            s.to_str().unwrap().chars().count() as f32 * if bold { 12.0 } else { 10.0 }
        }
        fn cap_h(&self, _sz: i32) -> f32 {
            20.0
        }
        fn line_h(&self, _sz: i32) -> f32 {
            30.0
        }
    }

    fn text(l: &[(String, bool)]) -> String {
        l.iter().map(|r| r.0.as_str()).collect()
    }

    #[test]
    fn wraps_without_losing_or_cutting_text() {
        let runs = vec![("Fixed: it stopped.".to_string(), true), (" YouTube now cuts off the streams".to_string(), false)];
        let lines = wrap_runs(&Fixed, &runs, 300.0, SIZE);
        // The space after the bold run is kept, every line fits, no words are lost.
        assert_eq!(lines.iter().map(|l| text(l)).collect::<Vec<_>>().join(" "), "Fixed: it stopped. YouTube now cuts off the streams");
        for l in &lines {
            let w: f32 = l.iter().map(|(t, b)| t.chars().count() as f32 * if *b { 12.0 } else { 10.0 }).sum();
            assert!(w <= 300.0, "{:?} is {w} px", text(l));
        }
        assert_eq!(lines[0], vec![("Fixed: it stopped.".to_string(), true), (" YouTube".to_string(), false)]);
    }

    #[test]
    fn breaks_a_word_wider_than_the_line() {
        let long = "https://github.com/danzig666/ytnative/releases/tag/v0.2.95";
        let lines = wrap_runs(&Fixed, &[(format!("see {long} now"), false)], 200.0, SIZE);
        assert!(lines.len() >= 3);
        assert_eq!(lines.iter().map(|l| text(l)).collect::<String>().replace(' ', ""), format!("see{long}now"));
        for l in &lines {
            assert!(text(l).chars().count() <= 20, "{:?}", text(l));
        }
    }
}
