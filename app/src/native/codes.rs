//! The 2FA panel (otp.rs): one row per account with its code and the seconds it has left; a click copies the code (kept
//! out of clipboard history). The box at the top takes a pasted setup key or otpauth link (a bare key asks for a name
//! next); the button beside it reads a setup QR code off the screen. Keys: Up/Down select, Enter copies (or adds what
//! was typed), Esc closes. While open it repaints once a second (`tick`), nothing else.

use super::anim::{Ease, Prop, t};
use super::gfx::{self, Font, Gfx, Matrix3x2, Rect, Text, mul, rgb, translate};
use super::otp::{self, Account, Parsed};
use super::panel::{self, DeleteButton, Empty, HEAD_Y, HeadButton, Painter, Part, ROW_GAP, ROW_H, RowFonts, Scroll, SearchField};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use windows::Win32::Graphics::{
    Direct2D::{Common::*, *},
    DirectWrite::*,
};

pub const ICON_SHIELD: &str = "M12 3.5l7 2.8v5.2c0 4.3-2.9 7.6-7 9c-4.1-1.4-7-4.7-7-9V6.3ZM9 12l2.2 2.2L15.5 10";
pub(super) const ICON_ADD: &str = "M12 6.5v11M6.5 12h11";
const ICON_SCAN: &str = "M4 9V6a2 2 0 0 1 2-2h3M15 4h3a2 2 0 0 1 2 2v3M20 15v3a2 2 0 0 1-2 2h-3M9 20H6a2 2 0 0 1-2-2v-3M7.5 12h9";
const PLACEHOLDER: &str = "Paste a setup key or link";
/// The last seconds of a code: its ring turns red.
const HURRY: u64 = 5;
const RED: u32 = 0xff6b6b;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Close,
    /// Put this code on the clipboard (never in its history).
    Copy(String),
    /// Look for a setup QR code on the screen.
    Scan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hot {
    Back,
    Field,
    Scan,
    Row(usize),
    Remove(usize),
}

struct Row {
    title: Text,
    sub: Option<Text>,
    code: Text,
    secs: Text,
    /// The code's period left, 1 -> 0, and in whole seconds.
    left: (f32, u64),
    enter: Prop,
    /// Closing up after a removed row: how far it still is from its place.
    shift: Prop,
    hover_bg: Prop,
    press: Prop,
    /// The Remove button, shown while the row is hovered.
    actions: Prop,
    remove: DeleteButton,
    /// "Copied" in place of the code, 1 -> 0.
    flash: Prop,
}

pub struct CodesPanel {
    pub open: bool,
    /// Where the accounts are kept; None (tests) reads and writes nothing.
    pub dir: Option<PathBuf>,
    accounts: Vec<Account>,
    loaded: bool,
    /// The saved list could not be opened: nothing is written over it.
    locked: bool,
    head: Part,
    list: Part,
    empty: Empty,
    pub field: SearchField,
    back: HeadButton,
    scan: HeadButton,
    rows: Vec<Row>,
    /// Removed rows on their way out: where they were, and since when.
    gone: Vec<(Row, f32, f64)>,
    selected: usize,
    pub scroll: Scroll,
    fade: panel::EdgeFade,
    hot: Option<Hot>,
    pub size: Cell<(f32, f32)>,
    /// A pasted bare key, waiting for its name.
    pending: Option<Vec<u8>>,
    /// A word at the box's right end: what went wrong, or "Scanning…".
    note: Option<Text>,
    fonts: RowFonts,
    code_font: Font,
    secs_font: Font,
    remove_text: Text,
    copied_text: Text,
    add_icon: ID2D1PathGeometry1,
    scan_icon: ID2D1PathGeometry1,
    shield_icon: ID2D1PathGeometry1,
    remove_icon: ID2D1PathGeometry1,
    /// Ring arcs by seconds left and period, made once a second at most (device-independent).
    arcs: RefCell<Vec<((u64, u64), ID2D1PathGeometry)>>,
    dwrite: IDWriteFactory6,
}

/// "482 913": the digits in two halves.
fn spaced(code: &str) -> String {
    // The dash of a code Windows refused does not split.
    code.split_at_checked(code.len().div_ceil(2)).map_or_else(|| code.into(), |(a, b)| format!("{a} {b}"))
}

/// A ring's arc from twelve o'clock, clockwise, `frac` of the way round, centred on the origin.
fn arc(dc: &ID2D1DeviceContext, frac: f32, r: f32) -> Option<ID2D1PathGeometry> {
    let point = |a: f32| gfx::d2d(gfx::Pt { x: r * a.sin(), y: -r * a.cos() });
    let segment = |a: f32, large: bool| D2D1_ARC_SEGMENT {
        point: point(a),
        size: D2D_SIZE_F { width: r, height: r },
        rotationAngle: 0.0,
        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
        arcSize: if large { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
    };
    let a = frac.clamp(0.0, 1.0) * std::f32::consts::TAU;
    unsafe {
        let g = dc.GetFactory().ok()?.CreatePathGeometry().ok()?;
        let sink = g.Open().ok()?;
        sink.BeginFigure(point(0.0), D2D1_FIGURE_BEGIN_HOLLOW);
        if frac >= 0.999 {
            sink.AddArc(&segment(std::f32::consts::PI, false));
            sink.AddArc(&segment(0.0, false));
        } else {
            sink.AddArc(&segment(a, a > std::f32::consts::PI));
        }
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close().ok()?;
        Some(g)
    }
}

impl CodesPanel {
    /// Releases the device brush of the list's edge fade.
    pub fn drop_gpu(&self) {
        self.fade.drop_gpu();
    }

    pub fn new(gfx: &Gfx) -> windows::core::Result<CodesPanel> {
        let dw = &gfx.dwrite;
        let path = |d: &str| gfx::svg_path(&gfx.factory, d);
        let fonts = RowFonts::new(dw)?;
        Ok(CodesPanel {
            open: false,
            dir: None,
            accounts: Vec::new(),
            loaded: false,
            locked: false,
            head: panel::part(-8.0, 0.97),
            list: panel::part(10.0, 0.98),
            empty: Empty::new(gfx)?,
            field: SearchField::new(gfx, PLACEHOLDER)?,
            back: HeadButton::new(),
            scan: HeadButton::new(),
            rows: Vec::new(),
            gone: Vec::new(),
            selected: 0,
            scroll: Scroll::new(),
            fade: panel::EdgeFade::new(),
            hot: None,
            size: Cell::new((520.0, 232.0)),
            pending: None,
            note: None,
            remove_text: Font::new(dw, 11.0, 500.0, 15.0, false, 0.0)?.layout(dw, "Remove")?,
            copied_text: panel::copied_text(dw)?,
            fonts,
            code_font: Font::new(dw, 15.0, 600.0, 18.0, true, 0.6)?,
            secs_font: Font::new(dw, 8.5, 600.0, 10.0, true, 0.0)?,
            add_icon: path(ICON_ADD)?,
            scan_icon: path(ICON_SCAN)?,
            shield_icon: path(ICON_SHIELD)?,
            remove_icon: path(super::clip::ICON_CLEAR)?,
            arcs: RefCell::new(Vec::new()),
            dwrite: dw.clone(),
        })
    }

    /// Test data: shown as if saved (nothing is written).
    #[cfg(test)]
    pub fn set_accounts(&mut self, accounts: Vec<Account>) {
        (self.accounts, self.loaded) = (accounts, true);
    }

    // ---------------------------------------------------------------- open / close

    /// Opens with the box focused, ready for a paste.
    pub fn show(&mut self, now: f64) {
        if !self.loaded && let Some(dir) = &self.dir {
            // Unreadable now, it is tried again at the next opening.
            match otp::load(dir) {
                Ok(list) => (self.accounts, self.loaded, self.locked) = (list, true, false),
                Err(()) => self.locked = true,
            }
        }
        self.open = true;
        self.pending = None;
        self.note = None;
        self.field.set_placeholder(PLACEHOLDER);
        self.field.reset();
        self.field.focus(now);
        self.selected = 0;
        self.scroll.0.snap(0.0);
        panel::part_in(&mut self.head, 150.0, now);
        panel::part_in(&mut self.list, 210.0, now);
        let ms = crate::clipboard::now_ms();
        self.gone.clear();
        self.rows = (0..self.accounts.len()).filter_map(|i| self.row(i, ms, Some(now))).collect();
        self.restyle(now);
        self.update_empty(now);
    }

    pub fn hide(&mut self, now: f64) {
        self.open = false;
        self.hot = None;
        self.field.blur(now);
        self.pending = None;
        self.rows.iter_mut().for_each(|r| r.remove.fold(now));
        panel::part_out(&mut self.head, now);
        panel::part_out(&mut self.list, now);
        self.empty.hide(now);
    }

    fn row(&self, i: usize, ms: u64, enter: Option<f64>) -> Option<Row> {
        let a = &self.accounts[i];
        let dw = &self.dwrite;
        let (title, sub) = match (a.issuer.is_empty(), a.name.is_empty()) {
            (false, false) => (a.issuer.as_str(), Some(a.name.as_str())),
            (false, true) => (a.issuer.as_str(), None),
            (true, false) => (a.name.as_str(), None),
            (true, true) => ("Account", None),
        };
        let code = self.code_font.layout(dw, &spaced(&a.code(ms / 1000))).ok()?;
        let mut row = Row {
            title: self.fonts.name.layout(dw, title).ok()?,
            sub: sub.and_then(|s| self.fonts.sub.layout(dw, s).ok()),
            secs: self.secs_font.layout(dw, "").ok()?,
            code,
            left: (1.0, 0),
            enter: enter.map_or_else(|| Prop::new(1.0), |now| panel::row_enter(i, now)),
            shift: Prop::new(0.0),
            hover_bg: Prop::new(0.0),
            press: Prop::new(1.0),
            actions: Prop::new(0.0),
            remove: DeleteButton::new(),
            flash: Prop::new(0.0),
        };
        self.refresh_row(&mut row, a, ms);
        // The title and detail stop before the Remove button left of the code.
        let width = (self.row_w() - 44.0 - panel::ROW_PAD_R - row.code.width - 8.0 - 24.0 - 8.0).max(10.0);
        self.fonts.trim(&row.title, width);
        if let Some(sub) = &row.sub {
            self.fonts.trim(sub, width);
        }
        Some(row)
    }

    fn refresh_row(&self, row: &mut Row, a: &Account, ms: u64) {
        let frac = a.left(ms);
        let secs = (a.next_ms(ms) - ms).div_ceil(1000);
        row.left = (frac, secs);
        self.code_font.relayout(&self.dwrite, &mut row.code, &spaced(&a.code(ms / 1000)));
        self.secs_font.relayout(&self.dwrite, &mut row.secs, &secs.to_string());
    }

    /// The next second: codes and rings move on; a Remove left asking gives up. False when closed.
    pub fn tick(&mut self, now: f64) -> bool {
        if !self.open {
            return false;
        }
        let ms = crate::clipboard::now_ms();
        let mut rows = std::mem::take(&mut self.rows);
        for (row, a) in rows.iter_mut().zip(&self.accounts) {
            self.refresh_row(row, a, ms);
            row.remove.tick(now);
        }
        self.rows = rows;
        self.gone.retain(|g| now < g.2 + panel::ROW_OUT_MS);
        self.arcs.borrow_mut().clear();
        true
    }

    /// Milliseconds to the next whole second, or to when a Remove left asking gives up.
    pub fn tick_in(&self, now: f64) -> f64 {
        let second = (1000 - crate::clipboard::now_ms() % 1000) as f64 + 5.0;
        self.rows.iter().filter_map(|r| r.remove.due).map(|due| (due - now).max(0.0)).fold(second, f64::min)
    }

    fn update_empty(&mut self, now: f64) {
        let on = self.open && self.accounts.is_empty();
        let (title, sub) = if self.locked {
            ("Saved codes can't be opened", "The file is damaged, in use, or another Windows account's. pebl leaves it as it is.")
        } else {
            ("No codes yet", "Paste a setup key or link above, or scan a setup QR code on your screen.")
        };
        self.empty.set(on, &self.dwrite, title, sub, now);
    }

    fn say(&mut self, note: Option<&str>) {
        self.note = note.and_then(|n| self.fonts.sub.layout(&self.dwrite, n).ok());
    }

    // ---------------------------------------------------------------- accounts

    /// Adds an account (from a paste, a name or a scan) and saves the list.
    pub fn add(&mut self, account: Account, now: f64) {
        if self.locked {
            return self.say(Some("Can't save here"));
        }
        if let Some(i) = self.accounts.iter().position(|a| a.same_key(&account)) {
            self.select(i, now);
            return self.say(Some("Already added"));
        }
        self.accounts.push(account);
        if !self.persist() {
            self.accounts.pop();
            return self.say(Some("Couldn't save"));
        }
        let i = self.accounts.len() - 1;
        if let Some(row) = self.row(i, crate::clipboard::now_ms(), Some(now - 120.0)) {
            self.rows.push(row);
        }
        self.say(None);
        self.select(i, now);
        self.update_empty(now);
    }

    /// The scan's outcome.
    pub fn scanned(&mut self, found: Option<Account>, now: f64) {
        match found {
            Some(a) if self.open => self.add(a, now),
            // Password managers and some other apps hide their windows from screen capture.
            _ if self.open => self.say(Some("No QR code found · some apps block capture")),
            _ => {}
        }
    }

    fn remove(&mut self, i: usize, now: f64) {
        let gone = self.accounts.remove(i);
        if !self.persist() {
            self.accounts.insert(i, gone);
            self.rows[i].remove.fold(now);
            return self.say(Some("Couldn't save"));
        }
        let mut was: Vec<f32> = (0..self.rows.len()).map(|j| self.row_rect(j, now).y).collect();
        self.gone.push((self.rows.remove(i), was.remove(i), now));
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        self.scroll.clamp(self.list(), self.content_h());
        for (j, was) in was.into_iter().enumerate() {
            self.rows[j].shift.snap(0.0);
            let delta = was - self.row_rect(j, now).y;
            if delta != 0.0 {
                self.rows[j].shift = panel::row_glide(delta, now);
            }
        }
        // The row gliding under the pointer is not hovered until the pointer moves.
        self.set_pointer(None, None, now);
        self.update_empty(now);
    }

    fn persist(&self) -> bool {
        self.dir.as_ref().is_none_or(|dir| otp::save(dir, &self.accounts).is_ok())
    }

    fn select(&mut self, i: usize, now: f64) {
        self.selected = i;
        self.scroll.show_row(i, self.list().h, self.list(), self.content_h(), now);
        self.restyle(now);
    }

    /// What was typed: a link adds its account; a bare key waits for a name; the name then adds it.
    fn submit(&mut self, text: &str, now: f64) {
        let text = text.trim();
        if let Some(key) = self.pending.take() {
            if text.is_empty() {
                self.pending = Some(key);
                return self.say(Some("Type a name"));
            }
            self.field.set_placeholder(PLACEHOLDER);
            self.field.clear();
            return self.add(Account::new(text, key), now);
        }
        match otp::parse(text) {
            Some(Parsed::Account(a)) => {
                self.field.clear();
                self.add(a, now);
            }
            Some(Parsed::Key(key)) => {
                self.pending = Some(key);
                self.field.clear();
                self.field.set_placeholder("Name this account, then Enter");
                self.say(None);
            }
            None => self.say(Some("Not a setup key or link")),
        }
    }

    fn copy(&self, i: usize) -> Option<Action> {
        Some(Action::Copy(self.accounts.get(i)?.code(crate::clipboard::now_ms() / 1000)))
    }

    /// The selected row's code is on the clipboard (or could not be put there).
    pub fn copied(&mut self, ok: bool, now: f64) {
        if !ok {
            self.say(Some("Couldn't copy"));
        } else if let Some(row) = self.rows.get_mut(self.selected) {
            panel::copied(&mut row.flash, now);
        }
    }

    // ---------------------------------------------------------------- geometry

    fn list(&self) -> Rect {
        panel::list_rect(self.size.get())
    }
    fn content_h(&self) -> f32 {
        let n = self.rows.len() as f32;
        if n == 0.0 { 0.0 } else { n * ROW_H + (n - 1.0) * ROW_GAP }
    }
    fn row_w(&self) -> f32 {
        let n = self.accounts.len() as f32;
        let scrolls = n * (ROW_H + ROW_GAP) - ROW_GAP > self.list().h;
        self.list().w - if scrolls { panel::BAR_SPACE } else { 0.0 }
    }
    fn row_rect(&self, index: usize, now: f64) -> Rect {
        Rect::new(self.list().x, self.list().y + index as f32 * (ROW_H + ROW_GAP) - self.scroll.0.get(now) + self.rows[index].shift.get(now), self.row_w(), ROW_H)
    }
    /// The code's left edge in its row.
    fn code_x(r: Rect, row: &Row) -> f32 {
        r.x + r.w - panel::ROW_PAD_R - row.code.ink_right()
    }
    /// The Remove button, left of the code; asking, it widens leftwards.
    fn remove_rect(&self, row: &Row, r: Rect, now: f64) -> Rect {
        let w = row.remove.width(24.0, &self.remove_text, now);
        Rect::new(Self::code_x(r, row) - 8.0 - w, r.y + (r.h - 24.0) / 2.0, w, 24.0)
    }
    /// Back, the box, the scan button.
    fn head_layout(&self) -> [Rect; 3] {
        let (y, w) = (HEAD_Y + 1.0, self.size.get().0);
        let x = panel::EDGE + 36.0;
        [Rect::new(panel::EDGE, y, 28.0, 28.0), Rect::new(x, y, w - 2.0 * x, 28.0), Rect::new(w - panel::EDGE - 28.0, y, 28.0, 28.0)]
    }
    pub fn search_rect(&self, island: Rect) -> Rect {
        self.size.set((island.w, island.h));
        let s = self.head_layout()[1];
        Rect::new(island.x + s.x, island.y + s.y, s.w, s.h)
    }

    // ---------------------------------------------------------------- input

    pub fn hit(&self, x: f32, y: f32, now: f64) -> Option<Hot> {
        if !self.open {
            return None;
        }
        let [back, field, scan] = self.head_layout();
        for (r, hot) in [(back, Hot::Back), (field, Hot::Field), (scan, Hot::Scan)] {
            if r.contains(x, y) {
                return Some(hot);
            }
        }
        if !self.list().contains(x, y) {
            return None;
        }
        let i = (0..self.rows.len()).find(|&i| self.row_rect(i, now).contains(x, y))?;
        let row = &self.rows[i];
        let remove = row.flash.get(now) <= 0.0 && self.remove_rect(row, self.row_rect(i, now), now).contains(x, y);
        Some(if remove { Hot::Remove(i) } else { Hot::Row(i) })
    }

    pub fn set_pointer(&mut self, hot: Option<Hot>, pressed: Option<Hot>, now: f64) {
        self.hot = hot;
        self.back.aim(Hot::Back, hot, pressed, now);
        self.scan.aim(Hot::Scan, hot, pressed, now);
        for (i, row) in self.rows.iter_mut().enumerate() {
            row.remove.key.aim(Hot::Remove(i), hot, pressed, now);
            let over = matches!(hot, Some(Hot::Row(j) | Hot::Remove(j)) if j == i);
            row.actions.set(if over { 1.0 } else { 0.0 }, if over { super::anim::CONTROL_HOVER } else { super::anim::ACTIONS_OUT }, now);
            let down = hot == Some(Hot::Row(i)) && pressed == hot;
            row.press.set(if down { 0.985 } else { 1.0 }, super::anim::control_scale(down), now);
        }
        self.restyle(now);
    }

    fn restyle(&mut self, now: f64) {
        for (i, row) in self.rows.iter_mut().enumerate() {
            let lit = i == self.selected || matches!(self.hot, Some(Hot::Row(j) | Hot::Remove(j)) if j == i);
            row.hover_bg.set(if lit { 1.0 } else { 0.0 }, super::anim::hover(lit, t(160.0, Ease::Ease)), now);
        }
    }

    /// A click that went down and up on the same element.
    pub fn click(&mut self, hot: Hot, x: f32, now: f64) -> Option<Action> {
        match hot {
            Hot::Back => Some(Action::Close),
            Hot::Field => {
                self.field.click(x, self.head_layout()[1]);
                None
            }
            Hot::Scan => {
                self.say(Some("Scanning\u{2026}"));
                Some(Action::Scan)
            }
            Hot::Row(i) => {
                self.selected = i;
                self.restyle(now);
                self.copy(i)
            }
            Hot::Remove(i) => {
                // One asks at a time.
                self.rows.iter_mut().enumerate().filter(|(j, r)| *j != i && r.remove.due.is_some()).for_each(|(_, r)| r.remove.fold(now));
                if self.rows[i].remove.press(now) {
                    self.remove(i, now);
                }
                None
            }
        }
    }

    pub fn type_char(&mut self, c: char, now: f64) {
        if self.field.type_char(c, now) {
            self.say(None);
        }
    }

    /// A paste that is a setup key or link goes in at once; anything else is typed into the box. True if it was a key.
    pub fn paste(&mut self, text: &str, now: f64) -> bool {
        let key = self.pending.is_none() && otp::parse(text).is_some();
        if key && self.field.query.trim().is_empty() {
            self.submit(text, now);
        } else if self.field.paste(text, now) {
            self.say(None);
        }
        key
    }

    pub fn key(&mut self, vk: u16, ctrl: bool, now: f64) -> Option<Action> {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        self.field.epoch = now;
        match VIRTUAL_KEY(vk) {
            VK_ESCAPE if self.pending.take().is_some() => {
                self.field.set_placeholder(PLACEHOLDER);
                self.field.clear();
                self.say(None);
                None
            }
            VK_ESCAPE => Some(Action::Close),
            VK_UP | VK_DOWN if !self.rows.is_empty() => {
                let last = self.rows.len() - 1;
                let i = if vk == VK_UP.0 { self.selected.saturating_sub(1) } else { (self.selected + 1).min(last) };
                self.select(i, now);
                None
            }
            VK_RETURN if self.pending.is_some() || !self.field.query.trim().is_empty() => {
                let text = self.field.query.clone();
                self.submit(&text, now);
                None
            }
            VK_RETURN => self.copy(self.selected),
            _ => {
                if self.field.key(vk, ctrl) {
                    self.say(None);
                }
                None
            }
        }
    }

    pub fn bar_grab(&mut self, x: f32, y: f32, now: f64) -> bool {
        self.scroll.grab(self.list(), self.content_h(), x, y, now)
    }
    pub fn bar_drag(&mut self, y: f32) {
        self.scroll.drag(self.list(), self.content_h(), y);
    }
    pub fn wheel(&mut self, x: f32, y: f32, delta: i16, now: f64) {
        if self.list().contains(x, y) {
            self.scroll.wheel(delta, self.list(), self.content_h(), now);
        }
    }

    // ---------------------------------------------------------------- frames

    pub fn animating(&self, now: f64) -> bool {
        panel::part_moving(&self.head, now)
            || panel::part_moving(&self.list, now)
            || self.empty.moving(now)
            || self.scroll.0.moving(now)
            || self.field.moving(now)
            || self.back.moving(now)
            || self.scan.moving(now)
            || self.gone.iter().any(|g| now < g.2 + panel::ROW_OUT_MS)
            || self.rows.iter().any(|r| r.enter.moving(now) || r.shift.moving(now) || r.hover_bg.moving(now) || r.press.moving(now) || r.actions.moving(now) || r.remove.moving(now) || r.flash.moving(now))
    }

    pub fn visible(&self, now: f64) -> bool {
        self.open || self.head.0.get(now) > 0.0 || self.list.0.get(now) > 0.0 || self.empty.op.get(now) > 0.0
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, dc: &ID2D1DeviceContext, brush: &ID2D1SolidColorBrush, base: Matrix3x2, island: Rect, accent: [f32; 3], round: &ID2D1StrokeStyle, now: f64, blink: f64) {
        self.size.set((island.w, island.h));
        if !self.visible(now) {
            return;
        }
        let p = Painter { dc, brush, round, origin: translate(island.x, island.y), base, accent: Some(accent) };
        let hop = self.head.0.get(now);
        if hop > 0.0 {
            let [back, field, scan] = self.head_layout();
            let hm = panel::part_matrix(&self.head, panel::head_box(island.w), now);
            panel::paint_back(&p, &self.back, back, hm, hop, now);
            let reserve = self.note.as_ref().map_or(0.0, |t| t.width + 8.0);
            self.field.paint(&p, field, hm, hop, accent, &self.add_icon, reserve, now, blink);
            if let Some(note) = &self.note {
                p.with(hm);
                p.set(rgb(gfx::T3, hop));
                note.draw(dc, brush, field.x + field.w - 11.0 - note.width, field.y + 8.0);
            }
            let m = self.scan.paint(&p, scan, hm, hop, panel::white(0.0), now);
            p.icon(&self.scan_icon, scan.x + 7.0, scan.y + 7.0, 14.0, m, rgb(gfx::T2, hop), false);
        }
        let lop = self.list.0.get(now);
        if lop > 0.0 && !(self.rows.is_empty() && self.gone.is_empty()) {
            let list = self.list();
            let lm = panel::part_matrix(&self.list, list, now);
            p.with(lm);
            p.push_clip(list, D2D1_ANTIALIAS_MODE_ALIASED);
            let faded = self.fade.begin(&p, list, self.scroll.0.get(now), Scroll::max(list, self.content_h()));
            for (row, y, start) in &self.gone {
                let r = Rect::new(list.x, *y, self.row_w(), ROW_H);
                let (m, op) = panel::row_leave(r, *start, now, lm);
                self.paint_row(&p, row, r, m, lop * op, accent, now);
            }
            for (i, row) in self.rows.iter().enumerate() {
                let r = self.row_rect(i, now);
                if r.y <= list.y + list.h && r.y + r.h >= list.y {
                    let e = row.enter.get(now);
                    self.paint_row(&p, row, r, panel::row_matrix(r, row.press.get(now), e, lm), lop * e.clamp(0.0, 1.0), accent, now);
                }
            }
            self.fade.end(&p, faded);
            if self.content_h() > list.h {
                self.scroll.paint_bar(&p, list, self.content_h(), lm, lop, now);
            }
            p.with(lm);
            p.pop_clip();
        }
        self.empty.paint(&p, self.list(), &self.shield_icon, now);
        p.reset();
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_row(&self, p: &Painter, row: &Row, r: Rect, m: Matrix3x2, op: f32, accent: [f32; 3], now: f64) {
        if op <= 0.0 {
            return;
        }
        p.with(m);
        let flash = row.flash.get(now).clamp(0.0, 1.0);
        let lead = panel::row_chrome(p, r, panel::copied_fill(row.hover_bg.get(now), accent, flash, op));
        panel::lead_box(p, lead, op);
        self.paint_ring(p, row, lead, m, accent, op);
        p.with(m);
        panel::row_body(p, r, lead, &row.title, row.sub.as_ref(), op);
        // The code, giving way to "Copied" for a moment once copied.
        p.set(rgb(gfx::T1, op * (1.0 - flash)));
        row.code.draw(p.dc, p.brush, Self::code_x(r, row), r.y + (r.h - 18.0) / 2.0);
        panel::copied_label(p, r, &self.copied_text, accent, op * flash);
        // Just copied, Remove steps aside for "Copied", as the clipboard's row actions do. Asking, it stays when the
        // pointer leaves, and fades as it folds back.
        let a = (row.actions.get(now) * (1.0 - flash)).max(row.remove.open(now));
        if a > 0.0 {
            let rr = self.remove_rect(row, r, now);
            let pop = mul(panel::action_pop(a, rr.x + rr.w / 2.0, rr.y + rr.h / 2.0), m);
            row.remove.paint(p, rr, pop, op * a, &self.remove_icon, Some(&self.remove_text), now);
        }
    }

    /// The seconds left: a ring round their number in the row's leading box, red near the end.
    fn paint_ring(&self, p: &Painter, row: &Row, lead: Rect, m: Matrix3x2, accent: [f32; 3], op: f32) {
        let (cx, cy, radius) = (lead.x + 13.0, lead.y + 13.0, 9.0);
        let hurry = row.left.1 <= HURRY;
        let ink = if hurry { rgb(RED, op) } else { panel::mix(accent, op) };
        p.with(mul(translate(cx, cy), m));
        p.set(panel::white(0.1 * op));
        let circle = D2D1_ELLIPSE { point: gfx::d2d(gfx::Pt { x: 0.0, y: 0.0 }), radiusX: radius, radiusY: radius };
        unsafe { p.dc.DrawEllipse(&circle, p.brush, 2.0, None) };
        let key = (row.left.1, (row.left.0 * 1000.0) as u64);
        let mut arcs = self.arcs.borrow_mut();
        let g = match arcs.iter().find(|(k, _)| *k == key) {
            Some((_, g)) => Some(g.clone()),
            None => arc(p.dc, row.left.0, radius).inspect(|g| arcs.push((key, g.clone()))),
        };
        if let Some(g) = g {
            p.set(ink);
            unsafe { p.dc.DrawGeometry(&g, p.brush, 2.0, p.round) };
        }
        p.with(m);
        p.set(if hurry { ink } else { rgb(gfx::T2, op) });
        row.secs.draw(p.dc, p.brush, cx - row.secs.width / 2.0, cy - 5.0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn codes_split_in_halves() {
        assert_eq!(super::spaced("482913"), "482 913");
        assert_eq!(super::spaced("1234567"), "1234 567");
        assert_eq!(super::spaced("12345678"), "1234 5678");
        assert_eq!(super::spaced("\u{2013}"), "\u{2013}");
    }
}
