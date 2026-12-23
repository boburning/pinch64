// SPDX-License-Identifier: GPL-3.0-or-later

//! A small signature of one scanned-out picture, for telling a still screen
//! from a moving one and one screen from another without reading pixels.
//!
//! A signature is a grid of cells, 32 by 24 unless another grid is chosen.
//! Cell `(i, j)` of a `GW` by `GH` grid over a `W` by `H` picture covers the
//! pixels with `i*W/GW <= x < (i+1)*W/GW` and `j*H/GH <= y < (j+1)*H/GH`
//! (integer division; where that range is empty, the one pixel at its
//! start). Its value is the mean, rounded down, of those pixels' luma
//! `(77*R + 150*G + 29*B) >> 8`. A cell is a fraction of the picture, so the
//! same scene scanned out at another size gives the same or a close
//! signature.
//!
//! Everything here is integer arithmetic on the RGB8 bytes that a field's
//! `rgb_sha256` covers, so equal pixels give equal signatures on every host.
//! The pixels themselves come from the renderer and can differ between
//! Vulkan devices.

use std::fmt;
use std::str::FromStr;

/// The largest grid side. A signature's text is two characters per cell, so
/// this bounds it at 8 KiB.
const MAX_SIDE: u32 = 64;

/// How many cells a signature has across and down.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Grid {
    columns: u32,
    rows: u32,
}

impl Grid {
    /// The grid of reports: 32 columns by 24 rows, 20 by 10 pixels a cell
    /// for a 640 by 240 field.
    pub const DEFAULT: Self = Self {
        columns: 32,
        rows: 24,
    };

    /// A grid of `columns` by `rows` cells, each from 1 to 64.
    pub fn new(columns: u32, rows: u32) -> Option<Self> {
        let valid = |side| (1..=MAX_SIDE).contains(&side);
        (valid(columns) && valid(rows)).then_some(Self { columns, rows })
    }

    fn cells(self) -> usize {
        (self.columns * self.rows) as usize
    }
}

/// `COLUMNSxROWS`, such as `32x24`.
impl fmt::Display for Grid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}x{}", self.columns, self.rows)
    }
}

/// Parses exactly what [`Grid`]'s `Display` writes.
impl FromStr for Grid {
    type Err = ParseSignatureError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // Digits only: `parse` alone would also take a sign.
        let side = |text: &str| -> Option<u32> {
            let plain = !text.starts_with('0') && text.bytes().all(|byte| byte.is_ascii_digit());
            plain.then(|| text.parse().ok()).flatten()
        };
        text.split_once('x')
            .and_then(|(columns, rows)| Self::new(side(columns)?, side(rows)?))
            .ok_or(ParseSignatureError::Grid)
    }
}

/// A rectangle of a grid's cells: the cells `(x, y)` with `x0 <= x < x1`
/// and `y0 <= y < y1`, counted from the top left.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Region {
    grid: Grid,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl Region {
    /// The cells of `grid` from column `x0` up to but not `x1` and from
    /// row `y0` up to but not `y1`, or `None` if that is no cell or
    /// reaches outside the grid.
    pub fn new(grid: Grid, [x0, y0, x1, y1]: [u32; 4]) -> Option<Self> {
        let inside = x0 < x1 && x1 <= grid.columns && y0 < y1 && y1 <= grid.rows;
        inside.then_some(Self {
            grid,
            x0,
            y0,
            x1,
            y1,
        })
    }

    /// Every cell of `grid`.
    pub fn whole(grid: Grid) -> Self {
        Self {
            grid,
            x0: 0,
            y0: 0,
            x1: grid.columns,
            y1: grid.rows,
        }
    }

    fn cells(self) -> u32 {
        (self.x1 - self.x0) * (self.y1 - self.y0)
    }
}

/// One picture's cell values, row by row from the top left.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Signature {
    grid: Grid,
    cells: Box<[u8]>,
}

impl Signature {
    /// The signature of a `width` by `height` picture of row-major RGB8
    /// `rgb`, or `None` for a picture without pixels.
    ///
    /// # Panics
    ///
    /// If `rgb` is not three bytes for each pixel.
    pub fn of_rgb(grid: Grid, width: u32, height: u32, rgb: &[u8]) -> Option<Self> {
        let (wide, high) = (width as usize, height as usize);
        assert_eq!(
            rgb.len(),
            3 * wide * high,
            "a {width} by {height} RGB8 picture"
        );
        if rgb.is_empty() {
            return None;
        }
        let columns: Vec<_> = (0..grid.columns)
            .map(|column| span(column, grid.columns, width))
            .collect();
        let mut cells = Vec::with_capacity(grid.cells());
        for row in 0..grid.rows {
            let lines = span(row, grid.rows, height);
            for pixels in &columns {
                let mut sum = 0u64;
                for line in lines.clone() {
                    let start = 3 * (line * wide + pixels.start);
                    let line = &rgb[start..start + 3 * pixels.len()];
                    sum += line.as_chunks::<3>().0.iter().map(luma).sum::<u64>();
                }
                let count = (lines.len() * pixels.len()) as u64;
                // A mean of values below 256.
                cells.push((sum / count) as u8);
            }
        }
        Some(Self {
            grid,
            cells: cells.into(),
        })
    }

    /// How far apart two pictures are: 100 times the mean absolute
    /// difference of their cells, rounded up, so 0 only for equal
    /// signatures and at most 25500. `None` for signatures of different
    /// grids, which do not compare.
    pub fn distance(&self, other: &Self) -> Option<u32> {
        self.distance_in(other, Region::whole(self.grid))
    }

    /// [`Self::distance`] over the cells of `region` alone: 100 times the
    /// mean absolute difference of those cells, rounded up, whatever the
    /// cells outside it hold. `None` unless both signatures and the region
    /// are of one grid.
    pub fn distance_in(&self, other: &Self, region: Region) -> Option<u32> {
        if self.grid != other.grid || self.grid != region.grid {
            return None;
        }
        let columns = self.grid.columns as usize;
        let sum: u32 = (region.y0 as usize..region.y1 as usize)
            .flat_map(|row| {
                let start = row * columns;
                start + region.x0 as usize..start + region.x1 as usize
            })
            .map(|cell| u32::from(self.cells[cell].abs_diff(other.cells[cell])))
            .sum();
        Some((100 * sum).div_ceil(region.cells()))
    }

    /// The grid of the cells.
    pub fn grid(&self) -> Grid {
        self.grid
    }

    /// The mean of the cells, rounded down: how bright the picture is, from
    /// 0 to 255.
    pub fn mean_luma(&self) -> u32 {
        let sum: u32 = self.cells.iter().map(|&cell| u32::from(cell)).sum();
        sum / self.cells.len() as u32
    }
}

/// The pixels along one side of `length` that cell `index` of `cells`
/// covers: at least one.
fn span(index: u32, cells: u32, length: u32) -> std::ops::Range<usize> {
    let edge = |index: u32| (u64::from(index) * u64::from(length) / u64::from(cells)) as usize;
    let start = edge(index);
    start..edge(index + 1).max(start + 1)
}

/// The luma of one RGB8 pixel, from 0 to 255: the weights sum to 256.
fn luma(&[red, green, blue]: &[u8; 3]) -> u64 {
    (77 * u64::from(red) + 150 * u64::from(green) + 29 * u64::from(blue)) >> 8
}

/// `COLUMNSxROWS:HEX`, with two lowercase hexadecimal digits per cell in
/// row-major order, such as `32x24:` and 1536 digits.
impl fmt::Display for Signature {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:", self.grid)?;
        self.cells
            .iter()
            .try_for_each(|cell| write!(formatter, "{cell:02x}"))
    }
}

/// Why text is not a [`Signature`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParseSignatureError {
    /// The text is not `COLUMNSxROWS:HEX` with decimal sides from 1 to 64.
    Grid,
    /// The cells are not two lowercase hexadecimal digits for each cell of
    /// the grid.
    Cells,
}

impl fmt::Display for ParseSignatureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Grid => "expected COLUMNSxROWS:HEX with sides from 1 to 64",
            Self::Cells => "expected two lowercase hexadecimal digits for each cell of the grid",
        })
    }
}

impl std::error::Error for ParseSignatureError {}

/// Parses exactly what [`Signature`]'s `Display` writes, so a signature has
/// one text.
impl FromStr for Signature {
    type Err = ParseSignatureError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        };
        let (grid, cells) = text.split_once(':').ok_or(ParseSignatureError::Grid)?;
        let grid: Grid = grid.parse()?;
        let (pairs, rest) = cells.as_bytes().as_chunks::<2>();
        if !rest.is_empty() || pairs.len() != grid.cells() {
            return Err(ParseSignatureError::Cells);
        }
        let cells: Option<Box<[u8]>> = pairs
            .iter()
            .map(|&[high, low]| Some(digit(high)? << 4 | digit(low)?))
            .collect();
        let cells = cells.ok_or(ParseSignatureError::Cells)?;
        Ok(Self { grid, cells })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture whose pixel at `(x, y)` of a `scale` times wider scan-out
    /// is `pixel(x / scale, y)`.
    fn picture(
        width: u32,
        height: u32,
        scale: u32,
        pixel: impl Fn(u32, u32) -> [u8; 3],
    ) -> Vec<u8> {
        (0..height)
            .flat_map(|y| (0..width * scale).map(move |x| (x / scale, y)))
            .flat_map(|(x, y)| pixel(x, y))
            .collect()
    }

    fn gradient(x: u32, y: u32) -> [u8; 3] {
        [(x * 255 / 319) as u8, (y * 255 / 239) as u8, (x ^ y) as u8]
    }

    fn signature(width: u32, height: u32, rgb: &[u8]) -> Signature {
        Signature::of_rgb(Grid::DEFAULT, width, height, rgb).expect("a picture with pixels")
    }

    fn flat(value: u8) -> Signature {
        signature(64, 48, &picture(64, 48, 1, |_, _| [value; 3]))
    }

    #[test]
    fn the_same_gradient_at_two_widths_has_one_signature() {
        let narrow = signature(320, 240, &picture(320, 240, 1, gradient));
        let wide = signature(640, 240, &picture(320, 240, 2, gradient));
        assert_eq!(narrow, wide);
        assert_eq!(narrow.distance(&wide), Some(0));
        // The gradient is not flat, so the equality is not vacuous.
        assert!(narrow.cells.iter().any(|&cell| cell != narrow.cells[0]));
    }

    #[test]
    fn cells_are_the_floor_of_the_mean_luma_of_their_pixels() {
        // Luma weights 77, 150 and 29 of 256: full red, green and blue.
        let grid = Grid::new(2, 2).unwrap();
        let rgb = picture(4, 2, 1, |x, y| match (x, y) {
            (0 | 1, 0) => [255, 0, 0],
            (2 | 3, 0) => [0, 255, 0],
            (0, 1) => [0, 0, 255],
            // With a black neighbour, as blue has: the mean rounds down.
            (2, 1) => [255, 255, 255],
            _ => [0, 0, 0],
        });
        let signature = Signature::of_rgb(grid, 4, 2, &rgb).unwrap();
        // 77 * 255 >> 8, 150 * 255 >> 8, (29 * 255 >> 8) / 2 and 255 / 2.
        assert_eq!(*signature.cells, [76, 149, 14, 127]);
        assert_eq!(signature.to_string(), "2x2:4c950e7f");
        assert_eq!(signature.mean_luma(), (76 + 149 + 14 + 127) / 4);
    }

    #[test]
    fn luma_is_rounded_down_for_each_pixel_before_the_mean() {
        // (77 * 3) >> 8 = 0 and (150 * 2) >> 8 = 1, whose mean rounds down
        // to 0. The mean of the weighted sums, shifted afterwards, would be
        // ((231 + 300) / 2) >> 8 = 1.
        let grid = Grid::new(1, 1).unwrap();
        let rgb = picture(2, 1, 1, |x, _| if x == 0 { [3, 0, 0] } else { [0, 2, 0] });
        let signature = Signature::of_rgb(grid, 2, 1, &rgb).unwrap();
        assert_eq!(*signature.cells, [0]);
    }

    #[test]
    fn a_picture_smaller_than_the_grid_samples_its_nearest_pixel() {
        let grid = Grid::new(4, 1).unwrap();
        let rgb = picture(2, 1, 1, |x, _| [x as u8 * 255; 3]);
        let signature = Signature::of_rgb(grid, 2, 1, &rgb).unwrap();
        assert_eq!(*signature.cells, [0, 0, 255, 255]);
    }

    #[test]
    fn a_picture_without_pixels_has_no_signature() {
        assert_eq!(Signature::of_rgb(Grid::DEFAULT, 0, 0, &[]), None);
        assert_eq!(Signature::of_rgb(Grid::DEFAULT, 640, 0, &[]), None);
    }

    #[test]
    fn distance_is_a_hundred_times_the_mean_difference_rounded_up() {
        let black = flat(0);
        assert_eq!(black.distance(&black), Some(0));
        assert_eq!(black.distance(&flat(255)), Some(25_500));
        assert_eq!(flat(255).distance(&black), Some(25_500));
        assert_eq!(flat(7).distance(&flat(10)), Some(300));
        // One cell of 768 one step apart is the smallest difference, and
        // it is not rounded away.
        let mut nearly = black.clone();
        nearly.cells[5] = 1;
        assert_eq!(black.distance(&nearly), Some(1));
        nearly.cells[5] = 8;
        assert_eq!(black.distance(&nearly), Some(2));
        assert_eq!(black.mean_luma(), 0);
        assert_eq!(flat(255).mean_luma(), 255);
    }

    #[test]
    fn signatures_of_different_grids_do_not_compare() {
        let rgb = picture(64, 48, 1, |_, _| [9; 3]);
        let coarse = Signature::of_rgb(Grid::new(8, 6).unwrap(), 64, 48, &rgb).unwrap();
        assert_eq!(flat(9).distance(&coarse), None);
    }

    #[test]
    fn a_region_compares_only_its_cells() {
        let grid = Grid::new(4, 2).unwrap();
        // Rows 00 10 20 30 and 40 50 60 ff against 05 10 28 30 and
        // 40 4e 70 00: differences 5 0 8 0 and 0 2 16 255.
        let ours: Signature = "4x2:00102030405060ff".parse().unwrap();
        let theirs: Signature = "4x2:05102830404e7000".parse().unwrap();
        let distance = |corners| {
            let region = Region::new(grid, corners).expect("a region of the grid");
            ours.distance_in(&theirs, region)
        };
        // (5 + 8 + 2 + 16 + 255) * 100 / 8.
        assert_eq!(ours.distance(&theirs), Some(3575));
        assert_eq!(distance([0, 0, 4, 2]), Some(3575));
        // Columns 1 and 2 of both rows: (0 + 8 + 2 + 16) * 100 / 4.
        assert_eq!(distance([1, 0, 3, 2]), Some(650));
        // Three cells of the top row: (5 + 0 + 8) * 100 / 3, rounded up.
        assert_eq!(distance([0, 0, 3, 1]), Some(434));
        // Single cells: the first, an equal one and the farthest.
        assert_eq!(distance([0, 0, 1, 1]), Some(500));
        assert_eq!(distance([1, 0, 2, 1]), Some(0));
        assert_eq!(distance([3, 1, 4, 2]), Some(25_500));
        // The order of the two pictures does not matter.
        let region = Region::new(grid, [1, 0, 3, 2]).unwrap();
        assert_eq!(theirs.distance_in(&ours, region), Some(650));
    }

    #[test]
    fn a_region_lies_inside_its_grid_and_holds_a_cell() {
        let grid = Grid::new(4, 2).unwrap();
        assert_eq!(Region::new(grid, [0, 0, 4, 2]), Some(Region::whole(grid)));
        for corners in [
            [0, 0, 0, 2],
            [2, 0, 2, 2],
            [3, 0, 2, 2],
            [0, 1, 4, 1],
            [0, 2, 4, 1],
            [0, 0, 5, 2],
            [0, 0, 4, 3],
            [4, 0, 5, 2],
            [0, 0, u32::MAX, 2],
        ] {
            assert_eq!(Region::new(grid, corners), None, "{corners:?}");
        }
        // A region of another grid selects no cells of this one.
        let ours: Signature = "4x2:0000000000000000".parse().unwrap();
        let other = Region::new(Grid::new(2, 2).unwrap(), [0, 0, 2, 2]).unwrap();
        assert_eq!(ours.distance_in(&ours, other), None);
        let coarse: Signature = "2x2:00000000".parse().unwrap();
        assert_eq!(ours.distance_in(&coarse, Region::whole(grid)), None);
    }

    #[test]
    fn a_grid_has_one_text() {
        assert_eq!(Grid::DEFAULT.to_string(), "32x24");
        assert_eq!("32x24".parse(), Ok(Grid::DEFAULT));
        assert_eq!("64x1".parse(), Ok(Grid::new(64, 1).unwrap()));
        assert_eq!(ours_grid("1x1:00"), Grid::new(1, 1).unwrap());
        for text in [
            "", "32", "32x", "x24", "0x24", "65x24", "032x24", "+32x24", "32X24", "32x24:",
            "32 x24", "32x24 ",
        ] {
            assert_eq!(
                text.parse::<Grid>(),
                Err(ParseSignatureError::Grid),
                "{text:?}"
            );
        }
    }

    fn ours_grid(signature: &str) -> Grid {
        signature.parse::<Signature>().unwrap().grid()
    }

    #[test]
    fn text_round_trips() {
        let signature = signature(320, 240, &picture(320, 240, 1, gradient));
        let text = signature.to_string();
        assert_eq!(text.len(), "32x24:".len() + 2 * 32 * 24);
        assert_eq!(text.parse(), Ok(signature));
        assert_eq!("1x1:0a".parse::<Signature>().unwrap().to_string(), "1x1:0a");
    }

    #[test]
    fn malformed_text_is_refused() {
        for text in [
            "",
            "32x24",
            "2x:0000",
            "x2:0000",
            "0x2:",
            "65x1:00",
            "02x1:0000",
            "+2x1:0000",
            "2 x1:0000",
            "2X1:0000",
            "4294967298x1:0000",
        ] {
            assert_eq!(
                text.parse::<Signature>(),
                Err(ParseSignatureError::Grid),
                "{text:?}"
            );
        }
        for text in [
            "2x1:",
            "2x1:00",
            "2x1:000",
            "2x1:00000",
            "2x1:000000",
            "2x1:00 0",
            "2x1:00FF",
            "2x1:00fg",
            "2x1:0000\n",
            "1x1:é",
        ] {
            assert_eq!(
                text.parse::<Signature>(),
                Err(ParseSignatureError::Cells),
                "{text:?}"
            );
        }
        assert!(Grid::new(64, 64).is_some());
        assert!(Grid::new(0, 1).is_none() && Grid::new(1, 65).is_none());
    }
}
