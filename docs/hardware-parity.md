# Hardware parity

> **Last reviewed:** 2026-10-10 · **Last updated:** 2026-10-31 · **Change:** trivial (Intel Mac start-up; shared-string streaming and parallel recalc landed; worksheet parts still stop at 512 MiB; historical bench only) · **Target:** Microsoft Excel (Microsoft 365), Excel for Mac 16.113.4

The hardware Excel uses, per platform, against GridCraft. Part of
[target-app-parity.md](target-app-parity.md). **Hardware: ~40% ready, 25–40 h** (estimated).

| Hardware feature | Excel | GridCraft (macOS · Windows · Linux · BSD · web) | Gap and estimate |
|---|---|---|---|
| Multi-core recalculation | Multi-threaded recalculation on all cores (Windows and Mac), configurable thread count | Native recalc uses every processor by default (count 0), clamped at 64, stored as `concurrentCalc` / `concurrentManualCount`. A level whose formulas do not read each other statically runs together; levels under 512 formulas stay on one thread. `RAND`, `RANDBETWEEN` and `RANDARRAY` stay on the main thread; iterative calculation and WASM stay on one thread. Release bench on an Intel Xeon E5-2680 v3 @ 2.50GHz (historical 8-thread cap): median 46.373 ms (100k independent dependents) and 61.866 ms (100k same-row SUM). A 100k-step serial chain took 230.038 ms and is not the pass | Manual count and multi-threaded off match serial behaviour for random and iterative work |
| GPU rendering of the grid and charts | DirectX / Metal accelerated drawing | wgpu: Metal (Intel Macs skip wgpu's indirect-call validation shaders, which Metal's Intel compiler aborts on, #2812) · DirectX 12 (default since 10-08; OpenGL when DirectX 12 has no GPU driver or fails to start; Vulkan only on request, so the Intel UHD `igvk64.dll` crash (#120) can't happen; shaders compiled with FXC, so no DXC runtime is needed, #339) · Vulkan/GL · Vulkan/GL · WebGPU or WebGL2 | At parity in kind. Driver problems: screen flashing on Windows 11 (#76): 2–4 h |
| Pen and touch (Draw tab) | Pen pressure and tilt, eraser end, touch mode, Ink to Shape, ink replay | Pen, highlighter, eraser, Ink to Shape with mouse/pen input; **no pressure or tilt**, no touch mode | Pressure-sensitive strokes where winit reports force; touch-friendly ribbon spacing: 4–6 h |
| Trackpad and mouse | Smooth scrolling, pinch zoom, horizontal scroll, Magic Mouse | Smooth scrolling and zoom via egui | Verify pinch zoom on each platform: 1–2 h |
| Multiple windows and monitors | One window per workbook, New Window for the same workbook, per-monitor DPI | A native window per workbook window on the desktop, New Window for the same workbook; new windows cascade from the last one on its monitor; View › Arrange All tiles, stacks or cascades them over the main window's monitor (web: one window) | Arrange All across monitors; verify per-monitor DPI with windows on two monitors: 2–3 h |
| High-DPI and display scaling | yes | yes (100% worksheet zoom maps sheet pixels 1:1 on Windows and Linux; other targets keep their density. View › Interface size scales the whole app separately, #230) | — |
| Accessibility hardware (screen readers, braille displays, switch control) | Narrator, JAWS, NVDA, VoiceOver | AccessKit enabled in eframe; grid cells and ribbon not yet exposed as an accessible tree | Counted under UI ([ui-parity.md](ui-parity.md)) |
| Printers | System print with driver options | Desktop submits through craft-print with printer choice, copies, duplex and grayscale; web browser printing | Counted under print |

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-10-31 | trivial | macOS: Intel Macs skip wgpu's indirect-call validation shaders, so they no longer exit on Metal's compiler error there (#2812). Macs run with OpenCore Legacy Patcher on macOS 15 can still fail earlier, on the MSL version (#1116). |
| 2026-10-22 | minor | View › Arrange All over the main window's monitor. |
| 2026-10-22 | minor | Multiple windows: each workbook window is a native window of its own (desktop). |
| 2026-10-21 | minor | Later the same day, after the wasm calc warning fix and the bench CPU fallback, no hot-path change: same Intel Xeon E5-2680 v3 @ 2.50GHz, cap 8, median 48.043 ms and 71.120 ms. Serial chain 265.927 ms, recorded only. The 46.373 ms and 61.866 ms line stands. Hardware readiness stays ~40% |
| 2026-10-21 | minor | Release bench on an Intel Xeon E5-2680 v3 @ 2.50GHz, historical 8-thread cap: median 46.373 ms (100k independent dependents) and 61.866 ms (100k same-row SUM). Serial chain 230.038 ms, recorded only. Native thread settings were workbook-local only at the time. WASM stays on the caller. Hardware readiness stays ~40% |
| 2026-10-21 | minor | Earlier the same day: native recalc runs independent formula waves on up to 8 threads. Dynamic formulas, iterative calculation, cycles and WASM stay on one thread. The user thread cap and the 100 ms edit were measured later the same day |
| 2026-10-12 | minor | Desktop File > Print now discovers printers and submits PDF jobs through pinned craft-print with printer choice, copies, duplex and grayscale; browser printing and PDF export remain available. Remaining print parity includes page ranges and driver-specific tray/options UI; physical printer fidelity needs hardware validation. |
| 2026-10-11 | trivial | Windows: DirectX 12 shaders compiled with FXC, no DXC runtime needed (#339, #354) |
| 2026-10-11 | trivial | Windows: OpenGL fallback when DirectX 12 has no GPU or fails to start; Vulkan never by default (#120) |
| 2026-10-10 | major | Created. Calc threading landed on 2026-10-21; this snapshot recorded wgpu rendering, no pen pressure, and a single window |
