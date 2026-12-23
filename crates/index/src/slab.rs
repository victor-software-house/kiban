//! Six-layer search slab for fast in-memory file skips.
//!
//! Each file stores six small layers:
//! 1. Hump letters and hump pairs.
//! 2. Fixed 256-bit hump Bloom filter.
//! 3. Sparse hash-valley n-grams.
//! 4. Container hump letters.
//! 5. 64-bit symbol length bitset.
//! 6. 184-byte (`[u64; 23]`) fuzzy bigram bitset.

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

const BLOOM_BITS: usize = 256;
const UKKONEN_WORDS: usize = 23;
const UKKONEN_BITS: usize = UKKONEN_WORDS * 64;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Tunable n-gram bounds for [`SearchSlab`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlabConfig {
    /// Minimum hash-valley n-gram length (default `3`).
    pub min_ngram_len: usize,
    /// Maximum query n-gram length (default `16`).
    pub max_query_ngram_len: usize,
}

impl Default for SlabConfig {
    fn default() -> Self {
        Self {
            min_ngram_len: 3,
            max_query_ngram_len: 16,
        }
    }
}

/// Six-layer search slab stored for one indexed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSlab {
    /// Sorted unique ASCII hump letters from symbols.
    pub hump_initials: Vec<u8>,
    /// Sorted unique adjacent hump pairs as `(a << 8) | b`.
    pub hump_pairs: Vec<u16>,
    /// 256-bit Bloom filter for hump prefixes.
    pub hump_bloom: [u64; 4],
    /// Sorted unique 64-bit hashes of valley n-grams.
    pub valley_ngrams: Vec<u64>,
    /// Sorted unique ASCII hump letters from parent containers.
    pub container_humps: Vec<u8>,
    /// 64-bit mask where bit `len.min(63)` marks a symbol length.
    pub length_bitset: u64,
    /// 184-byte bigram bitset for typo-safe filtering.
    pub ukkonen_bigrams: [u64; UKKONEN_WORDS],
}

impl Default for SearchSlab {
    fn default() -> Self {
        Self {
            hump_initials: Vec::new(),
            hump_pairs: Vec::new(),
            hump_bloom: [0; 4],
            valley_ngrams: Vec::new(),
            container_humps: Vec::new(),
            length_bitset: 0,
            ukkonen_bigrams: [0; UKKONEN_WORDS],
        }
    }
}

impl SearchSlab {
    /// Builds a six-layer search slab from declared symbol and container names.
    #[must_use]
    pub fn build<'a, I, C>(symbols: I, containers: C, config: SlabConfig) -> Self
    where
        I: IntoIterator<Item = &'a str>,
        C: IntoIterator<Item = &'a str>,
    {
        let mut slab = Self::default();
        for name in symbols {
            if name.is_empty() {
                continue;
            }
            let len_bit = name.len().min(63);
            slab.length_bitset |= 1u64 << len_bit;

            let humps = extract_humps(name);
            for &ch in &humps {
                slab.hump_initials.push(ch);
            }
            for pair in humps.windows(2) {
                if let [first, second] = pair {
                    slab.hump_pairs
                        .push((u16::from(*first) << 8) | u16::from(*second));
                }
            }
            insert_hump_prefixes(&mut slab.hump_bloom, &humps);
            collect_valley_ngrams(name, config, &mut slab.valley_ngrams);
            insert_ukkonen_bigrams(&mut slab.ukkonen_bigrams, name);
        }

        for container in containers {
            for ch in extract_humps(container) {
                slab.container_humps.push(ch);
            }
        }

        slab.hump_initials.sort_unstable();
        slab.hump_initials.dedup();
        slab.hump_pairs.sort_unstable();
        slab.hump_pairs.dedup();
        slab.valley_ngrams.sort_unstable();
        slab.valley_ngrams.dedup();
        slab.container_humps.sort_unstable();
        slab.container_humps.dedup();
        slab
    }

    /// Returns `true` when this slab could contain an exact symbol named
    /// `query`.
    #[must_use]
    pub fn may_match_exact(&self, query: &str, config: SlabConfig) -> bool {
        if query.is_empty() {
            return true;
        }
        let len_bit = query.len().min(63);
        if (self.length_bitset & (1u64 << len_bit)) == 0 {
            return false;
        }
        self.may_match_camel(query) && self.may_match_substring(query, config)
    }

    /// Returns `true` when this slab could contain a CamelCase or snake-case
    /// match for `query`.
    #[must_use]
    pub fn may_match_camel(&self, query: &str) -> bool {
        let humps = extract_humps(query);
        if humps.is_empty() {
            return true;
        }
        for &ch in &humps {
            if self.hump_initials.binary_search(&ch).is_err() {
                return false;
            }
        }
        for pair in humps.windows(2) {
            if let [first, second] = pair {
                let packed = (u16::from(*first) << 8) | u16::from(*second);
                if self.hump_pairs.binary_search(&packed).is_err() {
                    return false;
                }
            }
        }
        if humps.len() >= 2 {
            let prefix_len = humps.len().min(6);
            if let Some(prefix) = humps.get(..prefix_len)
                && !bloom_contains(&self.hump_bloom, prefix)
            {
                return false;
            }
        }
        true
    }

    /// Returns `true` when every hash-valley sparse n-gram of `query` appears
    /// in this slab.
    #[must_use]
    pub fn may_match_substring(&self, query: &str, config: SlabConfig) -> bool {
        let min_len = config.min_ngram_len.max(2);
        let lower = query.to_ascii_lowercase();
        let bytes = lower.as_bytes();
        if bytes.len() < min_len {
            return self.may_match_fuzzy(query, 0);
        }
        let mut needed = Vec::new();
        collect_valley_ngrams(&lower, config, &mut needed);
        needed
            .iter()
            .all(|hash| self.valley_ngrams.binary_search(hash).is_ok())
    }

    /// Returns `true` when the Ukkonen bigram bitset keeps this file as a
    /// candidate within `max_edits` single-character edits or transpositions.
    #[must_use]
    pub fn may_match_fuzzy(&self, query: &str, max_edits: usize) -> bool {
        let lower: Vec<u8> = query
            .bytes()
            .filter(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .map(|b| b.to_ascii_lowercase())
            .collect();
        if lower.len() < 2 {
            return true;
        }
        let total = lower.len() - 1;
        // One character edit or transposition affects at most 3 adjacent
        // bigrams.
        let allowed_misses = max_edits.saturating_mul(3);
        let mut misses = 0usize;
        for pair in lower.windows(2) {
            if let [a, b] = pair {
                let bit = ukkonen_bit(*a, *b);
                if !bitset_contains(&self.ukkonen_bigrams, bit) {
                    misses += 1;
                    if misses > allowed_misses {
                        return false;
                    }
                }
            }
        }
        total >= misses
    }

    /// Returns `true` when `container` hump initials appear in this file.
    #[must_use]
    pub fn may_match_container(&self, container: &str) -> bool {
        extract_humps(container)
            .iter()
            .all(|ch| self.container_humps.binary_search(ch).is_ok())
    }
}

fn extract_humps(ident: &str) -> Vec<u8> {
    let bytes = ident.as_bytes();
    let mut humps = Vec::new();
    let mut prev_sep = true;
    let mut prev_lower = false;

    for &byte in bytes {
        if !byte.is_ascii_alphanumeric() {
            prev_sep = true;
            prev_lower = false;
            continue;
        }
        let is_upper = byte.is_ascii_uppercase();
        if prev_sep || (is_upper && prev_lower) {
            humps.push(byte.to_ascii_lowercase());
        }
        prev_sep = false;
        prev_lower = byte.is_ascii_lowercase() || byte.is_ascii_digit();
    }
    humps
}

fn insert_hump_prefixes(bloom: &mut [u64; 4], humps: &[u8]) {
    let limit = humps.len().min(6);
    for end in 2..=limit {
        if let Some(prefix) = humps.get(..end) {
            bloom_insert(bloom, prefix);
        }
    }
}

fn bloom_insert(bloom: &mut [u64; 4], bytes: &[u8]) {
    let h1 = fnv1a_64(bytes);
    let h2 = h1.rotate_left(29).wrapping_mul(FNV_PRIME);
    for raw in [h1, h2] {
        let bit = usize::try_from(raw % u64::try_from(BLOOM_BITS).unwrap_or(256)).unwrap_or(0);
        if let Some(word) = bloom.get_mut(bit / 64) {
            *word |= 1u64 << (bit % 64);
        }
    }
}

fn bloom_contains(bloom: &[u64; 4], bytes: &[u8]) -> bool {
    let h1 = fnv1a_64(bytes);
    let h2 = h1.rotate_left(29).wrapping_mul(FNV_PRIME);
    for raw in [h1, h2] {
        let bit = usize::try_from(raw % u64::try_from(BLOOM_BITS).unwrap_or(256)).unwrap_or(0);
        let Some(&word) = bloom.get(bit / 64) else {
            return false;
        };
        if (word & (1u64 << (bit % 64))) == 0 {
            return false;
        }
    }
    true
}

/// Extracts valley n-grams with a monotonic stack.
/// Every substring of length `>= min_ngram_len` hits at least one stored gram.
fn collect_valley_ngrams(text: &str, config: SlabConfig, out: &mut Vec<u64>) {
    let min_len = config.min_ngram_len.max(2);
    let max_len = config.max_query_ngram_len.max(min_len);
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    if bytes.len() < min_len {
        return;
    }

    let count = bytes.len() - min_len + 1;
    let mut gram_hashes: Vec<u64> = Vec::with_capacity(count);
    for idx in 0..count {
        if let Some(gram) = bytes.get(idx..idx + min_len) {
            let h = fnv1a_64(gram);
            gram_hashes.push(h);
            out.push(h);
        }
    }

    // Find strict interior hash valleys via monotonic comparisons.
    // Any interior valley pair (v_a, v_b) is invariant across substrings that
    // contain [v_a - 1 .. v_b + 1], giving longer selective grams with zero
    // false negatives.
    let mut valleys: Vec<usize> = Vec::new();
    for idx in 1..count.saturating_sub(1) {
        let prev = gram_hashes.get(idx - 1).copied().unwrap_or(u64::MAX);
        let cur = gram_hashes.get(idx).copied().unwrap_or(u64::MAX);
        let next = gram_hashes.get(idx + 1).copied().unwrap_or(u64::MAX);
        if cur <= prev && cur < next {
            while let Some(&last_v) = valleys.last() {
                if gram_hashes.get(last_v).copied().unwrap_or(u64::MAX) > cur {
                    let span_end = idx + min_len;
                    if span_end - last_v <= max_len
                        && let Some(span) = bytes.get(last_v..span_end)
                    {
                        out.push(fnv1a_64(span));
                    }
                    let _ = valleys.pop();
                } else {
                    break;
                }
            }
            if let Some(&last_v) = valleys.last() {
                let span_end = idx + min_len;
                if span_end - last_v <= max_len
                    && let Some(span) = bytes.get(last_v..span_end)
                {
                    out.push(fnv1a_64(span));
                }
            }
            valleys.push(idx);
        }
    }
}

fn insert_ukkonen_bigrams(bits: &mut [u64; UKKONEN_WORDS], text: &str) {
    let lower: Vec<u8> = text
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .map(|b| b.to_ascii_lowercase())
        .collect();
    for pair in lower.windows(2) {
        if let [a, b] = pair {
            let bit = ukkonen_bit(*a, *b);
            if let Some(word) = bits.get_mut(bit / 64) {
                *word |= 1u64 << (bit % 64);
            }
        }
    }
}

fn bitset_contains(bits: &[u64; UKKONEN_WORDS], bit: usize) -> bool {
    bits.get(bit / 64)
        .is_some_and(|word| (word & (1u64 << (bit % 64))) != 0)
}

fn ukkonen_bit(a: u8, b: u8) -> usize {
    let idx_a = usize::from(char_bucket(a));
    let idx_b = usize::from(char_bucket(b));
    (idx_a * 37 + idx_b) % UKKONEN_BITS
}

const fn char_bucket(byte: u8) -> u8 {
    match byte {
        b'a'..=b'z' => byte - b'a',
        b'0'..=b'9' => 26 + (byte - b'0'),
        _ => 36,
    }
}

/// Computes a deterministic 64-bit FNV-1a hash for `bytes`.
#[must_use]
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}
