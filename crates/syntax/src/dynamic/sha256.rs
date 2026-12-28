//! Pure-Rust SHA-256 helper for checking pinned dynamic grammar files.
//! Uses zero extra crates.

#[cfg(test)]
use std::path::Path;
use std::{
    fmt::Write as _,
    fs::File,
    io::{Read as _, Result as IoResult, Write as _},
};

#[cfg(test)]
use kiban_core::error::KibanError;

const INITIAL_STATE: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const ROUND_CONSTANTS: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_bytes: u64,
}

impl Sha256 {
    const fn new() -> Self {
        Self {
            state: INITIAL_STATE,
            buffer: [0u8; 64],
            buffer_len: 0,
            total_bytes: 0,
        }
    }

    fn update(&mut self, mut input: &[u8]) {
        self.total_bytes = self
            .total_bytes
            .wrapping_add(u64::try_from(input.len()).unwrap_or(u64::MAX));

        if self.buffer_len > 0 {
            let take = (64 - self.buffer_len).min(input.len());
            if let (Some(dst), Some(src)) = (
                self.buffer.get_mut(self.buffer_len..self.buffer_len + take),
                input.get(..take),
            ) {
                dst.copy_from_slice(src);
            }
            self.buffer_len += take;
            input = input.get(take..).unwrap_or(&[]);
            if self.buffer_len == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffer_len = 0;
            }
        }

        let (chunks, rem) = input.as_chunks::<64>();
        for block in chunks {
            self.compress(block);
        }

        if !rem.is_empty() {
            if let Some(dst) = self.buffer.get_mut(..rem.len()) {
                dst.copy_from_slice(rem);
            }
            self.buffer_len = rem.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let total_bits = self.total_bytes.wrapping_mul(8);
        if let Some(slot) = self.buffer.get_mut(self.buffer_len) {
            *slot = 0x80;
        }
        self.buffer_len += 1;

        if self.buffer_len > 56 {
            if let Some(tail) = self.buffer.get_mut(self.buffer_len..) {
                tail.fill(0);
            }
            let block = self.buffer;
            self.compress(&block);
            self.buffer.fill(0);
            self.buffer_len = 0;
        } else if let Some(mid) = self.buffer.get_mut(self.buffer_len..56) {
            mid.fill(0);
        }

        if let Some(len_slot) = self.buffer.get_mut(56..64) {
            len_slot.copy_from_slice(&total_bits.to_be_bytes());
        }
        let final_block = self.buffer;
        self.compress(&final_block);

        let mut digest = [0u8; 32];
        let (slots, _) = digest.as_chunks_mut::<4>();
        for (word, slot) in self.state.iter().zip(slots.iter_mut()) {
            *slot = word.to_be_bytes();
        }
        digest
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut schedule = [0u32; 64];
        let (words, _) = block.as_chunks::<4>();
        for (slot, bytes) in schedule.iter_mut().zip(words.iter()) {
            *slot = u32::from_be_bytes(*bytes);
        }
        for idx in 16..64 {
            let (Some(&w15), Some(&w2), Some(&w16), Some(&w7)) = (
                schedule.get(idx - 15),
                schedule.get(idx - 2),
                schedule.get(idx - 16),
                schedule.get(idx - 7),
            ) else {
                continue;
            };
            let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
            let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
            if let Some(target) = schedule.get_mut(idx) {
                *target = w16.wrapping_add(s0).wrapping_add(w7).wrapping_add(s1);
            }
        }

        let [
            mut h0,
            mut h1,
            mut h2,
            mut h3,
            mut h4,
            mut h5,
            mut h6,
            mut h7,
        ] = self.state;
        for (&round_k, &word) in ROUND_CONSTANTS.iter().zip(schedule.iter()) {
            let s1 = h4.rotate_right(6) ^ h4.rotate_right(11) ^ h4.rotate_right(25);
            let ch = (h4 & h5) ^ ((!h4) & h6);
            let temp1 = h7
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(round_k)
                .wrapping_add(word);
            let s0 = h0.rotate_right(2) ^ h0.rotate_right(13) ^ h0.rotate_right(22);
            let maj = (h0 & h1) ^ (h0 & h2) ^ (h1 & h2);
            let temp2 = s0.wrapping_add(maj);

            h7 = h6;
            h6 = h5;
            h5 = h4;
            h4 = h3.wrapping_add(temp1);
            h3 = h2;
            h2 = h1;
            h1 = h0;
            h0 = temp1.wrapping_add(temp2);
        }

        for (slot, delta) in self.state.iter_mut().zip([h0, h1, h2, h3, h4, h5, h6, h7]) {
            *slot = slot.wrapping_add(delta);
        }
    }
}

/// Computes the SHA-256 digest of an in-memory byte slice.
#[cfg(test)]
#[must_use]
pub(crate) fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize()
}

/// Copies `src` into `dst` in 8 KiB chunks while computing the lowercase hex
/// SHA-256 digest of the exact bytes written.
pub(crate) fn copy_and_hash_hex(src: &mut File, dst: &mut File) -> IoResult<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let count = src.read(&mut buf)?;
        if count == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..count) {
            hasher.update(chunk);
            dst.write_all(chunk)?;
        }
    }
    dst.flush()?;
    Ok(format_hex(&hasher.finalize()))
}

/// Streams a file from disk in 8 KiB chunks and returns its lowercase hex
/// SHA-256 digest.
#[cfg(test)]
pub(crate) fn sha256_file_hex(path: &Path) -> Result<String, KibanError> {
    let mut file = File::open(path).map_err(|err| KibanError::io(path, err))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let count = file
            .read(&mut buf)
            .map_err(|err| KibanError::io(path, err))?;
        if count == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..count) {
            hasher.update(chunk);
        }
    }
    Ok(format_hex(&hasher.finalize()))
}

/// Encodes a 32-byte digest as a 64-character lowercase hexadecimal string.
#[must_use]
pub(crate) fn format_hex(digest: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}
