//! The picture on the empty screen: the king from Herald's island on
//! <https://vsslog.dev>, in stone and on his throne.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

/// One letter per pixel, two rows of pixels per line of text. Pixels come out
/// about square that way.
const KING: &[&str] = &[
    "....................tttt....................",
    "..................tttttttt..................",
    ".................ttwwwwnntt.................",
    "......tttt.....ttthhwwwwhhttt.....tttt......",
    ".......ttt...ttmohhhwwwwhhhottt...ttt.......",
    "........ttt.tmmoihhwwwwwwhhioott.ttt........",
    "........tttttoiiiwwwwwwwwnniiiottttt........",
    "........ttttoiiiwkkwwwwwwkkniiiotttt........",
    "........ttttiiinwwkkkwwkkknnniiitttt........",
    "......kkttttiiinnweewnnweennniiittttkk......",
    "......kkkkttiiinnwwwwnnwwwwnniiittkkkk......",
    ".......kkkkkiinnwwwwnnnnwwwwnniikkkkk.......",
    "........kkkkkkkkkknnnnnnnnkkkkkkkkkk........",
    ".......wtkkkkkkkkkkkknnkkkkkkkkkkkktw.......",
    ".......wwtckkkkkkkkkkkkkkkkkkkkkkctww.......",
    "..w....wwwtcckkkkkkkkcckkkkkkkkcctwww....w..",
    "..www...wwwticccccccckkccccccccitwww...www..",
    "...wwww.gggggiyykkkkkkkkkkkkyyiggggg.wwww...",
    "....wwwggggggssskkkckkkkckkksssggggggwww....",
    "......ggssgggggskkkckkkkckkksgggggssgg......",
    "......gsgsssgssskkkckkkkckkksssgsssgsg......",
    ".....igsssgsssgskskkkkkkkksksgsssgsssgi.....",
    "....iissgsssgsssgskkgkkgkksgsssgsssgssii....",
    "...iiigsssgsssgsssksskkssksssgsssgsssgiii...",
    "...iddddddssgsssgsssgkkgsssgsssgssddddddi...",
    "...mmmddddssssssssssoooossssssssssddddmmm...",
    "..immmdddddddddddddoobboodddddddddddddmmmi..",
    "..iggggdgggddddddddobooboddddddddgggdggggi..",
    "..iiaaaaaasiiiiiiiiiooooiiiiiiiiisaaaaaaii..",
    ".iiiaaaaaasiillllllgiiiiglllllliisaaaaaaiii.",
    ".iiiaaaaaasgllllllllgiigllllllllgsaaaaaaiii.",
    ".iiiaaaaaasgglllllllgssglllllllggsaaaaaaiii.",
    ".iiiaaaaaassgllllllggssggllllllgssaaaaaaiii.",
    ".iiaaaaaaasggggggggggssggggggggggsaaaaaaaii.",
    "....aaaaaattgggggggggiigggggggggttaaaaaa....",
    "....aaaaaa..ggggggggg..ggggggggg..aaaaaa....",
    "....aaaaaatdggggggggg..gggggggggdtaaaaaa....",
    "....aaaaammdddddddddd..dddddddddddaaaaaa....",
    "....aaaaammmddddddddd..dddddddddddaaaaaa....",
    "..........mmddddddddd..ddddddddddd..........",
];

const NAME: &[&str] = &[
    "1...1.22222.3333...444..5.....6666.",
    "1...1.2.....3...3.4...4.5.....6...6",
    "11111.2222..3333..44444.5.....6...6",
    "1...1.2.....3..3..4...4.5.....6...6",
    "1...1.22222.3...3.4...4.55555.6666.",
];

const KING_WIDTH: u16 = 44;
const KING_HEIGHT: u16 = 20;
/// Down to his chest, for when there is no room for all of him.
const BUST_HEIGHT: u16 = 12;
const NAME_WIDTH: u16 = 35;
const NAME_HEIGHT: u16 = 3;

fn color(pixel: u8) -> Option<Color> {
    let index = match pixel {
        // Stone, from light to dark.
        b'w' => 254,
        b'l' => 252,
        b's' => 250,
        b'n' => 249,
        b'g' => 247,
        b'h' => 246,
        b't' => 242,
        b'a' => 241,
        b'i' => 239,
        b'd' => 238,
        // Beard and brows, with lighter strands.
        b'k' => 23,
        b'c' => 66,
        // Gold, the shadow in it, and glowing eyes and clasps.
        b'o' => 178,
        b'b' => 94,
        b'e' | b'y' => 221,
        // Moss.
        b'm' => 71,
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
    let room = area.height.checked_sub(NAME_HEIGHT + below)?;
    if area.width < NAME_WIDTH {
        return None;
    }
    // With an empty row between him and the name.
    let king = [KING_HEIGHT, BUST_HEIGHT]
        .into_iter()
        .find(|&height| height < room && area.width >= KING_WIDTH);
    let mut y = area.y + (room - king.map_or(0, |height| height + 1)) / 2;
    let center = |width: u16| area.x + (area.width - width) / 2;
    if let Some(height) = king {
        draw(&KING[..2 * height as usize], center(KING_WIDTH), y, buf);
        y += height + 1;
    }
    draw(NAME, center(NAME_WIDTH), y, buf);
    Some(y + NAME_HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_have_their_stated_size() {
        assert!(KING.iter().all(|row| row.len() == KING_WIDTH as usize));
        assert_eq!(KING.len(), 2 * KING_HEIGHT as usize);
        assert!(NAME.iter().all(|row| row.len() == NAME_WIDTH as usize));
        assert_eq!(NAME.len().div_ceil(2), NAME_HEIGHT as usize);
        let unknown = |&p: &u8| p != b'.' && color(p).is_none();
        assert!(!KING.iter().chain(NAME).any(|row| row.as_bytes().iter().any(unknown)));
    }

    #[test]
    fn draws_what_fits() {
        let below = |width, height| {
            let area = Rect::new(0, 0, width, height);
            render(area, 2, &mut Buffer::empty(area))
        };
        assert_eq!(below(50, 26), Some(24));
        // Only his head and chest, and then only the name.
        assert_eq!(below(50, 25), Some(19));
        assert_eq!(below(50, 18), Some(16));
        assert_eq!(below(50, 17), Some(9));
        assert_eq!(below(43, 26), Some(13));
        assert_eq!(below(50, 5), Some(3));
        assert_eq!(below(50, 4), None);
        assert_eq!(below(34, 40), None);
    }
}
