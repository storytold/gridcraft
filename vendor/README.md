# WinSafe 0.0.29 — pinned SDK extension

The SDK source is no longer copied into this repository. `[patch.crates-io]`
selects the `https://github.com/Matheus-TestUser1/winsafe.git` fork at
`218684b13b39991b90abc0814ee159029e4e35a2`. This exact revision is published on the fork's `gridcraft-0.0.29` branch.
The consuming application changes remain local pending user approval.

- [Full migration audit, source comparison and validation](../docs/winsafe-migration.md)
- [Original crate provenance and all ten changed code files](upstream.json)
- [Complete patch against the original crates.io source](winsafe-gridcraft.patch)
- [Original MIT licence](winsafe-LICENSE.md)

The extension preserves COM lookup, indexed PUT/PUTREF, null Automation values,
borrowed-file byte-range locks and regional code-page wrappers. The previous
180-line patch omitted the two regional files; the complete patch has 172 lines.
No application functionality is intentionally changed. The consuming application
crates retain `unsafe_code = "forbid"`. No Office source or binaries were used.

Apply the zero-context patch inside the SHA-256-verified extracted crate using
`git apply --unidiff-zero /absolute/path/to/winsafe-gridcraft.patch`.

The review follow-up adds SAFETY comments to the preserved native extensions;
these are the only SDK changes after the source-preservation commit.
