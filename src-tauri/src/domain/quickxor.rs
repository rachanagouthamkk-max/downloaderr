//! Microsoft's QuickXorHash, used by OneDrive (especially OneDrive for
//! Business / SharePoint) as the file content hash.
//!
//! The hash is a 160-bit circular buffer: byte `k` of the input is XORed in at
//! bit offset `(k * 11) mod 160`, and the input length (little-endian u64) is
//! XORed into the last 8 bytes. The result is base64-encoded by the API.

const WIDTH_BITS: u64 = 160;
const WIDTH_BYTES: usize = 20;
const SHIFT: u64 = 11;

#[derive(Clone)]
pub struct QuickXorHash {
    cells: [u8; WIDTH_BYTES],
    length: u64,
}

impl Default for QuickXorHash {
    fn default() -> Self {
        Self::new()
    }
}

impl QuickXorHash {
    pub fn new() -> Self {
        QuickXorHash {
            cells: [0u8; WIDTH_BYTES],
            length: 0,
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        let mut bit = (self.length % WIDTH_BITS) * SHIFT % WIDTH_BITS;
        for &b in data {
            let byte_idx = (bit / 8) as usize;
            let offset = (bit % 8) as u32;
            self.cells[byte_idx] ^= b << offset;
            if offset != 0 {
                self.cells[(byte_idx + 1) % WIDTH_BYTES] ^= b >> (8 - offset);
            }
            bit = (bit + SHIFT) % WIDTH_BITS;
        }
        self.length = self.length.wrapping_add(data.len() as u64);
    }

    pub fn finalize(&self) -> [u8; WIDTH_BYTES] {
        let mut out = self.cells;
        let len = self.length.to_le_bytes();
        for (i, b) in len.iter().enumerate() {
            out[WIDTH_BYTES - 8 + i] ^= *b;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Direct port of Microsoft's published C# reference implementation,
    /// used to cross-check the compact implementation above.
    struct Reference {
        data: [u64; 3],
        length_so_far: i64,
        shift_so_far: i32,
    }

    impl Reference {
        const BITS_IN_LAST_CELL: i32 = 32;
        const SHIFT: i32 = 11;
        const WIDTH_IN_BITS: i32 = 160;

        fn new() -> Self {
            Reference {
                data: [0; 3],
                length_so_far: 0,
                shift_so_far: 0,
            }
        }

        fn hash_core(&mut self, array: &[u8]) {
            let cb_size = array.len() as i32;
            let current_shift = self.shift_so_far;
            let mut vector_array_index = (current_shift / 64) as usize;
            let mut vector_offset = current_shift % 64;
            let iterations = cb_size.min(Self::WIDTH_IN_BITS);
            for i in 0..iterations {
                let is_last_cell = vector_array_index == self.data.len() - 1;
                let bits_in_vector_cell = if is_last_cell { Self::BITS_IN_LAST_CELL } else { 64 };
                if vector_offset <= bits_in_vector_cell - 8 {
                    let mut j = i;
                    while j < cb_size {
                        self.data[vector_array_index] ^= (array[j as usize] as u64) << vector_offset;
                        j += Self::WIDTH_IN_BITS;
                    }
                } else {
                    let index1 = vector_array_index;
                    let index2 = if is_last_cell { 0 } else { vector_array_index + 1 };
                    let low = (bits_in_vector_cell - vector_offset) as u32;
                    let mut xored: u8 = 0;
                    let mut j = i;
                    while j < cb_size {
                        xored ^= array[j as usize];
                        j += Self::WIDTH_IN_BITS;
                    }
                    self.data[index1] ^= (xored as u64) << vector_offset;
                    self.data[index2] ^= (xored as u64) >> low;
                }
                vector_offset += Self::SHIFT;
                while vector_offset >= bits_in_vector_cell {
                    vector_array_index = if is_last_cell { 0 } else { vector_array_index + 1 };
                    vector_offset -= bits_in_vector_cell;
                }
            }
            self.shift_so_far = (self.shift_so_far
                + Self::SHIFT * (cb_size % Self::WIDTH_IN_BITS))
                % Self::WIDTH_IN_BITS;
            self.length_so_far += cb_size as i64;
        }

        fn hash_final(&self) -> [u8; 20] {
            let mut rgb = [0u8; 20];
            rgb[0..8].copy_from_slice(&self.data[0].to_le_bytes());
            rgb[8..16].copy_from_slice(&self.data[1].to_le_bytes());
            rgb[16..20].copy_from_slice(&self.data[2].to_le_bytes()[0..4]);
            let len = self.length_so_far.to_le_bytes();
            for i in 0..8 {
                rgb[20 - 8 + i] ^= len[i];
            }
            rgb
        }
    }

    fn pseudo_random(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn empty_input_is_zero() {
        assert_eq!(QuickXorHash::new().finalize(), [0u8; 20]);
    }

    #[test]
    fn matches_reference_single_update() {
        for (n, seed) in [(1usize, 1u64), (7, 2), (159, 3), (160, 4), (161, 5), (1000, 6), (65_537, 7)] {
            let data = pseudo_random(n, seed);
            let mut ours = QuickXorHash::new();
            ours.update(&data);
            let mut reference = Reference::new();
            reference.hash_core(&data);
            assert_eq!(ours.finalize(), reference.hash_final(), "n={n}");
        }
    }

    #[test]
    fn chunked_updates_match_single_update() {
        let data = pseudo_random(10_000, 99);
        let mut whole = QuickXorHash::new();
        whole.update(&data);
        let mut parts = QuickXorHash::new();
        let mut reference = Reference::new();
        for chunk in data.chunks(333) {
            parts.update(chunk);
            reference.hash_core(chunk);
        }
        assert_eq!(whole.finalize(), parts.finalize());
        assert_eq!(parts.finalize(), reference.hash_final());
    }
}
