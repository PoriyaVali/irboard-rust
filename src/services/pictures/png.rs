//! PNG: every kind of colour and depth, interlaced ones too.

use super::{Picture, on_white};
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;

pub const MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

struct Head {
    width: usize,
    height: usize,
    depth: usize,
    colour: u8,
    interlaced: bool,
}

impl Head {
    fn read(bytes: &[u8]) -> Option<Self> {
        let head = bytes.get(8..29).filter(|head| &head[4..8] == b"IHDR")?;
        let number = |at: usize| Some(u32::from_be_bytes(*head.get(at..)?.first_chunk()?) as usize);
        let (depth, colour) = (usize::from(head[16]), head[17]);
        let fits = match colour {
            0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
            3 => matches!(depth, 1 | 2 | 4 | 8),
            2 | 4 | 6 => matches!(depth, 8 | 16),
            _ => false,
        };
        fits.then_some(Self {
            width: number(8)?,
            height: number(12)?,
            depth,
            colour,
            interlaced: head[20] == 1,
        })
    }

    /// Values of one pixel.
    fn channels(&self) -> usize {
        match self.colour {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }

    fn line(&self, width: usize) -> usize {
        (width * self.channels() * self.depth).div_ceil(8)
    }
}

pub fn measure(bytes: &[u8]) -> Option<(usize, usize)> {
    Head::read(bytes).map(|head| (head.width, head.height))
}

pub fn read(bytes: &[u8]) -> Option<Picture> {
    let head = Head::read(bytes)?;
    let (mut packed, mut palette, mut clear) = (Vec::new(), Vec::new(), Vec::new());
    let mut rest = &bytes[8..];
    while rest.len() >= 12 {
        let length = u32::from_be_bytes(*rest.first_chunk()?) as usize;
        let Some(body) = rest.get(8..length.saturating_add(8)) else {
            break;
        };
        match &rest[4..8] {
            b"IDAT" => packed.extend_from_slice(body),
            b"PLTE" => palette = body.as_chunks::<3>().0.to_vec(),
            b"tRNS" => clear = body.to_vec(),
            b"IEND" => break,
            _ => {}
        }
        rest = rest.get(length + 12..).unwrap_or_default();
    }
    // Where each pass begins and how far its pixels are from each other: x, y, step x, step y.
    let passes: &[[usize; 4]] = if head.interlaced {
        &[
            [0, 0, 8, 8],
            [4, 0, 8, 8],
            [0, 4, 4, 8],
            [2, 0, 4, 4],
            [0, 2, 2, 4],
            [1, 0, 2, 2],
            [0, 1, 1, 2],
        ]
    } else {
        &[[0, 0, 1, 1]]
    };
    let sizes = passes.iter().map(|[left, top, across, down]| {
        let width = head.width.saturating_sub(*left).div_ceil(*across);
        (width, head.height.saturating_sub(*top).div_ceil(*down))
    });
    let whole: usize = sizes
        .clone()
        .filter(|(width, _)| *width > 0)
        .map(|(width, height)| (head.line(width) + 1) * height)
        .sum();
    let data = match decompress_to_vec_zlib_with_limit(&packed, whole) {
        Ok(data) => data,
        // A picture that breaks off shows what arrived.
        Err(error) => error.output,
    };
    let mut pixels = vec![[255; 3]; head.width.checked_mul(head.height)?];
    let apart = (head.channels() * head.depth).div_ceil(8);
    let mut rest = data.as_slice();
    for (pass, (width, height)) in passes.iter().zip(sizes) {
        if width == 0 {
            continue;
        }
        let length = head.line(width);
        let mut before = vec![0; length];
        for y in 0..height {
            let Some((line, after)) = rest.split_at_checked(length + 1) else {
                break;
            };
            rest = after;
            let mut line = line.to_vec();
            unfilter(&mut line, &before, apart)?;
            line.remove(0);
            for x in 0..width {
                let at = (pass[1] + y * pass[3]) * head.width + pass[0] + x * pass[2];
                pixels[at] = pixel(&head, &line, x, &palette, &clear)?;
            }
            before = line;
        }
    }
    Some(Picture {
        width: head.width,
        height: head.height,
        pixels,
    })
}

/// Takes back what the first byte of [line] says was done to the others.
fn unfilter(line: &mut [u8], before: &[u8], apart: usize) -> Option<()> {
    let (kind, line) = line.split_first_mut()?;
    for at in 0..line.len() {
        let left = if at >= apart { line[at - apart] } else { 0 };
        let above = before[at];
        let corner = if at >= apart { before[at - apart] } else { 0 };
        let guess = match *kind {
            0 => break,
            1 => left,
            2 => above,
            3 => u8::midpoint(left, above),
            4 => {
                let [a, b, c] = [left, above, corner].map(i16::from);
                let (by_left, by_above, by_corner) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
                if by_left <= by_above && by_left <= by_corner {
                    left
                } else if by_above <= by_corner {
                    above
                } else {
                    corner
                }
            }
            _ => return None,
        };
        line[at] = line[at].wrapping_add(guess);
    }
    Some(())
}

fn pixel(head: &Head, line: &[u8], x: usize, palette: &[[u8; 3]], clear: &[u8]) -> Option<[u8; 3]> {
    let channels = head.channels();
    // A value as it is in the file, and as one of 256.
    let value = |channel: usize| -> Option<(u16, u8)> {
        let at = x * channels + channel;
        Some(match head.depth {
            8 => (u16::from(*line.get(at)?), line[at]),
            16 => (u16::from_be_bytes(*line.get(at * 2..)?.first_chunk()?), line[at * 2]),
            depth => {
                let bit = at * depth;
                let most = (1_u16 << depth) - 1;
                let value = u16::from(*line.get(bit / 8)?) >> (8 - depth - bit % 8) & most;
                (value, (value * 255 / most) as u8)
            }
        })
    };
    let marked = |channel: usize| {
        clear
            .get(channel * 2..)
            .and_then(|rest| rest.first_chunk())
            .map(|bytes| u16::from_be_bytes(*bytes))
    };
    match head.colour {
        0 => {
            let (raw, grey) = value(0)?;
            Some(on_white([grey; 3], if marked(0) == Some(raw) { 0 } else { 255 }))
        }
        2 => {
            let [red, green, blue] = [value(0)?, value(1)?, value(2)?];
            let hidden = marked(0) == Some(red.0) && marked(1) == Some(green.0) && marked(2) == Some(blue.0);
            Some(on_white([red.1, green.1, blue.1], if hidden { 0 } else { 255 }))
        }
        3 => {
            let at = usize::from(value(0)?.0);
            let alpha = clear.get(at).copied().unwrap_or(255);
            Some(on_white(palette.get(at).copied().unwrap_or([0; 3]), alpha))
        }
        4 => Some(on_white([value(0)?.1; 3], value(1)?.1)),
        _ => Some(on_white([value(0)?.1, value(1)?.1, value(2)?.1], value(3)?.1)),
    }
}

/// A PNG of [picture], for tests.
#[cfg(test)]
pub fn write(picture: &Picture) -> Vec<u8> {
    fn crc(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0, |mut crc, byte| {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    0xEDB8_8320 ^ (crc >> 1)
                } else {
                    crc >> 1
                };
            }
            crc
        })
    }
    let mut out = MAGIC.to_vec();
    let mut chunk = |name: &[u8], body: &[u8]| {
        out.extend((body.len() as u32).to_be_bytes());
        let named = [name, body].concat();
        out.extend(&named);
        out.extend(crc(&named).to_be_bytes());
    };
    let mut head = Vec::new();
    head.extend((picture.width as u32).to_be_bytes());
    head.extend((picture.height as u32).to_be_bytes());
    head.extend([8, 2, 0, 0, 0]);
    chunk(b"IHDR", &head);
    let mut lines = Vec::new();
    for line in picture.pixels.chunks(picture.width) {
        lines.push(0);
        lines.extend(line.iter().flatten());
    }
    chunk(b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&lines, 6));
    chunk(b"IEND", &[]);
    out
}
