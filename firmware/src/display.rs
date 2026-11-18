//! Pictures for the 16 × 12 display on the LED chain (`led.rs`; docs/hardware.md, "LED chain and IODMA"): text in a
//! 3 × 5 font of our own, a battery gauge, and the vendor's own display images, read from fw 1.13 in bank B.
//!
//! An `Image` is one 16-bit word per row, row 0 at the top, bit c = column c (0 at the left): the layout of fw 1.13's
//! images (`0x1301CBCE` draws them), so both kinds go through `led::set_display`.

use crate::flash;
use crate::led::{DISPLAY_COLS, DISPLAY_ROWS};

pub type Image = [u16; DISPLAY_ROWS];

const GLYPH_W: usize = 3;
const GLYPH_H: usize = 5;
/// Two lines of five rows and one row between them fit into 12 rows; four glyphs and their gaps into 16 columns.
pub const MAX_LINES: usize = 2;
pub const MAX_CHARS: usize = (DISPLAY_COLS + 1) / (GLYPH_W + 1);

/// fw 1.13 in bank B: the first 16 bytes of its `ABIN` header (magic, header version, a word 0x6A9925C3, payload length
/// 0x51964; the payload CRC-32 follows at 0x10), as in the vendor's update file and in both flash dumps.
pub(crate) const VENDOR_BANK: u32 = 0x78000;
pub(crate) const VENDOR_HEADER: [u8; 16] = *b"ABIN\x01\x00\x00\x00\xc3\x25\x99\x6a\x64\x19\x05\x00";
/// Its key labels, 24 bytes each, at `0x13050BA8` (image offset `0x4EBA8`; `vendor_image`). Images 0–95 are pictures
/// (key labels, digits, symbols); what follows is no longer image data.
pub const VENDOR_IMAGE_COUNT: usize = 96;

#[derive(Clone, Copy)]
pub enum Error {
    /// More than `MAX_LINES` lines or `MAX_CHARS` characters on a line.
    TooLong,
    /// No glyph for this byte of the text (any byte of a non-ASCII character).
    Glyph(u8),
    /// The image number is not below `VENDOR_IMAGE_COUNT`.
    Range,
    /// Bank B does not hold fw 1.13 (its header differs), so its images are not where we expect them.
    NoVendorFirmware,
    Flash(flash::Error),
}

impl core::fmt::Display for Error {
    #[unsafe(link_section = ".xip.text.display")]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::TooLong => write!(f, "at most {MAX_LINES} lines of {MAX_CHARS} characters"),
            // Not `{:?}` of a char: its escaping pulls about 4 KB of Unicode tables into SRAM.
            Error::Glyph(b) if b.is_ascii_graphic() => write!(f, "no glyph for '{}' {GLYPHS}", *b as char),
            Error::Glyph(b) => write!(f, "no glyph for byte {b:#04x} {GLYPHS}"),
            Error::Range => write!(f, "image 0 to {}", VENDOR_IMAGE_COUNT - 1),
            Error::NoVendorFirmware => write!(f, "bank B does not hold fw 1.13"),
            Error::Flash(e) => write!(f, "flash: {e}"),
        }
    }
}

/// 3 × 5 glyphs, one byte per row from the top, bit 2 = the left column. Lower case is drawn as upper case.
const FONT: [(u8, [u8; GLYPH_H]); 49] = [
    (b' ', [0b000, 0b000, 0b000, 0b000, 0b000]),
    (b'0', [0b111, 0b101, 0b101, 0b101, 0b111]),
    (b'1', [0b010, 0b110, 0b010, 0b010, 0b111]),
    (b'2', [0b111, 0b001, 0b111, 0b100, 0b111]),
    (b'3', [0b111, 0b001, 0b111, 0b001, 0b111]),
    (b'4', [0b101, 0b101, 0b111, 0b001, 0b001]),
    (b'5', [0b111, 0b100, 0b111, 0b001, 0b111]),
    (b'6', [0b111, 0b100, 0b111, 0b101, 0b111]),
    (b'7', [0b111, 0b001, 0b001, 0b001, 0b001]),
    (b'8', [0b111, 0b101, 0b111, 0b101, 0b111]),
    (b'9', [0b111, 0b101, 0b111, 0b001, 0b111]),
    (b'A', [0b010, 0b101, 0b111, 0b101, 0b101]),
    (b'B', [0b110, 0b101, 0b110, 0b101, 0b110]),
    (b'C', [0b011, 0b100, 0b100, 0b100, 0b011]),
    (b'D', [0b110, 0b101, 0b101, 0b101, 0b110]),
    (b'E', [0b111, 0b100, 0b110, 0b100, 0b111]),
    (b'F', [0b111, 0b100, 0b110, 0b100, 0b100]),
    (b'G', [0b011, 0b100, 0b101, 0b101, 0b011]),
    (b'H', [0b101, 0b101, 0b111, 0b101, 0b101]),
    (b'I', [0b111, 0b010, 0b010, 0b010, 0b111]),
    (b'J', [0b001, 0b001, 0b001, 0b101, 0b010]),
    (b'K', [0b101, 0b101, 0b110, 0b101, 0b101]),
    (b'L', [0b100, 0b100, 0b100, 0b100, 0b111]),
    (b'M', [0b101, 0b111, 0b111, 0b101, 0b101]),
    (b'N', [0b110, 0b101, 0b101, 0b101, 0b101]),
    (b'O', [0b010, 0b101, 0b101, 0b101, 0b010]),
    (b'P', [0b110, 0b101, 0b110, 0b100, 0b100]),
    (b'Q', [0b010, 0b101, 0b101, 0b110, 0b011]),
    (b'R', [0b110, 0b101, 0b110, 0b101, 0b101]),
    (b'S', [0b011, 0b100, 0b010, 0b001, 0b110]),
    (b'T', [0b111, 0b010, 0b010, 0b010, 0b010]),
    (b'U', [0b101, 0b101, 0b101, 0b101, 0b111]),
    (b'V', [0b101, 0b101, 0b101, 0b101, 0b010]),
    (b'W', [0b101, 0b101, 0b111, 0b111, 0b101]),
    (b'X', [0b101, 0b101, 0b010, 0b101, 0b101]),
    (b'Y', [0b101, 0b101, 0b010, 0b010, 0b010]),
    (b'Z', [0b111, 0b001, 0b010, 0b100, 0b111]),
    (b'.', [0b000, 0b000, 0b000, 0b000, 0b010]),
    (b'-', [0b000, 0b000, 0b111, 0b000, 0b000]),
    (b':', [0b000, 0b010, 0b000, 0b010, 0b000]),
    (b'%', [0b101, 0b001, 0b010, 0b100, 0b101]),
    (b'/', [0b001, 0b001, 0b010, 0b100, 0b100]),
    (b'+', [0b000, 0b010, 0b111, 0b010, 0b000]),
    (b'!', [0b010, 0b010, 0b010, 0b000, 0b010]),
    (b'?', [0b110, 0b001, 0b010, 0b000, 0b010]),
    (b'=', [0b000, 0b111, 0b000, 0b111, 0b000]),
    (b'_', [0b000, 0b000, 0b000, 0b000, 0b111]),
    (b'<', [0b001, 0b010, 0b100, 0b010, 0b001]),
    (b'>', [0b100, 0b010, 0b001, 0b010, 0b100]),
];

const GLYPHS: &str = "(A-Z, 0-9, space and . - : % / + ! ? = _ < >)";

fn glyph(c: u8) -> Option<&'static [u8; GLYPH_H]> {
    let c = c.to_ascii_uppercase();
    FONT.iter().find(|(g, _)| *g == c).map(|(_, rows)| rows)
}

/// Up to `MAX_LINES` lines of up to `MAX_CHARS` characters, each line centred, the block centred vertically. In XIP,
/// like its callers (the console's `led`).
#[unsafe(link_section = ".xip.text.display")]
pub fn text(lines: &[&str]) -> Result<Image, Error> {
    if lines.len() > MAX_LINES {
        return Err(Error::TooLong);
    }
    let mut image = [0u16; DISPLAY_ROWS];
    let height = (lines.len() * (GLYPH_H + 1)).saturating_sub(1);
    let mut top = (DISPLAY_ROWS - height) / 2;
    for line in lines {
        draw_line(&mut image, top, line)?;
        top += GLYPH_H + 1;
    }
    Ok(image)
}

/// Draw `line` (up to `MAX_CHARS` characters) centred across the display, its glyphs' top on row `top`.
#[unsafe(link_section = ".xip.text.display")]
fn draw_line(image: &mut Image, top: usize, line: &str) -> Result<(), Error> {
    // Bytes: a non-ASCII character has no glyph, and fails below.
    let n = line.len();
    if n > MAX_CHARS {
        return Err(Error::TooLong);
    }
    let width = (n * (GLYPH_W + 1)).saturating_sub(1);
    let mut left = (DISPLAY_COLS - width) / 2;
    for &c in line.as_bytes() {
        let rows = glyph(c).ok_or(Error::Glyph(c))?;
        for (r, bits) in rows.iter().enumerate() {
            for x in 0..GLYPH_W {
                if bits >> (GLYPH_W - 1 - x) & 1 != 0 {
                    image[top + r] |= 1 << (left + x);
                }
            }
        }
        left += GLYPH_W + 1;
    }
    Ok(())
}

/// A 5 × 5 symbol beside the battery of `gauge`.
#[derive(Clone, Copy)]
pub enum Symbol {
    /// An antenna: the key output is the 2.4 GHz radio.
    Radio,
    /// A lightning bolt: USB power, the charger at work or done.
    Charging,
}

impl Symbol {
    /// One byte per row from the top, bit 4 = the left column.
    fn rows(self) -> [u8; 5] {
        match self {
            Symbol::Radio => [0b10101, 0b01110, 0b00100, 0b00100, 0b00100],
            Symbol::Charging => [0b00110, 0b01100, 0b11111, 0b00110, 0b01100],
        }
    }
}

/// Columns of the battery's inside, filled from the left.
const GAUGE_FILL: usize = 7;
/// The battery's outline: columns 6–14 on rows 0 and 4, columns 6 and 14 on rows 1–3, and the terminal, column 15 on
/// rows 1–3. Its inside: columns 7–13 on rows 1–3.
const GAUGE_EDGE: u16 = 0x7FC0;
const GAUGE_SIDES: u16 = 1 << 6 | 1 << 14 | 1 << 15;
const GAUGE_INSIDE: usize = 7;
/// The label's top row: rows 7–11, under a gap of two rows.
const GAUGE_LABEL_TOP: usize = 7;

/// The battery gauge: `symbol` (if any) in columns 0–4 and a battery in columns 6–15 on rows 0–4, its inside filled in
/// proportion to `percent` (none if `None` or 0; at least one column from 1 %), and `label` centred on rows 7–11.
#[unsafe(link_section = ".xip.text.display")]
pub fn gauge(percent: Option<u32>, symbol: Option<Symbol>, label: &str) -> Result<Image, Error> {
    let mut image = [0u16; DISPLAY_ROWS];
    if let Some(s) = symbol {
        for (row, bits) in image.iter_mut().zip(s.rows()) {
            for x in 0..5 {
                if bits >> (4 - x) & 1 != 0 {
                    *row |= 1 << x;
                }
            }
        }
    }
    let filled = match percent.map(|p| p.min(100) as usize) {
        None | Some(0) => 0,
        Some(p) => ((p * GAUGE_FILL + 50) / 100).max(1),
    };
    let fill = ((1u16 << filled) - 1) << GAUGE_INSIDE;
    image[0] |= GAUGE_EDGE;
    image[4] |= GAUGE_EDGE;
    for row in &mut image[1..4] {
        *row |= GAUGE_SIDES | fill;
    }
    draw_line(&mut image, GAUGE_LABEL_TOP, label)?;
    Ok(image)
}

/// fw 1.13's display image `n`, read from bank B through the XIP window, after checking that bank B holds fw 1.13.
#[unsafe(link_section = ".xip.text.display")]
pub fn vendor_image(n: usize) -> Result<Image, Error> {
    if n >= VENDOR_IMAGE_COUNT {
        return Err(Error::Range);
    }
    vendor_mono(VENDOR_LINK + 0x4EBA8 + (n * 2 * DISPLAY_ROWS) as u32)
}

/// fw 1.13 is linked at this address, its `ABIN` header included (docs/display-fw113.md).
pub const VENDOR_LINK: u32 = 0x1300_2000;

/// The bytes at `addr` in fw 1.13's own view (`VENDOR_LINK` + image offset), read from bank B after checking that bank
/// B holds fw 1.13 (docs/display-fw113.md has the addresses of its pictures and frames).
#[unsafe(link_section = ".xip.text.display")]
pub fn vendor_bytes(addr: u32, buf: &mut [u8]) -> Result<(), Error> {
    let mut header = [0u8; 16];
    flash::read_raw(VENDOR_BANK, &mut header).map_err(Error::Flash)?;
    if header != VENDOR_HEADER {
        return Err(Error::NoVendorFirmware);
    }
    let off = addr.checked_sub(VENDOR_LINK).ok_or(Error::Range)?;
    flash::read_raw(VENDOR_BANK + off, buf).map_err(Error::Flash)
}

/// A 24-byte mono picture of fw 1.13 at `addr` (a u16 LE per row, bit c = column c).
#[unsafe(link_section = ".xip.text.display")]
pub fn vendor_mono(addr: u32) -> Result<Image, Error> {
    let mut bytes = [0u8; 2 * DISPLAY_ROWS];
    vendor_bytes(addr, &mut bytes)?;
    let mut image = [0u16; DISPLAY_ROWS];
    for (row, pair) in image.iter_mut().zip(bytes.chunks_exact(2)) {
        *row = u16::from_le_bytes([pair[0], pair[1]]);
    }
    Ok(image)
}
