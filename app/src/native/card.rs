//! Home tiles: layout, motion, painting and pointer controls.

use super::anim::{Ease, Prop, Spec, t};
use super::gfx::{self, Font, Gfx, Matrix3x2, Rect, Text, d2d, mul, rgb, scale_at, translate};
use super::panel::{PRESS, Part, part, part_matrix, part_moving};
use windows::Win32::Graphics::Direct2D::{
    Common::D2D1_COLOR_F,
    ID2D1DeviceContext, ID2D1PathGeometry1, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};

pub const PLAYER_SIZE: f32 = 116.0;
/// The tile grid's side padding inside the home card: the panels' content margin, so every view lines up.
pub const PLAYER_LEFT: f32 = super::panel::EDGE;
/// Three 116 DIP columns and the 54 DIP utility column, 12 DIP apart, inside the padding.
pub const HOME_W: f32 = 2.0 * PLAYER_LEFT + 3.0 * PLAYER_SIZE + 3.0 * 12.0 + 54.0;
pub const PLAYER_TOP: f32 = 8.0;
/// The shape of every wide button: a square's width and radius, a 20 px icon and the label in a row.
const FEATURE_H: f32 = 54.0;
/// Between the squares and the buttons below them, and between the two buttons that take a square's place.
const ROW_GAP: f32 = 12.0;
/// The squares are as tall as two buttons and the gap between them, so every edge is shared.
const PLAYER_H: f32 = 2.0 * FEATURE_H + ROW_GAP;
/// The open card's height: the buttons end as far above its bottom edge as the squares start below its top.
pub const CARD_H: f32 = PLAYER_TOP + PLAYER_H + ROW_GAP + FEATURE_H + PLAYER_TOP;
/// Tile corner radius, concentric with the shell: its 28 radius less the 16 side margin.
pub(super) const RADIUS: f32 = 12.0;
/// The round knob at the end of the volume and progress fills.
pub const KNOB_R: f32 = 4.5;

/// The progress row of the media square (the lyrics player draws the same): the bar from the left, the elapsed time
/// right-aligned to `right` just above it, the knob coming up while scrubbing. `with` sets a transform.
#[allow(clippy::too_many_arguments)]
pub fn paint_progress(dc: &ID2D1DeviceContext, brush: &ID2D1SolidColorBrush, with: &dyn Fn(Matrix3x2), m: Matrix3x2, bar: Rect, right: f32, frac: f32, knob: f32, elapsed: &Text, op: f32) {
    let set = |c: D2D1_COLOR_F| unsafe { brush.SetColor(&c) };
    with(m);
    set(rgb(super::gfx::T2, op));
    elapsed.draw(dc, brush, right - elapsed.width, bar.y - 4.0);
    let (y, h, r) = (bar.y, bar.h, bar.h / 2.0);
    unsafe {
        set(super::panel::white(0.14 * op));
        dc.FillRoundedRectangle(&gfx::rounded(bar.x, y, bar.w, h, r, r), brush);
        let f = frac.clamp(0.0, 1.0);
        if f > 0.0 {
            // scaleX of a rounded fill, clipped by the bar's rounded box (overflow hidden + inherited radius).
            with(mul(scale_at(f, 1.0, bar.x, y), m));
            set(rgb(super::gfx::T1, op));
            dc.FillRoundedRectangle(&gfx::rounded(bar.x, y, bar.w, h, r / f.max(0.01), r), brush);
        }
        let k = knob.max(0.0);
        if k > 0.0 {
            with(m);
            let r = KNOB_R * k;
            set(rgb(super::gfx::T1, op * k.min(1.0)));
            dc.FillEllipse(&ellipse(bar.x + bar.w * f, bar.y + bar.h / 2.0, r, r), brush);
        }
    }
}
/// What the list squares (Clipboard, Notes) share, in square coordinates. Their content keeps the media square's edge
/// (`COVER_INSET`) on every side; the header is an icon and a name; the first line is level with the song's title, the next
/// with its artist.
pub mod square {
    pub const W: f32 = 116.0;
    pub const EDGE: f32 = super::COVER_INSET;
    /// The header's icons are 16 wide with their own empty margin inside: `ink` is where theirs starts (24-unit path), so
    /// that the ink, not the box, stands on the edge.
    pub fn icon_x(ink: f32) -> f32 {
        EDGE - (ink - 1.0) * 16.0 / 24.0
    }
    pub const ICON_Y: f32 = EDGE;
    /// The name (a 15 high line), centred on the icon.
    pub const NAME: (f32, f32) = (27.0, EDGE + 0.5);
    /// The text: its size, its lines, and the middle of the first.
    pub const TEXT: f32 = 10.5;
    pub const LINE: f32 = 13.0;
    pub const FIRST: f32 = 51.0;
}
/// The media square's cover thumbnail: its side and its inset from the square's edges, the content edge (border 1 +
/// padding 8; also its corner radius's share).
pub const COVER: f32 = 28.0;
pub const COVER_INSET: f32 = 9.0;
/// The one-pixel hover rise: an ease-out, no overshoot (a bounce on a pixel reads as jitter).
pub(super) const TILE_HOVER: Spec = t(180.0, Ease::EaseOut);
/// Feature-card and standalone-button rim alpha (1 physical px, inset), at rest and hovered.
pub const RIM_REST: f32 = 0.025 * 1.17 * 1.15 * 1.1 * 1.1 * 1.2 * 1.1 * 0.84;
/// Every card's resting fill (tiles, rows, buttons, keys): clearly apart from the glass behind it.
pub const FILL_REST: f32 = 0.05;
pub const RIM_HOVER: f32 = 0.055 * 1.17 * 1.15 * 1.1 * 1.1 * 1.2 * 1.1 * 0.6;

pub const ICON_PREV: &str = "M6 5v14M19 6v12L8 12z";
pub const ICON_PLAY: &str = "M8 5v14l11-7z";
pub const ICON_PAUSE: &str = "M7 5h4v14H7zM15 5h4v14h-4z";
pub const ICON_NEXT: &str = "M18 5v14M5 6v12l11-6z";
const ICON_LENS: &str = "M4 9V5a1 1 0 0 1 1-1h4M15 4h4a1 1 0 0 1 1 1v4M20 15v4a1 1 0 0 1-1 1h-4M9 20H5a1 1 0 0 1-1-1v-4M14.4 11.2a3.2 3.2 0 1 1-6.4 0a3.2 3.2 0 1 1 6.4 0ZM13.6 13.6l2.4 2.4";
const ICON_GEAR: &str = "M19.14 12.94c.04-.31.06-.62.06-.94s-.02-.63-.07-.94l2.03-1.58a.5.5 0 0 0 .12-.64l-1.92-3.32a.5.5 0 0 0-.61-.22l-2.39.96a7.2 7.2 0 0 0-1.63-.94l-.36-2.54A.49.49 0 0 0 13.88 2h-3.76a.49.49 0 0 0-.49.42l-.36 2.54c-.59.23-1.14.55-1.63.94l-2.39-.96a.49.49 0 0 0-.61.22l-1.92 3.32a.49.49 0 0 0 .12.64l2.03 1.58c-.05.31-.08.63-.08.95s.03.64.08.95l-2.03 1.58a.49.49 0 0 0-.12.64l1.92 3.32c.12.2.37.29.61.22l2.39-.96c.49.39 1.04.71 1.63.94l.36 2.54c.04.24.24.42.49.42h3.76c.25 0 .45-.18.49-.42l.36-2.54c.59-.23 1.14-.55 1.63-.94l2.39.96c.24.09.49-.02.61-.22l1.92-3.32a.5.5 0 0 0-.12-.64l-2.02-1.58zM12 15.5a3.5 3.5 0 1 1 0-7 3.5 3.5 0 0 1 0 7z";
pub const ICON_SPEAKER: &str = "M3 9v6h4l5 4V5L7 9z";
pub const ICON_ARC: [&str; 3] = ["M15 9.5a3.5 3.5 0 0 1 0 5", "M17.5 7a7 7 0 0 1 0 10", "M20 4.5a10.5 10.5 0 0 1 0 15"];

/// What the pointer can hit in the open island.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    MediaTitle,
    Prev,
    Toggle,
    Next,
    Clip,
    /// A recent copy in the Clipboard square, by its history id (clip_tile.rs).
    ClipRow(u64),
    /// The Notes square's name: opens the panel.
    Notes,
    /// Its text, written on in place, and its + (notes.rs).
    NotePad,
    NoteNew,
    Lens,
    /// The 2FA square: opens the codes panel.
    Codes,
    Gear,
    Find,
    Calc,
    /// A control of the Timer tile (countdown.rs, which draws and hit-tests it).
    Timer(super::countdown::Spot),
    /// The progress bar.
    Seek,
    /// Empty space in the media square: opens the lyrics panel.
    Media,
}

impl Hit {
    /// The tile that shrinks as a whole when this is pressed (the transport and a tile's own controls press alone).
    fn tile(self) -> Option<Tile> {
        Some(match self {
            Hit::Media => Tile::Media, Hit::Clip => Tile::Clip, Hit::Notes => Tile::Notes, Hit::Find => Tile::Find,
            // The Timer tile's empty space presses the whole tile, as the Clipboard square's does.
            Hit::Timer(super::countdown::Spot::Expand) => Tile::Timer,
            Hit::Lens => Tile::Lens, Hit::Calc => Tile::Calc, Hit::Gear => Tile::Gear, Hit::Codes => Tile::Codes,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Media, Clip, Notes, Find, Timer, Lens, Calc, Gear, Codes,
}

impl Tile {
    const ALL: [Self; 9] = [Self::Media, Self::Clip, Self::Notes, Self::Find, Self::Timer, Self::Lens, Self::Calc, Self::Gear, Self::Codes];

    pub fn at(x: f32, y: f32) -> Option<Self> {
        Self::ALL.into_iter().find(|tile| tile.rect().contains(x, y))
    }

    fn rect(self) -> Rect {
        match self {
            Self::Media => Card::media_box(),
            Self::Clip => Card::clip_square(),
            Self::Notes => Card::notes_square(),
            Self::Find => Card::find_box(),
            Self::Timer => Card::timer_box(),
            Self::Lens => Card::lens_box(),
            Self::Gear => Card::utility_box(0),
            Self::Codes => Card::utility_box(1),
            Self::Calc => Card::utility_box(2),
        }
    }
}

/// An entrance's targets: closed, (0, its rest pose) with `closed` timings; open, (1, 0, 1) with `opened` timings.
fn set_part(p: &mut Part, open: bool, closed: (Spec, Spec), opened: (Spec, Spec), now: f64) {
    let (o, tf) = if open { opened } else { closed };
    p.0.set(if open { 1.0 } else { 0.0 }, o, now);
    p.1.set(if open { 0.0 } else { p.3 }, tf, now);
    p.2.set(if open { 1.0 } else { p.4 }, tf, now);
}

pub struct Card {
    /// Each tile's entrance, by `Tile as usize`; the media square's inner parts have their own.
    enter: [Part; Tile::ALL.len()],
    progress: Part,
    details: Part,
    controls: Part,
    /// Each tile's press as a whole (empty space in the media, Clipboard and Notes squares opens the lyrics / the full list).
    press: [Prop; Tile::ALL.len()],
    hot_tile: Option<Tile>,
    tile_hover: [Prop; Tile::ALL.len()],
    tile_glow: [Prop; Tile::ALL.len()],
    /// Previous, play/pause, next (shared with the lyrics panel).
    transport: Transport,
    pub muted: bool,
    pub volume: f32,
    /// The progress bar is held, at this fraction of the track.
    pub seeking: Option<f32>,
    /// The player takes a new position (and the track has a length).
    pub seekable: bool,
    /// The progress bar's knob, shown under the pointer.
    scrub: Prop,
    pub hot: Option<Hit>,
    pub pressed: Option<Hit>,
    // text
    small: Font,
    artist_font: Font,
    elapsed: Text,
    shown_secs: i64,
    artist: Text,
    lens_text: Text,
    find_text: Text,
    // icons
    icons: Icons,
    pub progress_frac: f32,
    pub session: bool,
    pub playing: bool,
    pub artist_visible: bool,
    pub error: bool,
    pub can: [bool; 3],
    /// One device pixel in card units (1 / (DPI scale x zoom)), set by the island each frame, for the hover rise.
    pub pixel: std::cell::Cell<f32>,
}

struct Icons {
    prev: ID2D1PathGeometry1,
    play: ID2D1PathGeometry1,
    pause: ID2D1PathGeometry1,
    next: ID2D1PathGeometry1,
    lens: ID2D1PathGeometry1,
    find: ID2D1PathGeometry1,
    calc: ID2D1PathGeometry1,
    gear: ID2D1PathGeometry1,
    codes: ID2D1PathGeometry1,
}

impl Card {
    pub fn new(gfx: &Gfx) -> windows::core::Result<Card> {
        let dw = &gfx.dwrite;
        let path = |d: &str| gfx::svg_path(&gfx.factory, d);
        let card_font = Font::new(dw, 11.0, 500.0, 15.0, false, 0.0)?;
        let small = Font::new(dw, 9.0, 400.0, 12.0, true, 0.0)?;
        let artist_font = Font::new(dw, 10.0, 400.0, 11.0, false, 0.0)?;
        Ok(Card {
            enter: std::array::from_fn(|_| part(8.0, 0.94)),
            progress: part(6.0, 0.96),
            details: part(8.0, 1.0),
            controls: part(10.0, 0.9),
            press: [Prop::new(1.0); Tile::ALL.len()],
            hot_tile: None,
            tile_hover: [Prop::new(0.0); Tile::ALL.len()],
            tile_glow: [Prop::new(0.0); Tile::ALL.len()],
            transport: Transport::new(),
            muted: false,
            volume: 0.5,
            seeking: None,
            seekable: false,
            scrub: Prop::new(0.0),
            hot: None,
            pressed: None,
            elapsed: small.layout(dw, "0:00")?,
            shown_secs: 0,
            artist: artist_font.layout(dw, "")?,
            lens_text: card_font.layout(dw, "Search image")?,
            find_text: card_font.layout(dw, "Search files")?,
            small,
            artist_font,
            icons: Icons {
                prev: path(ICON_PREV)?,
                play: path(ICON_PLAY)?,
                pause: path(ICON_PAUSE)?,
                next: path(ICON_NEXT)?,
                lens: path(ICON_LENS)?,
                find: path(super::panel::ICON_SEARCH)?,
                calc: path(super::calc::ICON_CALC)?,
                gear: path(ICON_GEAR)?,
                codes: path(super::codes::ICON_SHIELD)?,
            },
            progress_frac: 0.0,
            session: false,
            playing: false,
            artist_visible: false,
            error: false,
            can: [false; 3],
            pixel: std::cell::Cell::new(1.0),
        })
    }

    /// The open card's elements.
    pub fn style(&mut self, open: bool, view: bool, now: f64) {
        use super::anim::{island_t as t, island_td as td};
        let sp = Ease::spring(open);
        let e = Ease::Ease;
        // Closing, everything fades together (250 ms) while shrinking with the glass (`Island::fit`): nothing is sliced.
        let closed = |tf: f32| (t(250.0, e), t(tf, sp));
        let opened = |d: f32, tf: f32| (td(220.0, e, d), td(tf, sp, d));
        // The squares enter once the growing glass reaches under them; the media square's own parts follow it.
        set_part(
            &mut self.enter[Tile::Media as usize],
            open,
            closed(768.0),
            (td(280.0, Ease::EaseInOut, 100.0), td(768.0, sp, 100.0)),
            now,
        );
        set_part(&mut self.progress, open, closed(500.0), opened(210.0, 640.0), now);
        set_part(&mut self.details, open, closed(500.0), opened(150.0, 640.0), now);
        set_part(&mut self.controls, open, closed(512.0), opened(170.0, 704.0), now);
        set_part(&mut self.enter[Tile::Clip as usize], open, closed(768.0), opened(140.0, 768.0), now);
        set_part(&mut self.enter[Tile::Notes as usize], open, closed(768.0), opened(180.0, 768.0), now);
        // Whatever reaches low or far in the card enters once the glass has grown past it.
        for (tile, delay) in [(Tile::Gear, 280.0), (Tile::Lens, 300.0), (Tile::Find, 300.0), (Tile::Calc, 300.0), (Tile::Timer, 300.0), (Tile::Codes, 300.0)] {
            set_part(&mut self.enter[tile as usize], open, closed(768.0), opened(delay, 768.0), now);
        }
        if view {
            // A panel view takes over: the home tiles fade and shrink away (110 / 260 ms).
            let away = (t(110.0, e), t(260.0, Ease::EaseOut));
            for el in &mut self.enter {
                el.0.set(0.0, away.0, now);
                el.1.set(0.0, away.1, now);
                el.2.set(0.94, away.1, now);
            }
        }
        if !open {
            self.hot = None;
            self.pressed = None;
            self.seeking = None;
        }
        self.style_buttons(now);
    }

    fn style_buttons(&mut self, now: f64) {
        let down = self.hot.filter(|&h| self.pressed == Some(h) && self.enabled(h)).and_then(Hit::tile);
        for (tile, press) in Tile::ALL.into_iter().zip(&mut self.press) {
            let down = down == Some(tile);
            press.set_shell(if down { PRESS } else { 1.0 }, super::anim::control_scale(down), now);
        }
        let index = |h: Option<Hit>| match h { Some(Hit::Prev) => Some(0), Some(Hit::Toggle) => Some(1), Some(Hit::Next) => Some(2), _ => None };
        let can = self.can.map(|c| self.session && c);
        self.transport.style(can, index(self.hot), index(self.pressed), now);
        let held = self.seeking.is_some() || (self.seekable && self.hot == Some(Hit::Seek));
        let knob = if self.seeking.is_some() { 1.2 } else if held { 1.0 } else { 0.0 };
        self.scrub.set(knob, t(200.0, Ease::EaseOut), now);
    }

    #[cfg(test)]
    pub fn shown_secs(&self) -> i64 {
        self.shown_secs
    }

    pub fn set_seeking(&mut self, at: Option<f32>, now: f64) {
        self.seeking = at;
        self.style_buttons(now);
    }

    /// The progress bar, island-relative.
    pub(super) fn seek_bar() -> Rect {
        let m = Card::media_box();
        Rect::new(m.x + 9.0, m.y + 80.0, 68.0, 4.0)
    }

    /// The fraction of the track under a pointer at island-relative x.
    pub fn seek_at(x: f32) -> f32 {
        let bar = Card::seek_bar();
        ((x - bar.x) / bar.w).clamp(0.0, 1.0)
    }

    pub fn set_pointer(&mut self, hot: Option<Hit>, pressed: Option<Hit>, now: f64) {
        if hot != self.hot || pressed != self.pressed {
            self.hot = hot;
            self.pressed = pressed;
            self.style_buttons(now);
        }
    }

    pub fn set_hot_tile(&mut self, tile: Option<Tile>, now: f64) {
        if self.hot_tile != tile {
            if let Some(old) = self.hot_tile {
                self.tile_hover[old as usize].set(0.0, super::anim::HOVER_OUT, now);
                self.tile_glow[old as usize].set(0.0, super::anim::HOVER_OUT, now);
            }
            if let Some(new) = tile {
                self.tile_hover[new as usize].set(1.0, TILE_HOVER, now);
                self.tile_glow[new as usize].set(1.0, super::anim::CONTROL_HOVER, now);
            }
            self.hot_tile = tile;
        }
    }

    /// The hover rise: one whole device pixel, so the tile's backing, icon and (pixel-snapped) text move as one, in one
    /// step, instead of drifting apart for a moment.
    pub fn tile_matrix(&self, tile: Tile, now: f64) -> Matrix3x2 {
        translate(0.0, -self.tile_hover[tile as usize].get(now).round() * self.pixel.get())
    }

    fn enter(&self, tile: Tile) -> &Part {
        &self.enter[tile as usize]
    }

    fn tile_transform(&self, tile: Tile, now: f64) -> Matrix3x2 {
        let r = tile.rect();
        let m = mul(self.tile_matrix(tile, now), part_matrix(self.enter(tile), r, now));
        let s = self.press[tile as usize].get(now);
        mul(scale_at(s, s, r.x + r.w / 2.0, r.y + r.h / 2.0), m)
    }

    pub fn set_media(&mut self, gfx: &Gfx, session: bool, playing: bool, artist: Option<&str>, can: [bool; 3], now: f64) {
        self.session = session;
        self.playing = playing;
        self.can = can;
        let empty = artist.map_or(self.artist.text.is_empty(), str::is_empty);
        if let Some(a) = artist {
            self.set_artist_text(gfx, a);
        }
        self.artist_visible = session && !empty;
        self.style_buttons(now);
    }

    pub fn set_artist_text(&mut self, gfx: &Gfx, text: &str) {
        self.artist_font.relayout(&gfx.dwrite, &mut self.artist, text);
    }

    /// Progress: elapsed seconds and the fraction; returns true when the text changed.
    pub fn set_progress(&mut self, gfx: &Gfx, now_secs: f64, duration: f64) -> bool {
        self.progress_frac = if duration > 0.0 { (now_secs / duration) as f32 } else { 0.0 };
        let secs = now_secs.floor() as i64;
        if secs != self.shown_secs || self.elapsed.text.is_empty() {
            self.shown_secs = secs;
            if let Ok(text) = self.small.layout(&gfx.dwrite, &format!("{}:{:02}", secs / 60, secs % 60)) {
                self.elapsed = text;
            }
            return true;
        }
        false
    }

    pub fn animating(&self, now: f64) -> bool {
        self.enter.iter().chain([&self.progress, &self.details, &self.controls]).any(|e| part_moving(e, now))
    }

    /// Hover, press and control motion that stays inside its tile: the moving tiles' boxes (island-relative), repainted alone.
    pub fn local_motion(&self, now: f64) -> Rect {
        let moving = |&tile: &Tile| {
            let i = tile as usize;
            self.press[i].moving(now) || self.tile_hover[i].moving(now) || self.tile_glow[i].moving(now)
                || tile == Tile::Media && (self.transport.moving(now) || self.scrub.moving(now))
        };
        Tile::ALL.into_iter().filter(moving).fold(Rect::default(), |r, t| r.union(t.rect()))
    }

    /// True once every element is fully closed (nothing of the card to paint).
    fn hidden(&self, now: f64) -> bool {
        self.enter.iter().all(|e| e.0.get(now) <= 0.0)
    }

    // ---------------------------------------------------------------- geometry (island-relative, untransformed)

    pub fn media_box() -> Rect {
        Card::card_box(0)
    }
    /// The cover: a thumbnail in the media square's top-right corner, the waveform's mirror at the other end of its row
    /// (same height, same margin); its right edge is the elapsed time's, its corners concentric with the square's.
    pub fn cover_box() -> Rect {
        let m = Card::media_box();
        Rect::new(m.x + m.w - COVER_INSET - COVER, m.y + COVER_INSET, COVER, COVER)
    }
    /// The square of column `i` (media, Clipboard, Notes).
    fn card_box(i: usize) -> Rect {
        Rect::new(PLAYER_LEFT + i as f32 * (PLAYER_SIZE + 12.0), PLAYER_TOP, PLAYER_SIZE, PLAYER_H)
    }
    /// A wide button: column 0-2, row 2 (below the squares; rows 0 and 1 are the utility column's, beside them).
    fn feature_box(column: usize, row: usize) -> Rect {
        Rect { y: PLAYER_TOP + row as f32 * (FEATURE_H + ROW_GAP), h: FEATURE_H, ..Card::card_box(column) }
    }
    /// The Clipboard square, beside the media square.
    pub fn clip_square() -> Rect {
        Card::card_box(1)
    }
    /// The Notes square, beside the Clipboard square.
    pub fn notes_square() -> Rect {
        Card::card_box(2)
    }
    /// Under the Clipboard square.
    pub fn find_box() -> Rect {
        Card::feature_box(1, 2)
    }
    /// Under the media square.
    pub fn timer_box() -> Rect {
        Card::feature_box(0, 2)
    }
    /// Under the Notes square.
    pub fn lens_box() -> Rect {
        Card::feature_box(2, 2)
    }
    /// The controls row: centered at the bottom of the media square (padding box = card inset by its 1 px border).
    fn controls_box() -> Rect {
        let m = Card::media_box();
        Rect::new(m.x + 1.0 + 57.0 - 36.0, m.y + m.h - 1.0 - 2.0 - 24.0, 72.0, 24.0)
    }
    fn control_rect(i: usize) -> Rect {
        let c = Card::controls_box();
        Transport::rect(i, c.x, c.y)
    }
    /// Quarter-size utility tiles share their neighbours' rows and the common 12 DIP gap.
    pub fn utility_box(row: usize) -> Rect {
        let b = Card::feature_box(2, row);
        Rect::new(b.x + b.w + ROW_GAP, b.y, FEATURE_H, FEATURE_H)
    }
    /// Artist clip box (`.player-artist`), island-relative.
    pub fn artist_box() -> Rect {
        let m = Card::media_box();
        Rect::new(m.x + 1.0 + 8.0, m.y + 1.0 + 58.0, 98.0, 11.0)
    }

    /// The element under (x, y), island-relative, open layout.
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        // The bar's target is far taller than its 4 DIPs, and a little past its ends: easy to catch.
        let bar = Card::seek_bar();
        let spots = [
            (Card::control_rect(0), Hit::Prev), (Card::control_rect(1), Hit::Toggle), (Card::control_rect(2), Hit::Next),
            (Rect::new(bar.x - 6.0, bar.y - 8.0, bar.w + 12.0, 20.0), Hit::Seek),
            (Card::clip_square(), Hit::Clip), (Card::notes_square(), Hit::Notes), (Card::lens_box(), Hit::Lens), (Card::find_box(), Hit::Find),
            (Card::media_box(), Hit::Media), (Card::utility_box(0), Hit::Gear), (Card::utility_box(1), Hit::Codes), (Card::utility_box(2), Hit::Calc),
        ];
        spots.into_iter().find(|(r, _)| r.contains(x, y)).map(|(_, hit)| hit)
    }

    pub fn enabled(&self, hit: Hit) -> bool {
        match hit {
            Hit::Prev => self.session && self.can[0],
            Hit::Toggle => self.session && self.can[1],
            Hit::Next => self.session && self.can[2],
            Hit::Seek => self.session && self.seekable,
            Hit::Media => self.session,
            _ => true,
        }
    }

    /// Rectangles that change when the progress text or bar updates (island-relative).
    pub fn progress_rect() -> Rect {
        let m = Card::media_box();
        Rect::new(m.x, m.y + 72.0, m.w, 20.0)
    }
    // ---------------------------------------------------------------- painting

    pub fn paint(&self, dc: &ID2D1DeviceContext, brush: &ID2D1SolidColorBrush, round: &ID2D1StrokeStyle, base: Matrix3x2, island: Rect, open: bool, dirty: Rect, accent: [f32; 3], now: f64, paint_artwork: impl FnOnce(Rect, f32, f32)) {
        if !open && self.hidden(now) {
            return;
        }
        // Only what touches the repainted rectangle (entrance transforms move things by a few px: generous margin).
        let touches = |r: Rect| dirty.intersects(Rect::new(island.x + r.x, island.y + r.y, r.w, r.h).inflate(16.0));
        let o = translate(island.x, island.y);
        let set = |c: D2D1_COLOR_F| unsafe { brush.SetColor(&c) };
        let with = |m: Matrix3x2| unsafe { dc.SetTransform(&d2d(mul(mul(m, o), base))) };
        let white = |a: f32| rgb(0xffffff, a);
        let rim = |tile: Tile, r: Rect, op: f32| {
            let width = gfx::foreground_pixel(); let inset = width * 0.5;
            let hover = self.tile_glow[tile as usize].get(now).clamp(0.0, 1.0);
            set(white((RIM_REST + (RIM_HOVER - RIM_REST) * hover) * op));
            gfx::draw_smooth(dc, r.x + inset, r.y + inset, r.w - width, r.h - width, RADIUS - inset, brush, width);
        };
        let card_bg = |tile: Tile, r: Rect, op: f32| {
            let glow = self.tile_glow[tile as usize].get(now) * op * 0.35;
            if glow > 0.0 {
                // Sample the soft falloff outside the tile using the existing brush, with no blur surface.
                for (i, alpha) in [0.13, 0.08, 0.046, 0.023, 0.010, 0.004].into_iter().enumerate() {
                    let offset = 1.0 + 2.0 * i as f32;
                    let edge = r.inflate(offset);
                    let radius = RADIUS + offset;
                    set(gfx::color(accent[0], accent[1], accent[2], alpha * glow));
                    gfx::draw_smooth(dc, edge.x, edge.y, edge.w, edge.h, radius, brush, 2.0);
                }
            }
            set(white((FILL_REST + 0.04 * self.tile_glow[tile as usize].get(now)) * op));
            gfx::fill_smooth(dc, r.x, r.y, r.w, r.h, RADIUS, brush);
            if tile != Tile::Media { rim(tile, r, op); }
        };
        let icon = |g: &ID2D1PathGeometry1, m: Matrix3x2, color: u32, op: f32, stroke: Option<f32>| unsafe {
            with(m);
            set(rgb(color, op));
            gfx::foreground(dc, brush, || match stroke {
                Some(w) => dc.DrawGeometry(g, brush, w, round),
                None => dc.FillGeometry(g, brush, None),
            });
        };

        // Media square (z-index 1) with its progress, artist and controls.
        let m = Card::media_box();
        let mm = self.tile_transform(Tile::Media, now);
        let mop = self.enter(Tile::Media).0.get(now);
        if mop > 0.0 && touches(m) {
            with(mm);
            card_bg(Tile::Media, m, mop);
            let k = Card::cover_box();
            paint_artwork(k, mop, island.y + (k.y + k.h) * mm.M22 + mm.M32);
            with(mm); rim(Tile::Media, m, mop);
            // Progress (hidden without a session).
            let pop = mop * self.progress.0.get(now);
            if self.session && pop > 0.0 {
                let row = Rect::new(m.x + 9.0, m.y + 76.0, 98.0, 12.0);
                let pm = mul(part_matrix(&self.progress, row, now), mm);
                paint_progress(dc, brush, &with, pm, Card::seek_bar(), row.x + row.w, self.progress_frac, self.scrub.get(now), &self.elapsed, pop);
            }
            // Artist is a compositor layer (island.rs); controls here.
            let cop = mop * self.controls.0.get(now);
            if cop > 0.0 {
                let cm = mul(part_matrix(&self.controls, Card::controls_box(), now), mm);
                let c = Card::controls_box();
                self.transport.paint(dc, brush, round, [&self.icons.prev, &self.icons.play, &self.icons.pause, &self.icons.next], self.playing, (c.x, c.y), cop, self.pixel.get(), |m| mul(mul(mul(m, cm), o), base), now);
            }
        }

        // Then the other tiles: the Clipboard, Notes and Timer backgrounds (their contents are painted over them,
        // clip_tile.rs, notes.rs, countdown.rs), the wide buttons (icon and label), the right column's squares (an icon).
        for (tile, text, glyph) in [
            (Tile::Clip, None, None),
            (Tile::Notes, None, None),
            (Tile::Lens, Some(&self.lens_text), Some(&self.icons.lens)),
            (Tile::Find, Some(&self.find_text), Some(&self.icons.find)),
            (Tile::Timer, None, None),
            (Tile::Codes, None, Some(&self.icons.codes)),
            (Tile::Calc, None, Some(&self.icons.calc)),
            (Tile::Gear, None, Some(&self.icons.gear)),
        ] {
            let b = tile.rect();
            let op = self.enter(tile).0.get(now);
            if op <= 0.0 || !touches(b) {
                continue;
            }
            let cm = self.tile_transform(tile, now);
            with(cm);
            card_bg(tile, b, op);
            let Some(g) = glyph else { continue };
            let stroke = Some(gfx::icon_stroke(20.0) * 24.0 / 20.0);
            if let Some(text) = text {
                let (inner_x, inner_y, inner_w, inner_h) = (b.x + 1.0, b.y + 1.0, b.w - 2.0, b.h - 2.0);
                // Row: 20 px icon, 8 px gap, text.
                let row_w = 20.0 + 8.0 + text.width;
                let x = inner_x + (inner_w - row_w) / 2.0;
                icon(g, mul(mul(scale_at(20.0 / 24.0, 20.0 / 24.0, 0.0, 0.0), translate(x, inner_y + (inner_h - 20.0) / 2.0)), cm), 0xf3f3f3, op, stroke);
                with(cm);
                set(rgb(super::gfx::T1, op));
                text.draw(dc, brush, x + 28.0, inner_y + (inner_h - 15.0) / 2.0);
            } else {
                // A hair off the pixel boundary the gear's edge falls on up here: a tie there drew one pixel differently by frame.
                let im = mul(mul(scale_at(20.0 / 24.0, 20.0 / 24.0, 0.0, 0.0), translate(b.x + 17.01, b.y + 17.01)), cm);
                icon(g, im, 0xf3f3f3, op, if tile == Tile::Gear { None } else { stroke });
            }
        }
        with(translate(0.0, 0.0));
    }

    /// Trace fields (`"name":[x,y,w,h,opacity]`, window DIPs, transformed bounds, effective opacity) like the probe's.
    pub fn record(&self, island: Rect, now: f64) -> String {
        let field = |name: &str, r: Rect, m: Matrix3x2, op: f32| super::panel::trace_field(name, r, m, island, op);
        let mm = self.tile_transform(Tile::Media, now);
        let mop = self.enter(Tile::Media).0.get(now);
        let m = Card::media_box();
        let row = Rect::new(m.x + 9.0, m.y + 76.0, 98.0, 12.0);
        let mut out = vec![
            field("media", m, mm, mop),
            field("progress", row, mul(part_matrix(&self.progress, row, now), mm), if self.session { mop * self.progress.0.get(now) } else { 0.0 }),
            field("details", Card::artist_box(), mul(part_matrix(&self.details, Card::artist_box(), now), mm), if self.artist_visible { mop * self.details.0.get(now) } else { 0.0 }),
            field("controls", Card::controls_box(), mul(part_matrix(&self.controls, Card::controls_box(), now), mm), mop * self.controls.0.get(now)),
        ];
        for (name, tile) in [("clipcard", Tile::Clip), ("notes", Tile::Notes), ("lens", Tile::Lens), ("findcard", Tile::Find), ("calccard", Tile::Calc), ("timercard", Tile::Timer), ("codes", Tile::Codes), ("gear", Tile::Gear)] {
            out.push(field(name, tile.rect(), self.tile_transform(tile, now), self.enter(tile).0.get(now)));
        }
        out.join(",")
    }

    /// The Clipboard, Notes or Timer tile's transform and opacity (its contents follow it).
    pub fn tile_state(&self, tile: Tile, now: f64) -> (Matrix3x2, f32) {
        (self.tile_transform(tile, now), self.enter(tile).0.get(now))
    }

    pub fn media_opacity(&self, now: f64) -> f32 {
        self.enter(Tile::Media).0.get(now)
    }

    /// The media square's transform and opacity (the artist layer follows it).
    pub fn media_transform(&self, now: f64) -> (Matrix3x2, f32) {
        let mm = self.tile_transform(Tile::Media, now);
        let details = part_matrix(&self.details, Card::artist_box(), now);
        (mul(details, mm), self.enter(Tile::Media).0.get(now) * self.details.0.get(now))
    }

    pub fn artist(&self) -> &Text {
        &self.artist
    }

    /// `.player-artist` color: about 50 % white, or #d0d0d0 while a control error is shown.
    pub fn artist_gray(&self) -> f32 {
        // T3 (the error reads brighter).
        if self.error { 208.0 } else { (gfx::T3 & 0xff) as f32 }
    }
}

/// Previous, play/pause and next, as both players draw them (the media square, the lyrics panel's header): 20 / 24 / 20
/// circles 4 apart in a 72 x 24 box, filled and outlined icons, a whole-pixel rise and a glow on hover, a press, and
/// a fade to 28 % when the player can't.
pub struct Transport {
    hover: [Prop; 3],
    press: [Prop; 3],
    enabled: [Prop; 3],
}

impl Transport {
    pub const W: f32 = 72.0;
    pub const H: f32 = 24.0;

    pub fn new() -> Transport {
        Transport { hover: std::array::from_fn(|_| Prop::new(0.0)), press: std::array::from_fn(|_| Prop::new(1.0)), enabled: std::array::from_fn(|_| Prop::new(0.28)) }
    }

    /// Button `i` of the box whose top-left is (x, y).
    pub fn rect(i: usize, x: f32, y: f32) -> Rect {
        match i {
            0 => Rect::new(x, y + 2.0, 20.0, 20.0),
            1 => Rect::new(x + 24.0, y, 24.0, 24.0),
            _ => Rect::new(x + 52.0, y + 2.0, 20.0, 20.0),
        }
    }

    /// What the player allows, and the pointer (button indices; a disabled one never lights).
    pub fn style(&mut self, can: [bool; 3], hot: Option<usize>, pressed: Option<usize>, now: f64) {
        for i in 0..3 {
            let over = can[i] && hot == Some(i);
            let down = over && pressed == Some(i);
            self.hover[i].set(if over { 1.0 } else { 0.0 }, super::anim::hover(over, super::anim::CONTROL_HOVER), now);
            self.press[i].set_shell(if down { super::panel::PRESS } else { 1.0 }, super::anim::control_scale(down), now);
            self.enabled[i].set(if can[i] { 1.0 } else { 0.28 }, t(160.0, Ease::Ease), now);
        }
    }

    /// Straight to where it is going (nothing on screen to animate).
    pub fn settle(&mut self) {
        for p in self.hover.iter_mut().chain(&mut self.press).chain(&mut self.enabled) {
            p.snap(p.target());
        }
    }

    pub fn moving(&self, now: f64) -> bool {
        self.hover.iter().chain(&self.press).chain(&self.enabled).any(|p| p.moving(now))
    }

    /// `icons`: previous, play, pause, next; `at`: the box's top-left; `pixel`: one device pixel (the rise);
    /// `place`: the box's local transform to the target's.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, dc: &ID2D1DeviceContext, brush: &ID2D1SolidColorBrush, round: &ID2D1StrokeStyle, icons: [&ID2D1PathGeometry1; 4], playing: bool, at: (f32, f32), op: f32, pixel: f32, place: impl Fn(Matrix3x2) -> Matrix3x2, now: f64) {
        for i in 0..3 {
            let r = Transport::rect(i, at.0, at.1);
            let s = self.press[i].get(now);
            let hover = self.hover[i].get(now);
            let lift = translate(0.0, -hover.round() * pixel);
            let bm = mul(scale_at(s, s, r.x + r.w / 2.0, r.y + r.h / 2.0), lift);
            let op = op * self.enabled[i].get(now);
            unsafe {
                dc.SetTransform(&d2d(place(bm)));
                brush.SetColor(&rgb(0xffffff, (0.04 + 0.1 * hover) * op));
                dc.FillEllipse(&ellipse(r.x + r.w / 2.0, r.y + r.h / 2.0, r.w / 2.0, r.h / 2.0), brush);
            }
            // Content box: border 1 + padding 4 (5 for play/pause).
            let pad = if i == 1 { 6.0 } else { 5.0 };
            let size = r.w - 2.0 * pad;
            let g = match i { 0 => icons[0], 1 if playing => icons[2], 1 => icons[1], _ => icons[3] };
            let im = mul(mul(scale_at(size / 24.0, size / 24.0, 0.0, 0.0), translate(r.x + pad, r.y + pad)), bm);
            unsafe {
                dc.SetTransform(&d2d(place(im)));
                brush.SetColor(&rgb(0xf3f3f3, op));
                gfx::foreground(dc, brush, || {
                    dc.FillGeometry(g, brush, None);
                    dc.DrawGeometry(g, brush, gfx::icon_stroke(size) * 24.0 / size, round);
                });
            }
        }
    }
}

/// The speaker glyph of the lyrics panel's volume control: one, two or three waves by thirds of the level, fading; muted or at zero, a line that draws itself across, cut out of the
/// speaker so it reads on any surface.
pub struct Speaker {
    arcs: [Prop; 3],
    slash: Prop,
}

impl Speaker {
    pub fn new() -> Speaker {
        Speaker { arcs: std::array::from_fn(|i| Prop::new(if i < 2 { 1.0 } else { 0.0 })), slash: Prop::new(0.0) }
    }

    pub fn set(&mut self, level: f32, muted: bool, now: f64) {
        let v = (level.clamp(0.0, 1.0) * 100.0).round();
        let shown = if v <= 33.0 { 1 } else if v <= 66.0 { 2 } else { 3 };
        for (i, a) in self.arcs.iter_mut().enumerate() {
            a.set(if shown > i { 1.0 } else { 0.0 }, t(250.0, Ease::Ease), now);
        }
        self.slash.set(if muted || v == 0.0 { 1.0 } else { 0.0 }, t(250.0, Ease::EaseOut), now);
    }

    /// Straight to where it is going (nothing on screen to animate).
    pub fn settle(&mut self) {
        for arc in &mut self.arcs { arc.snap(arc.target()); }
        self.slash.snap(self.slash.target());
    }

    pub fn moving(&self, now: f64) -> bool {
        self.arcs.iter().any(|a| a.moving(now)) || self.slash.moving(now)
    }

    /// `m`: the 24-unit icon box to the target (complete); `size`: its nominal drawn size, for the stroke.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, dc: &ID2D1DeviceContext, brush: &ID2D1SolidColorBrush, round: &ID2D1StrokeStyle, speaker: &ID2D1PathGeometry1, arcs: &[ID2D1PathGeometry1; 3], m: Matrix3x2, size: f32, color: D2D1_COLOR_F, now: f64) {
        use windows::Win32::Graphics::Direct2D::{D2D1_LAYER_PARAMETERS1, D2D1_PRIMITIVE_BLEND_COPY, Common::D2D_RECT_F};
        let stroke = gfx::icon_stroke(size) * 24.0 / size;
        let d = self.slash.get(now).clamp(0.0, 1.0);
        let set = |a: f32| unsafe { brush.SetColor(&D2D1_COLOR_F { a: color.a * a, ..color }) };
        unsafe {
            dc.SetTransform(&d2d(m));
            if d > 0.0 {
                let layer = D2D1_LAYER_PARAMETERS1 { contentBounds: D2D_RECT_F { left: -2.0, top: -2.0, right: 26.0, bottom: 26.0 }, opacity: 1.0, ..Default::default() };
                dc.PushLayer(&layer, None);
            }
            set(1.0);
            gfx::foreground(dc, brush, || dc.FillGeometry(speaker, brush, None));
            for (arc, a) in arcs.iter().zip(&self.arcs) {
                set(a.get(now));
                gfx::foreground(dc, brush, || dc.DrawGeometry(arc, brush, stroke, round));
            }
            if d > 0.0 {
                let (from, to) = (d2d(gfx::Pt { x: 3.0, y: 3.0 }), d2d(gfx::Pt { x: 3.0 + 18.0 * d, y: 3.0 + 18.0 * d }));
                // The gap: cleared out of the layer, then the line in it.
                let blend = dc.GetPrimitiveBlend();
                dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
                brush.SetColor(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });
                dc.DrawLine(from, to, brush, 4.0, round);
                dc.SetPrimitiveBlend(blend);
                set(1.0);
                dc.DrawLine(from, to, brush, 1.5, round);
                dc.PopLayer();
            }
        }
    }
}

fn ellipse(x: f32, y: f32, rx: f32, ry: f32) -> windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
    windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE { point: d2d(gfx::Pt { x, y }), radiusX: rx, radiusY: ry }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_share_every_edge_with_the_squares() {
        let (square, below) = (Card::media_box(), Card::find_box());
        let [top, middle, last] = [0, 1, 2].map(Card::utility_box);
        // Two utility squares fill a square's height; the row below keeps the same gap and the same margin as above.
        assert_eq!((top.y, middle.y + middle.h), (square.y, square.y + square.h));
        assert_eq!(middle.y - (top.y + top.h), below.y - (square.y + square.h));
        assert_eq!((last.y, last.h), (below.y, below.h));
        assert_eq!([Card::timer_box().x, below.x, Card::lens_box().x], [square.x, Card::clip_square().x, Card::notes_square().x]);
        assert_eq!((below.w, Card::notes_square().w), (square.w, square.w));
        assert_eq!(CARD_H - (below.y + below.h), square.y);
    }
}
