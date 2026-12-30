//! The bar at the bottom: what the buttons in the player's hands do here.
//! A pad gets pictures of its own buttons (letters in rings, or the four
//! shapes), the keyboard the names of its keys, the mouse nothing. All of it
//! is our own drawing: rings, strokes and letters.

use super::canvas::{Fit, Font, Rect};
use super::palette as p;
use super::scene::{BODY, Family, Input, Scene, Sign};
use super::words;

/// The height of a sign, and of a ring.
const SIGN: i32 = 22;
const LETTER: Font = Font { size: 12, bold: true };

/// The words on a key or a shoulder button; `None`: this input has no such sign.
fn caps(input: Input, sign: Sign) -> Option<Vec<&'static str>> {
    Some(match (input, sign) {
        (Input::Mouse, _) => return None,
        (Input::Keys, Sign::Accept) => vec![words::key_enter()],
        (Input::Keys, Sign::Back) => vec![words::key_escape()],
        (Input::Keys, Sign::Fourth) => vec![words::key_delete()],
        (Input::Keys, Sign::View) => vec!["F11"],
        (Input::Keys, Sign::Move) => vec!["\u{2191}", "\u{2193}"],
        (Input::Keys, Sign::Sideways) => vec!["\u{2190}", "\u{2192}"],
        (Input::Keys, Sign::Third | Sign::Shoulders) => return None,
        (Input::Pad(Family::Letters), Sign::Shoulders) => vec!["LB", "RB"],
        (Input::Pad(Family::Shapes), Sign::Shoulders) => vec!["L1", "R1"],
        (Input::Pad(Family::Letters), Sign::View) => vec!["View"],
        (Input::Pad(Family::Shapes), Sign::View) => vec!["Create"],
        (Input::Pad(_), _) => vec![],
    })
}

fn cap_width(cap: &str) -> i32 {
    (16 + cap.chars().count() as i32 * 7).max(SIGN + 4)
}

/// The width a sign takes; `None`: it is not shown for this input.
pub(super) fn width(input: Input, sign: Sign) -> Option<i32> {
    let caps = caps(input, sign)?;
    Some(if caps.is_empty() { SIGN } else { caps.iter().map(|c| cap_width(c) + 4).sum::<i32>() - 4 })
}

/// Draws a sign with its left upper corner at `(x, y)`.
pub(super) fn sign(s: &mut Scene, (x, y): (i32, i32), input: Input, sign: Sign) {
    let Some(caps) = caps(input, sign) else { return };
    let mut at = x;
    for cap in &caps {
        let area = Rect::new(at, y, cap_width(cap), SIGN);
        s.frame(area, 6, 1, p::DIM);
        s.text(area, *cap, LETTER, Fit::Centre, p::TEXT);
        at += area.w + 4;
    }
    if !caps.is_empty() {
        return;
    }
    let Input::Pad(family) = input else { return };
    let ring = Rect::new(x, y, SIGN, SIGN);
    // Tenths of a unit, from the ring's middle.
    let (cx, cy) = (x * 10 + SIGN * 5, y * 10 + SIGN * 5);
    let stroke = |s: &mut Scene, a: (i32, i32), b: (i32, i32)| s.line((cx + a.0, cy + a.1), (cx + b.0, cy + b.1), 16, p::TEXT);
    match sign {
        Sign::Move | Sign::Sideways => {
            // The cross of the pad: its arms, the used ones bright.
            s.frame(ring, SIGN / 2, 1, p::LINE);
            for (dx, dy) in [(0, -1), (0, 1), (-1, 0), (1, 0)] {
                let used = sign == Sign::Move || dy == 0;
                let colour = if used { p::TEXT } else { p::LINE };
                s.line((cx + dx * 26, cy + dy * 26), (cx + dx * 68, cy + dy * 68), 26, colour);
            }
        }
        _ if family == Family::Letters => {
            s.frame(ring, SIGN / 2, 1, p::DIM);
            let letter = match sign {
                Sign::Accept => "A",
                Sign::Back => "B",
                Sign::Third => "X",
                _ => "Y",
            };
            s.text(ring, letter, LETTER, Fit::Centre, p::TEXT);
        }
        _ => {
            s.frame(ring, SIGN / 2, 1, p::LINE);
            match sign {
                Sign::Accept => {
                    stroke(s, (-38, -38), (38, 38));
                    stroke(s, (-38, 38), (38, -38));
                }
                Sign::Back => s.frame(ring.inset(5), 6, 2, p::TEXT),
                Sign::Third => s.frame(ring.inset(6), 1, 2, p::TEXT),
                _ => {
                    stroke(s, (0, -46), (44, 32));
                    stroke(s, (44, 32), (-44, 32));
                    stroke(s, (-44, 32), (0, -46));
                }
            }
        }
    }
}

/// The hints, from the right end of `area`.
pub(super) fn bar(s: &mut Scene, area: Rect, hints: &[(Sign, &'static str)]) {
    s.fill(area, 0, p::RAIL);
    s.fill(Rect::new(area.x, area.y, area.w, 1), 0, p::RAISED);
    let input = s.input();
    let y = area.y + (area.h - SIGN) / 2;
    let mut x = area.right() - 24;
    for (what, label) in hints.iter().rev() {
        let Some(w) = width(input, *what) else { continue };
        let words = label.chars().count() as i32 * 7 + 6;
        x -= words;
        s.text(Rect::new(x, y, words, SIGN), *label, BODY, Fit::Left, p::DIM);
        x -= w + 8;
        sign(s, (x, y), input, *what);
        x -= 22;
    }
}
