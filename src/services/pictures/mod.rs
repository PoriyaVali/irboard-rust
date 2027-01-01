//! Pictures of songs, sections and apps: read from JPEG, PNG and WebP, cut square, made smaller and written as JPEG.
//!
//! PHP leaves this to its GD extension. Here it is a few small readers of our own: pictures come from strangers' pages,
//! and everything in them is checked against the bytes that are there.

mod jpeg;
mod png;
mod webp;

/// What a picture file is, read from its first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
    Webp,
}

impl Kind {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
        }
    }
}

/// Kind, width and height of the picture in [bytes], as far as its head tells.
pub fn measure(bytes: &[u8]) -> Option<(Kind, usize, usize)> {
    let (kind, (width, height)) = if bytes.starts_with(b"\xFF\xD8\xFF") {
        (Kind::Jpeg, jpeg::measure(bytes)?)
    } else if bytes.starts_with(png::MAGIC) {
        (Kind::Png, png::measure(bytes)?)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        (Kind::Webp, webp::measure(bytes)?)
    } else {
        return None;
    };
    (width > 0 && height > 0).then_some((kind, width, height))
}

/// The picture in [bytes]. What is clear in it stands on white.
pub fn read(bytes: &[u8]) -> Option<Picture> {
    match measure(bytes)?.0 {
        Kind::Jpeg => jpeg::read(bytes),
        Kind::Png => png::read(bytes),
        Kind::Webp => webp::read(bytes),
    }
}

/// Rows of red, green and blue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 3]>,
}

/// A part of a picture: where it begins and how large it is.
#[derive(Clone, Copy)]
pub struct Area {
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub height: usize,
}

/// A pixel of which [alpha] of 255 covers white.
fn on_white(colour: [u8; 3], alpha: u8) -> [u8; 3] {
    let alpha = u32::from(alpha);
    colour.map(|value| ((u32::from(value) * alpha + 255 * (255 - alpha) + 127) / 255) as u8)
}

/// For each of [to] places, the first of [from] places it covers and how much of it and of those after it.
fn shares(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let step = from as f64 / to as f64;
    (0..to)
        .map(|place| {
            let (begin, end) = (place as f64 * step, (place + 1) as f64 * step);
            let first = (begin as usize).min(from - 1);
            let last = (end.ceil() as usize).clamp(first + 1, from);
            let parts = (first..last).map(|at| ((end.min((at + 1) as f64) - begin.max(at as f64)) / step) as f32);
            (first, parts.collect())
        })
        .collect()
}

impl Picture {
    /// [area] of it as a picture of [width] x [height], every pixel the mean of what it covers.
    pub fn resized(&self, area: Area, width: usize, height: usize) -> Picture {
        let columns = shares(area.width, width);
        let mut pixels = Vec::with_capacity(width * height);
        let mut line = vec![[0.0_f32; 3]; width];
        let mut made = None;
        for (first, parts) in shares(area.height, height) {
            let mut sum = vec![[0.0_f32; 3]; width];
            for (row, share) in parts.iter().enumerate().map(|(at, share)| (first + at, share)) {
                // Two rows that follow each other can need the same one of the source.
                if made != Some(row) {
                    let start = (area.top + row) * self.width + area.left;
                    let source = &self.pixels[start..start + area.width];
                    for (pixel, (first, parts)) in line.iter_mut().zip(&columns) {
                        *pixel = [0.0; 3];
                        for (from, share) in source[*first..].iter().zip(parts) {
                            for (value, colour) in pixel.iter_mut().zip(from) {
                                *value += f32::from(*colour) * share;
                            }
                        }
                    }
                    made = Some(row);
                }
                for (total, pixel) in sum.iter_mut().zip(&line) {
                    for (total, value) in total.iter_mut().zip(pixel) {
                        *total += value * share;
                    }
                }
            }
            pixels.extend(sum.into_iter().map(|pixel| pixel.map(|value| value.round() as u8)));
        }
        Picture { width, height, pixels }
    }

    /// The middle of the picture as a square of at most [side] pixels.
    pub fn square(&self, side: usize) -> Picture {
        let most = self.width.min(self.height);
        let area = Area {
            left: (self.width - most) / 2,
            top: (self.height - most) / 2,
            width: most,
            height: most,
        };
        self.resized(area, side.min(most), side.min(most))
    }

    pub fn whole(&self) -> Area {
        Area {
            left: 0,
            top: 0,
            width: self.width,
            height: self.height,
        }
    }

    /// The colour a player page takes from the picture: the most lively one that covers a fair part of it, not the
    /// grey all colours average to.
    pub fn colour(&self) -> String {
        let tiny = self.resized(self.whole(), 24, 24);
        let mut groups: Vec<([u8; 3], [f64; 4])> = Vec::new();
        for pixel in tiny.pixels {
            let most = f64::from(pixel.into_iter().max().unwrap_or(0));
            let least = f64::from(pixel.into_iter().min().unwrap_or(0));
            let lively = if most > 0.0 { (most - least) / most } else { 0.0 };
            let weight = 0.06 + lively * (most / 255.0);
            let key = pixel.map(|value| value >> 6);
            let at = groups.iter().position(|(known, _)| *known == key).unwrap_or_else(|| {
                groups.push((key, [0.0; 4]));
                groups.len() - 1
            });
            let sums = &mut groups[at].1;
            sums[0] += weight;
            for (sum, value) in sums[1..].iter_mut().zip(pixel) {
                *sum += weight * f64::from(value);
            }
        }
        // Of equals the first, as PHP's stable sort leaves them.
        let mut best = [1.0, 0.0, 0.0, 0.0];
        let mut most = 0.0;
        for (_, sums) in groups {
            if sums[0] > most {
                (most, best) = (sums[0], sums);
            }
        }
        let [weight, red, green, blue] = best;
        let [red, green, blue] = [red, green, blue].map(|sum| (sum / weight).round() as u8);
        format!("#{red:02x}{green:02x}{blue:02x}")
    }

    pub fn jpeg(&self, quality: u8) -> Vec<u8> {
        jpeg::write(self, quality)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A PNG of one colour, for tests of what is done with pictures.
    pub fn plain_png(colour: [u8; 3], width: usize, height: usize) -> Vec<u8> {
        png::write(&Picture {
            width,
            height,
            pixels: vec![colour; width * height],
        })
    }

    fn slopes(width: usize, height: usize) -> Picture {
        let pixels = (0..width * height)
            .map(|at| {
                let (x, y) = (at % width, at / width);
                [
                    (x * 255 / width) as u8,
                    (y * 255 / height) as u8,
                    ((x + y) * 255 / (width + height)) as u8,
                ]
            })
            .collect();
        Picture { width, height, pixels }
    }

    fn far(one: &Picture, two: &Picture) -> f64 {
        assert_eq!((one.width, one.height), (two.width, two.height));
        let sum: u64 = one
            .pixels
            .iter()
            .flatten()
            .zip(two.pixels.iter().flatten())
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        sum as f64 / (one.pixels.len() * 3) as f64
    }

    #[test]
    fn a_jpeg_of_ours_reads_as_the_picture_it_was_made_of() {
        for (width, height) in [(64, 48), (17, 33), (1, 1), (100, 7)] {
            let picture = slopes(width, height);
            let bytes = picture.jpeg(90);
            assert_eq!(measure(&bytes), Some((Kind::Jpeg, width, height)));
            let back = read(&bytes).unwrap();
            assert!(far(&picture, &back) < 6.0, "{width}x{height}: {}", far(&picture, &back));
        }
    }

    #[test]
    fn a_picture_is_cut_square_and_never_made_larger() {
        let picture = slopes(900, 1200);
        assert_eq!((picture.square(320).width, picture.square(320).height), (320, 320));
        assert_eq!(slopes(60, 40).square(800).width, 40);
        let middle = slopes(300, 100).square(100);
        assert_eq!(middle.pixels[0], slopes(300, 100).pixels[100]);
    }

    #[test]
    fn the_colour_is_the_lively_one_and_not_the_mean() {
        let mut picture = slopes(40, 40);
        for (at, pixel) in picture.pixels.iter_mut().enumerate() {
            *pixel = if at < 1000 { [230, 230, 230] } else { [200, 20, 30] };
        }
        assert_eq!(picture.colour(), "#c8141e");
    }

    #[test]
    fn broken_pictures_are_refused_or_read_as_far_as_they_go() {
        let whole = slopes(80, 60).jpeg(80);
        for end in (0..whole.len()).step_by(7) {
            let _ = read(&whole[..end]);
        }
        let png = plain_png([1, 2, 3], 30, 20);
        for end in 0..png.len() {
            let _ = read(&png[..end]);
        }
        assert!(read(b"GIF89a....").is_none());
    }
}
