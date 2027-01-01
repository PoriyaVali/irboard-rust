//! JPEG: baseline and progressive files are read, baseline ones written.

use super::Picture;

/// Where the numbers of a block stand, in the order the file has them.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54,
    47, 55, 62, 63,
];

type Block = [i16; 64];

// ── Reading ────────────────────────────────────────────────────────────────

/// The markers of a file with what belongs to each; the sound of scans is not among them.
struct Marks<'b> {
    bytes: &'b [u8],
    at: usize,
}

impl<'b> Iterator for Marks<'b> {
    type Item = (u8, &'b [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            // Whatever stands between two parts is passed over.
            while *self.bytes.get(self.at)? != 0xFF {
                self.at += 1;
            }
            while *self.bytes.get(self.at)? == 0xFF {
                self.at += 1;
            }
            let mark = self.bytes[self.at];
            self.at += 1;
            match mark {
                0 | 0x01 | 0xD0..=0xD8 => {}
                0xD9 => return Some((mark, &[])),
                _ => {
                    let length = usize::from(u16::from_be_bytes(*self.bytes.get(self.at..)?.first_chunk()?));
                    let body = self.bytes.get(self.at + 2..self.at + length)?;
                    self.at += length;
                    return Some((mark, body));
                }
            }
        }
    }
}

pub fn measure(bytes: &[u8]) -> Option<(usize, usize)> {
    Marks { bytes, at: 0 }.find_map(|(mark, body)| {
        let frame = matches!(mark, 0xC0..=0xCF) && !matches!(mark, 0xC4 | 0xC8 | 0xCC);
        let side = |at: usize| Some(usize::from(u16::from_be_bytes(*body.get(at..)?.first_chunk()?)));
        frame.then(|| Some((side(3)?, side(1)?))).flatten()
    })
}

/// One of the colours a picture is made of.
struct Part {
    id: u8,
    /// How many blocks of it a unit holds, across and down.
    across: usize,
    down: usize,
    quantity: usize,
    /// Blocks in a row, and rows, units at the edge filled up.
    columns: usize,
    rows: usize,
    blocks: Vec<Block>,
    /// The last of its means, from which the next one differs.
    mean: i32,
}

/// For the next sixteen bits: how many of them are a code, and what it stands for.
struct Codes(Vec<(u8, u8)>);

impl Codes {
    fn read(counts: &[u8; 16], values: &[u8]) -> Option<Self> {
        let mut table = vec![(0, 0); 1 << 16];
        let (mut code, mut next) = (0_usize, 0);
        for (length, count) in (1_u8..).zip(counts) {
            for _ in 0..*count {
                let step = 1 << (16 - length);
                table.get_mut(code..code + step)?.fill((length, *values.get(next)?));
                code += step;
                next += 1;
            }
        }
        Some(Self(table))
    }
}

struct Bits<'b> {
    bytes: &'b [u8],
    at: usize,
    held: u32,
    count: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.count <= 24 {
            let mut byte = self.bytes.get(self.at).copied().unwrap_or(0);
            if byte == 0xFF {
                if self.bytes.get(self.at + 1) == Some(&0) {
                    self.at += 2;
                } else {
                    // A marker: nothing more until somebody steps over it.
                    byte = 0;
                }
            } else {
                self.at += 1;
            }
            self.held |= u32::from(byte) << (24 - self.count);
            self.count += 8;
        }
    }

    fn take(&mut self, count: u32) -> i32 {
        if count == 0 {
            return 0;
        }
        self.fill();
        let value = self.held >> (32 - count);
        self.held <<= count;
        self.count -= count;
        value as i32
    }

    fn code(&mut self, codes: &Codes) -> Option<u8> {
        self.fill();
        let (length, value) = codes.0[(self.held >> 16) as usize];
        if length == 0 {
            return None;
        }
        self.held <<= length;
        self.count -= u32::from(length);
        Some(value)
    }

    /// A number of [count] bits, of which the lower half are the negative ones.
    fn signed(&mut self, count: u32) -> i32 {
        let value = self.take(count);
        if count > 0 && value < 1 << (count - 1) {
            value - (1 << count) + 1
        } else {
            value
        }
    }

    /// Steps over the marker between two stretches of a scan.
    fn restart(&mut self) {
        (self.held, self.count) = (0, 0);
        if let Some(mark) = self.bytes[self.at.min(self.bytes.len())..]
            .windows(2)
            .position(|pair| pair[0] == 0xFF && (0xD0..=0xD7).contains(&pair[1]))
            .filter(|mark| *mark < 16)
        {
            self.at += mark + 2;
        }
    }
}

/// What a scan brings: which numbers of the blocks, and which of their bits.
struct Scan {
    first: usize,
    last: usize,
    high: u32,
    low: u32,
    /// Blocks that bring nothing more, in a progressive scan.
    idle: u32,
}

#[derive(Default)]
struct Reader {
    quantities: [Option<[u16; 64]>; 4],
    means: [Option<Codes>; 4],
    others: [Option<Codes>; 4],
    parts: Vec<Part>,
    width: usize,
    height: usize,
    progressive: bool,
    restart: usize,
    /// What Adobe's programs say about the colours.
    adobe: Option<u8>,
}

pub fn read(bytes: &[u8]) -> Option<Picture> {
    let mut reader = Reader::default();
    let mut marks = Marks { bytes, at: 0 };
    let mut scans = 0;
    while let Some((mark, body)) = marks.next() {
        match mark {
            0xC0..=0xC2 => reader.frame(body, mark == 0xC2)?,
            // Lossless and arithmetic files are nowhere on the web.
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return None,
            0xC4 => reader.codes(body)?,
            0xDB => reader.quantities(body)?,
            0xDD => reader.restart = usize::from(u16::from_be_bytes(*body.first_chunk()?)),
            0xEE if body.starts_with(b"Adobe") => reader.adobe = body.get(11).copied(),
            0xDA => {
                scans += 1;
                // A small file can ask for a large picture to be gone over without end.
                if scans > 100 {
                    break;
                }
                marks.at = reader.scan(body, bytes, marks.at)?;
            }
            0xD9 => break,
            _ => {}
        }
    }
    (scans > 0).then(|| reader.picture()).flatten()
}

impl Reader {
    fn quantities(&mut self, mut body: &[u8]) -> Option<()> {
        while let Some((head, rest)) = body.split_first() {
            let wide = head >> 4 != 0;
            let table = self.quantities.get_mut(usize::from(head & 15))?;
            let (values, rest) = rest.split_at_checked(if wide { 128 } else { 64 })?;
            let mut read = [0; 64];
            for (at, value) in read.iter_mut().enumerate() {
                *value = if wide {
                    u16::from_be_bytes([values[at * 2], values[at * 2 + 1]])
                } else {
                    u16::from(values[at])
                };
            }
            *table = Some(read);
            body = rest;
        }
        Some(())
    }

    fn codes(&mut self, mut body: &[u8]) -> Option<()> {
        while let Some((head, rest)) = body.split_first() {
            let (counts, rest) = rest.split_first_chunk::<16>()?;
            let (values, rest) = rest.split_at_checked(counts.iter().map(|count| usize::from(*count)).sum())?;
            let tables = if head >> 4 == 0 {
                &mut self.means
            } else {
                &mut self.others
            };
            *tables.get_mut(usize::from(head & 15))? = Some(Codes::read(counts, values)?);
            body = rest;
        }
        Some(())
    }

    fn frame(&mut self, body: &[u8], progressive: bool) -> Option<()> {
        if !self.parts.is_empty() || *body.first()? != 8 {
            return None;
        }
        self.progressive = progressive;
        let (parts, _) = body.get(6..)?.as_chunks::<3>();
        let side = |at: usize| usize::from(u16::from_be_bytes([body[at], body[at + 1]]));
        (self.width, self.height) = (side(3), side(1));
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let count = usize::from(body[5]);
        if !matches!(count, 1 | 3 | 4) || parts.len() < count {
            return None;
        }
        for [id, size, quantity] in &parts[..count] {
            let (across, down) = (usize::from(size >> 4), usize::from(size & 15));
            if !(1..=4).contains(&across) || !(1..=4).contains(&down) || *quantity > 3 {
                return None;
            }
            self.parts.push(Part {
                id: *id,
                across,
                down,
                quantity: usize::from(*quantity),
                columns: 0,
                rows: 0,
                blocks: Vec::new(),
                mean: 0,
            });
        }
        let (units, lines) = self.units();
        for part in &mut self.parts {
            part.columns = units * part.across;
            part.rows = lines * part.down;
            part.blocks = vec![[0; 64]; part.columns * part.rows];
        }
        Some(())
    }

    /// The most blocks a part has in a unit, across and down.
    fn largest(&self) -> (usize, usize) {
        let across = self.parts.iter().map(|part| part.across).max().unwrap_or(1);
        (across, self.parts.iter().map(|part| part.down).max().unwrap_or(1))
    }

    /// Units in a row, and rows of them.
    fn units(&self) -> (usize, usize) {
        let (across, down) = self.largest();
        (self.width.div_ceil(across * 8), self.height.div_ceil(down * 8))
    }

    /// Reads a scan that begins at [at] and says where it ends.
    fn scan(&mut self, body: &[u8], bytes: &[u8], at: usize) -> Option<usize> {
        let count = usize::from(*body.first()?);
        let (chosen, rest) = body[1..].split_at_checked(count * 2)?;
        let mut parts = Vec::new();
        for pair in chosen.as_chunks::<2>().0 {
            let part = self.parts.iter().position(|part| part.id == pair[0])?;
            parts.push((part, usize::from(pair[1] >> 4), usize::from(pair[1] & 15)));
        }
        let [first, last, steps] = *rest.first_chunk()?;
        let mut scan = Scan {
            first: usize::from(first),
            last: usize::from(last).min(63),
            high: u32::from(steps >> 4),
            low: u32::from(steps & 15).min(13),
            idle: 0,
        };
        if !self.progressive {
            (scan.first, scan.last, scan.high, scan.low) = (0, 63, 0, 0);
        }
        // Numbers other than the means come for one colour at a time.
        if parts.is_empty() || scan.first > scan.last || (self.progressive && scan.first > 0 && parts.len() > 1) {
            return None;
        }
        let mut bits = Bits {
            bytes,
            at,
            held: 0,
            count: 0,
        };
        let (largest, units) = (self.largest(), self.units());
        let (width, height) = (self.width, self.height);
        let (across, down) = if let [(part, ..)] = parts[..] {
            // Alone, a colour has as many blocks as it needs, and none to fill up a unit.
            let part = &self.parts[part];
            (
                (width * part.across).div_ceil(largest.0 * 8),
                (height * part.down).div_ceil(largest.1 * 8),
            )
        } else {
            units
        };
        for unit in 0..across * down {
            if self.restart > 0 && unit > 0 && unit % self.restart == 0 {
                bits.restart();
                scan.idle = 0;
                self.parts.iter_mut().for_each(|part| part.mean = 0);
            }
            let (x, y) = (unit % across, unit / across);
            let alone = parts.len() == 1;
            for (at, means, others) in &parts {
                let part = &mut self.parts[*at];
                let (wide, high) = if alone { (1, 1) } else { (part.across, part.down) };
                for place in 0..wide * high {
                    let (column, row) = (x * wide + place % wide, y * high + place / wide);
                    let block = &mut part.blocks[row * part.columns + column];
                    let means = self.means.get(*means)?.as_ref();
                    let others = self.others.get(*others)?.as_ref();
                    // A scan that makes no sense any more ends the reading, and what came before it is shown.
                    if scan
                        .block(&mut bits, block, &mut part.mean, means, others, self.progressive)
                        .is_none()
                    {
                        return Some(bytes.len());
                    }
                }
            }
        }
        self.parts.iter_mut().for_each(|part| part.mean = 0);
        Some(bits.at)
    }

    fn picture(self) -> Option<Picture> {
        let (width, height) = (self.width, self.height);
        let (across, down) = self.largest();
        let mut planes = Vec::new();
        for part in &self.parts {
            let quantity = self.quantities[part.quantity]?;
            let mut plane = vec![0_u8; part.columns * part.rows * 64];
            for (at, block) in part.blocks.iter().enumerate() {
                let (left, top) = (at % part.columns * 8, at / part.columns * 8);
                for (row, line) in values(block, &quantity).iter().enumerate() {
                    let start = (top + row) * part.columns * 8 + left;
                    plane[start..start + 8].copy_from_slice(line);
                }
            }
            planes.push(Plane {
                values: plane,
                line: part.columns * 8,
                across: (part.across, across),
                down: (part.down, down),
            });
        }
        let mut lines: Vec<Vec<u8>> = vec![vec![0; width]; planes.len()];
        let mut pixels = Vec::with_capacity(width * height);
        // Without a word from Adobe three colours are brightness and two differences, four are inks.
        let differences = match (planes.len(), self.adobe) {
            (3, adobe) => adobe != Some(0) && self.parts.iter().map(|part| part.id).ne(*b"RGB"),
            (4, adobe) => adobe == Some(2),
            _ => false,
        };
        for y in 0..height {
            for (plane, line) in planes.iter().zip(&mut lines) {
                plane.line(y, height, line);
            }
            for x in 0..width {
                let mut colour = match &lines[..] {
                    [grey] => [grey[x]; 3],
                    [one, two, three, ..] if differences => mixed(one[x], two[x], three[x]),
                    [one, two, three, ..] => [one[x], two[x], three[x]],
                    _ => return None,
                };
                if let Some(black) = lines.get(3) {
                    if differences {
                        colour = colour.map(|value| 255 - value);
                    }
                    // Inks stand for what they leave of the light; Adobe writes them the other way round.
                    let black = u32::from(if self.adobe.is_some() { black[x] } else { 255 - black[x] });
                    colour = colour.map(|ink| {
                        let light = u32::from(if self.adobe.is_some() { ink } else { 255 - ink });
                        (light * black / 255) as u8
                    });
                }
                pixels.push(colour);
            }
        }
        Some(Picture { width, height, pixels })
    }
}

impl Scan {
    /// Reads what the scan has for one block; nothing when the code is none there is.
    fn block(
        &mut self,
        bits: &mut Bits,
        block: &mut Block,
        mean: &mut i32,
        means: Option<&Codes>,
        others: Option<&Codes>,
        progressive: bool,
    ) -> Option<()> {
        let mut at = self.first;
        if at == 0 {
            if self.high > 0 {
                block[0] |= (bits.take(1) << self.low) as i16;
            } else {
                let size = u32::from(bits.code(means?)?).min(16);
                *mean = mean.wrapping_add(bits.signed(size));
                block[0] = (*mean << self.low) as i16;
            }
            if progressive {
                return Some(());
            }
            at = 1;
        }
        let others = others?;
        if self.high > 0 {
            return self.finer(bits, block, others);
        }
        if self.idle > 0 {
            self.idle -= 1;
            return Some(());
        }
        while at <= self.last {
            let code = bits.code(others)?;
            let (zeros, size) = (usize::from(code >> 4), u32::from(code & 15));
            if size == 0 {
                if zeros == 15 {
                    at += 16;
                    continue;
                }
                if progressive {
                    self.idle = (1 << zeros) + bits.take(zeros as u32) as u32 - 1;
                }
                break;
            }
            at += zeros;
            if at > 63 {
                return None;
            }
            block[ZIGZAG[at]] = (bits.signed(size) << self.low) as i16;
            at += 1;
        }
        Some(())
    }

    /// One more bit for the numbers a block has, and new ones between them.
    fn finer(&mut self, bits: &mut Bits, block: &mut Block, others: &Codes) -> Option<()> {
        let step = 1_i16 << self.low;
        let refine = |bits: &mut Bits, value: &mut i16| {
            if bits.take(1) == 1 && *value & step == 0 {
                *value = value.wrapping_add(if *value > 0 { step } else { -step });
            }
        };
        let mut at = self.first;
        if self.idle == 0 {
            while at <= self.last {
                let code = bits.code(others)?;
                let (mut zeros, size) = (usize::from(code >> 4), code & 15);
                let mut value = 0;
                if size == 0 {
                    if zeros < 15 {
                        self.idle = (1 << zeros) + bits.take(zeros as u32) as u32;
                        break;
                    }
                } else {
                    value = if bits.take(1) == 1 { step } else { -step };
                }
                while at <= self.last {
                    let place = &mut block[ZIGZAG[at]];
                    at += 1;
                    if *place != 0 {
                        refine(bits, place);
                    } else if zeros == 0 {
                        *place = value;
                        break;
                    } else {
                        zeros -= 1;
                    }
                }
            }
        }
        if self.idle > 0 {
            for at in at..=self.last {
                let place = &mut block[ZIGZAG[at]];
                if *place != 0 {
                    refine(bits, place);
                }
            }
            self.idle -= 1;
        }
        Some(())
    }
}

/// One colour of the picture, which may have fewer places than the picture: so many for so many of its pixels.
struct Plane {
    values: Vec<u8>,
    line: usize,
    across: (usize, usize),
    down: (usize, usize),
}

impl Plane {
    /// Row [y] of a picture of [height] rows, places between two values filled in from both.
    fn line(&self, y: usize, height: usize, out: &mut [u8]) {
        if self.across.0 == self.across.1 && self.down.0 == self.down.1 {
            out.copy_from_slice(&self.values[y * self.line..y * self.line + out.len()]);
            return;
        }
        // The place among the values in 256ths: its neighbours and the share of the second.
        let between = |at: usize, of: usize, (have, per): (usize, usize)| {
            let place = ((2 * at + 1) * have * 128 / per).saturating_sub(128);
            let last = (of * have).div_ceil(per) - 1;
            let first = (place / 256).min(last);
            (first, (first + 1).min(last), (place % 256) as u32)
        };
        let (above, below, share) = between(y, height, self.down);
        let (above, below) = (&self.values[above * self.line..], &self.values[below * self.line..]);
        let width = out.len();
        for (x, value) in out.iter_mut().enumerate() {
            let (left, right, more) = between(x, width, self.across);
            let mix = |line: &[u8]| u32::from(line[left]) * (256 - more) + u32::from(line[right]) * more;
            *value = ((mix(above) * (256 - share) + mix(below) * share + 32_768) >> 16) as u8;
        }
    }
}

/// Brightness and two differences as red, green and blue.
fn mixed(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let (y, cb, cr) = (i32::from(y) << 16, i32::from(cb) - 128, i32::from(cr) - 128);
    [y + 91_881 * cr, y - 22_554 * cb - 46_802 * cr, y + 116_130 * cb]
        .map(|value| ((value + 32_768) >> 16).clamp(0, 255) as u8)
}

/// The 64 values a block stands for.
fn values(block: &Block, quantity: &[u16; 64]) -> [[u8; 8]; 8] {
    let mut whole = [0_i64; 64];
    for (at, place) in ZIGZAG.iter().enumerate() {
        whole[*place] = i64::from(block[*place]) * i64::from(quantity[at]);
    }
    for column in 0..8 {
        let line = std::array::from_fn(|row| whole[row * 8 + column]);
        for (row, value) in waves(line, 512).into_iter().enumerate() {
            whole[row * 8 + column] = value >> 10;
        }
    }
    std::array::from_fn(|row| {
        let line = std::array::from_fn(|column| whole[row * 8 + column]);
        waves(line, 65_536 + (128 << 17)).map(|value| (value >> 17).clamp(0, 255) as u8)
    })
}

/// Eight values out of eight waves, times 4096.
fn waves(s: [i64; 8], rounding: i64) -> [i64; 8] {
    const fn fixed(value: f64) -> i64 {
        (value * 4096.0 + if value < 0.0 { -0.5 } else { 0.5 }) as i64
    }
    let middle = (s[2] + s[6]) * fixed(0.541_196_1);
    let t2 = middle + s[6] * fixed(-1.847_759_065);
    let t3 = middle + s[2] * fixed(0.765_366_865);
    let (t0, t1) = ((s[0] + s[4]) * 4096, (s[0] - s[4]) * 4096);
    let even = [t0 + t3, t1 + t2, t1 - t2, t0 - t3].map(|value| value + rounding);
    let (p1, p2, p3, p4) = (s[7] + s[1], s[5] + s[3], s[7] + s[3], s[5] + s[1]);
    let p5 = (p3 + p4) * fixed(1.175_875_602);
    let p1 = p5 + p1 * fixed(-0.899_976_223);
    let p2 = p5 + p2 * fixed(-2.562_915_447);
    let p3 = p3 * fixed(-1.961_570_560);
    let p4 = p4 * fixed(-0.390_180_644);
    let odd = [
        s[1] * fixed(1.501_321_110) + p1 + p4,
        s[3] * fixed(3.072_711_026) + p2 + p3,
        s[5] * fixed(2.053_119_869) + p2 + p4,
        s[7] * fixed(0.298_631_336) + p1 + p3,
    ];
    std::array::from_fn(|at| {
        if at < 4 {
            even[at] + odd[at]
        } else {
            even[7 - at] - odd[7 - at]
        }
    })
}

// ── Writing ────────────────────────────────────────────────────────────────

/// How coarsely each wave may be kept at quality 50: brightness, then colour.
const COARSE: [[u16; 64]; 2] = [
    [
        16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29,
        51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121,
        120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
    ],
    [
        17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99,
    ],
];

/// [picture] as a JPEG, colours at half the size, as every program writes them.
pub fn write(picture: &Picture, quality: u8) -> Vec<u8> {
    let quality = u32::from(quality.clamp(1, 100));
    let scale = if quality < 50 {
        5000 / quality
    } else {
        200 - quality * 2
    };
    let quantities =
        COARSE.map(|table| table.map(|value| ((u32::from(value) * scale + 50) / 100).clamp(1, 255) as u16));
    let (width, height) = (picture.width, picture.height);
    let units = (width.div_ceil(16), height.div_ceil(16));

    // The blocks in the order they are written: four of brightness, one of each difference.
    let mut blocks: Vec<(usize, Block)> = Vec::with_capacity(units.0 * units.1 * 6);
    for unit in 0..units.0 * units.1 {
        let (left, top) = (unit % units.0 * 16, unit / units.0 * 16);
        let mut bright = [[0.0_f32; 64]; 4];
        let mut blue = [0.0_f32; 64];
        let mut red = [0.0_f32; 64];
        for at in 0..256 {
            let (x, y) = (at % 16, at / 16);
            let pixel = picture.pixels[(top + y).min(height - 1) * width + (left + x).min(width - 1)];
            let [r, g, b] = pixel.map(f32::from);
            bright[y / 8 * 2 + x / 8][y % 8 * 8 + x % 8] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
            let small = y / 2 * 8 + x / 2;
            blue[small] += (-0.168_736 * r - 0.331_264 * g + 0.5 * b) / 4.0;
            red[small] += (0.5 * r - 0.418_688 * g - 0.081_312 * b) / 4.0;
        }
        blocks.extend(bright.iter().map(|block| (0, kept(block, &quantities[0]))));
        blocks.extend([(1, kept(&blue, &quantities[1])), (2, kept(&red, &quantities[1]))]);
    }

    // First how often each code is needed, then the codes, the frequent ones short.
    let mut counts = [[0_u32; 256]; 4];
    signs(&blocks, |table, sign, _, _| counts[table][usize::from(sign)] += 1);
    let codes = counts.map(|counts| Shortest::of(&counts));

    let mut out = vec![
        0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0,
    ];
    let mut part = |mark: u8, body: &[u8]| {
        out.extend([0xFF, mark]);
        out.extend((body.len() as u16 + 2).to_be_bytes());
        out.extend(body);
    };
    for (at, table) in (0_u8..).zip(&quantities) {
        let values = ZIGZAG.map(|place| table[place] as u8);
        part(0xDB, &[&[at][..], &values[..]].concat());
    }
    let [[high, low], [wide, narrow]] = [(height as u16).to_be_bytes(), (width as u16).to_be_bytes()];
    part(
        0xC0,
        &[8, high, low, wide, narrow, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1],
    );
    for (codes, name) in codes.iter().zip([0x00, 0x10, 0x01, 0x11]) {
        part(0xC4, &[&[name][..], &codes.counts[..], &codes.signs].concat());
    }
    part(0xDA, &[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);

    let (mut held, mut count) = (0_u64, 0_u32);
    let mut push = |value: u32, length: u32| {
        held = held << length | u64::from(value);
        count += length;
        while count >= 8 {
            count -= 8;
            let byte = (held >> count) as u8;
            out.push(byte);
            if byte == 0xFF {
                out.push(0);
            }
        }
    };
    signs(&blocks, |table, sign, value, length| {
        let (code, size) = codes[table].codes[usize::from(sign)];
        push(code, size);
        push(value, length);
    });
    // The last byte is filled up with ones.
    push(0x7F, 7);
    out.extend([0xFF, 0xD9]);
    out
}

/// The waves of a block as they are kept.
fn kept(block: &[f32; 64], quantity: &[u16; 64]) -> Block {
    static COSINES: std::sync::LazyLock<[[f32; 8]; 8]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|wave| {
            std::array::from_fn(|at| {
                let share = if wave == 0 { 0.125_f64.sqrt() } else { 0.5 };
                let angle = (2 * at + 1) as f64 * wave as f64 * std::f64::consts::PI / 16.0;
                (share * angle.cos()) as f32
            })
        })
    });
    let cosines = &*COSINES;
    let mut half = [[0.0_f32; 8]; 8];
    for (row, line) in block.as_chunks::<8>().0.iter().enumerate() {
        for (wave, cosines) in cosines.iter().enumerate() {
            half[wave][row] = line.iter().zip(cosines).map(|(value, cosine)| value * cosine).sum();
        }
    }
    let mut out = [0; 64];
    for (down, cosines) in cosines.iter().enumerate() {
        for (across, column) in half.iter().enumerate() {
            let sum: f32 = column.iter().zip(cosines).map(|(value, cosine)| value * cosine).sum();
            out[down * 8 + across] = (sum / f32::from(quantity[down * 8 + across])).round() as i16;
        }
    }
    out
}

/// Goes over [blocks] and names every sign to be written: which table it is from, the sign, and the bits after it.
fn signs(blocks: &[(usize, Block)], mut write: impl FnMut(usize, u8, u32, u32)) {
    // The bits of a number, the negative ones counted from below.
    let bits = |value: i32| {
        let length = 32 - value.unsigned_abs().leading_zeros();
        let low = if value < 0 { value + (1 << length) - 1 } else { value };
        (low as u32, length)
    };
    let mut means = [0; 3];
    for (part, block) in blocks {
        let table = usize::from(*part > 0) * 2;
        let mean = i32::from(block[0]);
        let (value, length) = bits(mean - std::mem::replace(&mut means[*part], mean));
        write(table, length as u8, value, length);
        let mut zeros = 0_u8;
        for place in &ZIGZAG[1..] {
            let value = i32::from(block[*place]);
            if value == 0 {
                zeros += 1;
                continue;
            }
            while zeros > 15 {
                write(table + 1, 0xF0, 0, 0);
                zeros -= 16;
            }
            let (value, length) = bits(value);
            write(table + 1, zeros << 4 | length as u8, value, length);
            zeros = 0;
        }
        if zeros > 0 {
            write(table + 1, 0, 0, 0);
        }
    }
}

/// Codes of at most sixteen bits, short for the signs that come often.
struct Shortest {
    /// How many codes there are of each length.
    counts: [u8; 16],
    signs: Vec<u8>,
    codes: [(u32, u32); 256],
}

impl Shortest {
    fn of(counts: &[u32; 256]) -> Self {
        // One more sign than there are keeps a code of ones free, which no file may use.
        let mut weights: Vec<(u64, Vec<usize>)> = counts
            .iter()
            .enumerate()
            .filter(|(_, count)| **count > 0)
            .map(|(sign, count)| (u64::from(*count), vec![sign]))
            .collect();
        weights.push((0, vec![256]));
        if weights.len() == 1 {
            weights.push((1, vec![0]));
        }
        let mut lengths = [0_usize; 257];
        while weights.len() > 1 {
            // The two rarest become one; among equals the later, so that the sign that is none has the longest code.
            let mut rarest = || {
                let least = weights.iter().map(|(weight, _)| *weight).min().unwrap_or(0);
                let at = weights.iter().rposition(|(weight, _)| *weight == least).unwrap_or(0);
                weights.remove(at)
            };
            let ((one, mut signs), (two, more)) = (rarest(), rarest());
            signs.extend(more);
            signs.iter().for_each(|sign| lengths[*sign] += 1);
            weights.push((one + two, signs));
        }
        let mut long = [0_usize; 258];
        lengths
            .iter()
            .filter(|length| **length > 0)
            .for_each(|length| long[*length] += 1);
        // Codes longer than sixteen bits make room higher up.
        for length in (17..258).rev() {
            while long[length] > 0 {
                let shorter = (1..length - 1).rev().find(|length| long[*length] > 0).unwrap_or(1);
                long[length] -= 2;
                long[length - 1] += 1;
                long[shorter + 1] += 2;
                long[shorter] -= 1;
            }
        }
        // The sign that is none goes: it has one of the longest codes.
        if let Some(longest) = (1..17).rev().find(|length| long[*length] > 0) {
            long[longest] -= 1;
        }
        let mut signs: Vec<u8> = (0..=255).filter(|sign| lengths[usize::from(*sign)] > 0).collect();
        signs.sort_by_key(|sign| (lengths[usize::from(*sign)], *sign));
        let mut codes = [(0, 0); 256];
        let (mut code, mut next) = (0_u32, 0);
        for length in 1..17 {
            for sign in &signs[next..next + long[length]] {
                codes[usize::from(*sign)] = (code, length as u32);
                code += 1;
            }
            next += long[length];
            code <<= 1;
        }
        Self {
            counts: std::array::from_fn(|at| long[at + 1] as u8),
            signs,
            codes,
        }
    }
}
