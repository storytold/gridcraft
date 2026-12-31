# Textual files: `Write #`, `Input #`, `Width #` and `Open` locks

> Current installation: matching GridCraft + craft-vba, documentEvents 2, debugger 4,
> UserForms 14, runtime checkpoint 22. The v43 behavior below is a milestone contract;
> later file sharing/range-lock changes supersede the earlier implementation details.

Last reviewed: 2026-12-05.

This revision completes the sequential text block over the explicitly authorized host-held
file capability: `Print #` and `Line Input #` (v39) plus `Write #`, `Input #`, `Width #` and
the `Shared`/`Lock` options of `Open`. `Print #` and `Line Input #` are unchanged and keep
their v39 semantics. No behavior was invented: the reading and writing rules follow the
published specifications, and every divergence between the two Microsoft sources is listed
below as pending Excel comparison.

## Sources

- [MS-VBAL] 5.4.5.1 Open Statement, 5.4.5.7 Width Statement, 5.4.5.8 Print Statement,
  5.4.5.9 Write Statement, 5.4.5.10 Input Statement (v20140424).
- Office VBA Language Reference: [Write #](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/writestatement),
  [Input #](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/inputstatement),
  [Width #](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/widthstatement),
  [Open](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/open-statement).

## `Write #` (craft-vba `text_io.rs`)

- Same output-list grammar as `Print #` (expressions, `Spc`, `Tab`, `,`/`;` positions);
  `Write #n,` with no list writes a blank line.
- Strings are surrounded by double quotes; embedded quotes are **not** doubled (MS-VBAL
  writes only surrounding quotes, which is why both sources warn against round-tripping
  strings that contain quotes).
- Numbers: locale-independent, `.` decimal, no padding spaces. `True`/`False` become
  `#TRUE#`/`#FALSE#`, `Null` becomes `#NULL#`, Error values become `#ERROR n#`.
- Dates use the universal format `#yyyy-mm-dd hh:mm:ss#` (24-hour); a zero fraction writes
  the date only, a zero whole part writes the time only, and the epoch 1899-12-30 00:00:00
  writes `#1899-12-30#`.
- A comma is inserted after every clause except a final clause with no `,`/`;` position;
  the line ends with `\r\n` unless the last item's position is `,` or `;`. A `Tab` clause
  without a number writes a comma character (MS-VBAL 5.4.5.9).

## `Input #`

- The declared type of each variable drives the reading ([MS-VBAL] 5.4.5.10). The host
  reads a field without advancing (`field` op), the interpreter maps it to the declared
  type, the store coerces it, and only then is the cursor advanced (`advanceField` op).
- Leading whitespace (space, tab, CR, LF) is discarded. A quoted field runs to its closing
  quote; a `#` field to its closing `#`; an unquoted field to the next `,`, end of line or
  quote. A delimiter comma after a field is consumed with it. Reading past the end of
  file is error 62.
- Quoted data into a declared type other than String/Variant gives the type's default
  value. Non-numeric data into a numeric type gives zero (Office reference). Numeric data
  into a Boolean is error 6; data without `#` into a Date is error 6. Whole arrays,
  objects and whole user-defined types are rejected at compile time (elements are allowed).
- Variables may not repeat arrays under `For Each` locks; each variable is committed
  before the next one is read.

## `Width #` (engine channel state)

- `Width #n, w` with `w` in 0–255 (error 5 outside, error 6 on Integer overflow first);
  `0` — the default — means no limit. Binary and Random channels accept the statement but
  it has no effect on them ([MS-VBAL] 5.4.5.7). Width is per channel: it survives `Print #`
  and `Write #` calls until changed or closed.
- Expression output wraps to a new line when the current line reaches the width (the
  documented example — `Width 5` then one digit per `Print #` — produces five characters
  per line); `Spc` wraps by modulo and keeps the remainder; `Tab(n)` past the width wraps
  by modulo (one-based columns, so the last column stays inside the width).

## `Open` locks

- `Shared` (the default when omitted), `Lock Read`, `Lock Write`, `Lock Read Write`
  ([MS-VBAL] 5.4.5.1). Every open of the same file path in this process is checked: an
  existing lock denies the new access or the new lock denies an existing access →
  error 70. Sequential write modes (`Output`/`Append`) keep their exclusive association
  with the path across all workbooks (error 55).
- Current Unix behavior uses an exclusive data-file advisory lock for
  `Lock Read Write`, and a shared advisory lock for the other Open lock modes,
  including Shared and Lock Read. Exact read/write denials between cooperating
  clients are enforced by lifetime-held sidecar sharing leases, not solely by
  the shared/exclusive data-file lock. A foreign reader that only observes
  data-file advisory locks can therefore acquire a shared lock despite Lock Read.
  On Windows the data-file probe is used for Lock Read Write; other modes retain
  the documented shared-layer checks. Native behavior still needs platform acceptance.
- Byte-range `Lock #`/`Unlock #` were added after v43. See
  [the v48 contract](vba-file-locks-v48.md) for their supported range/lease/native
  behavior and remaining limitations; they are not entirely unimplemented.

## Divergences recorded for Excel comparison

- `Write #` of `Empty`: the Office page says "nothing is written"; MS-VBAL 5.4.5.9 quotes
  the String data value (→ `""`). v43 follows MS-VBAL.
- `Input #` into a Variant of numeric text: the Office page says numeric data is assigned
  "without modification"; MS-VBAL concatenates the characters and let-coerces them into
  the declared type (a String Variant). v43 follows MS-VBAL; `CLng` still reads 4 from
  `3.5`.
- Numeric field boundaries: MS-VBAL stops the cursor at the first non-number character;
  the Office rule "non-numeric → zero" requires the whole field. v43 reads the whole
  `,`/end-of-line delimited field.
- Blank lines between fields are skipped as leading whitespace (MS-VBAL); an empty field
  between commas gives Empty/""/0/False by declared type (Office table).

## Scope

- One explicitly authorized file per workbook, regular files up to 8 MiB, fields and lines
  up to 1 MiB, file numbers 1–511 per workbook, Windows-1252 encoding: all unchanged.
- The interpreter never reopens paths; the capability's held handle is used, and the
  authorization can be revoked between runs.
