# GPUI workbench preview (branch `gpui-workbench`)

A look-and-feel experiment: the V3 workbench rebuilt with GPUI 0.3.0 (Zed's GPU UI
framework) instead of egui + CPU software raster. Source lives in `gpui-preview/`
(arrow `gpui-preview/README.md`).

Screenshots (real Server 2016 RDP, build `e7fb2cc` / gpui-bin `20f3397`):
- `docs/screenshots/2026-12-15-gpui-workbench-main.png`
- `docs/screenshots/2026-12-15-gpui-workbench-palette.png`
- `docs/screenshots/2026-12-15-gpui-workbench-sidebar-closed.png`
- `docs/screenshots/2026-12-15-gpui-workbench-connections.png`
- `docs/screenshots/2026-12-15-gpui-workbench-connection-tab.png`

## What runs

The complete V3 workbench shell in GPUI: 40px integrated titlebar, 44px rail, 248px
Sessions/Connections sidebar, 36px tab strip, terminal scene, 26px status bar, Tokyo
Night tokens, SVG icons from `src/icons.rs`.

Interactions verified on Server 2016: command pill → palette (fade), palette command
"显示 / 隐藏侧栏" → 180ms eased sidebar collapse, rail → Connections page, connection
row → new tab with the connection colour; tab switch/close/+ and session rows also wired
in code. Window drag/double-click-maximise and min/max/close use GPUI
`WindowControlArea` hit testing.

Not wired: real pty/alacritty terminal rendering and input (the terminal area is a styled
text snapshot with ANSI colours), scrolling/selection, IME, split panes, settings/other
dialogs, Ctrl+Shift+P. This is a visual/feel prototype, not a finished port.

## Server 2016 (build 14393) compatibility patches

GPUI 0.3.0 assumes a newer Windows 10 for three things; the branch vendors and patches:

1. `gpui_renderer_d3d11`: `IDXGIFactory6` → `IDXGIFactory4` (DXGI 1.6 is Win10 1803+;
   the renderer only calls EnumAdapters, inherited from the base factory).
2. `gpui_platform_windows`: remove the only `icuuc.dll` import (`u_strlen` in
   destination_list.rs) — Server 2016 has no OS ICU. API-set imports resolve via the
   Windows API-set schema.
3. `gpui_platform_windows`: DirectWrite `IDWriteFactory5` requires build 15063 (1703);
   request `IDWriteFactory4` (available 1607) and drop the 1703-only
   IDWriteInMemoryFontFileLoader / font-set-builder path (use system font collection as
   the custom collection; add_fonts returns an error).
4. Windows-subsystem app (`#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]`)
   so no console window pops up.

The CI workflow `.github/workflows/gpui-preview.yml` (branch-only) builds the crate on
windows-latest and publishes `kubeterm-gpui.exe` to the `gpui-bin` branch.
