use gridcraft_vector::{MetafileDiagnostics, MetafileError, MetafileFormat, RenderLimits, parse};

use crate::support::{NEG_CLIPPATH_OR, NEG_TEXT, VECTOR_SIMPLE, emf_with_unknown_record, minimal_emf, minimal_wmf};

#[test]
fn parses_a_valid_emf_without_diagnostics() {
    let picture = parse(VECTOR_SIMPLE, &RenderLimits::default()).expect("valid EMF");
    assert_eq!(picture.format(), MetafileFormat::Emf);
    assert!(picture.frame_size().is_some());
    assert!(picture.item_count() > 0);
    assert_eq!(picture.diagnostics(), MetafileDiagnostics::default());
    assert_eq!(picture.ensure_complete(), Ok(()));
}

#[test]
fn parses_placeable_and_standard_wmf() {
    let placeable = parse(&minimal_wmf(true), &RenderLimits::default()).expect("placeable WMF");
    assert_eq!(placeable.format(), MetafileFormat::WmfPlaceable);
    assert!(placeable.frame_size().is_some());
    assert_eq!(placeable.ensure_complete(), Ok(()));

    let standard = parse(&minimal_wmf(false), &RenderLimits::default()).expect("standard WMF");
    assert_eq!(standard.format(), MetafileFormat::WmfStandard);
    assert_eq!(standard.ensure_complete(), Ok(()));
}

#[test]
fn malformed_and_truncated_inputs_are_errors() {
    assert_eq!(parse(&[], &RenderLimits::default()).unwrap_err(), MetafileError::UnsupportedFormat);
    assert_eq!(parse(b"\x89PNG\r\n\x1a\n", &RenderLimits::default()).unwrap_err(), MetafileError::UnsupportedFormat);
    let emf = minimal_emf();
    assert_eq!(parse(&emf[..20], &RenderLimits::default()).unwrap_err(), MetafileError::UnsupportedFormat);
    assert!(matches!(parse(&emf[..112], &RenderLimits::default()), Err(MetafileError::Malformed(_))));
}

#[test]
fn diagnostics_are_preserved_and_strict_mode_refuses_them() {
    let picture = parse(NEG_CLIPPATH_OR, &RenderLimits::default()).expect("well-formed EMF");
    assert_eq!(picture.diagnostics().ignored_clips, 1);
    assert!(!picture.diagnostics().is_complete());
    assert!(matches!(picture.ensure_complete(), Err(MetafileError::Incomplete(d, _)) if d.ignored_clips == 1));
}

#[test]
fn unknown_records_are_reported_not_hidden() {
    let picture = parse(&emf_with_unknown_record(), &RenderLimits::default()).expect("well-formed EMF");
    assert!(picture.diagnostics().skipped_records >= 1);
    assert!(picture.ensure_complete().is_err());
}

#[test]
fn text_parses_even_though_rendering_it_is_not_implemented() {
    let picture = parse(NEG_TEXT, &RenderLimits::default()).expect("well-formed EMF");
    assert!(picture.item_count() > 0);
    assert_eq!(picture.ensure_complete(), Ok(()), "parse completeness says nothing about renderability");
}
