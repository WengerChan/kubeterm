//go:build windows

package d3d11

import (
	"fmt"
	"syscall"
	"unsafe"

	"golang.org/x/sys/windows"
)

var (
	d3d11DLL                  = windows.NewLazySystemDLL("d3d11.dll")
	d3dcompilerDLL            = windows.NewLazySystemDLL("d3dcompiler_47.dll")
	procD3D11CreateDeviceSwap = d3d11DLL.NewProc("D3D11CreateDeviceAndSwapChain")
	procD3DCompile            = d3dcompilerDLL.NewProc("D3DCompile")
)

const (
	D3D_DRIVER_TYPE_HARDWARE = 1
	D3D_DRIVER_TYPE_WARP     = 5

	D3D11_SDK_VERSION = 7

	DXGI_FORMAT_R32G32B32A32_FLOAT = 2
	DXGI_FORMAT_R32G32_FLOAT       = 16
	DXGI_FORMAT_R32_FLOAT          = 41
	DXGI_FORMAT_R8_UNORM           = 61
	DXGI_FORMAT_B8G8R8A8_UNORM     = 87

	DXGI_USAGE_RENDER_TARGET_OUTPUT = 0x20
	DXGI_SWAP_EFFECT_DISCARD        = 0
	DXGI_SWAP_EFFECT_FLIP_DISCARD   = 4

	D3D11_USAGE_DEFAULT = 0
	D3D11_USAGE_DYNAMIC = 2

	D3D11_BIND_VERTEX_BUFFER   = 0x1
	D3D11_BIND_CONSTANT_BUFFER = 0x4
	D3D11_BIND_SHADER_RESOURCE = 0x8

	D3D11_CPU_ACCESS_WRITE = 0x10000

	D3D11_MAP_WRITE_DISCARD = 4

	D3D11_INPUT_PER_VERTEX_DATA   = 0
	D3D11_INPUT_PER_INSTANCE_DATA = 1

	D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP = 5

	D3D11_BLEND_SRC_ALPHA     = 5
	D3D11_BLEND_INV_SRC_ALPHA = 6
	D3D11_BLEND_ONE           = 2
	D3D11_BLEND_OP_ADD        = 1
	D3D11_COLOR_WRITE_ENABLE_ALL = 0x0F

	D3D11_FILL_SOLID = 3
	D3D11_CULL_NONE  = 1

	D3D11_FILTER_MIN_MAG_MIP_LINEAR = 0x15
	D3D11_TEXTURE_ADDRESS_CLAMP     = 3
	D3D11_COMPARISON_NEVER          = 1
)

var (
	IID_ID3D11Texture2D = windows.GUID{
		Data1: 0x6f15aaf2, Data2: 0xd208, Data3: 0x4e89,
		Data4: [8]byte{0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c},
	}
	IID_IDXGIDevice3 = windows.GUID{
		Data1: 0x6007896c, Data2: 0x3244, Data3: 0x4afd,
		Data4: [8]byte{0xbf, 0x18, 0xa6, 0xd3, 0xbe, 0xda, 0x50, 0x23},
	}
)

// IUnknown base COM VTable (Release is at index 2).
type iUnknownVtbl struct {
	QueryInterface uintptr // 0
	AddRef         uintptr // 1
	Release        uintptr // 2
}

func comRelease(obj unsafe.Pointer) {
	if obj == nil {
		return
	}
	vtbl := *(**iUnknownVtbl)(obj)
	_, _, _ = syscall.SyscallN(vtbl.Release, uintptr(obj))
}

func comQueryInterface(obj unsafe.Pointer, iid *windows.GUID) (unsafe.Pointer, error) {
	if obj == nil {
		return nil, fmt.Errorf("nil COM object")
	}
	var out unsafe.Pointer
	vtbl := *(**iUnknownVtbl)(obj)
	hr, _, _ := syscall.SyscallN(vtbl.QueryInterface, uintptr(obj), uintptr(unsafe.Pointer(iid)), uintptr(unsafe.Pointer(&out)))
	if int32(hr) < 0 {
		return nil, fmt.Errorf("QueryInterface HRESULT=0x%x", uint32(hr))
	}
	return out, nil
}

// ID3DBlob VTable
type id3dBlob struct {
	vtbl *id3dBlobVtbl
}

type id3dBlobVtbl struct {
	iUnknownVtbl
	GetBufferPointer uintptr // 3
	GetBufferSize    uintptr // 4
}

func (b *id3dBlob) Release() { comRelease(unsafe.Pointer(b)) }

func (b *id3dBlob) Bytes() []byte {
	if b == nil {
		return nil
	}
	ptr, _, _ := syscall.SyscallN(b.vtbl.GetBufferPointer, uintptr(unsafe.Pointer(b)))
	size, _, _ := syscall.SyscallN(b.vtbl.GetBufferSize, uintptr(unsafe.Pointer(b)))
	if ptr == 0 || size == 0 {
		return nil
	}
	return unsafe.Slice((*byte)(unsafe.Pointer(ptr)), int(size))
}

// CompileShader compiles HLSL source into DXBC bytecode using d3dcompiler_47.dll.
func CompileShader(source, entryPoint, target string) ([]byte, error) {
	if err := procD3DCompile.Find(); err != nil {
		return nil, fmt.Errorf("d3dcompiler_47.dll unavailable: %w", err)
	}
	srcBytes := []byte(source)
	entryBytes := append([]byte(entryPoint), 0)
	targetBytes := append([]byte(target), 0)

	var codeBlob, errBlob *id3dBlob
	hr, _, _ := procD3DCompile.Call(
		uintptr(unsafe.Pointer(&srcBytes[0])),
		uintptr(len(srcBytes)),
		0, // pSourceName
		0, // pDefines
		0, // pInclude
		uintptr(unsafe.Pointer(&entryBytes[0])),
		uintptr(unsafe.Pointer(&targetBytes[0])),
		0, // Flags1
		0, // Flags2
		uintptr(unsafe.Pointer(&codeBlob)),
		uintptr(unsafe.Pointer(&errBlob)),
	)
	if errBlob != nil {
		defer errBlob.Release()
	}
	if int32(hr) < 0 {
		errMsg := ""
		if errBlob != nil {
			errMsg = string(errBlob.Bytes())
		}
		return nil, fmt.Errorf("D3DCompile(%s/%s) HRESULT=0x%x: %s", entryPoint, target, uint32(hr), errMsg)
	}
	defer codeBlob.Release()
	out := make([]byte, len(codeBlob.Bytes()))
	copy(out, codeBlob.Bytes())
	return out, nil
}

// IDXGISwapChain VTable
type IDXGISwapChain struct {
	vtbl *idxgiSwapChainVtbl
}

type idxgiSwapChainVtbl struct {
	iUnknownVtbl
	SetPrivateData          uintptr // 3
	SetPrivateDataInterface uintptr // 4
	GetPrivateData          uintptr // 5
	GetParent               uintptr // 6
	GetDevice               uintptr // 7
	Present                 uintptr // 8
	GetBuffer               uintptr // 9
	SetFullscreenState      uintptr // 10
	GetFullscreenState      uintptr // 11
	GetDesc                 uintptr // 12
	ResizeBuffers           uintptr // 13
}

func (sc *IDXGISwapChain) Release() { comRelease(unsafe.Pointer(sc)) }

func (sc *IDXGISwapChain) Present(syncInterval, flags uint32) error {
	hr, _, _ := syscall.SyscallN(sc.vtbl.Present, uintptr(unsafe.Pointer(sc)), uintptr(syncInterval), uintptr(flags))
	if int32(hr) < 0 {
		return fmt.Errorf("IDXGISwapChain::Present HRESULT=0x%x", uint32(hr))
	}
	return nil
}

func (sc *IDXGISwapChain) GetBackBuffer() (unsafe.Pointer, error) {
	var tex unsafe.Pointer
	hr, _, _ := syscall.SyscallN(
		sc.vtbl.GetBuffer,
		uintptr(unsafe.Pointer(sc)),
		0,
		uintptr(unsafe.Pointer(&IID_ID3D11Texture2D)),
		uintptr(unsafe.Pointer(&tex)),
	)
	if int32(hr) < 0 {
		return nil, fmt.Errorf("IDXGISwapChain::GetBuffer HRESULT=0x%x", uint32(hr))
	}
	return tex, nil
}

func (sc *IDXGISwapChain) ResizeBuffers(bufferCount, width, height, format, flags uint32) error {
	hr, _, _ := syscall.SyscallN(
		sc.vtbl.ResizeBuffers,
		uintptr(unsafe.Pointer(sc)),
		uintptr(bufferCount),
		uintptr(width),
		uintptr(height),
		uintptr(format),
		uintptr(flags),
	)
	if int32(hr) < 0 {
		return fmt.Errorf("IDXGISwapChain::ResizeBuffers HRESULT=0x%x", uint32(hr))
	}
	return nil
}

// IDXGIDevice3 VTable (for Trim)
type idxgiDevice3 struct {
	vtbl *idxgiDevice3Vtbl
}

type idxgiDevice3Vtbl struct {
	iUnknownVtbl
	_pad [14]uintptr // indices 3..16
	Trim uintptr     // 17
}

func (d *idxgiDevice3) Trim() {
	if d == nil {
		return
	}
	_, _, _ = syscall.SyscallN(d.vtbl.Trim, uintptr(unsafe.Pointer(d)))
}

// ID3D11Device VTable (indices strictly matching Windows SDK d3d11.h)
type ID3D11Device struct {
	vtbl *id3d11DeviceVtbl
}

type id3d11DeviceVtbl struct {
	iUnknownVtbl
	CreateBuffer                       uintptr // 3
	CreateTexture1D                    uintptr // 4
	CreateTexture2D                    uintptr // 5
	CreateTexture3D                    uintptr // 6
	CreateShaderResourceView           uintptr // 7
	CreateUnorderedAccessView          uintptr // 8
	CreateRenderTargetView             uintptr // 9
	CreateDepthStencilView             uintptr // 10
	CreateInputLayout                  uintptr // 11
	CreateVertexShader                 uintptr // 12
	CreateGeometryShader               uintptr // 13
	CreateGeometryShaderWithStreamOut  uintptr // 14
	CreatePixelShader                  uintptr // 15
	CreateHullShader                   uintptr // 16
	CreateDomainShader                 uintptr // 17
	CreateComputeShader                uintptr // 18
	CreateClassLinkage                 uintptr // 19
	CreateBlendState                   uintptr // 20
	CreateDepthStencilState            uintptr // 21
	CreateRasterizerState              uintptr // 22
	CreateSamplerState                 uintptr // 23
}

func (d *ID3D11Device) Release() { comRelease(unsafe.Pointer(d)) }

func (d *ID3D11Device) CreateBuffer(desc *D3D11BufferDesc, initData *D3D11SubresourceData) (unsafe.Pointer, error) {
	var buf unsafe.Pointer
	hr, _, _ := syscall.SyscallN(
		d.vtbl.CreateBuffer,
		uintptr(unsafe.Pointer(d)),
		uintptr(unsafe.Pointer(desc)),
		uintptr(unsafe.Pointer(initData)),
		uintptr(unsafe.Pointer(&buf)),
	)
	if int32(hr) < 0 {
		return nil, fmt.Errorf("CreateBuffer HRESULT=0x%x", uint32(hr))
	}
	return buf, nil
}

func (d *ID3D11Device) CreateTexture2D(desc *D3D11Texture2DDesc, initData *D3D11SubresourceData) (unsafe.Pointer, error) {
	var tex unsafe.Pointer
	hr, _, _ := syscall.SyscallN(
		d.vtbl.CreateTexture2D,
		uintptr(unsafe.Pointer(d)),
		uintptr(unsafe.Pointer(desc)),
		uintptr(unsafe.Pointer(initData)),
		uintptr(unsafe.Pointer(&tex)),
	)
	if int32(hr) < 0 {
		return nil, fmt.Errorf("CreateTexture2D HRESULT=0x%x", uint32(hr))
	}
	return tex, nil
}

func (d *ID3D11Device) CreateShaderResourceView(res unsafe.Pointer) (unsafe.Pointer, error) {
	var srv unsafe.Pointer
	hr, _, _ := syscall.SyscallN(
		d.vtbl.CreateShaderResourceView,
		uintptr(unsafe.Pointer(d)),
		uintptr(res),
		0, // default SRV desc
		uintptr(unsafe.Pointer(&srv)),
	)
	if int32(hr) < 0 {
		return nil, fmt.Errorf("CreateShaderResourceView HRESULT=0x%x", uint32(hr))
	}
	return srv, nil
}

func (d *ID3D11Device) CreateRenderTargetView(res unsafe.Pointer) (unsafe.Pointer, error) {
	var rtv unsafe.Pointer
	hr, _, _ := syscall.SyscallN(
		d.vtbl.CreateRenderTargetView,
		uintptr(unsafe.Pointer(d)),
		uintptr(res),
		0,
		uintptr(unsafe.Pointer(&rtv)),
	)
	if int32(hr) < 0 {
		return nil, fmt.Errorf("CreateRenderTargetView HRESULT=0x%x", uint32(hr))
	}
	return rtv, nil
}

func (d *ID3D11Device) CreateInputLayout(elements []D3D11InputElementDesc, vsBytecode []byte) (unsafe.Pointer, error) {
	var layout unsafe.Pointer
	hr, _, _ := syscall.SyscallN(
		d.vtbl.CreateInputLayout,
		uintptr(unsafe.Pointer(d)),
		uintptr(unsafe.Pointer(&elements[0])),
		uintptr(len(elements)),
		uintptr(unsafe.Pointer(&vsBytecode[0])),
		uintptr(len(vsBytecode)),
		uintptr(unsafe.Pointer(&layout)),
	)
	if int32(hr) < 0 {
		return nil, fmt.Errorf("CreateInputLayout HRESULT=0x%x", uint32(hr))
	}
	return layout, nil
}

func (d *ID3D11Device) CreateVertexShader(bytecode []byte) (unsafe.Pointer, error) {
	var vs unsafe.Pointer
	hr, _, _ := syscall.SyscallN(
		d.vtbl.CreateVertexShader,
		uintptr(unsafe.Pointer(d)),
		uintptr(unsafe.Pointer(&bytecode[0])),
		uintptr(len(bytecode)),
		0,
		uintptr(unsafe.Pointer(&vs)),
	)
	if int32(hr) < 0 {
		return nil, fmt.Errorf("CreateVertexShader HRESULT=0x%x", uint32(hr))
	}
	return vs, nil
}

func (d *ID3D11Device) CreatePixelShader(bytecode []byte) (unsafe.Pointer, error) {
	var ps unsafe.Pointer
	hr, _, _ := syscall.SyscallN(
		d.vtbl.CreatePixelShader,
		uintptr(unsafe.Pointer(d)),
		uintptr(unsafe.Pointer(&bytecode[0])),
		uintptr(len(bytecode)),
		0,
		uintptr(unsafe.Pointer(&ps)),
	)
	if int32(hr) < 0 {
		return nil, fmt.Errorf("CreatePixelShader HRESULT=0x%x", uint32(hr))
	}
	return ps, nil
}

func (d *ID3D11Device) CreateBlendState(desc *D3D11BlendDesc) (unsafe.Pointer, error) {
	var bs unsafe.Pointer
	hr, _, _ := syscall.SyscallN(
		d.vtbl.CreateBlendState,
		uintptr(unsafe.Pointer(d)),
		uintptr(unsafe.Pointer(desc)),
		uintptr(unsafe.Pointer(&bs)),
	)
	if int32(hr) < 0 {
		return nil, fmt.Errorf("CreateBlendState HRESULT=0x%x", uint32(hr))
	}
	return bs, nil
}

func (d *ID3D11Device) CreateRasterizerState(desc *D3D11RasterizerDesc) (unsafe.Pointer, error) {
	var rs unsafe.Pointer
	hr, _, _ := syscall.SyscallN(
		d.vtbl.CreateRasterizerState,
		uintptr(unsafe.Pointer(d)),
		uintptr(unsafe.Pointer(desc)),
		uintptr(unsafe.Pointer(&rs)),
	)
	if int32(hr) < 0 {
		return nil, fmt.Errorf("CreateRasterizerState HRESULT=0x%x", uint32(hr))
	}
	return rs, nil
}

func (d *ID3D11Device) CreateSamplerState(desc *D3D11SamplerDesc) (unsafe.Pointer, error) {
	var ss unsafe.Pointer
	hr, _, _ := syscall.SyscallN(
		d.vtbl.CreateSamplerState,
		uintptr(unsafe.Pointer(d)),
		uintptr(unsafe.Pointer(desc)),
		uintptr(unsafe.Pointer(&ss)),
	)
	if int32(hr) < 0 {
		return nil, fmt.Errorf("CreateSamplerState HRESULT=0x%x", uint32(hr))
	}
	return ss, nil
}

// ID3D11DeviceContext VTable (indices strictly matching Windows SDK d3d11.h)
type ID3D11DeviceContext struct {
	vtbl *id3d11DeviceContextVtbl
}

type id3d11DeviceContextVtbl struct {
	iUnknownVtbl
	GetDevice                                 uintptr // 3
	GetPrivateData                            uintptr // 4
	SetPrivateData                            uintptr // 5
	SetPrivateDataInterface                   uintptr // 6
	VSSetConstantBuffers                      uintptr // 7
	PSSetShaderResources                      uintptr // 8
	PSSetShader                               uintptr // 9
	PSSetSamplers                             uintptr // 10
	VSSetShader                               uintptr // 11
	DrawIndexed                               uintptr // 12
	Draw                                      uintptr // 13
	Map                                       uintptr // 14
	Unmap                                     uintptr // 15
	PSSetConstantBuffers                      uintptr // 16
	IASetInputLayout                          uintptr // 17
	IASetVertexBuffers                        uintptr // 18
	IASetIndexBuffer                          uintptr // 19
	DrawIndexedInstanced                      uintptr // 20
	DrawInstanced                             uintptr // 21
	GSSetConstantBuffers                      uintptr // 22
	GSSetShader                               uintptr // 23
	IASetPrimitiveTopology                    uintptr // 24
	VSSetShaderResources                      uintptr // 25
	VSSetSamplers                             uintptr // 26
	Begin                                     uintptr // 27
	End                                       uintptr // 28
	GetData                                   uintptr // 29
	SetPredication                            uintptr // 30
	GSSetShaderResources                      uintptr // 31
	GSSetSamplers                             uintptr // 32
	OMSetRenderTargets                        uintptr // 33
	OMSetRenderTargetsAndUnorderedAccessViews uintptr // 34
	OMSetBlendState                           uintptr // 35
	OMSetDepthStencilState                    uintptr // 36
	SOSetTargets                              uintptr // 37
	DrawAuto                                  uintptr // 38
	DrawIndexedInstancedIndirect              uintptr // 39
	DrawInstancedIndirect                     uintptr // 40
	Dispatch                                  uintptr // 41
	DispatchIndirect                          uintptr // 42
	RSSetState                                uintptr // 43
	RSSetViewports                            uintptr // 44
	RSSetScissorRects                         uintptr // 45
	CopySubresourceRegion                     uintptr // 46
	CopyResource                              uintptr // 47
	UpdateSubresource                         uintptr // 48
	CopyStructureCount                        uintptr // 49
	ClearRenderTargetView                     uintptr // 50
	_pad51To109                               [59]uintptr
	ClearState                                uintptr // 110
	Flush                                     uintptr // 111
}

func (c *ID3D11DeviceContext) Release() { comRelease(unsafe.Pointer(c)) }

func (c *ID3D11DeviceContext) VSSetConstantBuffers(slot uint32, buf unsafe.Pointer) {
	_, _, _ = syscall.SyscallN(c.vtbl.VSSetConstantBuffers, uintptr(unsafe.Pointer(c)), uintptr(slot), 1, uintptr(unsafe.Pointer(&buf)))
}

func (c *ID3D11DeviceContext) PSSetConstantBuffers(slot uint32, buf unsafe.Pointer) {
	_, _, _ = syscall.SyscallN(c.vtbl.PSSetConstantBuffers, uintptr(unsafe.Pointer(c)), uintptr(slot), 1, uintptr(unsafe.Pointer(&buf)))
}

func (c *ID3D11DeviceContext) PSSetShaderResources(slot uint32, srv unsafe.Pointer) {
	_, _, _ = syscall.SyscallN(c.vtbl.PSSetShaderResources, uintptr(unsafe.Pointer(c)), uintptr(slot), 1, uintptr(unsafe.Pointer(&srv)))
}

func (c *ID3D11DeviceContext) PSSetShader(ps unsafe.Pointer) {
	_, _, _ = syscall.SyscallN(c.vtbl.PSSetShader, uintptr(unsafe.Pointer(c)), uintptr(ps), 0, 0)
}

func (c *ID3D11DeviceContext) PSSetSamplers(slot uint32, ss unsafe.Pointer) {
	_, _, _ = syscall.SyscallN(c.vtbl.PSSetSamplers, uintptr(unsafe.Pointer(c)), uintptr(slot), 1, uintptr(unsafe.Pointer(&ss)))
}

func (c *ID3D11DeviceContext) VSSetShader(vs unsafe.Pointer) {
	_, _, _ = syscall.SyscallN(c.vtbl.VSSetShader, uintptr(unsafe.Pointer(c)), uintptr(vs), 0, 0)
}

func (c *ID3D11DeviceContext) Map(res unsafe.Pointer, subresource, mapType, mapFlags uint32) (D3D11MappedSubresource, error) {
	var mapped D3D11MappedSubresource
	hr, _, _ := syscall.SyscallN(
		c.vtbl.Map,
		uintptr(unsafe.Pointer(c)),
		uintptr(res),
		uintptr(subresource),
		uintptr(mapType),
		uintptr(mapFlags),
		uintptr(unsafe.Pointer(&mapped)),
	)
	if int32(hr) < 0 {
		return mapped, fmt.Errorf("ID3D11DeviceContext::Map HRESULT=0x%x", uint32(hr))
	}
	return mapped, nil
}

func (c *ID3D11DeviceContext) Unmap(res unsafe.Pointer, subresource uint32) {
	_, _, _ = syscall.SyscallN(c.vtbl.Unmap, uintptr(unsafe.Pointer(c)), uintptr(res), uintptr(subresource))
}

func (c *ID3D11DeviceContext) IASetInputLayout(layout unsafe.Pointer) {
	_, _, _ = syscall.SyscallN(c.vtbl.IASetInputLayout, uintptr(unsafe.Pointer(c)), uintptr(layout))
}

func (c *ID3D11DeviceContext) IASetVertexBuffer(slot uint32, buf unsafe.Pointer, stride, offset uint32) {
	_, _, _ = syscall.SyscallN(
		c.vtbl.IASetVertexBuffers,
		uintptr(unsafe.Pointer(c)),
		uintptr(slot),
		1,
		uintptr(unsafe.Pointer(&buf)),
		uintptr(unsafe.Pointer(&stride)),
		uintptr(unsafe.Pointer(&offset)),
	)
}

func (c *ID3D11DeviceContext) DrawInstanced(vertexCountPerInstance, instanceCount, startVertex, startInstance uint32) {
	_, _, _ = syscall.SyscallN(
		c.vtbl.DrawInstanced,
		uintptr(unsafe.Pointer(c)),
		uintptr(vertexCountPerInstance),
		uintptr(instanceCount),
		uintptr(startVertex),
		uintptr(startInstance),
	)
}

func (c *ID3D11DeviceContext) IASetPrimitiveTopology(topology uint32) {
	_, _, _ = syscall.SyscallN(c.vtbl.IASetPrimitiveTopology, uintptr(unsafe.Pointer(c)), uintptr(topology))
}

func (c *ID3D11DeviceContext) OMSetRenderTargets(rtv unsafe.Pointer) {
	if rtv == nil {
		_, _, _ = syscall.SyscallN(c.vtbl.OMSetRenderTargets, uintptr(unsafe.Pointer(c)), 0, 0, 0)
		return
	}
	_, _, _ = syscall.SyscallN(c.vtbl.OMSetRenderTargets, uintptr(unsafe.Pointer(c)), 1, uintptr(unsafe.Pointer(&rtv)), 0)
}

func (c *ID3D11DeviceContext) OMSetBlendState(bs unsafe.Pointer) {
	blendFactor := [4]float32{0, 0, 0, 0}
	_, _, _ = syscall.SyscallN(
		c.vtbl.OMSetBlendState,
		uintptr(unsafe.Pointer(c)),
		uintptr(bs),
		uintptr(unsafe.Pointer(&blendFactor[0])),
		0xFFFFFFFF,
	)
}

func (c *ID3D11DeviceContext) RSSetState(rs unsafe.Pointer) {
	_, _, _ = syscall.SyscallN(c.vtbl.RSSetState, uintptr(unsafe.Pointer(c)), uintptr(rs))
}

func (c *ID3D11DeviceContext) RSSetViewports(vp *D3D11Viewport) {
	_, _, _ = syscall.SyscallN(c.vtbl.RSSetViewports, uintptr(unsafe.Pointer(c)), 1, uintptr(unsafe.Pointer(vp)))
}

func (c *ID3D11DeviceContext) UpdateSubresource(dst unsafe.Pointer, subresource uint32, srcData unsafe.Pointer, rowPitch, depthPitch uint32) {
	_, _, _ = syscall.SyscallN(
		c.vtbl.UpdateSubresource,
		uintptr(unsafe.Pointer(c)),
		uintptr(dst),
		uintptr(subresource),
		0, // pDstBox = nil (full resource)
		uintptr(srcData),
		uintptr(rowPitch),
		uintptr(depthPitch),
	)
}

func (c *ID3D11DeviceContext) ClearRenderTargetView(rtv unsafe.Pointer, rgba [4]float32) {
	_, _, _ = syscall.SyscallN(
		c.vtbl.ClearRenderTargetView,
		uintptr(unsafe.Pointer(c)),
		uintptr(rtv),
		uintptr(unsafe.Pointer(&rgba[0])),
	)
}

func (c *ID3D11DeviceContext) ClearState() {
	_, _, _ = syscall.SyscallN(c.vtbl.ClearState, uintptr(unsafe.Pointer(c)))
}

func (c *ID3D11DeviceContext) Flush() {
	_, _, _ = syscall.SyscallN(c.vtbl.Flush, uintptr(unsafe.Pointer(c)))
}

// Win32 / D3D11 C-compatible struct layouts (amd64)

type dxgiRational struct {
	Numerator   uint32
	Denominator uint32
}

type dxgiModeDesc struct {
	Width            uint32
	Height           uint32
	RefreshRate      dxgiRational
	Format           uint32
	ScanlineOrdering uint32
	Scaling          uint32
}

type dxgiSampleDesc struct {
	Count   uint32
	Quality uint32
}

type dxgiSwapChainDesc struct {
	BufferDesc   dxgiModeDesc
	SampleDesc   dxgiSampleDesc
	BufferUsage  uint32
	BufferCount  uint32
	OutputWindow uintptr
	Windowed     int32
	SwapEffect   uint32
	Flags        uint32
}

type D3D11BufferDesc struct {
	ByteWidth           uint32
	Usage               uint32
	BindFlags           uint32
	CPUAccessFlags      uint32
	MiscFlags           uint32
	StructureByteStride uint32
}

type D3D11SubresourceData struct {
	PSysMem          unsafe.Pointer
	SysMemPitch      uint32
	SysMemSlicePitch uint32
}

type D3D11MappedSubresource struct {
	PData      unsafe.Pointer
	RowPitch   uint32
	DepthPitch uint32
}

type D3D11Texture2DDesc struct {
	Width          uint32
	Height         uint32
	MipLevels      uint32
	ArraySize      uint32
	Format         uint32
	SampleDesc     dxgiSampleDesc
	Usage          uint32
	BindFlags      uint32
	CPUAccessFlags uint32
	MiscFlags      uint32
}

type D3D11InputElementDesc struct {
	SemanticName         *byte
	SemanticIndex        uint32
	Format               uint32
	InputSlot            uint32
	AlignedByteOffset    uint32
	InputSlotClass       uint32
	InstanceDataStepRate uint32
}

type D3D11RenderTargetBlendDesc struct {
	BlendEnable           int32
	SrcBlend              uint32
	DestBlend             uint32
	BlendOp               uint32
	SrcBlendAlpha         uint32
	DestBlendAlpha        uint32
	BlendOpAlpha          uint32
	RenderTargetWriteMask uint8
	_                     [3]byte
}

type D3D11BlendDesc struct {
	AlphaToCoverageEnable  int32
	IndependentBlendEnable int32
	RenderTarget           [8]D3D11RenderTargetBlendDesc
}

type D3D11RasterizerDesc struct {
	FillMode              uint32
	CullMode              uint32
	FrontCounterClockwise int32
	DepthBias             int32
	DepthBiasClamp        float32
	SlopeScaledDepthBias  float32
	DepthClipEnable       int32
	ScissorEnable         int32
	MultisampleEnable     int32
	AntialiasedLineEnable int32
}

type D3D11SamplerDesc struct {
	Filter         uint32
	AddressU       uint32
	AddressV       uint32
	AddressW       uint32
	MipLODBias     float32
	MaxAnisotropy  uint32
	ComparisonFunc uint32
	BorderColor    [4]float32
	MinLOD         float32
	MaxLOD         float32
}

type D3D11Viewport struct {
	TopLeftX float32
	TopLeftY float32
	Width    float32
	Height   float32
	MinDepth float32
	MaxDepth float32
}

// DeviceBundle holds initialized D3D11 device, immediate context, and swap chain.
// Automatically falls back from HARDWARE to WARP software rasterizer.
type DeviceBundle struct {
	Device    *ID3D11Device
	Context   *ID3D11DeviceContext
	SwapChain *IDXGISwapChain
	IsWARP    bool
}

func CreateDeviceAndSwapChain(hwnd uintptr, width, height uint32) (*DeviceBundle, error) {
	if width == 0 {
		width = 1
	}
	if height == 0 {
		height = 1
	}

	swapEffects := []uint32{DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_SWAP_EFFECT_DISCARD}
	drivers := []uint32{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP}
	var lastHR uint32

	for _, drv := range drivers {
		for _, effect := range swapEffects {
			desc := dxgiSwapChainDesc{
				BufferDesc: dxgiModeDesc{
					Width:  width,
					Height: height,
					Format: DXGI_FORMAT_B8G8R8A8_UNORM,
				},
				SampleDesc:   dxgiSampleDesc{Count: 1, Quality: 0},
				BufferUsage:  DXGI_USAGE_RENDER_TARGET_OUTPUT,
				BufferCount:  2,
				OutputWindow: hwnd,
				Windowed:     1,
				SwapEffect:   effect,
			}

			var dev *ID3D11Device
			var ctx *ID3D11DeviceContext
			var sc *IDXGISwapChain
			var featLevel uint32

			hr, _, _ := procD3D11CreateDeviceSwap.Call(
				0,
				uintptr(drv),
				0,
				0,
				0,
				0,
				D3D11_SDK_VERSION,
				uintptr(unsafe.Pointer(&desc)),
				uintptr(unsafe.Pointer(&sc)),
				uintptr(unsafe.Pointer(&dev)),
				uintptr(unsafe.Pointer(&featLevel)),
				uintptr(unsafe.Pointer(&ctx)),
			)
			if int32(hr) >= 0 {
				return &DeviceBundle{
					Device:    dev,
					Context:   ctx,
					SwapChain: sc,
					IsWARP:    drv == D3D_DRIVER_TYPE_WARP,
				}, nil
			}
			lastHR = uint32(hr)
		}
	}
	return nil, fmt.Errorf("D3D11CreateDeviceAndSwapChain failed on both HARDWARE and WARP, last HRESULT=0x%x", lastHR)
}

func (b *DeviceBundle) Trim() {
	if b == nil || b.Device == nil || b.Context == nil {
		return
	}
	b.Context.ClearState()
	b.Context.Flush()
	if dxgi3Ptr, err := comQueryInterface(unsafe.Pointer(b.Device), &IID_IDXGIDevice3); err == nil && dxgi3Ptr != nil {
		dxgi3 := (*idxgiDevice3)(dxgi3Ptr)
		dxgi3.Trim()
		comRelease(dxgi3Ptr)
	}
}

func (b *DeviceBundle) Close() {
	if b == nil {
		return
	}
	if b.SwapChain != nil {
		b.SwapChain.Release()
		b.SwapChain = nil
	}
	if b.Context != nil {
		b.Context.Release()
		b.Context = nil
	}
	if b.Device != nil {
		b.Device.Release()
		b.Device = nil
	}
}
