//! A text area: many lines, wrapped, with a caret, a selection (mouse and Shift), undo, and its own scrolling. Text is kept
//! as DirectWrite counts it (UTF-16), so every caret place is one its layout knows.

use super::anim::{Ease, t};
use super::gfx::{self, Font, Gfx, Matrix3x2, Rect, Text, rgb};
use super::panel::{self, Painter, Scroll};
use windows::Win32::Graphics::{
    Direct2D::{Common::D2D_RECT_F, *},
    DirectWrite::*,
};

/// The most a note holds, in UTF-16 units: past it, laying it out on every key would be felt.
pub const MAX: usize = 50_000;
const UNDOS: usize = 100;
/// Typing without a pause longer than this is undone as one.
const RUN_MS: f64 = 1000.0;
const NL: u16 = b'\n' as u16;

/// What a key did.
#[derive(Debug, PartialEq)]
pub enum Did {
    Nothing,
    Changed,
    Copy(String),
    Cut(String),
}

pub struct Editor {
    text: Vec<u16>,
    caret: usize,
    anchor: usize,
    /// The column Up and Down keep to.
    goal: Option<f32>,
    layout: Text,
    placeholder: Text,
    font: Font,
    /// The text's inset from its area.
    pad: f32,
    /// On a surface of its own, with a scroll bar (a page); else straight on what is there (the Notes square).
    page: bool,
    pub scroll: Scroll,
    /// When the caret last became solid.
    pub epoch: f64,
    undo: Vec<(Vec<u16>, usize)>,
    redo: Vec<(Vec<u16>, usize)>,
    /// When the last character was typed, if nothing else happened since.
    typed: Option<f64>,
    /// The last press, for a double-click.
    pressed: (f64, usize),
    dwrite: IDWriteFactory6,
}

fn word(u: u16) -> bool {
    char::from_u32(u.into()).is_none_or(|c| c.is_alphanumeric() || c == '_')
}

impl Editor {
    /// Text `size` high on lines `line` apart.
    pub fn new(gfx: &Gfx, placeholder: &str, (size, line): (f32, f32), pad: f32, page: bool) -> windows::core::Result<Editor> {
        let dw = &gfx.dwrite;
        let font = Font::new(dw, size, 400.0, line, false, 0.0)?;
        Ok(Editor {
            text: vec![], caret: 0, anchor: 0, goal: None,
            layout: font.layout(dw, "")?, placeholder: font.layout(dw, placeholder)?, font, pad, page,
            scroll: Scroll::new(), epoch: 0.0, undo: vec![], redo: vec![], typed: None, pressed: (f64::MIN, 0),
            dwrite: dw.clone(),
        })
    }

    /// Shows `text` in `area`, from its top, the caret at its end.
    pub fn open(&mut self, text: &str, area: Rect, now: f64) {
        self.text = text.encode_utf16().collect();
        let at = self.text.len();
        (self.caret, self.anchor, self.goal, self.typed, self.epoch) = (at, at, None, None, now);
        self.undo.clear();
        self.redo.clear();
        self.relayout(area);
        self.scroll.0.snap(0.0);
    }

    /// Drops undo and redo: a closed page holds no old copies of its text.
    pub fn forget_history(&mut self) {
        (self.undo, self.redo, self.typed) = (vec![], vec![], None);
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// There is more than `area` shows.
    pub fn overflows(&self, area: Rect) -> bool {
        self.total() > area.h
    }

    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.text)
    }

    fn relayout(&mut self, area: Rect) {
        if let Ok(layout) = self.font.layout(&self.dwrite, &self.text()) {
            unsafe {
                let _ = layout.layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                let _ = layout.layout.SetMaxWidth(area.w - 2.0 * self.pad - if self.page { 6.0 } else { 0.0 });
            }
            self.layout = layout;
        }
    }

    // ---------------------------------------------------------------- places

    /// The caret's place before unit `i`, in the text's own coordinates.
    fn place(&self, i: usize) -> (f32, f32) {
        let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        // SAFETY: a live layout and outputs of this call.
        let _ = unsafe { self.layout.layout.HitTestTextPosition(i as u32, false, &mut x, &mut y, &mut m) };
        (x, y)
    }

    fn index_at(&self, x: f32, y: f32) -> usize {
        let (mut trailing, mut inside, mut m) = (Default::default(), Default::default(), DWRITE_HIT_TEST_METRICS::default());
        // SAFETY: as above.
        if unsafe { self.layout.layout.HitTestPoint(x, y, &mut trailing, &mut inside, &mut m) }.is_err() {
            return self.caret;
        }
        let at = m.textPosition as usize;
        // Past a line's end is before its break, not on the next line.
        let after = trailing.as_bool() && self.text.get(at).is_some_and(|u| *u != NL);
        (at + if after { m.length as usize } else { 0 }).min(self.text.len())
    }

    /// The next caret place from `i` (or the one before): over a whole visible character.
    fn step(&self, i: usize, forward: bool) -> usize {
        let mut n = 0;
        // SAFETY: the second call gets a buffer of the count the first reported.
        let clusters = unsafe {
            let _ = self.layout.layout.GetClusterMetrics(None, &mut n);
            let mut c = vec![DWRITE_CLUSTER_METRICS::default(); n as usize];
            let _ = self.layout.layout.GetClusterMetrics(Some(&mut c), &mut n);
            c
        };
        let ends = clusters.iter().scan(0, |at, c| { *at += c.length as usize; Some(*at) });
        if forward { ends.into_iter().find(|&e| e > i).unwrap_or(self.text.len()) } else { std::iter::once(0).chain(ends).take_while(|&e| e < i).last().unwrap_or(0) }
    }

    fn step_word(&self, mut i: usize, forward: bool) -> usize {
        let at = |i: usize| if forward { self.text.get(i) } else { i.checked_sub(1).and_then(|j| self.text.get(j)) }.copied();
        let go = |i: usize| if forward { i + 1 } else { i - 1 };
        // Back: over the gap, then the word. On: over the word, then the gap.
        for over in [forward, !forward] {
            while at(i).is_some_and(|u| word(u) == over) {
                i = go(i);
            }
        }
        i
    }

    fn selection(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    fn selected(&self) -> Option<String> {
        let s = self.selection();
        (!s.is_empty()).then(|| String::from_utf16_lossy(&self.text[s]))
    }

    fn move_to(&mut self, i: usize, keep: bool) {
        self.caret = i;
        if !keep {
            self.anchor = i;
        }
        (self.goal, self.typed) = (None, None);
    }

    // ---------------------------------------------------------------- scrolling

    fn total(&self) -> f32 {
        self.place(self.text.len()).1 + self.font.line + 2.0 * self.pad
    }

    /// Where the text should be scrolled to for the caret to be seen.
    fn wanted(&self, area: Rect) -> f32 {
        let y = self.place(self.caret).1;
        let s = self.scroll.0.target();
        let s = if y < s { y } else if y + self.font.line + 2.0 * self.pad > s + area.h { y + self.font.line + 2.0 * self.pad - area.h } else { s };
        s.clamp(0.0, Scroll::max(area, self.total()))
    }

    fn follow(&mut self, area: Rect, now: f64) {
        self.epoch = now;
        let to = self.wanted(area);
        self.scroll.0.set(to, t(120.0, Ease::EaseOut), now);
    }

    pub fn wheel(&mut self, delta: i16, area: Rect, now: f64) {
        self.scroll.wheel(delta, area, self.total(), now);
    }
    pub fn bar_grab(&mut self, area: Rect, x: f32, y: f32, now: f64) -> bool {
        self.scroll.grab(area, self.total(), x, y, now)
    }
    pub fn bar_drag(&mut self, area: Rect, y: f32) {
        self.scroll.drag(area, self.total(), y);
    }

    // ---------------------------------------------------------------- changes

    /// Puts `new` in the selection's place; false if there is no room for it.
    fn replace(&mut self, new: &[u16], typing: bool, area: Rect, now: f64) -> bool {
        let s = self.selection();
        if self.text.len() - s.len() + new.len() > MAX {
            return false;
        }
        if !(typing && self.typed.is_some_and(|at| now - at < RUN_MS)) {
            if self.undo.len() == UNDOS {
                self.undo.remove(0);
            }
            self.undo.push((self.text.clone(), self.caret));
        }
        self.redo.clear();
        self.text.splice(s.clone(), new.iter().copied());
        self.move_to(s.start + new.len(), false);
        self.typed = typing.then_some(now);
        self.relayout(area);
        self.follow(area, now);
        true
    }

    /// A typed character; false if the note is full.
    pub fn type_char(&mut self, c: char, area: Rect, now: f64) -> bool {
        self.replace(c.encode_utf16(&mut [0; 2]), true, area, now)
    }

    /// Pasted text; false if there is no room for all of it (nothing is put in then).
    pub fn paste(&mut self, text: &str, area: Rect, now: f64) -> bool {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let units: Vec<u16> = text.chars().filter(|c| matches!(c, '\n' | '\t') || !c.is_control()).collect::<String>().encode_utf16().collect();
        self.replace(&units, false, area, now)
    }

    fn back(&mut self, undo: bool, area: Rect, now: f64) -> Did {
        let (from, to) = if undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some((text, caret)) = from.pop() else { return Did::Nothing };
        to.push((std::mem::replace(&mut self.text, text), self.caret));
        self.move_to(caret, false);
        self.relayout(area);
        self.follow(area, now);
        Did::Changed
    }

    pub fn key(&mut self, vk: u16, ctrl: bool, shift: bool, area: Rect, now: f64) -> Did {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let (len, s) = (self.text.len(), self.selection());
        match VIRTUAL_KEY(vk) {
            VK_Z if ctrl && !shift => return self.back(true, area, now),
            VK_Y | VK_Z if ctrl => return self.back(false, area, now),
            VK_C if ctrl => return self.selected().map_or(Did::Nothing, Did::Copy),
            VK_X if ctrl => {
                let Some(cut) = self.selected() else { return Did::Nothing };
                self.replace(&[], false, area, now);
                return Did::Cut(cut);
            }
            VK_BACK | VK_DELETE => {
                if s.is_empty() {
                    let on = vk == VK_DELETE.0;
                    self.anchor = if ctrl { self.step_word(self.caret, on) } else { self.step(self.caret, on) };
                    if self.anchor == self.caret {
                        return Did::Nothing;
                    }
                }
                self.replace(&[], false, area, now);
                return Did::Changed;
            }
            VK_RETURN => return if self.replace(&[NL], false, area, now) { Did::Changed } else { Did::Nothing },
            VK_A if ctrl => {
                self.move_to(0, false);
                self.move_to(len, true);
                // The view stays where it is.
                self.epoch = now;
                return Did::Nothing;
            }
            // An arrow without Shift leaves a selection at its side.
            VK_LEFT if !shift && !s.is_empty() => self.move_to(s.start, false),
            VK_RIGHT if !shift && !s.is_empty() => self.move_to(s.end, false),
            VK_LEFT | VK_RIGHT => {
                let on = vk == VK_RIGHT.0;
                self.move_to(if ctrl { self.step_word(self.caret, on) } else { self.step(self.caret, on) }, shift);
            }
            VK_UP | VK_DOWN => {
                let (x, y) = self.place(self.caret);
                let (goal, y) = (self.goal.unwrap_or(x), y + if vk == VK_UP.0 { -self.font.line } else { self.font.line });
                let last = self.place(len).1;
                self.move_to(if y < 0.0 { 0 } else if y > last { len } else { self.index_at(goal, y + self.font.line / 2.0) }, shift);
                self.goal = Some(goal);
            }
            VK_HOME | VK_END if ctrl => self.move_to(if vk == VK_HOME.0 { 0 } else { len }, shift),
            VK_HOME => self.move_to(self.index_at(0.0, self.place(self.caret).1 + self.font.line / 2.0), shift),
            VK_END => {
                let y = self.place(self.caret).1;
                let end = self.index_at(1e5, y + self.font.line / 2.0);
                // A wrapped line ends before the space it wrapped at: past it is the next line.
                self.move_to(if self.place(end).1 > y { self.step(end, false) } else { end }, shift);
            }
            _ => return Did::Nothing,
        }
        self.follow(area, now);
        Did::Nothing
    }

    // ---------------------------------------------------------------- pointer

    fn under(&self, x: f32, y: f32, area: Rect, now: f64) -> usize {
        self.index_at(x - area.x - self.pad, y - area.y - self.pad + self.scroll.0.get(now))
    }

    pub fn press(&mut self, x: f32, y: f32, shift: bool, area: Rect, now: f64) {
        let i = self.under(x, y, area, now);
        let again = now - self.pressed.0 < 500.0 && self.pressed.1 == i;
        self.pressed = (if again { f64::MIN } else { now }, i);
        self.move_to(i, shift);
        if again {
            // The word under it.
            let start = (0..i).rev().find(|&j| !word(self.text[j])).map_or(0, |j| j + 1);
            let end = (i..self.text.len()).find(|&j| !word(self.text[j])).unwrap_or(self.text.len());
            self.move_to(start, false);
            self.move_to(end, true);
        }
        self.epoch = now;
    }

    pub fn drag(&mut self, x: f32, y: f32, area: Rect, now: f64) {
        let i = self.under(x, y, area, now);
        if i != self.pressed.1 {
            self.pressed.1 = usize::MAX;
            self.move_to(i, true);
            self.follow(area, now);
        }
    }

    // ---------------------------------------------------------------- painting

    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, p: &Painter, area: Rect, m: Matrix3x2, op: f32, accent: [f32; 3], fade: &panel::EdgeFade, ink: u32, focused: bool, now: f64, blink: f64) {
        p.with(m);
        if self.page {
            p.smooth(area, super::card::RADIUS, gfx::color(0.0, 0.0, 0.0, 0.34 * op));
        }
        let (scroll, total) = (self.scroll.0.get(now), self.total());
        p.with(m);
        p.push_clip(area, D2D1_ANTIALIAS_MODE_ALIASED);
        let faded = fade.begin(p, area, scroll, Scroll::max(area, total));
        let (x, y) = (area.x + self.pad, area.y + self.pad - scroll);
        if self.text.is_empty() {
            p.set(rgb(gfx::T3, op));
            self.placeholder.draw(p.dc, p.brush, x, y);
        }
        let s = self.selection();
        if !s.is_empty() {
            let mut n = 0;
            // SAFETY: the second call gets a buffer of the count the first reported.
            let lines = unsafe {
                let _ = self.layout.layout.HitTestTextRange(s.start as u32, s.len() as u32, x, y, None, &mut n);
                let mut lines = vec![DWRITE_HIT_TEST_METRICS::default(); n as usize];
                let _ = self.layout.layout.HitTestTextRange(s.start as u32, s.len() as u32, x, y, Some(&mut lines), &mut n);
                lines
            };
            p.set(panel::mix(accent, 0.35 * op));
            for l in lines {
                // An empty line's break shows as a sliver.
                unsafe { p.dc.FillRectangle(&D2D_RECT_F { left: l.left, top: l.top, right: l.left + l.width.max(4.0), bottom: l.top + self.font.line }, p.brush) };
            }
        }
        p.set(rgb(ink, op));
        self.layout.draw(p.dc, p.brush, x, y);
        if focused && ((now - self.epoch) / blink).floor() as i64 % 2 == 0 {
            let (cx, cy) = self.place(self.caret);
            let cx = (x + cx).round();
            p.set(rgb(gfx::T1, op));
            unsafe { p.dc.FillRectangle(&D2D_RECT_F { left: cx, top: y + cy + 1.0, right: cx + 1.0, bottom: y + cy + self.font.line - 1.0 }, p.brush) };
        }
        fade.end(p, faded);
        p.with(m);
        p.pop_clip();
        if self.page && total > area.h {
            self.scroll.paint_bar(p, Rect::new(area.x, area.y + 6.0, area.w - 4.0, area.h - 12.0), total, m, op, now);
        }
    }
}
