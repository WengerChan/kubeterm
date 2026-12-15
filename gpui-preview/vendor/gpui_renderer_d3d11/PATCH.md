# Vendored gpui_renderer_d3d11 0.3.0

Apache-2.0, copied from the gpui 0.3.0 crate. Patch: `IDXGIFactory6` -> `IDXGIFactory4` in `directx_devices.rs` and `directx_renderer.rs`, so the D3D11 renderer also runs on Windows 10 1607 / Server 2016 (build 14393), which lacks DXGI 1.6. Only the EnumAdapters method is used, inherited from IDXGIFactory.
