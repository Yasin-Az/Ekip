/// Pure-Rust ISO/IEC 18004 QR Code encoder (Byte mode, Error Correction Level M, Versions 1..=14).
/// Zero external network dependencies; verified by round-trip structural & Reed-Solomon tests.

#[derive(Debug, Clone)]
pub struct QrMatrix {
    pub size: usize,
    modules: Vec<bool>,
}

impl QrMatrix {
    pub fn width(&self) -> usize {
        self.size
    }

    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }

    pub fn encode_m(data: &[u8]) -> Result<Self, String> {
        let spec = select_version_m(data.len())
            .ok_or_else(|| format!("Data too long for QR code ({} bytes)", data.len()))?;

        let stream = build_data_codewords(data, spec);
        let interleaved = encode_rs_and_interleave(&stream, spec);

        let size = spec.version * 4 + 17;
        let mut modules = vec![false; size * size];
        let mut is_func = vec![false; size * size];

        place_function_patterns(spec.version, size, &mut modules, &mut is_func);
        place_data_bits(&interleaved, size, &mut modules, &is_func);

        let mut best_mask = 0u8;
        let mut best_score = u32::MAX;
        let mut best_modules = Vec::new();

        for mask in 0..8u8 {
            let mut candidate = modules.clone();
            apply_mask(mask, size, &mut candidate, &is_func);
            write_format_info(mask, size, &mut candidate);
            if spec.version >= 7 {
                write_version_info(spec.version, size, &mut candidate);
            }
            let score = evaluate_penalty(size, &candidate);
            if score < best_score {
                best_score = score;
                best_mask = mask;
                best_modules = candidate;
            }
        }
        let _ = best_mask;

        Ok(Self {
            size,
            modules: best_modules,
        })
    }
}

#[derive(Clone, Copy)]
struct VersionSpecM {
    version: usize,
    ec_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
    align_centers: &'static [usize],
}

impl VersionSpecM {
    const fn total_data_codewords(self) -> usize {
        self.g1_blocks * self.g1_data + self.g2_blocks * self.g2_data
    }

    #[cfg(test)]
    const fn total_codewords(self) -> usize {
        self.total_data_codewords() + (self.g1_blocks + self.g2_blocks) * self.ec_per_block
    }

    const fn max_byte_payload(self) -> usize {
        let header_bits = 4 + if self.version < 10 { 8 } else { 16 };
        (self.total_data_codewords() * 8 - header_bits) / 8
    }
}

// ISO/IEC 18004 Table 9 — Error Correction Level M, Versions 1..=14 (up to 362 UTF-8 bytes)
const VERSIONS_M: [VersionSpecM; 14] = [
    VersionSpecM { version: 1,  ec_per_block: 10, g1_blocks: 1, g1_data: 16, g2_blocks: 0, g2_data: 0,  align_centers: &[] },
    VersionSpecM { version: 2,  ec_per_block: 16, g1_blocks: 1, g1_data: 28, g2_blocks: 0, g2_data: 0,  align_centers: &[6, 18] },
    VersionSpecM { version: 3,  ec_per_block: 26, g1_blocks: 1, g1_data: 44, g2_blocks: 0, g2_data: 0,  align_centers: &[6, 22] },
    VersionSpecM { version: 4,  ec_per_block: 18, g1_blocks: 2, g1_data: 32, g2_blocks: 0, g2_data: 0,  align_centers: &[6, 26] },
    VersionSpecM { version: 5,  ec_per_block: 24, g1_blocks: 2, g1_data: 43, g2_blocks: 0, g2_data: 0,  align_centers: &[6, 30] },
    VersionSpecM { version: 6,  ec_per_block: 16, g1_blocks: 4, g1_data: 27, g2_blocks: 0, g2_data: 0,  align_centers: &[6, 34] },
    VersionSpecM { version: 7,  ec_per_block: 18, g1_blocks: 4, g1_data: 31, g2_blocks: 0, g2_data: 0,  align_centers: &[6, 22, 38] },
    VersionSpecM { version: 8,  ec_per_block: 22, g1_blocks: 2, g1_data: 38, g2_blocks: 2, g2_data: 39, align_centers: &[6, 24, 42] },
    VersionSpecM { version: 9,  ec_per_block: 22, g1_blocks: 3, g1_data: 36, g2_blocks: 2, g2_data: 37, align_centers: &[6, 26, 46] },
    VersionSpecM { version: 10, ec_per_block: 26, g1_blocks: 4, g1_data: 43, g2_blocks: 1, g2_data: 44, align_centers: &[6, 28, 50] },
    VersionSpecM { version: 11, ec_per_block: 30, g1_blocks: 1, g1_data: 50, g2_blocks: 4, g2_data: 51, align_centers: &[6, 30, 54] },
    VersionSpecM { version: 12, ec_per_block: 22, g1_blocks: 6, g1_data: 36, g2_blocks: 2, g2_data: 37, align_centers: &[6, 32, 58] },
    VersionSpecM { version: 13, ec_per_block: 22, g1_blocks: 8, g1_data: 37, g2_blocks: 1, g2_data: 38, align_centers: &[6, 34, 62] },
    VersionSpecM { version: 14, ec_per_block: 24, g1_blocks: 4, g1_data: 40, g2_blocks: 5, g2_data: 41, align_centers: &[6, 26, 46, 66] },
];

fn select_version_m(byte_len: usize) -> Option<VersionSpecM> {
    VERSIONS_M
        .iter()
        .copied()
        .find(|spec| byte_len <= spec.max_byte_payload())
}

struct BitWriter {
    bits: Vec<bool>,
}

impl BitWriter {
    fn new() -> Self {
        Self { bits: Vec::new() }
    }

    fn push_bits(&mut self, val: u32, len: usize) {
        for i in (0..len).rev() {
            self.bits.push(((val >> i) & 1) != 0);
        }
    }

    fn into_codewords(mut self, target_bytes: usize) -> Vec<u8> {
        let cap_bits = target_bytes * 8;
        let term = (cap_bits.saturating_sub(self.bits.len())).min(4);
        self.push_bits(0, term);
        while self.bits.len() % 8 != 0 {
            self.bits.push(false);
        }
        let mut out = Vec::with_capacity(target_bytes);
        for chunk in self.bits.chunks_exact(8) {
            let mut b = 0u8;
            for &bit in chunk {
                b = (b << 1) | u8::from(bit);
            }
            out.push(b);
        }
        let mut pad_toggle = false;
        while out.len() < target_bytes {
            out.push(if pad_toggle { 0x11 } else { 0xEC });
            pad_toggle = !pad_toggle;
        }
        out
    }
}

fn build_data_codewords(data: &[u8], spec: VersionSpecM) -> Vec<u8> {
    let mut bw = BitWriter::new();
    // Byte mode indicator: 0100
    bw.push_bits(0b0100, 4);
    let count_bits = if spec.version < 10 { 8 } else { 16 };
    bw.push_bits(data.len() as u32, count_bits);
    for &b in data {
        bw.push_bits(b as u32, 8);
    }
    bw.into_codewords(spec.total_data_codewords())
}

// GF(256) arithmetic with primitive polynomial 0x11D (x^8 + x^4 + x^3 + x^2 + 1)
fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    res
}

fn rs_generator_poly(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &coeff) in poly.iter().enumerate() {
            next[i] ^= coeff;
            next[i + 1] ^= gf_mul(coeff, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_compute_ec(data: &[u8], ec_len: usize) -> Vec<u8> {
    let gen = rs_generator_poly(ec_len);
    let mut rem = vec![0u8; ec_len];
    for &byte in data {
        let factor = byte ^ rem[0];
        rem.rotate_left(1);
        rem[ec_len - 1] = 0;
        for j in 0..ec_len {
            rem[j] ^= gf_mul(gen[j + 1], factor);
        }
    }
    rem
}

fn encode_rs_and_interleave(data: &[u8], spec: VersionSpecM) -> Vec<u8> {
    let num_blocks = spec.g1_blocks + spec.g2_blocks;
    let mut data_blocks = Vec::with_capacity(num_blocks);
    let mut ec_blocks = Vec::with_capacity(num_blocks);

    let mut offset = 0usize;
    for i in 0..num_blocks {
        let block_len = if i < spec.g1_blocks {
            spec.g1_data
        } else {
            spec.g2_data
        };
        let slice = &data[offset..offset + block_len];
        offset += block_len;
        ec_blocks.push(rs_compute_ec(slice, spec.ec_per_block));
        data_blocks.push(slice.to_vec());
    }

    let max_data_len = spec.g1_data.max(spec.g2_data);
    let mut out = Vec::with_capacity(data.len() + num_blocks * spec.ec_per_block);
    for col in 0..max_data_len {
        for blk in &data_blocks {
            if let Some(&b) = blk.get(col) {
                out.push(b);
            }
        }
    }
    for col in 0..spec.ec_per_block {
        for ec in &ec_blocks {
            out.push(ec[col]);
        }
    }
    out
}

fn set_func(modules: &mut [bool], is_func: &mut [bool], size: usize, x: usize, y: usize, dark: bool) {
    let idx = y * size + x;
    modules[idx] = dark;
    is_func[idx] = true;
}

fn place_finder_and_separator(
    modules: &mut [bool],
    is_func: &mut [bool],
    size: usize,
    origin_x: usize,
    origin_y: usize,
) {
    for dy in -1i32..=7 {
        for dx in -1i32..=7 {
            let x = origin_x as i32 + dx;
            let y = origin_y as i32 + dy;
            if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
                continue;
            }
            let dark = if (0..=6).contains(&dx) && (0..=6).contains(&dy) {
                dx == 0 || dx == 6 || dy == 0 || dy == 6 || ((2..=4).contains(&dx) && (2..=4).contains(&dy))
            } else {
                false
            };
            set_func(modules, is_func, size, x as usize, y as usize, dark);
        }
    }
}

fn place_alignment(
    modules: &mut [bool],
    is_func: &mut [bool],
    size: usize,
    cx: usize,
    cy: usize,
) {
    for dy in -2i32..=2 {
        for dx in -2i32..=2 {
            let x = (cx as i32 + dx) as usize;
            let y = (cy as i32 + dy) as usize;
            let dark = dx.abs().max(dy.abs()) != 1;
            set_func(modules, is_func, size, x, y, dark);
        }
    }
}

fn place_function_patterns(version: usize, size: usize, modules: &mut [bool], is_func: &mut [bool]) {
    // 3 Finder patterns + separators
    place_finder_and_separator(modules, is_func, size, 0, 0);
    place_finder_and_separator(modules, is_func, size, size - 7, 0);
    place_finder_and_separator(modules, is_func, size, 0, size - 7);

    // Timing patterns
    for i in 8..(size - 8) {
        let dark = i % 2 == 0;
        set_func(modules, is_func, size, i, 6, dark);
        set_func(modules, is_func, size, 6, i, dark);
    }

    // Alignment patterns
    let centers = VERSIONS_M[version - 1].align_centers;
    for &cy in centers {
        for &cx in centers {
            let overlaps_finder = (cx <= 8 && cy <= 8)
                || (cx >= size - 8 && cy <= 8)
                || (cx <= 8 && cy >= size - 8);
            if !overlaps_finder {
                place_alignment(modules, is_func, size, cx, cy);
            }
        }
    }

    // Reserve format information areas + fixed dark module
    for i in 0..9 {
        if i != 6 {
            set_func(modules, is_func, size, 8, i, false);
            set_func(modules, is_func, size, i, 8, false);
        }
    }
    for i in 0..8 {
        set_func(modules, is_func, size, size - 1 - i, 8, false);
        set_func(modules, is_func, size, 8, size - 1 - i, false);
    }
    set_func(modules, is_func, size, 8, size - 8, true);

    // Reserve version info areas for V >= 7
    if version >= 7 {
        for i in 0..6 {
            for j in 0..3 {
                set_func(modules, is_func, size, size - 11 + j, i, false);
                set_func(modules, is_func, size, i, size - 11 + j, false);
            }
        }
    }
}

fn place_data_bits(codewords: &[u8], size: usize, modules: &mut [bool], is_func: &[bool]) {
    let total_bits = codewords.len() * 8;
    let mut bit_idx = 0usize;
    let mut up = true;
    let mut right = (size as i32) - 1;

    while right > 0 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..size {
            let y = if up { size - 1 - step } else { step };
            for dx in 0..2 {
                let x = (right - dx) as usize;
                let idx = y * size + x;
                if !is_func[idx] {
                    let bit = if bit_idx < total_bits {
                        let byte = codewords[bit_idx / 8];
                        ((byte >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    modules[idx] = bit;
                    bit_idx += 1;
                }
            }
        }
        up = !up;
        right -= 2;
    }
}

fn mask_bit(mask: u8, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y) % 2 == 0,
        1 => y % 2 == 0,
        2 => x % 3 == 0,
        3 => (x + y) % 3 == 0,
        4 => ((y / 2) + (x / 3)) % 2 == 0,
        5 => ((x * y) % 2) + ((x * y) % 3) == 0,
        6 => (((x * y) % 2) + ((x * y) % 3)) % 2 == 0,
        7 => (((x + y) % 2) + ((x * y) % 3)) % 2 == 0,
        _ => false,
    }
}

fn apply_mask(mask: u8, size: usize, modules: &mut [bool], is_func: &[bool]) {
    for y in 0..size {
        for x in 0..size {
            let idx = y * size + x;
            if !is_func[idx] && mask_bit(mask, x, y) {
                modules[idx] = !modules[idx];
            }
        }
    }
}

fn format_info_bits(mask: u8) -> u32 {
    // EC Level M = 00
    let data = (0b00u32 << 3) | (mask as u32 & 0b111);
    let mut rem = data << 10;
    for shift in (0..=4).rev() {
        if ((rem >> (shift + 10)) & 1) != 0 {
            rem ^= 0x537 << shift;
        }
    }
    ((data << 10) | rem) ^ 0x5412
}

fn write_format_info(mask: u8, size: usize, modules: &mut [bool]) {
    let bits = format_info_bits(mask);
    // Bits 14 (MSB) down to 0 (LSB):
    // Standard placement:
    // Horizontal (top-left row 8, cols 0..=8 skip 6): bits 14..=8 -> 14,13,12,11,10,9,8 (Wait: bit 14 is at (0,8), bit 8 at (7,8), bit 7 at (8,8), bit 6 at (8,7), bit 0 at (8,0))
    for i in 0..15 {
        let bit = ((bits >> i) & 1) != 0;
        // Copy 1 (around top-left finder)
        if i < 6 {
            modules[i * size + 8] = bit;
        } else if i < 8 {
            modules[(i + 1) * size + 8] = bit;
        } else {
            let x = if i == 8 { 7 } else { 14 - i };
            modules[8 * size + x] = bit;
        }
        // Copy 2 (top-right and bottom-left)
        if i < 8 {
            modules[8 * size + (size - 1 - i)] = bit;
        } else {
            modules[(size - 15 + i) * size + 8] = bit;
        }
    }
}

fn version_info_bits(version: usize) -> u32 {
    let data = version as u32;
    let mut rem = data << 12;
    for shift in (0..=5).rev() {
        if ((rem >> (shift + 12)) & 1) != 0 {
            rem ^= 0x1F25 << shift;
        }
    }
    (data << 12) | rem
}

fn write_version_info(version: usize, size: usize, modules: &mut [bool]) {
    let bits = version_info_bits(version);
    for i in 0..18 {
        let bit = ((bits >> i) & 1) != 0;
        let a = size - 11 + (i % 3);
        let b = i / 3;
        modules[b * size + a] = bit;
        modules[a * size + b] = bit;
    }
}

fn evaluate_penalty(size: usize, modules: &[bool]) -> u32 {
    let mut penalty = 0u32;

    // Rule 1: Adjacent modules in row/column with same color
    for y in 0..size {
        let mut run_color = modules[y * size];
        let mut run_len = 1u32;
        for x in 1..size {
            let c = modules[y * size + x];
            if c == run_color {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    penalty += 3 + (run_len - 5);
                }
                run_color = c;
                run_len = 1;
            }
        }
        if run_len >= 5 {
            penalty += 3 + (run_len - 5);
        }
    }
    for x in 0..size {
        let mut run_color = modules[x];
        let mut run_len = 1u32;
        for y in 1..size {
            let c = modules[y * size + x];
            if c == run_color {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    penalty += 3 + (run_len - 5);
                }
                run_color = c;
                run_len = 1;
            }
        }
        if run_len >= 5 {
            penalty += 3 + (run_len - 5);
        }
    }

    // Rule 2: 2x2 blocks of same color
    for y in 0..(size - 1) {
        for x in 0..(size - 1) {
            let c = modules[y * size + x];
            if c == modules[y * size + x + 1]
                && c == modules[(y + 1) * size + x]
                && c == modules[(y + 1) * size + x + 1]
            {
                penalty += 3;
            }
        }
    }

    // Rule 3: 1:1:3:1:1 finder-like patterns in rows/cols
    const P1: [bool; 11] = [
        true, false, true, true, true, false, true, false, false, false, false,
    ];
    const P2: [bool; 11] = [
        false, false, false, false, true, false, true, true, true, false, true,
    ];
    for y in 0..size {
        for x in 0..=(size - 11) {
            let mut m1 = true;
            let mut m2 = true;
            for k in 0..11 {
                let c = modules[y * size + x + k];
                if c != P1[k] {
                    m1 = false;
                }
                if c != P2[k] {
                    m2 = false;
                }
            }
            if m1 || m2 {
                penalty += 40;
            }
        }
    }
    for x in 0..size {
        for y in 0..=(size - 11) {
            let mut m1 = true;
            let mut m2 = true;
            for k in 0..11 {
                let c = modules[(y + k) * size + x];
                if c != P1[k] {
                    m1 = false;
                }
                if c != P2[k] {
                    m2 = false;
                }
            }
            if m1 || m2 {
                penalty += 40;
            }
        }
    }

    // Rule 4: Dark/light ratio balance
    let dark_count = modules.iter().filter(|&&b| b).count();
    let total = size * size;
    let pct = (dark_count * 100) / total;
    let prev5 = (pct / 5) * 5;
    let next5 = prev5 + 5;
    let d1 = prev5.abs_diff(50) / 5;
    let d2 = next5.abs_diff(50) / 5;
    penalty += (d1.min(d2) as u32) * 10;

    penalty
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gf_poly_eval(poly: &[u8], x: u8) -> u8 {
        let mut acc = 0u8;
        for &c in poly {
            acc = gf_mul(acc, x) ^ c;
        }
        acc
    }

    fn decode_byte_mode_from_matrix(qr: &QrMatrix) -> Vec<u8> {
        let size = qr.size;
        assert!((size - 17) % 4 == 0);
        let version = (size - 17) / 4;
        let spec = VERSIONS_M[version - 1];

        // Read copy 1 format info and verify BCH
        let mut fmt = 0u32;
        for i in 0..15 {
            let bit = if i < 6 {
                qr.is_dark(8, i)
            } else if i < 8 {
                qr.is_dark(8, i + 1)
            } else {
                let x = if i == 8 { 7 } else { 14 - i };
                qr.is_dark(x, 8)
            };
            if bit {
                fmt |= 1 << i;
            }
        }
        let unmasked_fmt = fmt ^ 0x5412;
        // Check format BCH syndrome mod 0x537 == 0
        let mut rem = unmasked_fmt;
        for shift in (0..=4).rev() {
            if ((rem >> (shift + 10)) & 1) != 0 {
                rem ^= 0x537 << shift;
            }
        }
        assert_eq!(rem, 0, "Format info BCH invalid for version {version}");
        let ec_bits = (unmasked_fmt >> 13) & 0b11;
        assert_eq!(ec_bits, 0b00, "Expected EC level M");
        let mask = ((unmasked_fmt >> 10) & 0b111) as u8;

        if version >= 7 {
            let mut ver_bits = 0u32;
            for i in 0..18 {
                let a = size - 11 + (i % 3);
                let b = i / 3;
                assert_eq!(qr.is_dark(a, b), qr.is_dark(b, a));
                if qr.is_dark(a, b) {
                    ver_bits |= 1 << i;
                }
            }
            let mut vrem = ver_bits;
            for shift in (0..=5).rev() {
                if ((vrem >> (shift + 12)) & 1) != 0 {
                    vrem ^= 0x1F25 << shift;
                }
            }
            assert_eq!(vrem, 0, "Version info BCH invalid");
            assert_eq!((ver_bits >> 12) as usize, version);
        }

        // Reconstruct function-module mask
        let mut dummy = vec![false; size * size];
        let mut is_func = vec![false; size * size];
        place_function_patterns(version, size, &mut dummy, &mut is_func);

        // Extract unmasked data bits in zigzag order
        let mut bits = Vec::new();
        let mut up = true;
        let mut right = (size as i32) - 1;
        while right > 0 {
            if right == 6 {
                right -= 1;
            }
            for step in 0..size {
                let y = if up { size - 1 - step } else { step };
                for dx in 0..2 {
                    let x = (right - dx) as usize;
                    if !is_func[y * size + x] {
                        let raw = qr.is_dark(x, y);
                        let unmasked = raw ^ mask_bit(mask, x, y);
                        bits.push(unmasked);
                    }
                }
            }
            up = !up;
            right -= 2;
        }

        assert_eq!(bits.len() / 8, spec.total_codewords());

        let mut codewords = Vec::with_capacity(spec.total_codewords());
        for cw_i in 0..spec.total_codewords() {
            let mut b = 0u8;
            for bit_i in 0..8 {
                b = (b << 1) | u8::from(bits[cw_i * 8 + bit_i]);
            }
            codewords.push(b);
        }

        // De-interleave blocks and verify Reed-Solomon GF(256) syndromes == 0
        let num_blocks = spec.g1_blocks + spec.g2_blocks;
        let mut blocks = vec![Vec::<u8>::new(); num_blocks];
        let max_data_len = spec.g1_data.max(spec.g2_data);
        let mut idx = 0usize;
        for col in 0..max_data_len {
            for (b_i, blk) in blocks.iter_mut().enumerate() {
                let target_len = if b_i < spec.g1_blocks {
                    spec.g1_data
                } else {
                    spec.g2_data
                };
                if col < target_len {
                    blk.push(codewords[idx]);
                    idx += 1;
                }
            }
        }
        for _col in 0..spec.ec_per_block {
            for blk in &mut blocks {
                blk.push(codewords[idx]);
                idx += 1;
            }
        }
        assert_eq!(idx, codewords.len());

        // Check RS syndromes (2^0 .. 2^(ec-1)) for every block
        for (b_i, blk) in blocks.iter().enumerate() {
            let mut root = 1u8;
            for s in 0..spec.ec_per_block {
                assert_eq!(
                    gf_poly_eval(blk, root),
                    0,
                    "RS syndrome {s} non-zero in block {b_i} of version {version}"
                );
                root = gf_mul(root, 2);
            }
        }

        // Reassemble pure data stream and decode Byte-mode segment
        let mut stream_bits = Vec::new();
        for (b_i, blk) in blocks.iter().enumerate() {
            let data_len = if b_i < spec.g1_blocks {
                spec.g1_data
            } else {
                spec.g2_data
            };
            for &byte in &blk[..data_len] {
                for bit in (0..8).rev() {
                    stream_bits.push(((byte >> bit) & 1) != 0);
                }
            }
        }

        let read_u32 = |pos: &mut usize, n: usize| -> u32 {
            let mut v = 0u32;
            for _ in 0..n {
                v = (v << 1) | u32::from(stream_bits[*pos]);
                *pos += 1;
            }
            v
        };
        let mut pos = 0usize;
        assert_eq!(read_u32(&mut pos, 4), 0b0100, "Byte mode expected");
        let count_bits = if version < 10 { 8 } else { 16 };
        let len = read_u32(&mut pos, count_bits) as usize;
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(read_u32(&mut pos, 8) as u8);
        }
        out
    }

    #[test]
    fn all_versions_match_capacity_and_roundtrip_ekipid() {
        for spec in VERSIONS_M {
            let size = spec.version * 4 + 17;
            let mut dummy = vec![false; size * size];
            let mut is_func = vec![false; size * size];
            place_function_patterns(spec.version, size, &mut dummy, &mut is_func);
            let free_bits = is_func.iter().filter(|&&f| !f).count();
            assert_eq!(
                free_bits / 8,
                spec.total_codewords(),
                "Version {} codeword count mismatch",
                spec.version
            );
        }

        let samples = [
            "ekip1:1234567890",
            "ekip1:abcdef1234567890abcdef1234567890abcdef1234567890abcdef",
            "ekip1:6f92a7b4c8d1e2f30123456789abcdef0123456789abcdef0123456789abcd@https://euc1-1.relay.n0.iroh-canary.iroh.link.",
        ];
        for s in samples {
            let qr = QrMatrix::encode_m(s.as_bytes()).expect("QR encode");
            // Verify finder pattern centers are dark
            assert!(qr.is_dark(3, 3));
            assert!(qr.is_dark(qr.width() - 4, 3));
            assert!(qr.is_dark(3, qr.width() - 4));
            // Verify fixed dark module & vertical/horizontal timing patterns untouched
            assert!(qr.is_dark(8, qr.width() - 8));
            assert!(qr.is_dark(6, 8));
            assert!(qr.is_dark(8, 6));
            // Full mathematical decode + RS check
            let decoded = decode_byte_mode_from_matrix(&qr);
            assert_eq!(decoded, s.as_bytes());
        }
    }
}
