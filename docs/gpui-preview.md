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

2026-12-16 收窄后（build `efb7c4b` / gpui-bin `3695e3f`）：
- `docs/screenshots/2026-12-16-gpui-workbench-compact-main.png`
- `docs/screenshots/2026-12-16-gpui-workbench-compact-palette.png`

收窄：顶栏 40→34px、tab 条 36→32px、rail 44→40px、侧栏 248→216px；右上
caption 按钮 46→40px 宽，图标 12→15px 并加大几何（minimize/min/max/restore/close
都换成更接近系统风格的清晰图标）。

2026-12-16 参考图重做（build `0b53f00` / gpui-bin `6c65af5`）：
- `docs/screenshots/2026-12-16-gpui-reference-design-main.png`
- `docs/screenshots/2026-12-16-gpui-reference-design-palette.png`

按用户参考图重做：58px 顶栏（蓝色 kube disc + kubeterm + v0.1.0、居中「搜索会话… Ctrl+Shift+P」pill、侧栏/分屏/设置三个 icon、细分割线 + caption），去掉左侧 activity rail；344px 连接侧栏（连接 (3) + 加/刷新/切换图标、过滤连接、生产集群 A·Prod / 预发环境·Staging / 测试集群·Testing 三张连接卡：状态点 + ctx/ns + Pods/latency、导入 kubeconfig 按钮、底部 14/14 Pods · 8/8 Pods）；38px tab strip（kube disc icon、active 底部 2px 蓝线、+ 和 split icon）；终端提示词改为 `demo-ctx (kube-system) ~ #`，Running / Ready 用绿色高亮背景；32px 状态栏（Connected / Namespace / Shell / KBs / Latency / GPUI: 144 FPS / 1/1 Panes）。
## What runs

The current (reference-image) shell in GPUI: 58px top bar, 344px connection sidebar
with three connection cards, 38px tab strip, terminal scene with Running/Ready
highlights, 32px status bar. The old activity rail is gone.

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
