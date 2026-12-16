# kubeterm GPUI workbench preview

Branch `gpui-workbench` is a look-and-feel experiment: the V3 workbench rebuilt with
[GPUI 0.3.0](https://crates.io/crates/gpui) (Zed's GPU UI framework) instead of egui + a
CPU rasteriser. Main / product-bin stay on the egui build.

## Run

```powershell
cd gpui-preview
cargo build --release
.\target\release\kubeterm-gpui.exe
```

Windows requirements: MSVC build tools, Windows SDK (the GPUI release build runs `fxc.exe` to
compile shaders), a DirectX 11 GPU/driver. On Windows the renderer is DirectX 11 + DirectWrite.

## Server 2016 compatibility patch

GPUI 0.3.0's D3D11 renderer creates `IDXGIFactory6` via `CreateDXGIFactory2`. That interface
only exists on Windows 10 1803 / Server 1709 and later. On our Server 2016 (build 14393)
`CreateDXGIFactory2` returns `E_NOINTERFACE` for it, while `IDXGIFactory2` and
`IDXGIFactory4` succeed. The renderer only calls `EnumAdapters` on that factory (an
IDXGIFactory method), so `vendor/gpui_renderer_d3d11` is 0.3.0 with `IDXGIFactory6` changed to
`IDXGIFactory4` (see `PATCH.md`) and wired in with `[patch.crates-io]`. This is harmless on
newer systems.

Server 2016 also predates the OS ICU DLL (`icuuc.dll`). GPUI's Windows platform imports one
function from it (`u_strlen`, in `destination_list.rs`). `vendor/gpui_platform_windows` is the
0.3.0 crate with that one call replaced by a local UTF-16 length scan, so the preview has no
`icuuc.dll` import. (The other API-set imports resolve through the Windows API-set schema.)

Server 2016 (1607) also predates `IDWriteInMemoryFontFileLoader` (Windows 10 1703+), which GPUI's
DirectWrite text system creates unconditionally. The same vendored platform crate patches
`direct_write.rs` to skip that loader, use the system font collection as its custom
collection, and requests `IDWriteFactory4` instead of `IDWriteFactory5` (which also requires
Windows 10 1703). `add_fonts` returns an error in this preview (we do not load custom fonts).

## What this shell has

- Reference-image GPUI layout: 58px top bar (blue kube disc, `v0.1.0` pill, centered
  search pill, sidebar/split/settings icons, separator + captions), 344px connection
  sidebar (connection (3) header actions, filter, Prod/Staging/Testing cards with ctx/ns
  + Pods stats, import button, pods footer), 38px tab strip (kube disc tabs, bottom
  accent, + and split), terminal prompt scene with green Running/Ready highlight pills,
  32px status bar (Connected / Namespace / Shell / KBs / Latency / 144 FPS / Panes).
- Real GPUI interactions: tab switch/close/+; sidebar rows, page switch from the rail,
  connections → new tab; sidebar toggle via the titlebar button with a 180ms eased width
  animation; the command pill opens a 640px animated command palette (with 8 commands;
  `新建本地标签` and `显示 / 隐藏侧栏` work); Esc is not wired.
- All icons are the same vector glyphs from `src/icons.rs`, translated to inline SVG for
  GPUI's SVG renderer.
- The terminal area is a **styled text snapshot** (the same ANSI sample as the egui preview
  renders), *not* wired to winpty/alacritty_terminal yet. No scrolling/selection/IME, no split
  panes, no dialogs/settings in this branch.
- Window drag / double-click maximise / min·max·close use GPUI `WindowControlArea` hit testing
  (HTCLIENT→HT... on Windows) and the same self-drawn caption buttons.

The point of the branch is to judge GPUI's rendering quality and motion objectively before
committing to a larger port.
