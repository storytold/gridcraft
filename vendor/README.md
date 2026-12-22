# WinSafe 0.0.29 — local SDK extension

Upstream: https://crates.io/crates/winsafe/0.0.29 — MIT; original LICENSE.md retained.

Additions: safe GetActiveObject/GetClassFile wrappers, indexed PROPERTYPUT/PROPERTYPUTREF helper and a null-dispatch Variant constructor. The native FFI implementation stays inside this SDK dependency. The GridCraft and craft-vba crates retain unsafe_code=forbid. This is a disclosed local SDK fork, not an upstream release. No Office source or binaries were used.

V48 additionally provides safe LockFileRegion/UnlockFileRegion wrappers for a borrowed std::fs::File, with checked nonzero lengths and no raw-handle ownership transfer. The OS calls are inside the disclosed MIT SDK fork.

V50 adds GetUserDefaultLCID, GetACP and LocaleAnsiCodePage (GetLocaleInfoW) in the kernel module. These new safe wrappers are used by craft-vba.
