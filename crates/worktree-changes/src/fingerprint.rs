//! The GUI's content fingerprint: 64-bit FNV-1a over UTF-16 code units, as
//! `crates/gui/src/utils/fnv1a64.ts` computes it, so a hash made here
//! re-anchors on the GUI's walk steps. A local identity, not a security
//! boundary.

const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME: u64 = 0x0100_0000_01b3;

/// `text`'s digest as 16 lowercase hex digits.
pub fn fnv1a64(text: &str) -> String {
    let hash = text.encode_utf16().fold(OFFSET, |hash, unit| {
        (hash ^ u64::from(unit)).wrapping_mul(PRIME)
    });

    format!("{hash:016x}")
}

#[cfg(test)]
mod tests;
