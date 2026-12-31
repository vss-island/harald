//! The picture on the empty screen: a herald's trumpet and its banner.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

/// One letter per pixel, two rows of pixels per line of text. Pixels come out
/// about square that way.
const TRUMPET: &[&str] = &[
    "................................oo.",
    "..............................oooo.",
    "oo.........................ooooooo.",
    "oooooooooooooooooooooooooooooooooo.",
    "oo...s..............s......sssssss.",
    ".....bbbbbbbbbbbbbbbb.........ssss.",
    ".....bbbbbbbbbbbbbbbb...........ss.",
    ".....bbbwwbbbbbbbbbbb..............",
    ".....bbbbwwbbbbbbbbbb..............",
    ".....bbbbbwwbbbbbbbbb..............",
    ".....bbbbwwbbbbbbbbbb..............",
    ".....bbbwwbbwwwwwbbbb..............",
    ".....bbbbbbbbbbbbbbbb..............",
    ".....bbbbbbbbbbbbbbbb..............",
    ".....bbbbbb....bbbbbb..............",
    ".....bbb..........bbb..............",
];

const NAME: &[&str] = &[
    "1...1.22222.3333...444..5.....6666.",
    "1...1.2.....3...3.4...4.5.....6...6",
    "11111.2222..3333..44444.5.....6...6",
    "1...1.2.....3..3..4...4.5.....6...6",
    "1...1.22222.3...3.4...4.55555.6666.",
];

const WIDTH: u16 = 35;
const TRUMPET_HEIGHT: u16 = 8;
const NAME_HEIGHT: u16 = 3;

fn color(pixel: u8) -> Option<Color> {
    let index = match pixel {
        b'o' => 214,
        b's' => 172,
        b'b' => 31,
        b'w' => 231,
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

fn draw(picture: &[&str], x: u16, y: u16, buf: &mut Buffer) {
    for (row, pair) in picture.chunks(2).enumerate() {
        let below = pair.get(1).copied().unwrap_or("").as_bytes();
        for (column, &pixel) in pair[0].as_bytes().iter().enumerate() {
            let below = below.get(column).and_then(|&p| color(p));
            let Some(cell) = buf.cell_mut((x + column as u16, y + row as u16)) else { continue };
            match (color(pixel), below) {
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
                // The banner goes behind its sign, whose color would otherwise
                // show at the edges of the cell in some terminals.
                (Some(top), Some(bottom)) if pixel == b'b' => {
                    cell.set_char('▄').set_fg(bottom).set_bg(top);
                }
                (Some(top), Some(bottom)) => {
                    cell.set_char('▀').set_fg(top).set_bg(bottom);
                }
            }
        }
    }
}

/// Draw as much of the picture as fits in the middle of the area, with `below`
/// rows left free under it. Returns the first of those, or `None` if there is
/// no room for any of it.
pub fn render(area: Rect, below: u16, buf: &mut Buffer) -> Option<u16> {
    let whole = TRUMPET_HEIGHT + 1 + NAME_HEIGHT;
    let height = if area.height >= whole + below { whole } else { NAME_HEIGHT };
    if area.width < WIDTH || area.height < height + below {
        return None;
    }
    let x = area.x + (area.width - WIDTH) / 2;
    let mut y = area.y + (area.height - height - below) / 2;
    if height == whole {
        draw(TRUMPET, x, y, buf);
        y += TRUMPET_HEIGHT + 1;
    }
    draw(NAME, x, y, buf);
    Some(y + NAME_HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_have_their_stated_size() {
        assert!(TRUMPET.iter().chain(NAME).all(|row| row.len() == WIDTH as usize));
        assert_eq!(TRUMPET.len().div_ceil(2), TRUMPET_HEIGHT as usize);
        assert_eq!(NAME.len().div_ceil(2), NAME_HEIGHT as usize);
    }

    #[test]
    fn draws_what_fits() {
        for (height, first_free) in [(14, Some(12)), (13, Some(7)), (5, Some(3)), (4, None)] {
            let area = Rect::new(0, 0, 40, height);
            assert_eq!(render(area, 2, &mut Buffer::empty(area)), first_free, "{height}");
        }
        let area = Rect::new(0, 0, 34, 40);
        assert_eq!(render(area, 2, &mut Buffer::empty(area)), None);
    }
}
