# VBA editor v24 — parameter help and chained completion

Updated 2026-11-21 (America/Sao_Paulo). This increment extends the v23 installation.
The interpreter stays at the v23 language implementation. UserForms 14, debugger 4,
runtime checkpoint 9 and symbols metadata 1 are unchanged. No dependency is added.

## Parameter help

The source field displays a signature while typing a recognized parenthesized call
or an ordinary VBA Sub call. The active argument is highlighted; named arguments
select the matching parameter, optional omitted arguments advance normally, and
ParamArray keeps its last parameter active for later arguments. Commas/parentheses
inside escaped string literals do not change the argument position. Nested calls
select the innermost named call; grouping parentheses retain the surrounding call.

Ctrl+Shift+Space or the Parameter help button explicitly requests the hint. Escape
closes it without changing source or closing the workbench. When a completion list
is open, Escape closes that list first. Ctrl+Space continues to control completion.

Signatures come from saved project metadata, supported active-draft procedure headers,
or a small manually checked catalog of VBA/host operations. A provenance line identifies
the source. Active-draft headers support line continuation and ordinary optional/default
arguments. Unqualified calls in the active draft can use its updated procedure headers. Member catalogs still use saved declarations, including class members. Other modules' unsaved tabs are not interpreted as saved declarations.
Truncated signatures, unknown calls and unresolved overloads are not invented.

## Chained and With completion

Return types and field types can resolve chains such as:

```vb
Application.Worksheets("Pedidos 2026").Range("A1").Offset(1, 0).
customer.NextCustomer.Address.
With ActiveSheet
    With .Range("A1")
        .
    End With
End With
```

Nested With receivers are lexical. An unknown inner receiver suppresses suggestions;
it never falls back to the outer object. Comments, strings, explicit line continuations
and procedure boundaries are respected. Qualified UDT types and supported typed array
elements retain their element/field types. Private members are filtered for external
receivers; Me uses the current class/document declarations.

This is static editor assistance: no property getter, constructor, host query, macro or
COM call executes to produce a hint. A sheet name need not exist for its expression to
receive a type suggestion. Suggestions are not a compile or runtime availability check.

## Bounds and remaining work

- This is not a full VBA compiler/language server or complete VBE IntelliSense.
- External COM type libraries, overload binding, full declaration syntax, default/indexed
  member type inference and semantic rename/find-references remain outside this increment.
- Source analysis is limited to 256 KiB and 16,384 lexical tokens; expression/With/call nesting
  is capped at 32. Draft procedure catalogs have at most 128 entries; displayed signatures
  have at most 32 parameters and 4,096 bytes. Larger/ambiguous input yields no hint.
- Completion retains the existing limits of 512 candidate entries and 32 displayed results.
- Signature results are cached per buffer text/caret. Suggestions and hints are disabled
  while a macro runs or is paused. No runtime or workbook state is changed.
- Existing tasks include full reference/type-library support, refactoring, a binary
  UserForm designer and native docking. [v25](vba-editor-recovery-v25.md) subsequently
  added saved-workbook code/tab/breakpoint recovery; untitled/designer recovery remains open.
- Windows binaries are cross-built; real Windows/Excel/PDV acceptance is a separate gate.

See VALIDATION.md in the package for checks actually executed and screenshots inspected.
