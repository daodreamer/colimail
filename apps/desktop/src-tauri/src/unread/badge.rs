//! Draws the number: a bright feather with dark digits, chosen by the user (DESIGN.md section 15.4,
//! D-139). Everything is drawn at its real size, since scaling would blur such small digits.

use dwrote::{FontCollection, FontStretch, FontStyle, FontWeight};
use tauri::{image::Image, include_image};
use ttf_parser::{Face, OutlineBuilder};

use super::Look;

/// The colours of the feather at its top and at its bottom.
const FEATHER: [[f32; 3]; 2] = [[154.0, 216.0, 255.0], [164.0, 247.0, 174.0]];
const INK: [f32; 3] = [4.0, 37.0, 43.0];
/// The least height of digits, which they have in [`WIDE`] and [`NARROW`].
const LOWEST: u32 = 7;

/// The icon without a number, by its size, from `icons/source/render.py`. Windows makes the next
/// larger one smaller if none fits.
static PICTURES: [Image<'static>; 9] = [
    include_image!("./icons/tray-16.png"),
    include_image!("./icons/tray-20.png"),
    include_image!("./icons/tray-24.png"),
    include_image!("./icons/tray-28.png"),
    include_image!("./icons/tray-32.png"),
    include_image!("./icons/tray-36.png"),
    include_image!("./icons/tray-40.png"),
    include_image!("./icons/tray-48.png"),
    include_image!("./icons/tray.png"),
];

/// Digits for the smallest sizes, set by hand: a font would only be a grey spot there.
const WIDE: [&str; 11] = [
    ".###. ##.## ##.## ##.## ##.## ##.## .###.",
    ".## ### .## .## .## .## .##",
    "####. ...## ...## .###. ##... ##... #####",
    "####. ...## ...## .###. ...## ...## ####.",
    "...## ..### .#.## ##.## ##### ...## ...##",
    "##### ##... ####. ...## ...## ...## ####.",
    ".###. ##... ##... ####. ##.## ##.## .###.",
    "##### ...## ...## ..##. ..##. .##.. .##..",
    ".###. ##.## ##.## .###. ##.## ##.## .###.",
    ".###. ##.## ##.## .#### ...## ...## .###.",
    "... ... .#. ### .#. ... ...",
];
/// For three characters in 16 pixels, which only are "99+".
const NARROW: [&str; 11] = {
    let mut glyphs = WIDE;
    glyphs[9] = ".##. #..# #..# .### ...# ...# .##.";
    glyphs
};

/// The size to draw for icons of `wanted` pixels.
pub fn side(wanted: u32) -> u32 {
    let mut sides = PICTURES.iter().map(Image::width);
    sides.find(|side| *side >= wanted).unwrap_or(64)
}

/// The icon for the tray, with the number in its upper right corner.
pub fn tray(look: &Look) -> Image<'static> {
    let side = look.side;
    let picture = PICTURES.iter().find(|image| image.width() == side);
    let picture = picture.unwrap_or(&PICTURES[PICTURES.len() - 1]);
    let Some(label) = &look.label else {
        return picture.clone();
    };
    let badge = Badge::new(label, side, true, Font::system().as_ref());
    let mut canvas = Canvas::new(side, picture.rgba().to_vec());
    // A gap around the feather keeps it apart from the icon.
    let gap = thin(side);
    let hole = feather(badge.width + 2 * gap, badge.height + 2 * gap);
    for y in 0..badge.height + gap {
        for x in 0..badge.width + gap {
            if let Some(column) = (side + x).checked_sub(badge.width + gap) {
                canvas.clear(column, y, hole.at(x, y + gap));
            }
        }
    }
    canvas.draw(&badge, side - badge.width, 0);
    canvas.finish()
}

/// The number for the button in the taskbar. Windows decides where it is on the icon.
pub fn button(look: &Look) -> Option<Image<'static>> {
    let side = look.side;
    let badge = Badge::new(look.label.as_ref()?, side, false, Font::system().as_ref());
    let mut canvas = Canvas::new(side, vec![0; (side * side * 4) as usize]);
    canvas.draw(&badge, side - badge.width, (side - badge.height) / 2);
    Some(canvas.finish())
}

/// The width of a gap.
fn thin(side: u32) -> u32 {
    if side < 32 { 1 } else { 2 }
}

/// How much of each pixel is covered, from 0 to 1.
#[derive(Clone)]
struct Mask {
    width: u32,
    height: u32,
    covered: Vec<f32>,
}

impl Mask {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            covered: vec![0.0; (width * height) as usize],
        }
    }

    fn at(&self, x: u32, y: u32) -> f32 {
        self.covered[(y * self.width + x) as usize]
    }

    fn set(&mut self, x: u32, y: u32, covered: f32) {
        self.covered[(y * self.width + x) as usize] = covered;
    }

    /// One after the other.
    fn row(parts: &[Self], gap: u32) -> Self {
        let gaps = gap * u32::try_from(parts.len().saturating_sub(1)).unwrap_or(0);
        let width = parts.iter().map(|part| part.width).sum::<u32>() + gaps;
        let mut row = Self::new(
            width,
            parts.iter().map(|part| part.height).max().unwrap_or(0),
        );
        let mut left = 0;
        for part in parts {
            for y in 0..part.height {
                for x in 0..part.width {
                    row.set(left + x, y, part.at(x, y));
                }
            }
            left += part.width + gap;
        }
        row
    }
}

/// A shape with two round corners, and two pointed ones at the upper right and the lower left.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the numbers are small and positive"
)]
fn feather(width: u32, height: u32) -> Mask {
    /// Points in each direction that are looked at within a pixel.
    const POINTS: u32 = 8;
    let radius = width.min(height) as f32 / 2.0;
    let is_inside = |x: f32, y: f32| {
        // The lower right corner is the upper left one, turned around.
        let (right, bottom) = (width as f32 - x, height as f32 - y);
        [(x, y), (right, bottom)]
            .into_iter()
            .all(|(x, y)| x >= radius || y >= radius || (radius - x).hypot(radius - y) <= radius)
    };
    let mut mask = Mask::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let corner = radius.ceil() as u32;
            let is_near = |x, y| x < corner && y < corner;
            if !is_near(x, y) && !is_near(width - 1 - x, height - 1 - y) {
                mask.set(x, y, 1.0);
                continue;
            }
            let points = (0..POINTS * POINTS).filter(|point| {
                let within = |part: u32| (part as f32 + 0.5) / POINTS as f32;
                let (across, down) = (within(point % POINTS), within(point / POINTS));
                is_inside(x as f32 + across, y as f32 + down)
            });
            mask.set(x, y, points.count() as f32 / (POINTS * POINTS) as f32);
        }
    }
    mask
}

struct Badge {
    width: u32,
    height: u32,
    shape: Mask,
    digits: Mask,
}

impl Badge {
    /// The numbers are for an icon of 16 pixels.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the numbers are small and positive"
    )]
    fn new(label: &str, side: u32, is_in_tray: bool, font: Option<&Font>) -> Self {
        let scaled = |length: f32| (length * side as f32 / 16.0).round() as u32;
        let (digits, width, height) = match (label.len(), is_in_tray) {
            (1, true) => (7.0, 11.0, 11.0),
            (2, true) => (7.0, 15.0, 11.0),
            (_, true) => (7.0, 16.0, 11.0),
            (1, false) => (9.0, 16.0, 16.0),
            (2, false) => (7.4, 16.0, 16.0),
            (_, false) => (6.8, 16.0, 13.0),
        };
        let (mut width, mut height) = (scaled(width), scaled(height));
        let digits = set(label, side, scaled(digits), width - 2, font);
        // One digit is exactly in the middle.
        height -= (height - digits.height) % 2 * u32::from(label.len() < 3);
        if label.len() < 3 && !is_in_tray {
            width = height;
        }
        if width < side {
            width -= (width - digits.width) % 2;
        }
        Self {
            width,
            height,
            shape: feather(width, height),
            digits,
        }
    }
}

/// The characters of a label, not wider than `room`.
fn set(label: &str, side: u32, height: u32, room: u32, font: Option<&Font>) -> Mask {
    if side > 20 || (side == 20 && label.len() < 3) {
        let rows = font.into_iter().flat_map(|font| {
            (LOWEST..=height)
                .rev()
                .filter_map(|height| font.set(label, height, thin(side)))
        });
        if let Some(row) = { rows }.find(|row| row.width <= room) {
            return row;
        }
    }
    let glyphs = if side < 20 && label.len() > 2 {
        &NARROW
    } else {
        &WIDE
    };
    let glyphs: Vec<_> = label.chars().map(|c| by_hand(glyphs, c)).collect();
    Mask::row(&glyphs, 1)
}

fn by_hand(glyphs: &[&str; 11], c: char) -> Mask {
    let index = c.to_digit(10).unwrap_or(10);
    let lines: Vec<_> = glyphs[index as usize].split(' ').collect();
    let covered: Vec<_> = lines
        .iter()
        .flat_map(|line| line.bytes())
        .map(|byte| if byte == b'#' { 1.0 } else { 0.0 })
        .collect();
    let height = LOWEST;
    Mask {
        width: u32::try_from(covered.len()).unwrap_or(0) / height,
        height,
        covered,
    }
}

/// The file of a font.
struct Font(Vec<u8>, u32);

impl Font {
    /// It is there on every Windows. It is only read when something is drawn, which is seldom.
    fn system() -> Option<Self> {
        let family = FontCollection::system().font_family_by_name("Segoe UI");
        let bold = family.ok()??.first_matching_font(
            FontWeight::Bold,
            FontStretch::Normal,
            FontStyle::Normal,
        );
        let face = bold.ok()?.create_font_face();
        let file = face.files().ok()?.into_iter().next()?;
        Some(Self(file.font_file_bytes().ok()?, face.get_index()))
    }

    /// The characters with digits of the given height.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the numbers are small and positive"
    )]
    fn set(&self, label: &str, height: u32, gap: u32) -> Option<Mask> {
        let face = Face::parse(&self.0, self.1).ok()?;
        let scale = height as f32 / Outline::of(&face, '8')?.size().1;
        let parts = label.chars().map(|c| {
            let outline = Outline::of(&face, c)?;
            if c != '+' {
                return Some(outline.fill(scale, height));
            }
            // It is only a hint, and leaves its room to the digits. It is exactly in the middle.
            let free = (height as f32 - outline.size().1 * scale * 0.8) / 2.0;
            let free = free.round() as u32;
            let plus = outline.fill(scale * 0.8, height - 2 * free);
            let mut part = Mask::new(plus.width, height);
            for y in 0..plus.height {
                for x in 0..plus.width {
                    part.set(x, free + y, plus.at(x, y));
                }
            }
            Some(part)
        });
        Some(Mask::row(&parts.collect::<Option<Vec<_>>>()?, gap))
    }
}

/// The outline of a character as straight lines, in the units of the font.
#[derive(Default)]
struct Outline {
    lines: Vec<[(f32, f32); 2]>,
    start: (f32, f32),
    end: (f32, f32),
}

impl Outline {
    fn of(face: &Face<'_>, c: char) -> Option<Self> {
        let mut outline = Self::default();
        face.outline_glyph(face.glyph_index(c)?, &mut outline)?;
        Some(outline)
    }

    /// The points furthest to the left and down, and to the right and up.
    fn bounds(&self) -> [(f32, f32); 2] {
        let points = self.lines.iter().flatten();
        let first = [(f32::MAX, f32::MAX), (f32::MIN, f32::MIN)];
        points.fold(first, |[low, high], point| {
            [
                (low.0.min(point.0), low.1.min(point.1)),
                (high.0.max(point.0), high.1.max(point.1)),
            ]
        })
    }

    fn size(&self) -> (f32, f32) {
        let [low, high] = self.bounds();
        (high.0 - low.0, high.1 - low.1)
    }

    /// Fills whole pixels: the shape is stretched a little until its edges are where pixels end.
    /// That keeps them sharp.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the numbers are small and positive"
    )]
    fn fill(&self, scale: f32, height: u32) -> Mask {
        /// Lines that are looked at within a pixel.
        const LINES: u32 = 16;
        let [low, high] = self.bounds();
        let size = self.size();
        let width = ((size.0 * scale).round() as u32).max(1);
        let place = |(x, y): (f32, f32)| {
            (
                (x - low.0) / size.0 * width as f32,
                (high.1 - y) / size.1 * height as f32,
            )
        };
        let lines: Vec<_> = self.lines.iter().map(|line| line.map(place)).collect();
        let mut mask = Mask::new(width, height);
        for line in 0..height * LINES {
            let y = (line as f32 + 0.5) / LINES as f32;
            let mut crossings: Vec<_> = lines
                .iter()
                .filter(|[from, to]| (from.1 <= y) != (to.1 <= y))
                .map(|[from, to]| {
                    let x = from.0 + (y - from.1) / (to.1 - from.1) * (to.0 - from.0);
                    (x, if from.1 < to.1 { 1 } else { -1 })
                })
                .collect();
            crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut winding = 0;
            for pair in crossings.windows(2) {
                winding += pair[0].1;
                if winding == 0 {
                    continue;
                }
                for x in 0..width {
                    let (left, right) = (x as f32, (x + 1) as f32);
                    let part = pair[1].0.min(right) - pair[0].0.max(left);
                    if part > 0.0 {
                        let old = mask.at(x, line / LINES);
                        mask.set(x, line / LINES, (old + part / LINES as f32).min(1.0));
                    }
                }
            }
        }
        mask
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = (x, y);
        self.end = (x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.lines.push([self.end, (x, y)]);
        self.end = (x, y);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        // The same curve with two points in between.
        let from = self.end;
        let toward = |end: f32, middle: f32| end + (middle - end) * 2.0 / 3.0;
        self.curve_to(
            toward(from.0, x1),
            toward(from.1, y1),
            toward(x, x1),
            toward(y, y1),
            x,
            y,
        );
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let from = self.end;
        for step in [0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0f32] {
            let rest = 1.0 - step;
            let at = |a: f32, b: f32, c: f32, d: f32| {
                a * rest.powi(3) + 3.0 * step * rest * (b * rest + c * step) + d * step.powi(3)
            };
            self.line_to(at(from.0, x1, x2, x), at(from.1, y1, y2, y));
        }
    }

    fn close(&mut self) {
        self.line_to(self.start.0, self.start.1);
    }
}

/// A square picture with four bytes for each pixel.
struct Canvas {
    side: u32,
    rgba: Vec<u8>,
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the numbers are from 0 to 255"
)]
impl Canvas {
    fn new(side: u32, rgba: Vec<u8>) -> Self {
        Self { side, rgba }
    }

    fn pixel(&mut self, x: u32, y: u32) -> &mut [u8] {
        let start = ((y * self.side + x) * 4) as usize;
        &mut self.rgba[start..start + 4]
    }

    /// Takes away what is covered.
    fn clear(&mut self, x: u32, y: u32, covered: f32) {
        let alpha = &mut self.pixel(x, y)[3];
        *alpha = (f32::from(*alpha) - 255.0 * covered).max(0.0).round() as u8;
    }

    fn paint(&mut self, x: u32, y: u32, colour: [f32; 3], covered: f32) {
        let pixel = self.pixel(x, y);
        let below = f32::from(pixel[3]) / 255.0 * (1.0 - covered);
        let alpha = covered + below;
        if alpha > 0.0 {
            for (old, new) in pixel.iter_mut().zip(colour) {
                *old = ((new * covered + f32::from(*old) * below) / alpha).round() as u8;
            }
            pixel[3] = (alpha * 255.0).round() as u8;
        }
    }

    fn draw(&mut self, badge: &Badge, left: u32, top: u32) {
        let digits = &badge.digits;
        let (across, down) = (
            (badge.width - digits.width) / 2,
            (badge.height - digits.height) / 2,
        );
        for y in 0..badge.height {
            let depth = y as f32 / (badge.height - 1) as f32;
            let [upper, lower] = FEATHER;
            let colour = [0, 1, 2].map(|i| upper[i] + (lower[i] - upper[i]) * depth);
            for x in 0..badge.width {
                self.paint(left + x, top + y, colour, badge.shape.at(x, y));
            }
        }
        for y in 0..digits.height {
            for x in 0..digits.width {
                self.paint(left + across + x, top + down + y, INK, digits.at(x, y));
            }
        }
    }

    fn finish(self) -> Image<'static> {
        Image::new_owned(self.rgba, self.side, self.side)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDES: [u32; 9] = [16, 20, 24, 28, 32, 36, 40, 48, 64];

    fn look(label: &str, side: u32) -> Look {
        Look {
            label: Some(label.to_owned()).filter(|label| !label.is_empty()),
            side,
        }
    }

    #[test]
    fn there_is_a_picture_for_every_scale() {
        assert_eq!(PICTURES.each_ref().map(Image::width), SIDES);
        for (wanted, expected) in [(16, 16), (17, 20), (24, 24), (56, 64), (80, 64)] {
            assert_eq!(side(wanted), expected);
        }
    }

    /// Nothing is cut off, whatever the number is.
    #[test]
    fn every_number_fits() {
        let font = Font::system();
        assert!(font.is_some());
        let labels = (1..=99).map(|count: u32| count.to_string());
        for label in labels.chain(["99+".to_owned()]) {
            for side in SIDES {
                for is_in_tray in [true, false] {
                    let badge = Badge::new(&label, side, is_in_tray, font.as_ref());
                    let digits = &badge.digits;
                    let place = format!("{label} at {side}, in the tray: {is_in_tray}");
                    assert!(badge.width <= side && badge.height <= side, "{place}");
                    assert!(digits.width + 2 <= badge.width, "{place}");
                    assert!(digits.height + 2 <= badge.height, "{place}");
                    assert!(digits.height >= LOWEST, "{place}");
                }
            }
        }
    }

    #[test]
    fn numbers_only_cover_the_upper_right_of_the_icon() {
        for side in SIDES {
            let (bare, numbered) = (tray(&look("", side)), tray(&look("8", side)));
            let size = (numbered.width(), numbered.height());
            assert_eq!(size, (side, side));
            let pixel = |image: &Image<'_>, x: u32, y: u32| {
                let start = ((y * side + x) * 4) as usize;
                image.rgba()[start..start + 4].to_vec()
            };
            // The pointed corner is as bright as the feather, on every taskbar.
            assert_eq!(pixel(&numbered, side - 1, 0), [154, 216, 255, 255]);
            for (x, y) in [(0, side / 2), (side / 2, side - 1), (side - 1, side - 2)] {
                assert_eq!(pixel(&numbered, x, y), pixel(&bare, x, y));
            }
        }
    }

    #[test]
    fn a_button_without_unread_messages_has_no_picture() {
        assert!(button(&look("", 16)).is_none());
        for label in ["1", "12", "99+"] {
            let picture = button(&look(label, 24)).unwrap();
            assert_eq!((picture.width(), picture.height()), (24, 24));
        }
    }

    /// For looking at them: `COLIMAIL_BADGES=<directory> cargo test -p colimail-desktop draws_all`.
    #[test]
    fn draws_all_for_a_person_to_check() {
        let Some(directory) = std::env::var_os("COLIMAIL_BADGES") else {
            return;
        };
        for side in SIDES {
            for label in ["", "1", "4", "8", "12", "47", "99", "99+"] {
                let look = look(label, side);
                let pictures = [("tray", Some(tray(&look))), ("button", button(&look))];
                for (name, picture) in pictures {
                    if let Some(picture) = picture {
                        let file = format!("{name}-{side}-{label}.rgba");
                        std::fs::write(std::path::Path::new(&directory).join(file), picture.rgba())
                            .unwrap();
                    }
                }
            }
        }
    }
}
