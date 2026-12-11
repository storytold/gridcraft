//! Raw Snappy block decoding, in internal code rather than a new dependency:
//! AGENTS.md rule 26 needs a licence review before a crate is added, and the
//! decoder the `.numbers` framing needs is a few dozen lines.
//!
//! The behaviour this implements is what the specification records for an IWA
//! chunk (FINDINGS §0, §5): a block starts with a varint holding the
//! decompressed length, then a run of elements. An element's low two tag bits
//! pick a literal (`00`: the length minus one in the top six bits, or one to
//! four little-endian extra length bytes when those six bits read 60 to 63) or
//! a copy back into the output at a 1-, 2- or 4-byte little-endian offset.
//! Every chunk decompresses to at most 65,536 bytes, which bounds the work a
//! hostile block can ask for.

use crate::error::FormatError;

/// The decompressed ceiling for one IWA chunk (the specification's proven
/// maximum: "Chunk payload decompresses to at most 65,536 bytes").
pub(crate) const MAX_CHUNK: usize = 65_536;

/// Decodes one raw Snappy block. `base` is the block's offset in the part,
/// used only to report where a bad block sits.
pub(crate) fn decode(block: &[u8], base: usize) -> Result<Vec<u8>, FormatError> {
    let bad = |detail: String| FormatError::Snappy { offset: base, detail };
    let mut pos = 0usize;
    // The declared decompressed length: a varint. Cap it early, so a huge
    // declaration never reaches a `Vec` allocation.
    let declared = read_varint(block, &mut pos).ok_or_else(|| bad("missing length varint".to_string()))?;
    if declared > MAX_CHUNK {
        return Err(bad(format!("declares {declared} bytes, past the {MAX_CHUNK}-byte chunk maximum")));
    }
    let mut out: Vec<u8> = Vec::new();
    while pos < block.len() {
        let tag = block[pos];
        pos += 1;
        // An element is a literal when the two low tag bits are clear, a copy
        // otherwise.
        if tag & 0x03 == 0 {
            // Literal: copy the next `len` input bytes verbatim.
            let high = tag >> 2;
            let len = if high < 60 {
                usize::from(high) + 1
            } else {
                let extra = usize::from(high) - 59;
                if pos + extra > block.len() {
                    return Err(bad("literal length bytes run off the block".to_string()));
                }
                let mut v = 0usize;
                for i in 0..extra {
                    v |= usize::from(block[pos + i]) << (8 * i);
                }
                pos += extra;
                v.checked_add(1).ok_or_else(|| bad("literal length overflows".to_string()))?
            };
            let end = pos.checked_add(len).ok_or_else(|| bad("literal length overflows".to_string()))?;
            if end > block.len() {
                return Err(bad("literal runs off the block".to_string()));
            }
            if out.len() + len > declared {
                return Err(bad(format!("literal of {len} bytes passes the declared length {declared}")));
            }
            out.extend_from_slice(&block[pos..end]);
            pos = end;
        } else {
            // Copy: repeat the `len` bytes ending `offset` back in the output.
            let (len, offset) = match tag & 0x03 {
                1 => {
                    if pos >= block.len() {
                        return Err(bad("1-byte copy offset runs off the block".to_string()));
                    }
                    let offset = (usize::from(tag >> 5) << 8) | usize::from(block[pos]);
                    pos += 1;
                    (4 + usize::from((tag >> 2) & 0x07), offset)
                }
                2 => {
                    if pos + 2 > block.len() {
                        return Err(bad("2-byte copy offset runs off the block".to_string()));
                    }
                    let offset = usize::from(u16::from_le_bytes([block[pos], block[pos + 1]]));
                    pos += 2;
                    (usize::from(tag >> 2) + 1, offset)
                }
                _ => {
                    if pos + 4 > block.len() {
                        return Err(bad("4-byte copy offset runs off the block".to_string()));
                    }
                    let offset = u32::from_le_bytes([block[pos], block[pos + 1], block[pos + 2], block[pos + 3]]) as usize;
                    pos += 4;
                    (usize::from(tag >> 2) + 1, offset)
                }
            };
            if offset == 0 || offset > out.len() {
                return Err(bad(format!("copy offset {offset} reaches before the output")));
            }
            if len == 0 || out.len() + len > declared {
                return Err(bad(format!("copy of {len} bytes passes the declared length {declared}")));
            }
            // Overlapping copies are how a run is stretched: start at the
            // window and read bytes the loop itself has just appended.
            let base = out.len() - offset;
            for i in 0..len {
                let b = out[base + i];
                out.push(b);
            }
        }
    }
    if out.len() != declared {
        return Err(bad(format!("block produced {} bytes, declared {declared}", out.len())));
    }
    Ok(out)
}

/// Reads a varint, or `None` when it is missing or wider than a `u64`. The
/// guard runs before the shift: a tenth payload group lands at shift 63,
/// where only one bit fits, and shifting first would read the over-long
/// encoding `80 ×9 02` as zero — an empty, silently valid block.
fn read_varint(data: &[u8], pos: &mut usize) -> Option<usize> {
    let mut value: u64 = 0;
    let mut shift = 0u32;
    loop {
        let byte = *data.get(*pos)?;
        *pos += 1;
        let payload = u64::from(byte & 0x7f);
        if shift >= 64 || (shift == 63 && payload > 1) {
            return None;
        }
        value |= payload << shift;
        if byte & 0x80 == 0 {
            break;
        }
        shift = shift.checked_add(7)?;
    }
    usize::try_from(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A literal-only block, the shape the specification's own writer emits
    /// (FINDINGS §5: "tag `len-1 << 2`").
    fn literal_block(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut n = data.len();
        loop {
            let b = (n & 0x7f) as u8;
            n >>= 7;
            out.push(if n == 0 { b } else { b | 0x80 });
            if n == 0 {
                break;
            }
        }
        // One literal covering the whole payload: valid only up to 60 bytes,
        // which is all the tests need.
        assert!(data.len() <= 60);
        out.push(((((data.len() - 1) as u32) << 2) & 0xff) as u8);
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn literal_only_round_trips() {
        let block = literal_block(b"hello numbers");
        assert_eq!(decode(&block, 0).ok().as_deref(), Some(&b"hello numbers"[..]));
    }

    #[test]
    fn copy_repeats_the_recent_window() {
        // Declared length 8: literal "ab" then a 1-byte-offset copy of 6 bytes
        // at offset 2, which must stretch "ab" to "abababab".
        let mut block = vec![0x08];
        block.push(1 << 2); // literal of 2 bytes.
        block.extend_from_slice(b"ab");
        block.push(0x01 | (2 << 2)); // 1-byte-offset copy, length 4 + 2 = 6.
        block.push(0x02); // offset 2.
        assert_eq!(decode(&block, 0).ok().as_deref(), Some(&b"abababab"[..]));
    }

    #[test]
    fn a_declared_length_past_the_chunk_maximum_is_refused() {
        // `80 80 05` declares 81,920 bytes, past the 65,536 ceiling. (Note
        // `ff ff 03` declares 65,535, under the ceiling: that one fails on
        // its produced length, not the cap, and is tested there.)
        let err = decode(&[0x80, 0x80, 0x05], 0).err();
        assert!(err.as_ref().is_some_and(|e| e.to_string().contains("past the 65536-byte chunk maximum")), "{err:?}");
    }

    #[test]
    fn a_literal_past_the_declared_length_is_refused() {
        // Declared 1 byte, a literal tag claiming 3 bytes past it.
        let err = decode(&[0x01, 2 << 2, b'a', b'b', b'c'], 0).err();
        assert!(err.as_ref().is_some_and(|e| e.to_string().contains("passes the declared length")), "{err:?}");
    }

    #[test]
    fn a_copy_reaching_before_the_output_is_refused() {
        // Declared 4, a literal-free copy with offset 9 from empty output.
        let err = decode(&[0x04, 0x01 | (1 << 2), 0x09, 0x00], 0).err();
        assert!(err.as_ref().is_some_and(|e| e.to_string().contains("before the output")), "{err:?}");
    }

    #[test]
    fn a_produced_length_that_disagrees_with_the_declaration_is_refused() {
        // Declared 65,535 — under the cap — but the block ends: produced 0.
        let err = decode(&[0xff, 0xff, 0x03], 0).err();
        assert!(err.as_ref().is_some_and(|e| e.to_string().contains("declared")), "{err:?}");
    }

    #[test]
    fn a_wide_varint_cannot_declare_an_empty_block() {
        // `80 ×9 02`: ten varint bytes whose tenth payload group lands at
        // shift 63. Read before the shift, that is zero — a silently valid
        // empty block; the reader must refuse it as a bad length.
        let mut block = vec![0x80u8; 9];
        block.push(0x02);
        let err = decode(&block, 0).err();
        assert!(err.as_ref().is_some_and(|e| e.to_string().contains("length varint")), "{err:?}");
    }

    #[test]
    fn an_empty_block_is_refused() {
        assert!(decode(&[], 0).is_err());
    }
}
