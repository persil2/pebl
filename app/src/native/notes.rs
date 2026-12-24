//! The Notes panel (kept by `crate::notes`). The list is the clipboard's: search, the newest edit first, a bin that deletes
//! at once, Clear that asks, the same keys (Up/Down, Enter, Delete, Esc). A note opens as a page to write on, saved as it
//! changes; Back or Esc returns to the list. The Notes square on the home card is the newest note itself, written on in
//! place (`pad`); its + starts another, its name opens this panel.

use super::anim::{Ease, Prop, t};
use super::card::{Hit, square};
use super::clip::ago;
use super::editor::{Did, Editor, MAX};
use super::gfx::{self, Font, Gfx, Matrix3x2, Rect, Text, mul, rgb, translate};
use super::island::{CLIP_H, EXP_W};
use super::panel::{self, DeleteButton, Empty, HEAD_Y, HeadButton, ICON_SEARCH, Painter, Part, ROW_GAP, ROW_H, RowFonts, Scroll, SearchField};
use crate::notes::{self, Note};
use std::cell::Cell;
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct2D::*, DirectWrite::IDWriteFactory6};

pub const ICON_NOTE: &str = "M6 3.5h12a1.5 1.5 0 0 1 1.5 1.5v9.5l-6 6H6A1.5 1.5 0 0 1 4.5 19V5A1.5 1.5 0 0 1 6 3.5ZM19.5 14.5h-4.5a1.5 1.5 0 0 0-1.5 1.5v4.5M8.5 8.5h7M8.5 12h4";
const ICON_WRITE: &str = "M4.5 19.5l1-4L16.2 4.8a1.8 1.8 0 0 1 2.5 0l.5.5a1.8 1.8 0 0 1 0 2.5L8.5 18.5ZM14 7l3 3";
pub(super) const ICON_COPY: &str = "M9 9h10v10H9zM5 15V5h10";
/// The square's inside, in its own coordinates (116 x 120 DIPs): the text under the header (five lines,
/// in from the edge), and the + at the header's end.
const PAD: Rect = Rect::new(0.0, square::FIRST - square::LINE / 2.0 - square::EDGE, square::W, 5.0 * square::LINE + 2.0 * square::EDGE);
const ADD: Rect = Rect::new(square::W - square::EDGE - 18.0, square::ICON_Y - 1.0, 18.0, 18.0);
pub(super) const ICON_DONE: &str = "M5.5 12.5l4 4 9-9";
/// The ages move on this often while the panel is open.
const AGES_MS: f64 = 30_000.0;
/// The pointer gone, the island stays this long after the last key.
const LINGER_MS: f64 = 5000.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Close,
    /// Put this on the clipboard.
    Copy(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hot {
    Back,
    Search,
    /// A new note, on a page.
    Write,
    Clear,
    Row(u64),
    Del(u64),
    /// The open note: its text, Copy, Delete.
    Page,
    Copy,
    Delete,
}

struct Row {
    id: u64,
    title: Text,
    sub: Option<Text>,
    age: Text,
    enter: Prop,
    /// The list changed: how far it still is from its place.
    shift: Prop,
    hover_bg: Prop,
    press: Prop,
    /// The bin, shown in the age's place while the row is hovered.
    actions: Prop,
    del: DeleteButton,
}

pub struct NotesPanel {
    pub open: bool,
    /// Where the notes are kept; None (tests) reads and writes nothing.
    pub dir: Option<PathBuf>,
    notes: Vec<Note>,
    /// The saved notes could not be read: nothing is written over them.
    locked: bool,
    /// The notes changed since `take_changed`.
    changed: bool,
    head: Part,
    list: Part,
    /// The open note's page and header.
    page: Part,
    empty: Empty,
    pub field: SearchField,
    back: HeadButton,
    write: HeadButton,
    copy: HeadButton,
    delete: DeleteButton,
    clear: DeleteButton,
    /// 1 while there is something to clear.
    clearable: Prop,
    rows: Vec<Row>,
    /// Deleted rows on their way out: where they were, and since when.
    gone: Vec<(Row, f32, f64)>,
    /// The row the arrow keys are on.
    focused: Option<u64>,
    scroll: Scroll,
    fade: panel::EdgeFade,
    hot: Option<Hot>,
    pub size: Cell<(f32, f32)>,
    /// The open note's id (it may hold nothing yet).
    editing: Option<u64>,
    editor: Editor,
    /// The square: the note it shows (none: a blank one, not kept until something is written), and whether it is
    /// being written on.
    pad: Editor,
    pad_id: Option<u64>,
    pad_on: bool,
    /// The last key while writing, here or on a page.
    typed: f64,
    pad_look: Prop,
    add_key: HeadButton,
    label: Text,
    add_icon: ID2D1PathGeometry1,
    /// When the open note last changed, as its header says it.
    edited: Text,
    /// The open note was copied, 1 -> 0.
    flash: Prop,
    /// A word in the header: what went wrong.
    note: Option<Text>,
    /// The first half of a character typed in two (an emoji).
    high: u16,
    fonts: RowFonts,
    meta_font: Font,
    clear_text: Text,
    icons: [ID2D1PathGeometry1; 6],
    dwrite: IDWriteFactory6,
}

/// A note's first two lines that say something.
fn lines(text: &str) -> (&str, Option<&str>) {
    let mut l = text.lines().map(str::trim).filter(|l| !l.is_empty());
    (l.next().unwrap_or("Empty note"), l.next())
}

impl NotesPanel {
    /// Releases the device brushes of the edge fades.
    pub fn drop_gpu(&self) {
        self.fade.drop_gpu();
    }

    pub fn new(gfx: &Gfx) -> windows::core::Result<NotesPanel> {
        let dw = &gfx.dwrite;
        let path = |d: &str| gfx::svg_path(&gfx.factory, d);
        let fonts = RowFonts::new(dw)?;
        Ok(NotesPanel {
            open: false,
            dir: None,
            notes: Vec::new(),
            locked: false,
            changed: false,
            head: panel::part(-8.0, 0.97),
            list: panel::part(10.0, 0.98),
            page: panel::part(10.0, 0.98),
            empty: Empty::new(gfx)?,
            field: SearchField::new(gfx, "Search notes")?,
            back: HeadButton::new(),
            write: HeadButton::new(),
            copy: HeadButton::new(),
            delete: DeleteButton::new(),
            clear: DeleteButton::new(),
            clearable: Prop::new(0.0),
            rows: Vec::new(),
            gone: Vec::new(),
            focused: None,
            scroll: Scroll::new(),
            fade: panel::EdgeFade::new(),
            hot: None,
            size: Cell::new((EXP_W, CLIP_H)),
            editing: None,
            editor: Editor::new(gfx, "Write something", (13.0, 18.0), 12.0, true)?,
            pad: Editor::new(gfx, "Write a note", (square::TEXT, square::LINE), square::EDGE, false)?,
            pad_id: None,
            pad_on: false,
            typed: f64::MIN,
            pad_look: Prop::new(0.0),
            add_key: HeadButton::new(),
            label: Font::new(dw, 11.0, 500.0, 15.0, false, 0.0)?.layout(dw, "Notes")?,
            add_icon: path(super::codes::ICON_ADD)?,
            edited: fonts.name.layout(dw, "")?,
            flash: Prop::new(0.0),
            note: None,
            high: 0,
            meta_font: Font::new(dw, 10.0, 400.0, 12.0, true, 0.0)?,
            clear_text: Font::new(dw, 11.0, 500.0, 15.0, false, 0.0)?.layout(dw, "Clear all?")?,
            fonts,
            icons: [path(ICON_NOTE)?, path(ICON_WRITE)?, path(ICON_COPY)?, path(ICON_DONE)?, path(super::clip::ICON_CLEAR)?, path(ICON_SEARCH)?],
            dwrite: dw.clone(),
        })
    }

    /// Reads the saved notes from `dir`, and keeps them there from now on.
    pub fn load(&mut self, dir: Option<PathBuf>) {
        self.dir = dir;
        self.read();
        self.changed = true;
    }

    fn read(&mut self) {
        let Some(dir) = &self.dir else { return };
        match notes::load(dir) {
            Ok(list) => (self.notes, self.locked) = (list, false),
            Err(()) => self.locked = true,
        }
    }

    #[cfg(test)]
    pub fn set_notes(&mut self, notes: Vec<Note>) {
        (self.notes, self.changed) = (notes, true);
    }

    /// Whether the notes changed since last asked; the square follows (unless it is where they are being written).
    pub fn take_changed(&mut self, now: f64) -> bool {
        let changed = std::mem::take(&mut self.changed);
        if changed && !self.pad_on {
            self.show_newest(now);
        }
        changed
    }

    fn show_newest(&mut self, now: f64) {
        let newest = self.notes.iter().find(|n| !n.text.trim().is_empty());
        self.pad_id = newest.map(|n| n.id);
        let text = newest.map_or(String::new(), |n| n.text.clone());
        self.pad.open(&text, PAD, now);
    }

    // ---------------------------------------------------------------- the square

    /// What is under (x, y), square coordinates.
    pub fn pad_hit(&self, x: f32, y: f32) -> Hit {
        if self.locked {
            Hit::Notes
        } else if ADD.contains(x, y) && !self.pad.is_empty() {
            Hit::NoteNew
        } else if PAD.contains(x, y) {
            Hit::NotePad
        } else {
            Hit::Notes
        }
    }

    /// The square is being written on.
    pub fn writing(&self) -> bool {
        self.pad_on
    }

    /// Pressed at (x, y): the caret goes there.
    pub fn pad_press(&mut self, x: f32, y: f32, shift: bool, now: f64) {
        self.pad_start(now);
        self.pad.press(x, y, shift, PAD, now);
    }
    pub fn pad_drag(&mut self, x: f32, y: f32, now: f64) {
        self.pad.drag(x, y, PAD, now);
    }

    /// A blank note in the square, ready to write; the one there is kept.
    pub fn pad_new(&mut self, now: f64) {
        self.pad_leave(now);
        self.pad_id = None;
        self.pad.open("", PAD, now);
        self.pad_start(now);
    }

    fn pad_start(&mut self, now: f64) {
        if !self.pad_on {
            (self.pad_on, self.typed) = (true, f64::MIN);
            self.pad_look.set(1.0, t(200.0, Ease::Ease), now);
        }
    }

    /// Writing in the square is over: it rests on the newest note.
    pub fn pad_leave(&mut self, now: f64) {
        if !std::mem::take(&mut self.pad_on) {
            return;
        }
        self.pad_look.set(0.0, t(200.0, Ease::Ease), now);
        self.drop_blank(self.pad_id);
        self.show_newest(now);
    }

    fn pad_written(&mut self) {
        let id = *self.pad_id.get_or_insert(self.fresh().id);
        self.keep(id, self.pad.text());
    }

    pub fn pad_pointer(&mut self, hot: bool, down: bool, now: f64) {
        self.add_key.pointer(hot, hot && down, now);
    }

    /// Scrolls a long note under the pointer; false if there is nothing to scroll.
    pub fn pad_wheel(&mut self, delta: i16, now: f64) -> bool {
        let more = self.pad.overflows(PAD);
        if more {
            self.pad.wheel(delta, PAD, now);
        }
        more
    }

    /// The Notes square's contents, over the card's background: `m` and `op` its entrance (and press).
    pub fn paint_pad(&self, p: &Painter, m: Matrix3x2, op: f32, accent: [f32; 3], now: f64, blink: f64) {
        p.icon(&self.icons[0], square::icon_x(4.5), square::ICON_Y, 16.0, m, rgb(gfx::T1, op), false);
        p.with(m);
        p.set(rgb(gfx::T1, op));
        self.label.draw(p.dc, p.brush, square::NAME.0, square::NAME.1);
        if !self.pad.is_empty() {
            let am = self.add_key.paint(p, ADD, m, op, panel::white(0.0), now);
            p.icon(&self.add_icon, ADD.x + 3.0, ADD.y + 3.0, 12.0, am, rgb(gfx::T2, op), false);
        }
        let look = self.pad_look.get(now).clamp(0.0, 1.0);
        self.pad.paint(p, PAD, m, op, accent, &self.fade, if look > 0.5 { gfx::T1 } else { gfx::T2 }, self.pad_on && self.field.window_focused, now, blink);
        if look > 0.0 {
            // Written on: outlined in the accent, as every box with the keyboard.
            let w = gfx::foreground_pixel();
            p.with(m);
            p.set(panel::mix(accent, 0.55 * look * op));
            gfx::draw_smooth(p.dc, w / 2.0, w / 2.0, 116.0 - w, 120.0 - w, super::card::RADIUS - w / 2.0, p.brush, w);
        }
    }

    fn touched(&mut self) {
        self.changed = true;
        if let Some(dir) = &self.dir
            && !self.locked
        {
            notes::queue(dir, &self.notes);
        }
    }

    // ---------------------------------------------------------------- open / close

    /// Opens on the list with its search box focused.
    pub fn show(&mut self, now: f64) {
        if self.locked {
            self.read();
        }
        self.open = true;
        self.note = None;
        self.editing = None;
        panel::part_in(&mut self.head, 150.0, now);
        self.enter_list(210.0, now);
    }

    pub fn hide(&mut self, now: f64) {
        self.leave_page();
        self.editor.forget_history();
        self.open = false;
        self.hot = None;
        self.field.blur(now);
        self.field.reset();
        self.clear.fold(now);
        for part in [&mut self.head, &mut self.list, &mut self.page] {
            panel::part_out(part, now);
        }
        self.empty.hide(now);
    }

    /// Being written on, here or in the square: the island stays open wherever the pointer goes, until a while after the last
    /// key. (The caret's blink has this asked again.)
    pub fn keeps_open(&self, now: f64) -> bool {
        self.field.window_focused && self.writes() && now - self.typed < LINGER_MS
    }

    fn writes(&self) -> bool {
        self.pad_on || self.editing.is_some()
    }

    fn enter_list(&mut self, delay: f32, now: f64) {
        self.editing = None;
        self.focus_search(now);
        self.scroll.0.snap(0.0);
        self.rows.clear();
        self.relist(now);
        self.gone.clear();
        panel::part_in(&mut self.list, delay, now);
    }

    fn focus_search(&mut self, now: f64) {
        self.focused = None;
        self.field.focus(now);
    }

    fn edit(&mut self, id: u64, now: f64) {
        let Some(n) = self.notes.iter().find(|n| n.id == id) else { return };
        let (text, edited) = (n.text.clone(), n.edited);
        self.edit_text(id, &text, Some(edited), now);
    }

    fn edit_text(&mut self, id: u64, text: &str, edited: Option<u64>, now: f64) {
        (self.editing, self.typed) = (Some(id), f64::MIN);
        self.note = None;
        self.field.blur(now);
        self.flash.snap(0.0);
        self.editor.open(text, self.list(), now);
        self.say_edited(edited);
        panel::part_out(&mut self.list, now);
        panel::part_in(&mut self.page, 60.0, now);
        self.empty.hide(now);
    }

    fn say_edited(&mut self, at: Option<u64>) {
        let text = match at.map(ago) {
            None => "New note".into(),
            Some(age) if age == "now" => "Edited now".into(),
            Some(age) if age.ends_with(['m', 'h', 'd']) => format!("Edited {age} ago"),
            Some(date) => format!("Edited {date}"),
        };
        self.fonts.name.relayout(&self.dwrite, &mut self.edited, &text);
    }

    /// The open note is put away; one left empty goes.
    fn leave_page(&mut self) {
        let id = self.editing.take();
        self.drop_blank(id);
    }

    fn drop_blank(&mut self, id: Option<u64>) {
        if let Some(i) = self.notes.iter().position(|n| Some(n.id) == id && n.text.trim().is_empty()) {
            self.notes.remove(i);
            self.touched();
        }
    }

    fn back_to_list(&mut self, now: f64) {
        self.leave_page();
        self.note = None;
        panel::part_out(&mut self.page, now);
        self.enter_list(60.0, now);
    }

    // ---------------------------------------------------------------- notes

    fn fresh(&self) -> Note {
        let now = crate::clipboard::now_ms();
        // Never one already used, even within a millisecond or after the clock went back.
        let id = self.notes.iter().map(|n| n.id + 1).max().unwrap_or(0).max(now);
        Note { id, text: String::new(), edited: now }
    }

    fn row(&self, n: &Note, width: f32) -> Option<Row> {
        let dw = &self.dwrite;
        let (title, sub) = lines(&n.text);
        // One line of a long text is all a row can show.
        let short = |s: &str| s.chars().take(200).collect::<String>();
        let row = Row {
            id: n.id,
            title: self.fonts.name.layout(dw, &short(title)).ok()?,
            sub: sub.and_then(|s| self.fonts.sub.layout(dw, &short(s)).ok()),
            age: self.meta_font.layout(dw, &ago(n.edited)).ok()?,
            enter: Prop::new(1.0),
            shift: Prop::new(0.0),
            hover_bg: Prop::new(0.0),
            press: Prop::new(1.0),
            actions: Prop::new(0.0),
            del: DeleteButton::new(),
        };
        self.fonts.trim(&row.title, width);
        if let Some(sub) = &row.sub {
            self.fonts.trim(sub, width);
        }
        Some(row)
    }

    fn say(&mut self, note: Option<&str>) {
        self.note = note.and_then(|n| self.fonts.sub.layout(&self.dwrite, n).ok());
    }

    /// The last write did not reach the disk (it is tried again with the next change, and on quitting).
    pub fn unsaved(&mut self) {
        self.say(Some("Couldn't save"));
    }

    fn update_empty(&mut self, now: f64) {
        let on = self.open && self.editing.is_none() && self.rows.is_empty();
        let (title, sub): (&str, String) = if self.locked {
            ("Saved notes can't be opened", "The file is damaged or in use. pebl leaves it as it is.".into())
        } else if !self.field.query.is_empty() {
            ("No matches", format!("Nothing in your notes matches \u{201c}{}\u{201d}.", self.field.query))
        } else {
            ("No notes yet", "Start one with the pencil, or write on the Notes square.".into())
        };
        self.empty.set(on, &self.dwrite, title, &sub, now);
    }

    /// The rows are the notes the search finds: new ones come in, those gone fade where they were, the rest glide over.
    fn relist(&mut self, now: f64) {
        let needle: Vec<char> = self.field.query.trim().to_lowercase().chars().collect();
        let found: Vec<&Note> = self.notes.iter().filter(|n| crate::clipboard::contains_ci(&n.text, &needle)).collect();
        // Leading box, its gaps, and the age's room, as the clipboard's.
        let width = self.row_w(found.len()) - 109.0;
        let before: Vec<f32> = (0..self.rows.len()).map(|i| self.row_rect(i, now).y).collect();
        let mut old: Vec<(Row, f32)> = std::mem::take(&mut self.rows).into_iter().zip(before).collect();
        let (mut rows, mut moved, mut fresh) = (Vec::with_capacity(found.len()), Vec::new(), 0);
        for n in found {
            if let Some(i) = old.iter().position(|(r, _)| r.id == n.id) {
                let (row, y) = old.remove(i);
                moved.push((rows.len(), y));
                rows.push(row);
            } else if let Some(mut row) = self.row(n, width) {
                row.enter = panel::row_enter(fresh, now);
                fresh += 1;
                rows.push(row);
            }
        }
        self.rows = rows;
        self.gone.retain(|g| now < g.2 + panel::ROW_OUT_MS);
        self.gone.extend(old.into_iter().map(|(row, y)| (row, y, now)));
        self.scroll.clamp(self.list(), self.content_h());
        for (i, was) in moved {
            self.rows[i].shift.snap(0.0);
            let delta = was - self.row_rect(i, now).y;
            if delta.abs() > 1.0 {
                self.rows[i].shift = panel::row_glide(delta, now);
            }
        }
        self.clearable.set(if self.notes.is_empty() { 0.0 } else { 1.0 }, t(160.0, Ease::Ease), now);
        // A row gliding under the pointer is not hovered until the pointer moves.
        self.set_pointer(None, None, now);
        self.update_empty(now);
    }

    fn delete(&mut self, id: u64, now: f64) {
        self.notes.retain(|n| n.id != id);
        self.touched();
        self.relist(now);
    }

    /// The open note's text changed: it is the newest now.
    fn written(&mut self) {
        let Some(id) = self.editing else { return };
        self.keep(id, self.editor.text());
        self.say(self.locked.then_some("Can't save here"));
        self.say_edited(Some(self.notes[0].edited));
    }

    /// Note `id` now says `text`: it is the newest.
    fn keep(&mut self, id: u64, text: String) {
        self.notes.retain(|n| n.id != id);
        self.notes.insert(0, Note { id, text, edited: crate::clipboard::now_ms() });
        self.touched();
    }

    /// A page for a new note (kept once something is written).
    fn write_page(&mut self, now: f64) {
        self.edit_text(self.fresh().id, "", None, now);
    }

    // ---------------------------------------------------------------- geometry

    fn list(&self) -> Rect {
        panel::list_rect(self.size.get())
    }
    fn content_h(&self) -> f32 {
        let n = self.rows.len() as f32;
        if n == 0.0 { 0.0 } else { n * ROW_H + (n - 1.0) * ROW_GAP }
    }
    fn row_w(&self, rows: usize) -> f32 {
        let scrolls = rows as f32 * (ROW_H + ROW_GAP) - ROW_GAP > self.list().h;
        self.list().w - if scrolls { panel::BAR_SPACE } else { 0.0 }
    }
    fn row_rect(&self, index: usize, now: f64) -> Rect {
        Rect::new(self.list().x, self.list().y + index as f32 * (ROW_H + ROW_GAP) - self.scroll.0.get(now) + self.rows[index].shift.get(now), self.row_w(self.rows.len()), ROW_H)
    }
    fn head_layout(&self, now: f64) -> [Rect; 4] {
        panel::list_head(self.size.get().0, self.clear.width(28.0, &self.clear_text, now))
    }
    /// A note's header: Copy and Delete, where the list has its two buttons.
    fn page_layout(&self) -> [Rect; 2] {
        let [_, _, copy, delete] = panel::list_head(self.size.get().0, 28.0);
        [copy, delete]
    }
    /// Where the caret can be, for its blink.
    pub fn caret_box(&self, island: Rect, now: f64) -> Rect {
        self.size.set((island.w, island.h));
        let r = if self.editing.is_some() { self.list() } else { self.head_layout(now)[1] };
        Rect::new(island.x + r.x, island.y + r.y, r.w, r.h)
    }

    // ---------------------------------------------------------------- input

    pub fn hit(&self, x: f32, y: f32, now: f64) -> Option<Hot> {
        if !self.open {
            return None;
        }
        if panel::back_rect().contains(x, y) {
            return Some(Hot::Back);
        }
        if self.editing.is_some() {
            let [copy, delete] = self.page_layout();
            return [(copy, Hot::Copy), (delete, Hot::Delete), (self.list(), Hot::Page)].into_iter().find(|(r, _)| r.contains(x, y)).map(|(_, h)| h);
        }
        let [_, search, write, clear] = self.head_layout(now);
        if let Some((_, hot)) = [(search, Hot::Search), (write, Hot::Write), (clear, Hot::Clear)].into_iter().find(|(r, _)| r.contains(x, y)) {
            return (hot != Hot::Clear || !self.notes.is_empty()).then_some(hot);
        }
        if !self.list().contains(x, y) {
            return None;
        }
        let i = (0..self.rows.len()).find(|&i| self.row_rect(i, now).contains(x, y))?;
        let id = self.rows[i].id;
        Some(if panel::row_delete(self.row_rect(i, now)).contains(x, y) { Hot::Del(id) } else { Hot::Row(id) })
    }

    pub fn set_pointer(&mut self, hot: Option<Hot>, pressed: Option<Hot>, now: f64) {
        self.hot = hot;
        self.back.aim(Hot::Back, hot, pressed, now);
        self.write.aim(Hot::Write, hot, pressed, now);
        self.copy.aim(Hot::Copy, hot, pressed, now);
        self.delete.key.aim(Hot::Delete, hot, pressed, now);
        self.clear.key.aim(Hot::Clear, hot, pressed, now);
        for row in &mut self.rows {
            let id = row.id;
            let shown = matches!(hot, Some(Hot::Row(i) | Hot::Del(i)) if i == id) || self.focused == Some(id);
            row.hover_bg.set(if shown { 1.0 } else { 0.0 }, super::anim::hover(shown, t(160.0, Ease::Ease)), now);
            let down = hot == Some(Hot::Row(id)) && pressed == hot;
            row.press.set(if down { 0.985 } else { 1.0 }, super::anim::control_scale(down), now);
            row.actions.set(if shown { 1.0 } else { 0.0 }, if shown { super::anim::CONTROL_HOVER } else { super::anim::ACTIONS_OUT }, now);
            row.del.key.aim(Hot::Del(id), hot, pressed, now);
        }
    }

    /// The button went down on `hot` (text takes a press at once, everything else on release).
    pub fn press(&mut self, hot: Option<Hot>, x: f32, y: f32, shift: bool, now: f64) {
        match hot {
            Some(Hot::Search) => {
                self.focus_search(now);
                self.field.click(x, self.head_layout(now)[1]);
                self.set_pointer(self.hot, hot, now);
            }
            Some(Hot::Page) => self.editor.press(x, y, shift, self.list(), now),
            _ => {}
        }
    }
    /// The pointer moved with the page held: it selects.
    pub fn drag(&mut self, x: f32, y: f32, now: f64) {
        self.editor.drag(x, y, self.list(), now);
    }

    /// A click that went down and up on the same element.
    pub fn click(&mut self, hot: Hot, now: f64) -> Option<Action> {
        match hot {
            Hot::Back => return self.up(now),
            Hot::Search | Hot::Page => {}
            Hot::Write => self.write_page(now),
            Hot::Row(id) => self.edit(id, now),
            Hot::Del(id) => self.delete(id, now),
            Hot::Clear => {
                if self.clear.press(now) {
                    self.clear.fold(now);
                    self.notes.clear();
                    self.touched();
                    self.relist(now);
                }
            }
            Hot::Copy => return Some(Action::Copy(self.editor.text())),
            Hot::Delete => {
                let id = self.editing.take();
                self.notes.retain(|n| Some(n.id) != id);
                self.touched();
                self.back_to_list(now);
            }
        }
        None
    }

    /// One level up: from a note to the list, from the list home.
    fn up(&mut self, now: f64) -> Option<Action> {
        if self.editing.is_none() {
            return Some(Action::Close);
        }
        self.back_to_list(now);
        None
    }

    /// The whole note is on the clipboard (or could not be put there).
    pub fn copied(&mut self, ok: bool, now: f64) {
        if ok { panel::copied(&mut self.flash, now) } else { self.say(Some("Couldn't copy")) }
    }

    /// A typed character, as Windows sends it (an emoji in two halves).
    pub fn type_unit(&mut self, unit: u16, now: f64) {
        if (0xd800..0xdc00).contains(&unit) {
            self.high = unit;
            return;
        }
        let high = std::mem::take(&mut self.high);
        let units = [high, unit];
        let Some(Ok(c)) = char::decode_utf16(units.into_iter().filter(|&u| u != 0)).next() else { return };
        if c.is_control() {
            return;
        }
        if self.writes() {
            self.typed = now;
        }
        if self.pad_on {
            if self.pad.type_char(c, PAD, now) {
                self.pad_written();
            }
        } else if self.editing.is_none() {
            if self.field.type_char(c, now) {
                self.searched(now);
            }
        } else if self.editor.type_char(c, self.list(), now) {
            self.written();
        } else {
            self.full();
        }
    }

    fn full(&mut self) {
        self.say(Some(&format!("A note holds {} characters", panel::grouped(MAX))));
    }

    /// The search changed: its results, from the top.
    fn searched(&mut self, now: f64) {
        self.say(None);
        self.scroll.0.snap(0.0);
        self.relist(now);
    }

    pub fn paste(&mut self, text: &str, now: f64) {
        self.typed = now;
        if self.pad_on {
            if self.pad.paste(text, PAD, now) {
                self.pad_written();
            }
        } else if self.editing.is_some() {
            if self.editor.paste(text, self.list(), now) { self.written() } else { self.full() }
        } else if self.field.paste(text, now) {
            self.searched(now);
        }
    }

    pub fn key(&mut self, vk: u16, ctrl: bool, shift: bool, now: f64) -> Option<Action> {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        if vk == VK_ESCAPE.0 {
            if self.pad_on {
                self.pad_leave(now);
                return None;
            }
            if self.editing.is_none() && !self.field.query.is_empty() {
                self.field.clear();
                self.searched(now);
                return None;
            }
            return self.up(now);
        }
        if self.writes() {
            self.typed = now;
            let did = if self.pad_on { self.pad.key(vk, ctrl, shift, PAD, now) } else { self.editor.key(vk, ctrl, shift, self.list(), now) };
            if matches!(did, Did::Changed | Did::Cut(_)) {
                if self.pad_on { self.pad_written() } else { self.written() }
            }
            return match did {
                Did::Copy(text) | Did::Cut(text) => Some(Action::Copy(text)),
                _ => None,
            };
        }
        self.field.epoch = now;
        let at = self.focused.and_then(|id| self.rows.iter().position(|r| r.id == id));
        match (VIRTUAL_KEY(vk), at) {
            (VK_DOWN, _) if !self.rows.is_empty() => {
                self.field.blur(now);
                self.focus_row(at.map_or(0, |i| (i + 1).min(self.rows.len() - 1)), now);
            }
            (VK_UP, Some(i)) if i > 0 => self.focus_row(i - 1, now),
            (VK_UP, _) => {
                self.focus_search(now);
                self.set_pointer(self.hot, None, now);
            }
            (VK_RETURN, Some(i)) => self.edit(self.rows[i].id, now),
            (VK_DELETE, Some(i)) => {
                // On to the next, or the one before at the end.
                self.focused = self.rows.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| self.rows.get(j))).map(|r| r.id);
                self.delete(self.rows[i].id, now);
            }
            _ => {
                let was = self.field.query.clone();
                if self.field.key(vk, ctrl) && self.field.query != was {
                    self.searched(now);
                }
            }
        }
        None
    }

    fn focus_row(&mut self, i: usize, now: f64) {
        self.focused = Some(self.rows[i].id);
        self.scroll.show_row(i, self.list().h, self.list(), self.content_h(), now);
        self.set_pointer(self.hot, None, now);
    }

    pub fn dragging(&self) -> bool {
        self.scroll.dragging() || self.editor.scroll.dragging()
    }
    pub fn release(&mut self) {
        self.scroll.release();
        self.editor.scroll.release();
    }
    pub fn bar_grab(&mut self, x: f32, y: f32, now: f64) -> bool {
        let (list, total) = (self.list(), self.content_h());
        if self.editing.is_some() { self.editor.bar_grab(list, x, y, now) } else { self.scroll.grab(list, total, x, y, now) }
    }
    pub fn bar_drag(&mut self, y: f32) {
        let (list, total) = (self.list(), self.content_h());
        if self.editing.is_some() { self.editor.bar_drag(list, y) } else { self.scroll.drag(list, total, y) }
    }
    pub fn wheel(&mut self, x: f32, y: f32, delta: i16, now: f64) {
        let (list, total) = (self.list(), self.content_h());
        if !list.contains(x, y) {
        } else if self.editing.is_some() {
            self.editor.wheel(delta, list, now);
        } else {
            self.scroll.wheel(delta, list, total, now);
        }
    }

    // ---------------------------------------------------------------- time

    /// Ages move on, and a Clear left asking gives up.
    pub fn tick(&mut self, now: f64) {
        self.clear.tick(now);
        self.gone.retain(|g| now < g.2 + panel::ROW_OUT_MS);
        for row in &mut self.rows {
            if let Some(n) = self.notes.iter().find(|n| n.id == row.id) {
                self.meta_font.relayout(&self.dwrite, &mut row.age, &ago(n.edited));
            }
        }
        if let Some(n) = self.editing.and_then(|id| self.notes.iter().find(|n| n.id == id)) {
            self.say_edited(Some(n.edited));
        }
    }

    pub fn tick_in(&self, now: f64) -> f64 {
        self.clear.due.map_or(AGES_MS, |due| (due - now).clamp(0.0, AGES_MS))
    }

    pub fn caret_due(&self, now: f64, blink: f64) -> Option<f64> {
        if self.editing.is_none() && !self.pad_on {
            return self.field.caret_due(now, blink);
        }
        let epoch = if self.pad_on { self.pad.epoch } else { self.editor.epoch };
        self.field.window_focused.then(|| epoch + (((now - epoch) / blink).floor() + 1.0) * blink)
    }

    pub fn window_focus(&mut self, on: bool, now: f64) {
        self.field.window_focused = on;
        (self.field.epoch, self.editor.epoch, self.pad.epoch) = (now, now, now);
        if !on {
            self.pad_leave(now);
        }
    }

    // ---------------------------------------------------------------- frames

    pub fn animating(&self, now: f64) -> bool {
        [&self.head, &self.list, &self.page].into_iter().any(|p| panel::part_moving(p, now))
            || self.empty.moving(now)
            || self.scroll.0.moving(now)
            || self.editor.scroll.0.moving(now)
            || self.pad.scroll.0.moving(now)
            || self.pad_look.moving(now)
            || self.add_key.moving(now)
            || self.field.moving(now)
            || [&self.back, &self.write, &self.copy].into_iter().any(|b| b.moving(now))
            || self.delete.moving(now)
            || self.clear.moving(now)
            || self.clearable.moving(now)
            || self.flash.moving(now)
            || self.gone.iter().any(|g| now < g.2 + panel::ROW_OUT_MS)
            || self.rows.iter().any(|r| r.enter.moving(now) || r.shift.moving(now) || r.hover_bg.moving(now) || r.press.moving(now) || r.actions.moving(now) || r.del.moving(now))
    }

    pub fn visible(&self, now: f64) -> bool {
        self.open || [&self.head, &self.list, &self.page].into_iter().any(|p| p.0.get(now) > 0.0) || self.empty.op.get(now) > 0.0
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, dc: &ID2D1DeviceContext, brush: &ID2D1SolidColorBrush, base: Matrix3x2, island: Rect, accent: [f32; 3], round: &ID2D1StrokeStyle, now: f64, blink: f64) {
        self.size.set((island.w, island.h));
        if !self.visible(now) {
            return;
        }
        let p = Painter { dc, brush, round, origin: translate(island.x, island.y), base, accent: Some(accent) };
        let [icon_note, icon_write, icon_copy, icon_done, icon_bin, icon_search] = &self.icons;
        let (hop, lop, pop) = (self.head.0.get(now), self.list.0.get(now), self.page.0.get(now));
        let head = panel::head_box(island.w);
        if hop > 0.0 {
            panel::paint_back(&p, &self.back, panel::back_rect(), panel::part_matrix(&self.head, head, now), hop, now);
        }
        // The list's header and the open note's take each other's place, with what is under them.
        if lop > 0.0 {
            let [_, field, write, clear] = self.head_layout(now);
            let (hm, op) = (panel::part_matrix(&self.head, head, now), hop.min(lop));
            let reserve = self.note.as_ref().map_or(0.0, |t| t.width + 8.0);
            self.field.paint(&p, field, hm, op, accent, icon_search, reserve, now, blink);
            if let Some(note) = &self.note {
                p.with(hm);
                p.set(rgb(gfx::T3, op));
                note.draw(dc, brush, field.x + field.w - 11.0 - note.width, field.y + 8.0);
            }
            let m = self.write.paint(&p, write, hm, op, panel::white(0.0), now);
            p.icon(icon_write, write.x + 7.0, write.y + 7.0, 14.0, m, rgb(gfx::T2, op), false);
            self.clear.paint(&p, clear, hm, op * (0.4 + 0.6 * self.clearable.get(now)), icon_bin, Some(&self.clear_text), now);
        }
        if pop > 0.0 {
            let [copy, delete] = self.page_layout();
            let (hm, op) = (panel::part_matrix(&self.head, head, now), hop.min(pop));
            p.with(hm);
            p.set(rgb(gfx::T2, op));
            let x = panel::back_rect().x + 28.0 + 10.0;
            self.edited.draw(dc, brush, x, HEAD_Y + 7.5);
            if let Some(note) = &self.note {
                p.set(rgb(gfx::T3, op));
                note.draw(dc, brush, x + self.edited.width + 10.0, HEAD_Y + 9.0);
            }
            // Copied: a tick in the accent for a moment.
            let flash = self.flash.get(now).clamp(0.0, 1.0);
            let m = self.copy.paint(&p, copy, hm, op, panel::white(0.0), now);
            let ink = panel::blend(rgb(gfx::T2, 1.0), panel::mix(accent, 1.0), flash, op);
            p.icon(if flash > 0.5 { icon_done } else { icon_copy }, copy.x + 7.0, copy.y + 7.0, 14.0, m, ink, false);
            self.delete.paint(&p, delete, hm, op, icon_bin, None, now);
            let area = self.list();
            self.editor.paint(&p, area, panel::part_matrix(&self.page, area, now), pop, accent, &self.fade, gfx::T1, self.editing.is_some() && self.field.window_focused, now, blink);
        }
        if lop > 0.0 && !(self.rows.is_empty() && self.gone.is_empty()) {
            let list = self.list();
            let lm = panel::part_matrix(&self.list, list, now);
            p.with(lm);
            p.push_clip(list, D2D1_ANTIALIAS_MODE_ALIASED);
            let faded = self.fade.begin(&p, list, self.scroll.0.get(now), Scroll::max(list, self.content_h()));
            for (row, y, start) in &self.gone {
                let r = Rect::new(list.x, *y, self.row_w(self.rows.len()), ROW_H);
                let (m, op) = panel::row_leave(r, *start, now, lm);
                self.paint_row(&p, row, r, m, lop * op, icon_note, icon_bin, now);
            }
            for (i, row) in self.rows.iter().enumerate() {
                let r = self.row_rect(i, now);
                if r.y <= list.y + list.h && r.y + r.h >= list.y {
                    let e = row.enter.get(now);
                    self.paint_row(&p, row, r, panel::row_matrix(r, row.press.get(now), e, lm), lop * e.clamp(0.0, 1.0), icon_note, icon_bin, now);
                }
            }
            self.fade.end(&p, faded);
            if self.content_h() > list.h {
                self.scroll.paint_bar(&p, list, self.content_h(), lm, lop, now);
            }
            p.with(lm);
            p.pop_clip();
        }
        self.empty.paint(&p, self.list(), icon_note, now);
        p.reset();
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_row(&self, p: &Painter, row: &Row, r: Rect, m: Matrix3x2, op: f32, icon: &ID2D1PathGeometry1, bin: &ID2D1PathGeometry1, now: f64) {
        if op <= 0.0 {
            return;
        }
        p.with(m);
        let lead = panel::row_chrome(p, r, panel::row_fill(row.hover_bg.get(now), op));
        panel::lead_box(p, lead, op);
        p.icon(icon, lead.x + 6.0, lead.y + 6.0, 14.0, m, rgb(gfx::T2, op), false);
        p.with(m);
        panel::row_body(p, r, lead, &row.title, row.sub.as_ref(), op);
        // Its age gives way to the bin.
        let a = row.actions.get(now);
        p.set(rgb(gfx::T3, op * (1.0 - a)));
        row.age.draw(p.dc, p.brush, r.x + r.w - panel::ROW_PAD_R - row.age.width, r.y + (r.h - 12.0) / 2.0);
        if a > 0.0 {
            let del = panel::row_delete(r);
            let pop = mul(panel::action_pop(a, del.x + 12.0, del.y + 12.0), m);
            row.del.paint(p, del, pop, op * a, bin, None, now);
        }
    }
}

#[test]
fn a_note_is_named_by_its_first_lines() {
    assert_eq!(lines("\n  milk \n\n eggs\nbread"), ("milk", Some("eggs")));
    assert_eq!(lines(" \n"), ("Empty note", None));
}

/// Writing: typing, moving, selecting, undo, emoji, wrapped lines, new notes, the order, and what is kept.
#[test]
#[ignore]
fn writing_sweep() {
    use windows::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};
    let hwnd = unsafe { CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, windows::core::w!("STATIC"), windows::core::w!("sim"), WS_POPUP, 0, 0, 64, 64, None, None, None, None).unwrap() };
    let gfx = Gfx::new(hwnd).unwrap();
    let mut n = NotesPanel::new(&gfx).unwrap();
    let mut now = 1000.0;
    let mut typed = |n: &mut NotesPanel, s: &str| {
        for u in s.encode_utf16() {
            n.type_unit(u, now);
        }
        now += 5000.0;
    };
    let press = |n: &mut NotesPanel, vk: VIRTUAL_KEY, ctrl: bool, shift: bool| n.key(vk.0, ctrl, shift, 1000.0);
    n.show(1000.0);
    // The pencil: a page each; one left blank is not kept.
    for text in ["first", "second \u{1f600}", ""] {
        let _ = n.click(Hot::Write, 1000.0);
        typed(&mut n, text);
        assert_eq!(press(&mut n, VK_ESCAPE, false, false), None);
    }
    assert_eq!(n.notes.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["second \u{1f600}", "first"]);
    assert!(n.notes[0].id != n.notes[1].id && n.rows.len() == 2);
    // Search, as the clipboard: any case, Esc clears it before it closes.
    typed(&mut n, "FIR");
    assert_eq!(n.rows.iter().map(|r| r.id).collect::<Vec<_>>(), [n.notes[1].id]);
    typed(&mut n, "x");
    assert!(n.rows.is_empty());
    assert_eq!((press(&mut n, VK_ESCAPE, false, false), n.rows.len(), n.open), (None, 2, true));
    // A page: the older note, written on, is the newest.
    let _ = n.click(Hot::Row(n.notes[1].id), 1000.0);
    typed(&mut n, "!");
    assert_eq!((n.notes[0].text.as_str(), n.notes.len()), ("first!", 2));
    let _ = press(&mut n, VK_RETURN, false, false);
    typed(&mut n, "a\u{1f600}b");
    assert_eq!(n.editor.text(), "first!\na\u{1f600}b");
    // One step back over b, one over the whole emoji.
    let _ = press(&mut n, VK_LEFT, false, false);
    let _ = press(&mut n, VK_BACK, false, false);
    assert_eq!(n.editor.text(), "first!\nab");
    let _ = press(&mut n, VK_Z, true, false);
    assert_eq!(n.editor.text(), "first!\na\u{1f600}b");
    let _ = press(&mut n, VK_Y, true, false);
    assert_eq!(n.editor.text(), "first!\nab");
    // Up keeps the column; End stops before the break; Shift selects; Ctrl+C copies just that.
    let _ = press(&mut n, VK_UP, false, false);
    let _ = press(&mut n, VK_END, false, false);
    typed(&mut n, "?");
    assert_eq!(n.editor.text(), "first!?\nab");
    let _ = press(&mut n, VK_HOME, false, true);
    assert_eq!(press(&mut n, VK_C, true, false), Some(Action::Copy("first!?".into())));
    assert_eq!(press(&mut n, VK_X, true, false), Some(Action::Copy("first!?".into())));
    assert_eq!((n.editor.text().as_str(), n.notes[0].text.as_str()), ("\nab", "\nab"));
    // Ctrl+A, typed over; whole words by Ctrl+Backspace.
    let _ = press(&mut n, VK_A, true, false);
    typed(&mut n, "one two three");
    let _ = press(&mut n, VK_BACK, true, false);
    assert_eq!(n.editor.text(), "one two ");
    // A long line wraps; End and Down stay on the lines as seen, and Windows line ends become plain ones.
    let _ = press(&mut n, VK_A, true, false);
    n.paste(&format!("{}\r\nend", "word ".repeat(60)), 1000.0);
    assert!(n.editor.text().ends_with(" \nend"));
    let _ = press(&mut n, VK_HOME, true, false);
    let _ = press(&mut n, VK_END, false, false);
    typed(&mut n, "|");
    let at = n.editor.text().find('|').unwrap();
    assert!(at > 20 && at < 200, "{at}");
    let _ = press(&mut n, VK_END, true, false);
    typed(&mut n, ".");
    assert!(n.editor.text().ends_with("\nend."));
    // Too much: nothing goes in, and it says so.
    let before = n.editor.text();
    n.paste(&"x".repeat(MAX), 1000.0);
    assert!(n.editor.text() == before && n.note.is_some());
    // Emptied, it is gone on leaving; Esc is one level at a time.
    let _ = press(&mut n, VK_A, true, false);
    let _ = press(&mut n, VK_DELETE, false, false);
    assert_eq!(press(&mut n, VK_ESCAPE, false, false), None);
    assert_eq!(n.notes.len(), 1);
    // Deleting is the clipboard's: the bin at once, the Delete key on the row the arrows are on (then the next), a page's bin
    // back to the list, and Clear only when pressed again after it has unfolded.
    for text in ["a", "b", "c", "d"] {
        let _ = n.click(Hot::Write, 1000.0);
        typed(&mut n, text);
        let _ = press(&mut n, VK_ESCAPE, false, false);
    }
    let texts = |n: &NotesPanel| n.notes.iter().map(|n| n.text.clone()).collect::<Vec<_>>().join("|");
    let _ = press(&mut n, VK_DELETE, false, false);
    assert_eq!(n.notes.len(), 5, "no row is chosen yet");
    let _ = n.click(Hot::Del(n.notes[0].id), 1000.0);
    assert!(texts(&n).starts_with("c|b|a|") && n.rows.len() == 4 && n.gone.len() == 1);
    for _ in 0..2 {
        let _ = press(&mut n, VK_DOWN, false, false);
    }
    let _ = press(&mut n, VK_DELETE, false, false);
    assert!(texts(&n).starts_with("c|a|") && n.focused == Some(n.notes[1].id));
    let _ = press(&mut n, VK_RETURN, false, false);
    assert_eq!(n.editor.text(), "a");
    let _ = n.click(Hot::Delete, 1000.0);
    assert!(texts(&n).starts_with("c|") && n.notes.len() == 2 && n.editing.is_none());
    let _ = (n.click(Hot::Clear, 1000.0), n.click(Hot::Clear, 1010.0));
    assert_eq!(n.notes.len(), 2);
    let _ = n.click(Hot::Del(n.notes[0].id), 1000.0);
    // The square: the newest note, written on in place; + starts another, a blank one leaves nothing. Typing holds the island
    // open, for a while.
    n.hide(1000.0);
    assert!(n.take_changed(1000.0));
    assert_eq!((n.pad.text(), n.notes.len()), (n.notes[0].text.clone(), 1));
    n.window_focus(true, 1000.0);
    n.pad_press(500.0, 500.0, false, 1000.0);
    assert!(n.writing() && !n.keeps_open(1000.0));
    typed(&mut n, " more");
    let last = n.typed;
    assert!(n.keeps_open(last + 1000.0) && !n.keeps_open(last + LINGER_MS) && n.notes[0].text.ends_with(" more") && n.notes.len() == 1);
    n.pad_new(1000.0);
    assert!(n.pad.is_empty());
    typed(&mut n, "quick");
    let _ = press(&mut n, VK_RETURN, false, false);
    typed(&mut n, "one");
    assert_eq!((n.notes[0].text.as_str(), n.notes.len()), ("quick\none", 2));
    n.pad_new(1000.0);
    assert_eq!(press(&mut n, VK_ESCAPE, false, false), None);
    assert_eq!((n.writing(), n.notes.len(), n.pad.text().as_str()), (false, 2, "quick\none"));
    // Emptied in place, it goes, and the next newest is there. Focus gone ends the writing.
    n.pad_press(0.0, 0.0, false, 1000.0);
    let _ = (press(&mut n, VK_A, true, false), press(&mut n, VK_DELETE, false, false));
    n.window_focus(false, 1000.0);
    assert_eq!((n.writing(), n.notes.len(), n.pad.text()), (false, 1, n.notes[0].text.clone()));
    // Clear, meant.
    n.show(1000.0);
    let _ = (n.click(Hot::Clear, 5000.0), n.click(Hot::Clear, 5500.0));
    assert!(n.notes.is_empty() && n.rows.is_empty() && n.take_changed(5500.0) && n.pad.is_empty());
}
