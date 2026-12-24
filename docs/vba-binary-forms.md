# Experimental native UserForm import

> Current v63 integration: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 22. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Last reviewed: 2026-11-09. Last updated: 2026-11-20.

This revision reads a bounded binary MSForms subset, including Frame/MultiPage/Page,
from `vbaProject.bin` or an explicitly supplied CFB-backed `.frm`/`.frx` pair.
It does not implement full MSForms or every FRX resource/envelope format.
No code, artwork, fonts or sample files from Office or another implementation were used.
The decoder is written from Microsoft's public [MS-OFORMS, revision 9.1, 2025-08-19](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-oforms/9c79701a-8c3e-4429-a139-b60ac3a1d50a).
The committed binary fixtures are generated from the original Rust inputs in the
pinned `craft-vba/examples/support/native.rs` and `containers.rs` generators.
The [provenance manifest](../validation/v33/fixtures/provenance.json) records exact
source URLs, commit, generator hashes, arguments, fixture hashes and licence.

## Data path

1. `Project::form_designers` finds class modules with `/Name/f` and `/Name/o` streams or a
   `PROJECT` BaseClass declaration. No interpreter is created during this inspection.
2. `craft-vba::oforms` reads bounded versioned property records, masks, aligned scalars,
   compressed Unicode/UTF-16 strings, form fonts, site runs, site records and object records.
3. `macros/forms` returns supported descriptors and per-form rejection reasons. One rejected
   form does not prevent an unrelated standard macro from running.
4. `gridcraft-vba-bridge::Form::from_binary` validates the wire model before the engine publishes
   it. Names, scalar types, coordinates, list properties, duplicates and memory sizes are checked.
5. The engine registers supported forms with the existing UserForms object model. Show, Initialize,
   control events, cell edits, recalculation and undo use the same existing command paths.

The initializer advertises UserForms capability **version 5**. This is intentionally incompatible
with earlier prototype runtimes: both projects must be rebuilt from matching source patches.

| MS-OFORMS structure | Imported state |
|---|---|
| FormControl (§2.2.10), f stream | caption, displayed dimensions, enabled state, child inventory |
| FormSiteData and OleSiteConcrete | names, positions, visibility, object sizes and cached types |
| CommandButtonControl (§2.2.1) | caption, size, enabled state |
| LabelControl (§2.2.4) | caption, size, enabled state |
| MorphDataControl (§2.2.5) | TextBox, CheckBox, ComboBox and ListBox; value/caption/size/enabled |
| MorphData list properties and ColumnInfo | column count, bound/text column, multi-selection mode and point widths |
| Frame/MultiPage/Page child storages | checked parents, PageID order, tab captions/selection and visibility/enabled flags |
| Strings (§2.4.14) | 8-bit compressed Unicode expansion or validated UTF-16; compression does not use the VBA project codepage |
| Sizes and positions | HIMETRIC converted to egui points using 72 / 2540 |

The decoder reads cached types 17, 21, 23–26, and generic MorphData type 15 with a supported
DisplayStyle. It supports StdFont and TextProps framing to locate following records, while
rendering uses GridCraft's fonts and styling. It refuses malformed masks, unsupported versions,
missing streams, inconsistent types, duplicate names, invalid depth runs and out-of-range data.

## Preservation and invalidation

Inspecting or running a native form does not write its layout into GridCraft's text-designer stash
and does not rewrite `vbaProject.bin`. Original binary streams stay in the workbook. On an explicit
source edit, craft-vba now retains `PROJECT` **BaseClass** declarations, which its previous writer
converted to Class declarations even though the associated designer streams were retained.
Tests compare the original f/o bytes before and after edits. This is not evidence of full Excel
interoperability or preservation of every compound-file metadata field.

The runtime inventory is cached per document against project bytes **and** the names of text
designer overrides. Editing source, undoing a project change or adding/removing an override
refreshes discovery and drops obsolete native state. An explicit text designer takes precedence
on a name collision and produces a warning. Close clears the document's inventory and cache.
Supported module and Static state now survives requests through bounded host checkpoints; see [runtime state](vba-runtime-state.md). Supported class instances now have persistent state; full class/interface conformance remains open.

## Commands and UI

- `vba.forms {}`: inspect supported native and text forms, without running their code.
- `vba.formDiagnostics {}`: inspect per-form rejection reasons and import warnings.
- `vba.run`: discovers native designers before resolving a form name; execution still requires consent.
- `vba.formEvent`: uses the native form's original class-module handler names.

Automate > VBA has **Inspect workbook forms** and **Form import diagnostics** controls. Opening a
file does not execute VBA. Form discovery can be requested while execution is disabled; running
or clicking a control remains gated by per-project approval.

## Current rejections and approximations

OptionButton/ToggleButton/Image/SpinButton/ScrollBar,
custom ActiveX classes, pictures and mouse icons, RowSource/ControlSource bindings, persisted
ListBox selections requiring a data source, password text boxes, explicit MaxLength, MultiLine,
ColumnHeads, scrolling/zoomed forms and tri-state check boxes are not implemented. Such forms
return a reason instead of a partly working window. Supported imported forms can now run through cooperative modal execution (`vba.start`); binary containers use the same host-owned runtime.

Fonts, colors, borders, accelerators, tab order, autosizing and some interaction styles use
GridCraft defaults and are reported as import limitations. Locked controls are disabled.
Editable ComboBox typing, full keyboard behavior and exact Forms error codes remain incomplete.
Explicit CFB-backed FRX import is described in [the v19 container increment](vba-userform-containers.md).
Other FRX resources, nonzero promoted site depths and binary editing/export remain unsupported.
The bounded import must not be reported as complete `.frx` or Excel UserForm compatibility.

## Reproduction

In the modified craft-vba repository:

```sh
cargo +1.95.0 run --example native_userform -- /absolute/path/native-vba.bin
cargo +1.95.0 run --example native_userform -- /absolute/path/unsupported-vba.bin --unsupported
cargo +1.95.0 test
cargo +1.95.0 clippy --all-targets -- -D warnings
```

In GridCraft, set GRIDCRAFT_TEST_VBA to the modified executable, GRIDCRAFT_TEST_NATIVE_PROJECT
to native-vba.bin and GRIDCRAFT_TEST_UNSUPPORTED_PROJECT to unsupported-vba.bin. Run:

```sh
cargo test -p gridcraft-engine live_vba_
cargo xtask ci
```

The optional GRIDCRAFT_TEST_NATIVE_XLSM_OUT writes the synthetic workbook used by the native
integration test for offscreen UI inspection. Fixtures test all supported control families,
Unicode, truncations, mutations, designer preservation, source-generation invalidation,
read-only discovery, unsupported-form isolation, events, cells and XLSM save/reopen. They have
not been verified in Excel or against a contributor's existing workbook. Real-file acceptance
is still a separate gate in [the compatibility work list](vba-compatibility.md).

The v8 [Windows COM bridge](vba-com.md) adds approved IDispatch activation/invocation. Its limited marshalling and Windows acceptance are separate from the portable SQLite adapter.

Revision 2026-11-20: binary containers and explicit CFB-backed FRM/FRX import; original
synthetic nested fixtures, source-edit stream preservation and XLSM reopen checks.
