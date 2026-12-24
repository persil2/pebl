//! Clawd: the pixel mascot, one renderer for the idle pill and his panel. A scene is a function of the frames since
//! its state began, so both places always show the same moment. Asleep he settles, then stays still and costs nothing.
use super::gfx;
use windows::Win32::Graphics::Direct2D::{
    Common::D2D_RECT_F,
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ELLIPSE, ID2D1DeviceContext, ID2D1SolidColorBrush,
};

pub const FRAME_MS: f64 = 150.;
/// "Awake" opens with this many frames of waking up: the z fades, his eyes open, he rises, one blink.
pub const WAKE: usize = 5;
const BODY: u32 = 0xd97757;
/// His underside, legs and (turned) side face: the shade that makes him read solid.
const SHADE: u32 = 0xb4603f;
const EYE: u32 = 0x1c1614;
pub const AMBER: u32 = 0xf5c15c;
pub const RED: u32 = 0xff6b6b;
pub const GREEN: u32 = 0x7ee2a8;
const INK: u32 = 0xf1f0f5;

/// How long his pebble trick takes, when he is clicked in his panel.
pub const HELLO_MS: f64 = 1500.;
/// How long his coffee takes.
pub const COFFEE_MS: f64 = 6000.;

/// One of his pixels on the idle pill, in DIPs: about 1.7, but always whole device pixels. At 100 % 1.7 made some of his
/// blocks one pixel and some two: slivers for eyes, lopsided shapes.
pub fn unit(scale: f32) -> f32 {
    (1.7 * scale).round().max(1.) / scale
}

/// Whether frame `k` of `state` differs from the next (a still pose needs no frames).
pub fn moving(state: &str, k: usize) -> bool {
    state != "Idle" || k < 6
}

/// "Awake" (waiting, in his panel), after waking: a 24-frame idle of blinks, glances and a little sway.
fn awake(k: usize) -> (i32, i32, bool) {
    let k = k.saturating_sub(WAKE) % 24;
    let look = match k {
        14..=17 => -1,
        18..=21 => 1,
        _ => 0,
    };
    (look, i32::from((4..=6).contains(&k)), k == 10 || k == 22)
}

/// Clawd with his ground centre at (x, y), `u` DIPs a pixel, at frame `k` of `state`. `snap` (the display scale, or 0)
/// lands his pixels on device pixels; `stage` adds his shadow.
#[allow(clippy::too_many_arguments)]
pub fn draw(dc: &ID2D1DeviceContext, b: &ID2D1SolidColorBrush, state: &str, k: usize, x: f32, y: f32, u: f32, snap: f32, alpha: f32, stage: bool) {
    let snapped = |v: f32| if snap > 0. { (v * snap).round() / snap } else { v };
    // Columns 0..22 (Clawd 1..17, his speech bubble 17..22); rows -4..10 (his body 0..10, the ground at 10).
    // Snapped, every block edge lands on a device pixel, measured from his centre line: blocks may differ by a pixel, but
    // his two sides always mirror each other.
    let (cx, gy) = (snapped(x), snapped(y));
    let (ox, oy) = (cx - 9. * u, gy - 10. * u);
    // Offsets snapped from the (snapped) centre: rounding absolute coordinates sent ±n.5 both the same way (a thin leg).
    let edge_x = |c: i32| cx + snapped((c - 9) as f32 * u);
    let edge_y = |r: i32| gy + snapped((r - 10) as f32 * u);
    let l8 = k % 8;
    let hop = matches!(state, "Question" | "Permission");
    let failed = matches!(state, "Tool failed" | "Error");
    let wake = state == "Awake" && k < WAKE;
    // Dozing off ("Idle": open, a blink, heavy eyes, closed, then the z) or waking up: eyes shut, z.
    let (shut, z) = match state {
        "Idle" => (k == 1 || k >= 3, if k >= 5 { 0.5 } else if k == 4 { 0.25 } else { 0. }),
        _ if wake => (matches!(k, 0 | 1 | 4), [0.5, 0.2, 0., 0., 0.][k]),
        _ => (false, 0.),
    };
    // Pose: offset, and the body's box (rows 1..9, low on short legs; squashed landing a hop, stretched leaving it).
    let (mut dx, mut dy) = (0i32, 0i32);
    let (mut bx, mut by, mut bw, mut bh) = (3, 1, 12, 8);
    if hop {
        dy = [0, 0, -1, -2, -2, -2, -2, -1][l8];
        match l8 {
            0 => (bx, by, bw, bh) = (2, 2, 14, 7),
            2 => (bx, by, bw, bh) = (4, 0, 10, 9),
            _ => {}
        }
    } else if state == "Done" && k < 4 {
        dy = [0, -2, -1, 0][k];
    } else if state == "Hello" && k == 7 {
        dy = -1;
    } else if failed && k < 8 {
        dx = [1, -1, 1, -1, 1, 0, 0, 0][k];
    }
    // On the pill (not his stage) nothing may rise above row -2: hops are lower, and what sits above his head drops 2 rows.
    let lift = if stage { 0 } else { 2 };
    if !stage {
        dy = dy.max(-2);
    }
    let old = unsafe { dc.GetAntialiasMode() };
    if stage {
        // A faint patch of floor that shrinks as he leaves the ground.
        let lift = (-dy) as f32;
        unsafe {
            b.SetColor(&gfx::rgb(0xffffff, alpha * (0.07 - 0.012 * lift)));
            dc.FillEllipse(&D2D1_ELLIPSE { point: gfx::d2d(gfx::Pt { x: ox + 9. * u, y: oy + 10.2 * u }), radiusX: (7. - lift) * u, radiusY: 1.1 * u }, b);
        }
    }
    unsafe { dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED) }
    // A pixel block in the moving pose, or (`fixed`) on the ground.
    let block = |gx: i32, gy: i32, w: i32, h: i32, c: u32, a: f32, fixed: bool| unsafe {
        let (mx, my) = if fixed { (0, 0) } else { (dx, dy) };
        b.SetColor(&gfx::rgb(c, alpha * a));
        let (c, r) = (gx + mx, gy + my);
        dc.FillRectangle(&D2D_RECT_F { left: edge_x(c), top: edge_y(r), right: edge_x(c + w), bottom: edge_y(r + h) }, b)
    };
    let at = |gx, gy, w, h, c| block(gx, gy, w, h, c, 1., false);
    // A 5×8 board beside his head from column `x` and row `top`, saying "!" or "?".
    let sign = |x: i32, top: i32, c: u32, bang: bool| {
        block(x, top, 5, 8, c, 1., true);
        let glyph: &[(i32, i32, i32)] = if bang { &[(2, 1, 4), (2, 6, 1)] } else { &[(1, 1, 2), (2, 1, 1), (3, 1, 3), (2, 4, 1), (2, 6, 1)] };
        for &(gx, gy, h) in glyph {
            block(x + gx, top + gy, 1, h, EYE, 1., true);
        }
    };

    // Busy with a tool he turns    // Busy with a tool he turns three-quarters to it, the tool in front of him at his left.
    if matches!(state, "Working" | "Editing" | "Web" | "Agents" | "Compacting" | "Coffee") {
        let pa = at;
        let pf = |c: i32, r: i32, col: u32, a: f32| block(c, r, 1, 1, col, a, false);
        // Front face, its underside, and the side face turned away, in shade.
        for lx in [7, 9, 12, 14] {
            pa(lx, 9, 1, 1, SHADE);
        }
        pa(6, 1, 9, 8, BODY);
        pa(6, 8, 9, 1, SHADE);
        pa(15, 1, 2, 8, SHADE);
        // Eyes toward the front, lowered to the work; his coffee he sips with them shut.
        let coffee = state == "Coffee";
        let sip = coffee && matches!(k, 13..=20 | 33..=37);
        for ex in [7, 10] {
            if sip || (!coffee && k % 16 == 11) {
                pa(ex, 5, 2, 1, EYE);
            } else {
                pa(ex, 4, 1, 2, EYE);
            }
        }
        match state {
            // At his laptop, typing: code scrolls up the screen turned to him, its light on his face.
            "Working" => {
                pa(1, 3, 3, 6, 0x2c2b31);
                for row in 0..5 {
                    let (len, col) = [(2, 0x7ab8ff), (1, AMBER), (2, INK), (0, 0), (1, GREEN), (2, 0x7ab8ff), (1, INK)][(row + k / 2) % 7];
                    if len > 0 {
                        block(2, 4 + row as i32, len, 1, col, 0.85, false);
                    }
                }
                pa(1, 9, 6, 1, 0x8d8c93);
                let tap = (k % 2) as i32;
                pa(4, 7, 2, 1, BODY);
                pa(4 + tap, 8, 1, 1, BODY);
                block(6, 2, 1, 6, 0x9fc6ff, 0.14 + 0.06 * (k % 3) as f32, false);
                if k % 4 < 2 {
                    pf(3 + tap, 7 - (k % 4) as i32, AMBER, 1. - 0.4 * (k % 4) as f32);
                }
            }
            // Changing a page on its stand: a line struck in red, two written in green, the pencil running along them.
            "Editing" => {
                pa(1, 1, 4, 8, 0xe9e4d8);
                pa(4, 1, 1, 1, 0xb5ae9e);
                pa(1, 9, 1, 1, 0x8d8c93);
                pa(4, 9, 1, 1, 0x8d8c93);
                let n = k % 9;
                let (line, len) = ((n / 3) as i32, (n % 3) as i32);
                for l in 0..3 {
                    let w = if l < line { 2 } else if l == line { len } else { 0 };
                    if w > 0 {
                        pa(2, 3 + 2 * l, w, 1, [0xd9534f, 0x3f9d6a, 0x3f9d6a][l as usize]);
                    }
                }
                let (px, py) = (2 + len, 3 + 2 * line);
                pa(px, py, 1, 1, 0x4a4a52);
                pa(px + 1, py - 1, 1, 1, AMBER);
                pa(px + 2, py - 2, 1, 1, AMBER);
                if px + 3 < 6 {
                    pa(px + 3, py - 2, 6 - (px + 3), 1, BODY);
                }
            }
            // Pressing a stack of pages flat, then the next stack.
            "Compacting" => {
                let h = [6, 6, 5, 4, 3, 3, 3, 5][k % 8];
                for r in 0..h {
                    pa(1, 9 - r, 5, 1, if r % 2 == 0 { 0xe9e4d8 } else { 0xb5ae9e });
                }
                // The board, and his hand on it.
                pa(1, 9 - h, 5, 1, 0x8d8c93);
                pa(4, 7 - h, 2, 2, BODY);
            }
            // A desk globe he spins with one hand: the land goes by.
            "Web" => {
                for (row, from, w) in [(3, 2, 3), (4, 1, 5), (5, 1, 5), (6, 1, 5), (7, 2, 3)] {
                    pa(from, row, w, 1, 0x4f8fe6);
                }
                const LAND: [&[u8; 8]; 5] = [b"..##....", b"##...##.", b".###..#.", b"..#..###", b"....##.."];
                for (row, land) in LAND.iter().enumerate() {
                    for c in 1..6 {
                        if (!matches!(row, 0 | 4) || (2..5).contains(&c)) && land[(c + k) % 8] == b'#' {
                            pa(c as i32, 3 + row as i32, 1, 1, 0x6fcf97);
                        }
                    }
                }
                pf(2, 4, 0xffffff, 0.55);
                pa(3, 8, 1, 1, 0x8d8c93);
                pa(2, 9, 3, 1, 0x8d8c93);
                pa(5, 4 + (k % 2) as i32, 1, 1, BODY);
            }
            // A mug in his hand, steaming; up to his mouth for a sip, and down again.
            "Coffee" => {
                let (x, y) = match k {
                    _ if sip => (4, 4),
                    11 | 12 | 21 | 22 | 31 | 32 | 38 => (3, 4),
                    _ => (2, 5),
                };
                pa(x, y, 3, 4, INK);
                pa(x, y, 3, 1, 0x7a4a2c);
                pa(x, y + 3, 3, 1, 0xb9b8c0);
                pa(x - 1, y + 1, 1, 2, 0x8d8c93);
                if y == 5 {
                    for n in 0..2 {
                        let r = (k as i32 / 3 + n * 2) % 4;
                        pf(x + n + r % 2, y - 1 - r, 0xffffff, 0.55 - 0.12 * r as f32);
                    }
                }
                // His hand round its side; lifted, the mug hides it.
                if y == 5 {
                    pa(x + 3, y + 1, 1, 2, BODY);
                }
            }
            // Directing his agents: a headset on, their progress on his screen, each at its own pace.
            _ => {
                pa(1, 2, 5, 7, 0x2c2b31);
                pa(2, 9, 3, 1, 0x8d8c93);
                for (n, (color, pace)) in [(0x7ab8ff, 4), (AMBER, 6), (GREEN, 5)].into_iter().enumerate() {
                    let y = 3 + 2 * n as i32;
                    pa(2, y, 3, 1, 0x4a4a52);
                    // Empty, one, two, done; done stays a while.
                    let done = ((k / pace + n) % 6).min(3) as i32;
                    if done > 0 {
                        pa(2, y, done, 1, color);
                    }
                }
                // Band over his head, cup at his ear, the microphone before his mouth.
                pa(8, 0, 5, 1, 0x8d8c93);
                pa(12, 1, 1, 2, 0x8d8c93);
                pa(12, 3, 2, 3, 0x3a3a42);
                pa(12, 6, 1, 1, 0x8d8c93);
                pa(10, 7, 2, 1, 0x8d8c93);
                pa(9, 7, 1, 1, 0x3a3a42);
            }
        }
        unsafe { dc.SetAntialiasMode(old) }
        return;
    }

    // Short legs reach the body wherever it is.
    for lx in [4, 6, 11, 13] {
        at(lx + i32::from(bx == 2 && lx > 8) - i32::from(bx == 2 && lx < 8), by + bh, 1, 10 - by - bh, SHADE);
    }
    at(bx, by, bw, bh, BODY);
    at(bx, by + bh - 1, bw, 1, SHADE);
    // Arms at his sides; one lifts his pebble.
    let (left, right) = match state {
        "Awake" if !wake => (awake(k).1, -awake(k).1),
        "Hello" if k == 0 => (-1, 0),
        // His hand on the magnifier's handle.
        "Searching" => (0, 1),
        _ => (0, 0),
    };
    // Always his short stubs, always at his sides (up by his head they looked like ears). Cheering, they bob in turn.
    let (left, right) = if state == "Done" && k < 9 { (-(k as i32 / 2) % 2, (k as i32 / 2) % 2 - 1) } else { (left, right) };
    at(bx - 2, by + 4 + left, 2, 2, BODY);
    at(bx + bw, by + 4 + right, 2, 2, BODY);

    // Eyes two columns in from each side of the body, each the other's mirror.
    let (el, er, ey) = (bx + 2, bx + bw - 3, by + 2);
    let open = |ox: i32, oy: i32| {
        at(el + ox, ey + oy, 1, 2, EYE);
        at(er + ox, ey + oy, 1, 2, EYE);
    };
    let closed = || {
        at(el - 1, ey + 1, 2, 1, EYE);
        at(er, ey + 1, 2, 1, EYE);
    };
    let smile = || {
        for ex in [el, er] {
            at(ex - 1, ey + 1, 1, 1, EYE);
            at(ex, ey, 1, 1, EYE);
            at(ex + 1, ey + 1, 1, 1, EYE);
        }
    };
    match state {
        _ if shut => closed(),
        "Done" => smile(),
        // Following his pebble over, then pleased with himself.
        "Hello" if k < 7 => open([-1, -1, -1, 0, 1, 1, 1][k], [0, 0, -1, -1, -1, 0, 0][k]),
        "Hello" => smile(),
        "Awake" if wake => open(0, 0),
        _ if failed => {
            for ex in [el, er] {
                for (ax, ay) in [(-1, 0), (1, 0), (0, 1), (-1, 2), (1, 2)] {
                    at(ex + ax, ey + ay, 1, 1, EYE);
                }
            }
        }
        "Thinking" if k % 24 == 14 => closed(),
        "Thinking" => open(0, -1),
        // One eye shut, the other big behind his magnifier.
        "Searching" => at(el - 1, ey + 1, 2, 1, EYE),
        "Awake" if awake(k).2 => closed(),
        "Awake" => open(awake(k).0, 0),
        _ if hop && l8 == 0 => closed(),
        _ => open(0, 0),
    }

    // Each state's scene around him.
    match state {
        // Claude's spark over his head: a small star that stays put and slowly brightens and dims (one that drifted about
        // was dizzying). Three blocks wide over his even body, so it is drawn from his centre line itself.
        "Thinking" => {
            let glow = [0.45, 0.7, 1., 0.7][k / 4 % 4];
            let edge = |c: i32| cx + snapped((c as f32 - 1.5) * u);
            for r in 0..3 {
                for c in 0..3 {
                    let (color, a) = match (r == 1, c == 1) {
                        (true, true) => (INK, 1.),
                        (false, false) => (0xf2a27e, (glow - 0.7) * 1.2),
                        _ => (0xf2a27e, glow),
                    };
                    if a > 0. {
                        let y = lift - 4 + r;
                        unsafe {
                            b.SetColor(&gfx::rgb(color, alpha * a));
                            dc.FillRectangle(&D2D_RECT_F { left: edge(c), top: edge_y(y), right: edge(c + 1), bottom: edge_y(y + 1) }, b);
                        }
                    }
                }
            }
        }
        // Looking through his magnifier, over and back.
        "Searching" => {
            let look = [0, 0, 1, 1, 2, 2, 1, 1][l8];
            at(10, 2, 4, 6, INK);
            at(9, 3, 6, 4, INK);
            at(10, 3, 4, 4, 0xbfe0ff);
            at(10 + look, 4, 2, 2, EYE);
            at(10, 3, 1, 1, 0xffffff);
            at(14, 7, 1, 1, 0xb9b8c0);
        }
        // Holding up a sign on a stick, pumping it as he hops. On the pill it stays below the pill's edge.
        _ if hop => {
            let hand = by + 4 + dy;
            let top = if stage { dy - 4 - i32::from(l8 == 1 || l8 == 2) } else { -1 };
            block(18, top + 8, 1, (hand + 3 - top - 8).max(0), 0xb9b8c0, 1., true);
            // His hand reaches the stick however wide the hop has him.
            block(bx + bw + 2, hand, (16 - bx - bw).max(0), 2, BODY, 1., true);
            sign(16, top, AMBER, state == "Permission");
        }
        // His pebble: tossed from one hand, over his head, into the other.
        "Hello" => {
            let (x, y) = [(1, 2), (1, -1), (4, -4), (8, -5), (12, -4), (15, -1), (15, 3)][k.min(6)];
            at(x, y, 2, 2, 0xb9b8c0);
            at(x, y, 1, 1, INK);
        }
        // Confetti bursting up and falling; then a slow twinkle.
        "Done" => {
            if k < 9 {
                let t = k as f32;
                for (n, (vx, vy)) in [(-3., -2.2), (-1.6, -3.), (0., -3.4), (1.6, -3.), (3., -2.2), (4.2, -1.2)].into_iter().enumerate() {
                    let (px, py) = (9. + vx * t * 0.55, -1. + vy * t * 0.55 + 0.26 * t * t);
                    let c = [GREEN, AMBER, INK, BODY, GREEN, AMBER][n];
                    // On the pill it falls clear of the divider and the label.
                    if k > 0 && (if stage { px < 17.5 } else { (1. ..18.).contains(&px) }) {
                        block(px.round() as i32, py.round().clamp(-4. + lift as f32, 9.) as i32, 1, 1, c, (1. - (t - 5.).max(0.) / 4.).clamp(0., 1.), true);
                    }
                }
            } else {
                let (sx, sy) = if (k / 4) % 2 == 0 { (18, -2) } else { (0, -1) };
                block(sx, sy - 1, 1, 3, GREEN, 0.9, true);
                block(sx - 1, sy, 3, 1, GREEN, 0.9, true);
            }
        }
        // A red bubble, and smoke rising from his head.
        _ if failed => {
            let top = if stage { -4 } else { -1 };
            sign(17, top, RED, true);
            block(17, top + 8, 1, 1, RED, 1., true);
            for (n, sx) in [7, 10].into_iter().enumerate() {
                let a = (k + n * 2) % 4;
                block(sx + (a as i32 % 2), (-1 - a as i32).max(-2 - dy), 1, 1, 0x9a9aa2, 0.8 - a as f32 * 0.13, false);
            }
        }
        _ if z > 0. => {
            // On the pill closer in, clear of its round end.
            for (gx, gy, w) in [(17, -3, 4), (19, -2, 1), (18, -1, 1), (17, 0, 4)] {
                block(gx - lift, gy + lift, w, 1, 0xffffff, z, true);
            }
        }
        _ => {}
    }
    unsafe { dc.SetAntialiasMode(old) }
}
