//! Page payload checks the decoder leaves out: how far a page really decompresses, and how many
//! values and bytes a delta-encoded page asks it to allocate.
use crate::limits::{Compact, MAX_DECODED};
use crate::{Result, invalid};
use parquet::{
    basic::{Compression, Encoding},
    column::page::Page,
    file::reader::FileReader,
};

/// Refuses a page that decompresses to another size than its header declares. The decoder reads
/// these codecs to their end and compares sizes afterwards, so a small page could fill memory
/// first. It bounds the other codecs' output itself.
pub(crate) fn decompressed_size(codec: Compression, input: &[u8], declared: usize) -> Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::io::Read;
        let mut reader: Box<dyn Read + '_> = match codec {
            Compression::GZIP(_) => Box::new(flate2::read::MultiGzDecoder::new(input)),
            Compression::BROTLI(_) => Box::new(brotli::Decompressor::new(input, 4096)),
            // This codec falls back to LZ4 frames when the page isn't in Hadoop's framing. An
            // unreadable frame leaves the decoder with its bounded attempts only.
            Compression::LZ4 => Box::new(lz4_flex::frame::FrameDecoder::new(input)),
            _ => return Ok(()),
        };
        let limit = (declared as u64).saturating_add(1);
        match std::io::copy(&mut reader.by_ref().take(limit), &mut std::io::sink()) {
            Ok(n) if n == declared as u64 => {}
            Err(_) if matches!(codec, Compression::LZ4) => {}
            Ok(_) => return Err(invalid("A Parquet page doesn't decompress to the size it declares")),
            Err(_) => return Err(invalid("Cannot decompress a damaged Parquet page")),
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (codec, input, declared);
    Ok(())
}

/// Checks the delta-encoded pages of `columns` (row group, column). Runs after
/// [`decompressed_size`] has passed every page, so reading them is bounded.
pub(crate) fn delta_pages(reader: &impl FileReader, columns: &[(usize, usize)]) -> Result<()> {
    let mut expanded = 0u64;
    for &(group, column) in columns {
        let group = reader.get_row_group(group)?;
        let chunk = group.metadata().column(column);
        let nullable = chunk.column_descr().max_def_level() > 0;
        // Many tiny pages could each claim a sheet's worth of values.
        let mut left = usize::try_from(chunk.num_values()).map_err(|_| invalid("Invalid flat Parquet column value count"))?;
        let mut pages = group.get_column_page_reader(column)?;
        while let Some(page) = pages.get_next_page()? {
            let count = page.num_values() as usize;
            let encoding = page.encoding();
            if !matches!(encoding, Encoding::DELTA_LENGTH_BYTE_ARRAY | Encoding::DELTA_BYTE_ARRAY) {
                continue;
            }
            left = left.checked_sub(count).ok_or_else(|| invalid("Parquet pages hold more values than their column declares"))?;
            let data: &[u8] = page.buffer();
            let levels = match &page {
                Page::DataPageV2 { def_levels_byte_len, rep_levels_byte_len, .. } => {
                    (*def_levels_byte_len as usize).saturating_add(*rep_levels_byte_len as usize)
                }
                Page::DataPage { def_level_encoding: Encoding::RLE, .. } if nullable => data
                    .first_chunk::<4>()
                    .map(|n| (u32::from_le_bytes(*n) as usize).saturating_add(4))
                    .ok_or_else(|| invalid("Truncated Parquet page levels"))?,
                // The old encoding packs each value's level in one bit.
                Page::DataPage { .. } if nullable => count.div_ceil(8),
                _ => 0,
            };
            let mut values = data.get(levels..).ok_or_else(|| invalid("Truncated Parquet page levels"))?;
            if encoding == Encoding::DELTA_BYTE_ARRAY {
                // Each value repeats a prefix of the one before it, in memory of its own.
                let (prefixes, end) = delta_lengths(values, count)?;
                expanded = expanded.saturating_add(prefixes);
                if expanded > MAX_DECODED as u64 {
                    return Err(invalid("Parquet data exceeds the 512 MiB decoded-data budget; select a smaller table first"));
                }
                values = values.get(end..).ok_or_else(|| invalid("Truncated Parquet delta page"))?;
            }
            let (bytes, end) = delta_lengths(values, count)?;
            if bytes > values.len().saturating_sub(end) as u64 {
                return Err(invalid("Parquet text lengths exceed their page"));
            }
        }
    }
    Ok(())
}

/// The sum of a `DELTA_BINARY_PACKED` list of at most `max` lengths, and where the list ends.
fn delta_lengths(data: &[u8], max: usize) -> Result<(u64, usize)> {
    let damaged = || invalid("Damaged Parquet delta page");
    let mut header = Compact::new(data);
    let (block, minis, count) = (header.length()?, header.length()?, header.length()?);
    if count > max {
        return Err(invalid("A Parquet delta page declares more values than the page holds"));
    }
    // The format's own rules: blocks of 128s, split in miniblocks of 32s.
    if block == 0 || !block.is_multiple_of(128) || minis == 0 || !block.is_multiple_of(minis) || !(block / minis).is_multiple_of(32) {
        return Err(damaged());
    }
    let per_mini = block / minis;
    // Lengths are 32-bit and their differences wrap.
    let mut last = header.integer()? as i32;
    let mut sum = 0u64;
    let mut left = count;
    if left > 0 {
        sum = u64::try_from(last).map_err(|_| damaged())?;
        left -= 1;
    }
    while left > 0 {
        let least = header.integer()? as i32;
        let widths = header.slice(minis)?;
        for &width in widths {
            if left == 0 {
                break;
            }
            let width = usize::from(width);
            if width > 32 {
                return Err(damaged());
            }
            let packed = header.slice((per_mini / 8).checked_mul(width).ok_or_else(damaged)?)?;
            for i in 0..per_mini.min(left) {
                let bit = i * width;
                let mut bits = 0u64;
                for (k, byte) in packed.iter().skip(bit / 8).take(5).enumerate() {
                    bits |= u64::from(*byte) << (8 * k);
                }
                let delta = (bits >> (bit % 8)) & ((1u64 << width) - 1);
                last = last.wrapping_add(least).wrapping_add(delta as u32 as i32);
                sum = sum.saturating_add(u64::try_from(last).map_err(|_| damaged())?);
            }
            left -= per_mini.min(left);
        }
    }
    Ok((sum, header.pos))
}
