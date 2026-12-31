//! The picture on the empty screen: Harald, who stands with his sword and now
//! and then marches off with it, his people behind him.

use std::sync::LazyLock;
use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

type Picture = Vec<&'static str>;

/// One letter per pixel, two rows of pixels per line of text. Pixels come out
/// about square that way. An empty line ends a picture. In order: standing,
/// `RAISE` of him lifting the sword, `STRIDE` of him walking, and `STRIDE` of
/// each of his `PEOPLE` walking.
static PICTURES: LazyLock<Vec<Picture>> =
    LazyLock::new(|| include_str!("harald.txt").split("\n\n").map(|p| p.lines().collect()).collect());

const RAISE: usize = 2;
const STRIDE: usize = 8;
const PEOPLE: usize = 3;

const NAME: &[&str] = &[
    "1...1..222..3333...444..5.....6666.",
    "1...1.2...2.3...3.4...4.5.....6...6",
    "11111.22222.3333..44444.5.....6...6",
    "1...1.2...2.3..3..4...4.5.....6...6",
    "1...1.2...2.3...3.4...4.55555.6666.",
];

const STANDING_WIDTH: u16 = 60;
/// He may lose the edges of his cloak, but not his mustache.
const MIN_WIDTH: u16 = 44;
const HEIGHT: u16 = 22;
/// Down to the hilt or to his beard, for when there is no room for all of him.
const BUST_HEIGHTS: [u16; 2] = [15, 10];
const WALKING_WIDTH: u16 = 76;
/// Room for each of his people.
const PERSON_WIDTH: u16 = 12;
const NAME_WIDTH: u16 = 35;
const NAME_HEIGHT: u16 = 3;

const FRAME: Duration = Duration::from_millis(100);
/// How long things take, in frames.
const FIRST_REST: usize = 20;
const REST: usize = 150;
const MARCH: usize = 12 * STRIDE;

#[derive(Debug, PartialEq)]
enum Pose {
    Standing,
    /// How far he has lifted the sword.
    Raising(usize),
    /// Frames since he set off.
    Walking(usize),
}

/// What he does this long after he appeared, and when that changes.
fn pose(shown_for: Duration) -> (Pose, Duration) {
    let frame = (shown_for.as_millis() / FRAME.as_millis()) as usize;
    let into_frame = Duration::from_nanos((shown_for.as_nanos() % FRAME.as_nanos()) as u64);
    // He rests less before the first march.
    let at = (frame + REST - FIRST_REST) % (REST + RAISE + MARCH + RAISE);
    let (pose, frames) = match at.checked_sub(REST) {
        None => (Pose::Standing, REST - at),
        Some(at) if at < RAISE => (Pose::Raising(at), 1),
        Some(at) if at < RAISE + MARCH => (Pose::Walking(at - RAISE), 1),
        Some(at) => (Pose::Raising(2 * RAISE + MARCH - 1 - at), 1),
    };
    (pose, FRAME * frames as u32 - into_frame)
}

/// The height of the part of him that fits, if any does.
fn king_height(area: Rect, below: u16) -> Option<u16> {
    // With an empty row between him and the name.
    let room = area.height.checked_sub(NAME_HEIGHT + below + 1)?;
    let fits = |&height: &u16| height <= room && area.width >= MIN_WIDTH;
    [HEIGHT].into_iter().chain(BUST_HEIGHTS).find(fits)
}

fn can_walk(area: Rect, below: u16) -> bool {
    area.width >= WALKING_WIDTH && king_height(area, below) == Some(HEIGHT)
}

/// How long the picture stays as it is, or `None` if it never moves at this size.
pub fn next_change(area: Rect, below: u16, shown_for: Duration) -> Option<Duration> {
    can_walk(area, below).then(|| pose(shown_for).1)
}

fn color(pixel: u8) -> Option<Color> {
    let index = match pixel {
        // The blade, from light to dark.
        b'w' => 255,
        b'l' => 252,
        b'g' => 246,
        // Skin, from light to dark, and tattoos.
        b'S' => 223,
        b's' => 180,
        b'p' => 137,
        b'P' => 95,
        b't' => 131,
        b'e' => 159,
        // Beard, mustache and leather. Not quite black, to show on black.
        b'k' => 236,
        b'x' => 237,
        b'd' => 238,
        b'K' | b'_' => 240,
        b'j' => 243,
        // Cloak and gloves.
        b'c' => 60,
        b'C' => 103,
        b'Q' => 146,
        // Shirt, gold, beads, grip and fur.
        b'm' => 95,
        b'M' => 131,
        b'o' => 178,
        b'y' => 221,
        b'b' => 94,
        b'v' => 72,
        b'V' => 115,
        b'h' => 73,
        b'H' => 30,
        b'f' => 67,
        b'F' => 110,
        // The name goes from cyan to blue.
        b'1' => 44,
        b'2' => 38,
        b'3' => 39,
        b'4' => 33,
        b'5' => 69,
        b'6' => 63,
        _ => return None,
    };
    Some(Color::Indexed(index))
}

/// Pixels to put pictures on, over each other. What is outside is left out.
struct Canvas {
    rows: Vec<Vec<u8>>,
}

impl Canvas {
    fn new(width: u16, height: u16) -> Self {
        Self { rows: vec![vec![b'.'; width as usize]; 2 * height as usize] }
    }

    fn put(&mut self, picture: &[&str], x: i32, y: i32) {
        for (row, y) in picture.iter().zip(y..) {
            let Some(target) = usize::try_from(y).ok().and_then(|y| self.rows.get_mut(y)) else { continue };
            for (pixel, x) in row.bytes().zip(x..) {
                let target = usize::try_from(x).ok().and_then(|x| target.get_mut(x));
                if let Some(target) = target.filter(|_| pixel != b'.') {
                    *target = pixel;
                }
            }
        }
    }

    /// Him walking, with as many people behind him as there is room for. They
    /// catch up from the left, and fall behind at the end.
    fn put_march(&mut self, frame: usize) {
        let spare = self.rows[0].len() as i32 - WALKING_WIDTH as i32;
        let person_width = PERSON_WIDTH as i32;
        // One of them can walk partly beside his cloak.
        let people = ((spare + person_width / 2) / person_width).min(PEOPLE as i32);
        let used = (people * person_width).min(spare);
        let x = (spare - used) / 2 + used;
        self.put(&PICTURES[1 + RAISE + frame % STRIDE], x, 0);
        // They take two pixels per frame.
        let behind = (x - 2 * frame.min(MARCH - 1 - frame) as i32).max(0);
        for person in 0..people {
            let picture = &PICTURES[1 + RAISE + STRIDE * (1 + person as usize) + frame % STRIDE];
            let y = 2 * HEIGHT as i32 - picture.len() as i32;
            self.put(picture, x - used + (people - 1 - person) * person_width - behind, y);
        }
        // The ground passes by under them.
        let ground = &mut self.rows[2 * HEIGHT as usize];
        for (x, pixel) in ground.iter_mut().enumerate() {
            if matches!((x + 2 * frame) % 11, 0..=2 | 6) {
                *pixel = b'_';
            }
        }
    }

    fn draw(&self, left: u16, top: u16, buf: &mut Buffer) {
        for (pair, y) in self.rows.chunks(2).zip(top..) {
            for ((&top, &bottom), x) in pair[0].iter().zip(&pair[1]).zip(left..) {
                let Some(cell) = buf.cell_mut((x, y)) else { continue };
                match (color(top), color(bottom)) {
                    (None, None) => {}
                    (Some(top), None) => {
                        cell.set_char('▀').set_fg(top);
                    }
                    (None, Some(bottom)) => {
                        cell.set_char('▄').set_fg(bottom);
                    }
                    (Some(top), Some(bottom)) if top == bottom => {
                        cell.set_char('█').set_fg(top);
                    }
                    (Some(top), Some(bottom)) => {
                        cell.set_char('▀').set_fg(top).set_bg(bottom);
                    }
                }
            }
        }
    }
}

/// Draw as much of the picture as fits in the middle of the area, with `below`
/// rows left free under it. Returns the first of those, or `None` if there is
/// no room for any of it. It moves with the time since it was first shown.
pub fn render(area: Rect, below: u16, shown_for: Duration, buf: &mut Buffer) -> Option<u16> {
    let room = area.height.checked_sub(NAME_HEIGHT + below)?;
    if area.width < NAME_WIDTH {
        return None;
    }
    let center = |width: u16| (area.width as i32 - width as i32) / 2;
    let king = king_height(area, below);
    let above_name = king.map_or(0, |height| height + 1);
    let top = area.y + (room - above_name) / 2;
    if let Some(height) = king {
        let mut canvas = Canvas::new(area.width, height + 1);
        let pose = if can_walk(area, below) { pose(shown_for).0 } else { Pose::Standing };
        match pose {
            Pose::Standing => {
                let picture = &PICTURES[0][..2 * height as usize];
                canvas.put(picture, center(STANDING_WIDTH), 0);
            }
            Pose::Raising(step) => canvas.put(&PICTURES[1 + step], center(WALKING_WIDTH), 0),
            Pose::Walking(frame) => canvas.put_march(frame),
        }
        canvas.draw(area.x, top, buf);
    }
    let mut name = Canvas::new(area.width, NAME_HEIGHT);
    name.put(NAME, center(NAME_WIDTH), 0);
    name.draw(area.x, top + above_name, buf);
    Some(top + above_name + NAME_HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARCH_START: Duration = Duration::from_millis(100 * (FIRST_REST + RAISE) as u64);

    fn drawn(width: u16, height: u16, shown_for: Duration) -> (Option<u16>, Buffer) {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        (render(area, 2, shown_for, &mut buf), buf)
    }

    #[test]
    fn pictures_have_their_stated_size() {
        let check = |picture: &[&str], width: u16, rows: usize| {
            assert_eq!(picture.len(), rows);
            for row in picture {
                assert_eq!(row.len(), width as usize);
                assert!(row.bytes().all(|p| p == b'.' || color(p).is_some()), "{row}");
            }
        };
        let (king, people) = PICTURES.split_at(1 + RAISE + STRIDE);
        check(&king[0], STANDING_WIDTH, 2 * HEIGHT as usize);
        king[1..].iter().for_each(|p| check(p, WALKING_WIDTH, 2 * HEIGHT as usize));
        assert_eq!(people.len(), PEOPLE * STRIDE);
        people.iter().for_each(|p| check(p, 14, 18));
        check(NAME, NAME_WIDTH, 5);
    }

    #[test]
    fn draws_what_fits() {
        let below = |width, height| drawn(width, height, Duration::ZERO).0;
        assert_eq!(below(60, 28), Some(26));
        // Less of him, and then only the name.
        assert_eq!(below(60, 27), Some(22));
        assert_eq!(below(44, 21), Some(19));
        assert_eq!(below(44, 20), Some(16));
        assert_eq!(below(44, 15), Some(8));
        assert_eq!(below(43, 28), Some(14));
        assert_eq!(below(50, 5), Some(3));
        assert_eq!(below(50, 4), None);
        assert_eq!(below(34, 40), None);
    }

    #[test]
    fn he_rests_marches_and_rests_again() {
        let at = |frames: usize| pose(FRAME * frames as u32);
        assert_eq!(at(0), (Pose::Standing, FRAME * 20));
        assert_eq!(pose(FRAME / 4), (Pose::Standing, FRAME * 20 - FRAME / 4));
        assert_eq!(at(20), (Pose::Raising(0), FRAME));
        assert_eq!(at(21), (Pose::Raising(1), FRAME));
        assert_eq!(at(22), (Pose::Walking(0), FRAME));
        assert_eq!(at(21 + MARCH), (Pose::Walking(MARCH - 1), FRAME));
        assert_eq!(at(22 + MARCH), (Pose::Raising(1), FRAME));
        assert_eq!(at(23 + MARCH), (Pose::Raising(0), FRAME));
        assert_eq!(at(24 + MARCH), (Pose::Standing, FRAME * REST as u32));
    }

    #[test]
    fn marches_only_where_there_is_room() {
        let moves = |width, height| next_change(Rect::new(0, 0, width, height), 2, MARCH_START);
        assert_eq!(moves(76, 28), Some(FRAME));
        assert_eq!(moves(75, 28), None);
        assert_eq!(moves(76, 27), None);
        assert_eq!(drawn(75, 28, MARCH_START), drawn(75, 28, Duration::ZERO));
    }

    #[test]
    fn people_follow_if_there_is_room() {
        // Half way through the march, when they have caught up.
        let spears = |width| {
            let buf = drawn(width, 28, MARCH_START + FRAME * (MARCH / 2) as u32).1;
            // Two of them have spears, the only wood this low.
            (0..width).filter(|&x| buf[(x, 19)].fg == Color::Indexed(94)).count()
        };
        assert_eq!(spears(77), 0);
        assert_eq!(spears(84), 1);
        assert_eq!(spears(112), 2);
    }

    #[test]
    fn draws_at_any_size_and_time() {
        for width in (0..130).step_by(3) {
            for height in 0..32 {
                for frame in (0..REST + MARCH).step_by(13) {
                    drawn(width, height, FRAME * frame as u32);
                }
            }
        }
    }
}
