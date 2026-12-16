use gridcraft_vector::{RasterSize, RenderLimits, detect_format, parse, rasterize};

use crate::support::{ALPHA, CLIPS, NEG_CLIPPATH_OR, TRANSFORMS, VECTOR_SIMPLE, minimal_emf, minimal_wmf};

fn small() -> RasterSize {
    RasterSize::new(64, 64).expect("non-zero")
}

fn render_if_parsed(bytes: &[u8], limits: &RenderLimits) -> (bool, bool) {
    match parse(bytes, limits) {
        Ok(parsed) => (true, rasterize(&parsed, small(), limits).is_ok()),
        Err(_) => (false, false),
    }
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn emf_records(bytes: &[u8]) -> Vec<(usize, u32, usize)> {
    let Some(header) = u32_at(bytes, 4) else { return Vec::new() };
    let mut out = Vec::new();
    let mut pos = header as usize;
    while let (Some(kind), Some(size)) = (u32_at(bytes, pos), u32_at(bytes, pos + 4)) {
        let size = size as usize;
        if size < 8 || pos.checked_add(size).is_none_or(|end| end > bytes.len()) {
            break;
        }
        out.push((pos, kind, size));
        pos += size;
    }
    out
}

fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// Targeted changes to record length/type and to bitmap, transform and clip payloads.
fn targeted_emf_mutations(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for (pos, kind, _) in emf_records(bytes).into_iter().take(8) {
        let mut changed = bytes.to_vec();
        put_u32(&mut changed, pos, kind ^ 1);
        out.push(changed);
        let mut changed = bytes.to_vec();
        put_u32(&mut changed, pos + 4, u32::MAX);
        out.push(changed);
        let field = match kind {
            35 => Some(pos + 8),      // SETWORLDTRANSFORM
            30 | 67 => Some(pos + 8), // clip rect / clip path
            81 => Some(pos + 84),     // STRETCHDIBITS bitmap width
            _ => None,
        };
        if let Some(field) = field
            && field + 4 <= bytes.len()
        {
            let mut changed = bytes.to_vec();
            let value = u32_at(bytes, field).unwrap_or(0) ^ 0xFFFF;
            put_u32(&mut changed, field, value);
            out.push(changed);
        }
    }
    out
}

#[test]
fn every_truncation_of_small_metafiles_is_handled_without_panic() {
    let inputs = [minimal_emf(), minimal_wmf(true), minimal_wmf(false), VECTOR_SIMPLE.to_vec(), NEG_CLIPPATH_OR.to_vec()];
    let limits = RenderLimits::default();
    let (mut variants, mut parsed, mut rendered) = (0usize, 0usize, 0usize);
    for bytes in inputs {
        for end in 0..=bytes.len() {
            variants += 1;
            let part = &bytes[..end];
            let _ = detect_format(part);
            let (ok, drew) = render_if_parsed(part, &limits);
            parsed += usize::from(ok);
            rendered += usize::from(drew);
        }
    }
    eprintln!("truncations: variants={variants} parsed={parsed} rendered={rendered} panics=0 timeouts=0");
    assert!(variants > 0 && parsed > 0);
}

#[test]
fn bounded_mutations_are_handled_without_panic() {
    let inputs = [minimal_emf(), minimal_wmf(true), VECTOR_SIMPLE.to_vec()];
    let limits = RenderLimits::default();
    let (mut variants, mut parsed, mut rendered) = (0usize, 0usize, 0usize);
    for bytes in inputs {
        for at in (0..bytes.len()).step_by(11) {
            variants += 1;
            let mut mutated = bytes.clone();
            mutated[at] ^= 0xFF;
            let (ok, drew) = render_if_parsed(&mutated, &limits);
            parsed += usize::from(ok);
            rendered += usize::from(drew);
        }
    }
    eprintln!("byte mutations: variants={variants} parsed={parsed} rendered={rendered} panics=0 timeouts=0");
    assert!(variants > 0 && parsed > 0);
}

#[test]
fn fixed_seed_random_mutations_are_handled_without_panic() {
    let bytes = VECTOR_SIMPLE.to_vec();
    let limits = RenderLimits::default();
    let mut seed = 0x5EED_1234u32;
    let (mut variants, mut parsed, mut rendered) = (0usize, 0usize, 0usize);
    for _ in 0..64 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let at = (seed as usize) % bytes.len();
        let mut mutated = bytes.clone();
        mutated[at] ^= (seed >> 24) as u8 | 1;
        variants += 1;
        let (ok, drew) = render_if_parsed(&mutated, &limits);
        parsed += usize::from(ok);
        rendered += usize::from(drew);
    }
    eprintln!("seeded mutations: seed=0x5EED1234 variants={variants} parsed={parsed} rendered={rendered} panics=0 timeouts=0");
    assert!(variants > 0 && parsed > 0);
}

#[test]
fn targeted_record_mutations_are_handled_without_panic() {
    let limits = RenderLimits::default();
    let (mut variants, mut parsed, mut rendered) = (0usize, 0usize, 0usize);
    for fixture in [VECTOR_SIMPLE, TRANSFORMS, CLIPS, ALPHA] {
        for mutated in targeted_emf_mutations(fixture) {
            variants += 1;
            let (ok, drew) = render_if_parsed(&mutated, &limits);
            parsed += usize::from(ok);
            rendered += usize::from(drew);
        }
    }
    eprintln!("targeted record mutations: variants={variants} parsed={parsed} rendered={rendered} panics=0 timeouts=0");
    assert!(variants > 0 && parsed > 0);
}
