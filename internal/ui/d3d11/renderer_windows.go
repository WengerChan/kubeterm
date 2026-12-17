//go:build windows

package d3d11

import (
	"fmt"
	"os"
	"path/filepath"
	"unsafe"

	"kubeterm/internal/ui"
)

const (
	defaultRectCapacity  = 4096
	defaultGlyphCapacity = 8192
)

// Renderer implements ui.Renderer using 2-Pass Instanced Direct3D 11 rendering (with WARP fallback).
type Renderer struct {
	shadersDir string
	atlas      *ui.GlyphAtlas

	bundle *DeviceBundle
	rtv    unsafe.Pointer

	viewportCB unsafe.Pointer
	blendState unsafe.Pointer
	rastState  unsafe.Pointer
	sampler    unsafe.Pointer

	// Pass 1: Rectangles + Rounded SDF
	bgVS          unsafe.Pointer
	bgPS          unsafe.Pointer
	bgLayout      unsafe.Pointer
	rectBuf       unsafe.Pointer
	rectBufCap    int

	// Pass 2: Glyph Atlas
	glyphVS       unsafe.Pointer
	glyphPS       unsafe.Pointer
	glyphLayout   unsafe.Pointer
	glyphBuf      unsafe.Pointer
	glyphBufCap   int
	atlasTex      unsafe.Pointer
	atlasSRV      unsafe.Pointer
	atlasW        int
	atlasH        int
	atlasVersion  uint64

	width      uint32
	height     uint32
	dpi        float32
	gammaBlend bool
}

// NewRenderer creates an uninitialized D3D11 renderer bound to the provided shader directory and glyph atlas.
func NewRenderer(shadersDir string, atlas *ui.GlyphAtlas) *Renderer {
	return &Renderer{
		shadersDir: shadersDir,
		atlas:      atlas,
		gammaBlend: true,
	}
}

// IsWARP reports whether the renderer fell back to the Microsoft WARP software rasterizer.
func (r *Renderer) IsWARP() bool {
	return r.bundle != nil && r.bundle.IsWARP
}

// Init creates the D3D11 device/swapchain, compiles both HLSL passes, and allocates GPU buffers.
func (r *Renderer) Init(hwnd uintptr, width, height uint32, dpi float32) error {
	if width == 0 {
		width = 1
	}
	if height == 0 {
		height = 1
	}
	r.width = width
	r.height = height
	r.dpi = dpi

	bundle, err := CreateDeviceAndSwapChain(hwnd, width, height)
	if err != nil {
		return err
	}
	r.bundle = bundle

	if err := r.createRenderTarget(); err != nil {
		r.Close()
		return err
	}
	if err := r.createPipelineStates(); err != nil {
		r.Close()
		return err
	}
	if err := r.createShaders(); err != nil {
		r.Close()
		return err
	}
	if err := r.ensureRectBuffer(defaultRectCapacity); err != nil {
		r.Close()
		return err
	}
	if err := r.ensureGlyphBuffer(defaultGlyphCapacity); err != nil {
		r.Close()
		return err
	}
	return nil
}

func (r *Renderer) createRenderTarget() error {
	if r.rtv != nil {
		comRelease(r.rtv)
		r.rtv = nil
	}
	backBuf, err := r.bundle.SwapChain.GetBackBuffer()
	if err != nil {
		return err
	}
	defer comRelease(backBuf)

	rtv, err := r.bundle.Device.CreateRenderTargetView(backBuf)
	if err != nil {
		return err
	}
	r.rtv = rtv
	return nil
}

func (r *Renderer) createPipelineStates() error {
	// Viewport constant buffer (16-byte aligned)
	cbDesc := D3D11BufferDesc{
		ByteWidth:      uint32(unsafe.Sizeof(ui.ViewportCB{})),
		Usage:          D3D11_USAGE_DYNAMIC,
		BindFlags:      D3D11_BIND_CONSTANT_BUFFER,
		CPUAccessFlags: D3D11_CPU_ACCESS_WRITE,
	}
	cb, err := r.bundle.Device.CreateBuffer(&cbDesc, nil)
	if err != nil {
		return err
	}
	r.viewportCB = cb

	// Standard alpha blending (SrcAlpha, InvSrcAlpha)
	var bDesc D3D11BlendDesc
	bDesc.RenderTarget[0] = D3D11RenderTargetBlendDesc{
		BlendEnable:           1,
		SrcBlend:              D3D11_BLEND_SRC_ALPHA,
		DestBlend:             D3D11_BLEND_INV_SRC_ALPHA,
		BlendOp:               D3D11_BLEND_OP_ADD,
		SrcBlendAlpha:         D3D11_BLEND_ONE,
		DestBlendAlpha:        D3D11_BLEND_INV_SRC_ALPHA,
		BlendOpAlpha:          D3D11_BLEND_OP_ADD,
		RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL,
	}
	bs, err := r.bundle.Device.CreateBlendState(&bDesc)
	if err != nil {
		return err
	}
	r.blendState = bs

	// Cull-none solid rasterizer
	rDesc := D3D11RasterizerDesc{
		FillMode:        D3D11_FILL_SOLID,
		CullMode:        D3D11_CULL_NONE,
		DepthClipEnable: 1,
	}
	rs, err := r.bundle.Device.CreateRasterizerState(&rDesc)
	if err != nil {
		return err
	}
	r.rastState = rs

	// Linear clamp sampler for glyph atlas
	sDesc := D3D11SamplerDesc{
		Filter:         D3D11_FILTER_MIN_MAG_MIP_LINEAR,
		AddressU:       D3D11_TEXTURE_ADDRESS_CLAMP,
		AddressV:       D3D11_TEXTURE_ADDRESS_CLAMP,
		AddressW:       D3D11_TEXTURE_ADDRESS_CLAMP,
		ComparisonFunc: D3D11_COMPARISON_NEVER,
		MaxLOD:         3.402823466e+38,
	}
	ss, err := r.bundle.Device.CreateSamplerState(&sDesc)
	if err != nil {
		return err
	}
	r.sampler = ss
	return nil
}

func (r *Renderer) createShaders() error {
	bgSrc := r.loadShaderSource("bg_shader.hlsl", fallbackBGShaderHLSL)
	glyphSrc := r.loadShaderSource("glyph_shader.hlsl", fallbackGlyphShaderHLSL)

	bgVSCode, err := CompileShader(bgSrc, "VSMain", "vs_5_0")
	if err != nil {
		return err
	}
	bgPSCode, err := CompileShader(bgSrc, "PSMain", "ps_5_0")
	if err != nil {
		return err
	}
	r.bgVS, err = r.bundle.Device.CreateVertexShader(bgVSCode)
	if err != nil {
		return err
	}
	r.bgPS, err = r.bundle.Device.CreatePixelShader(bgPSCode)
	if err != nil {
		return err
	}

	semPos := []byte("INST_POS\x00")
	semSize := []byte("INST_SIZE\x00")
	semColor := []byte("INST_COLOR\x00")
	semRadius := []byte("INST_RADIUS\x00")
	semUV := []byte("INST_UV\x00")

	bgElems := []D3D11InputElementDesc{
		{SemanticName: &semPos[0], Format: DXGI_FORMAT_R32G32_FLOAT, InputSlot: 1, AlignedByteOffset: 0, InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA, InstanceDataStepRate: 1},
		{SemanticName: &semSize[0], Format: DXGI_FORMAT_R32G32_FLOAT, InputSlot: 1, AlignedByteOffset: 8, InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA, InstanceDataStepRate: 1},
		{SemanticName: &semColor[0], Format: DXGI_FORMAT_R32G32B32A32_FLOAT, InputSlot: 1, AlignedByteOffset: 16, InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA, InstanceDataStepRate: 1},
		{SemanticName: &semRadius[0], Format: DXGI_FORMAT_R32_FLOAT, InputSlot: 1, AlignedByteOffset: 32, InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA, InstanceDataStepRate: 1},
	}
	r.bgLayout, err = r.bundle.Device.CreateInputLayout(bgElems, bgVSCode)
	if err != nil {
		return err
	}

	glyphVSCode, err := CompileShader(glyphSrc, "VSMain", "vs_5_0")
	if err != nil {
		return err
	}
	glyphPSCode, err := CompileShader(glyphSrc, "PSMain", "ps_5_0")
	if err != nil {
		return err
	}
	r.glyphVS, err = r.bundle.Device.CreateVertexShader(glyphVSCode)
	if err != nil {
		return err
	}
	r.glyphPS, err = r.bundle.Device.CreatePixelShader(glyphPSCode)
	if err != nil {
		return err
	}

	glyphElems := []D3D11InputElementDesc{
		{SemanticName: &semPos[0], Format: DXGI_FORMAT_R32G32_FLOAT, InputSlot: 1, AlignedByteOffset: 0, InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA, InstanceDataStepRate: 1},
		{SemanticName: &semSize[0], Format: DXGI_FORMAT_R32G32_FLOAT, InputSlot: 1, AlignedByteOffset: 8, InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA, InstanceDataStepRate: 1},
		{SemanticName: &semUV[0], Format: DXGI_FORMAT_R32G32B32A32_FLOAT, InputSlot: 1, AlignedByteOffset: 16, InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA, InstanceDataStepRate: 1},
		{SemanticName: &semColor[0], Format: DXGI_FORMAT_R32G32B32A32_FLOAT, InputSlot: 1, AlignedByteOffset: 32, InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA, InstanceDataStepRate: 1},
	}
	r.glyphLayout, err = r.bundle.Device.CreateInputLayout(glyphElems, glyphVSCode)
	if err != nil {
		return err
	}
	return nil
}

func (r *Renderer) loadShaderSource(filename, fallback string) string {
	if r.shadersDir != "" {
		if data, err := os.ReadFile(filepath.Join(r.shadersDir, filename)); err == nil && len(data) > 0 {
			return string(data)
		}
	}
	return fallback
}

func (r *Renderer) ensureRectBuffer(count int) error {
	if count <= r.rectBufCap && r.rectBuf != nil {
		return nil
	}
	newCap := r.rectBufCap
	if newCap == 0 {
		newCap = defaultRectCapacity
	}
	for newCap < count {
		newCap *= 2
	}
	if r.rectBuf != nil {
		comRelease(r.rectBuf)
		r.rectBuf = nil
	}
	desc := D3D11BufferDesc{
		ByteWidth:      uint32(newCap) * uint32(unsafe.Sizeof(ui.RectInstance{})),
		Usage:          D3D11_USAGE_DYNAMIC,
		BindFlags:      D3D11_BIND_VERTEX_BUFFER,
		CPUAccessFlags: D3D11_CPU_ACCESS_WRITE,
	}
	buf, err := r.bundle.Device.CreateBuffer(&desc, nil)
	if err != nil {
		return err
	}
	r.rectBuf = buf
	r.rectBufCap = newCap
	return nil
}

func (r *Renderer) ensureGlyphBuffer(count int) error {
	if count <= r.glyphBufCap && r.glyphBuf != nil {
		return nil
	}
	newCap := r.glyphBufCap
	if newCap == 0 {
		newCap = defaultGlyphCapacity
	}
	for newCap < count {
		newCap *= 2
	}
	if r.glyphBuf != nil {
		comRelease(r.glyphBuf)
		r.glyphBuf = nil
	}
	desc := D3D11BufferDesc{
		ByteWidth:      uint32(newCap) * uint32(unsafe.Sizeof(ui.GlyphInstance{})),
		Usage:          D3D11_USAGE_DYNAMIC,
		BindFlags:      D3D11_BIND_VERTEX_BUFFER,
		CPUAccessFlags: D3D11_CPU_ACCESS_WRITE,
	}
	buf, err := r.bundle.Device.CreateBuffer(&desc, nil)
	if err != nil {
		return err
	}
	r.glyphBuf = buf
	r.glyphBufCap = newCap
	return nil
}

func (r *Renderer) syncAtlasTexture() error {
	if r.atlas == nil {
		return nil
	}
	pixels, w, h, ver, dirty := r.atlas.TakePixels()
	if !dirty && r.atlasTex != nil {
		return nil
	}
	if len(pixels) == 0 {
		return nil
	}

	if r.atlasTex == nil || r.atlasW != w || r.atlasH != h || r.atlasVersion != ver {
		if r.atlasSRV != nil {
			comRelease(r.atlasSRV)
			r.atlasSRV = nil
		}
		if r.atlasTex != nil {
			comRelease(r.atlasTex)
			r.atlasTex = nil
		}
		texDesc := D3D11Texture2DDesc{
			Width:      uint32(w),
			Height:     uint32(h),
			MipLevels:  1,
			ArraySize:  1,
			Format:     DXGI_FORMAT_R8_UNORM,
			SampleDesc: dxgiSampleDesc{Count: 1, Quality: 0},
			Usage:      D3D11_USAGE_DEFAULT,
			BindFlags:  D3D11_BIND_SHADER_RESOURCE,
		}
		initData := D3D11SubresourceData{
			PSysMem:     unsafe.Pointer(&pixels[0]),
			SysMemPitch: uint32(w),
		}
		tex, err := r.bundle.Device.CreateTexture2D(&texDesc, &initData)
		if err != nil {
			return err
		}
		srv, err := r.bundle.Device.CreateShaderResourceView(tex)
		if err != nil {
			comRelease(tex)
			return err
		}
		r.atlasTex = tex
		r.atlasSRV = srv
		r.atlasW = w
		r.atlasH = h
		r.atlasVersion = ver
		return nil
	}

	r.bundle.Context.UpdateSubresource(r.atlasTex, 0, unsafe.Pointer(&pixels[0]), uint32(w), 0)
	return nil
}

// Resize resizes swapchain buffers and updates atlas DPI.
func (r *Renderer) Resize(width, height uint32, dpi float32) error {
	if r.bundle == nil {
		return nil
	}
	if width == 0 || height == 0 {
		return nil
	}
	r.width = width
	r.height = height
	r.dpi = dpi

	if r.atlas != nil && dpi > 0 {
		_ = r.atlas.UpdateDPI(dpi)
	}

	r.bundle.Context.OMSetRenderTargets(nil)
	if r.rtv != nil {
		comRelease(r.rtv)
		r.rtv = nil
	}
	if err := r.bundle.SwapChain.ResizeBuffers(0, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, 0); err != nil {
		return err
	}
	return r.createRenderTarget()
}

// CellSize returns the active monospace cell width and height from the glyph atlas.
func (r *Renderer) SetGammaBlend(enabled bool) {
	r.gammaBlend = enabled
}

func (r *Renderer) CellSize() (float32, float32) {
	if r.atlas == nil {
		return 8, 16
	}
	return r.atlas.CellSize()
}

// RenderFrame executes the 2-Pass Instanced pipeline (Pass 1 Rects -> Pass 2 Glyphs -> Present).
func (r *Renderer) RenderFrame(clearRGBA [4]float32, rects []ui.RectInstance, glyphs []ui.GlyphInstance) error {
	if r.bundle == nil || r.rtv == nil {
		return fmt.Errorf("renderer not initialized")
	}

	ctx := r.bundle.Context

	// Upload ViewportCB
	mappedCB, err := ctx.Map(r.viewportCB, 0, D3D11_MAP_WRITE_DISCARD, 0)
	if err != nil {
		return err
	}
	cbData := (*ui.ViewportCB)(mappedCB.PData)
	cbData.ViewportWidth = float32(r.width)
	cbData.ViewportHeight = float32(r.height)
	if r.gammaBlend {
		cbData.GammaPower = 1.45
	} else {
		cbData.GammaPower = 1.0
	}
	ctx.Unmap(r.viewportCB, 0)

	// Bind common pipeline state
	vp := D3D11Viewport{
		Width:    float32(r.width),
		Height:   float32(r.height),
		MaxDepth: 1.0,
	}
	ctx.OMSetRenderTargets(r.rtv)
	ctx.OMSetBlendState(r.blendState)
	ctx.RSSetState(r.rastState)
	ctx.RSSetViewports(&vp)
	ctx.ClearRenderTargetView(r.rtv, clearRGBA)
	ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP)
	ctx.VSSetConstantBuffers(0, r.viewportCB)
	ctx.PSSetConstantBuffers(0, r.viewportCB)

	// Pass 1: Background rectangles, selection highlights, cursor, and rounded overlays
	if len(rects) > 0 {
		if err := r.ensureRectBuffer(len(rects)); err != nil {
			return err
		}
		mapped, err := ctx.Map(r.rectBuf, 0, D3D11_MAP_WRITE_DISCARD, 0)
		if err != nil {
			return err
		}
		byteLen := len(rects) * int(unsafe.Sizeof(ui.RectInstance{}))
		src := unsafe.Slice((*byte)(unsafe.Pointer(&rects[0])), byteLen)
		dst := unsafe.Slice((*byte)(mapped.PData), byteLen)
		copy(dst, src)
		ctx.Unmap(r.rectBuf, 0)

		ctx.IASetInputLayout(r.bgLayout)
		ctx.IASetVertexBuffer(1, r.rectBuf, uint32(unsafe.Sizeof(ui.RectInstance{})), 0)
		ctx.VSSetShader(r.bgVS)
		ctx.PSSetShader(r.bgPS)
		ctx.DrawInstanced(4, uint32(len(rects)), 0, 0)
	}

	// Pass 2: Glyph atlas instanced text rendering
	if len(glyphs) > 0 {
		if err := r.syncAtlasTexture(); err != nil {
			return err
		}
		if r.atlasSRV != nil {
			if err := r.ensureGlyphBuffer(len(glyphs)); err != nil {
				return err
			}
			mapped, err := ctx.Map(r.glyphBuf, 0, D3D11_MAP_WRITE_DISCARD, 0)
			if err != nil {
				return err
			}
			byteLen := len(glyphs) * int(unsafe.Sizeof(ui.GlyphInstance{}))
			src := unsafe.Slice((*byte)(unsafe.Pointer(&glyphs[0])), byteLen)
			dst := unsafe.Slice((*byte)(mapped.PData), byteLen)
			copy(dst, src)
			ctx.Unmap(r.glyphBuf, 0)

			ctx.IASetInputLayout(r.glyphLayout)
			ctx.IASetVertexBuffer(1, r.glyphBuf, uint32(unsafe.Sizeof(ui.GlyphInstance{})), 0)
			ctx.VSSetShader(r.glyphVS)
			ctx.PSSetShader(r.glyphPS)
			ctx.PSSetShaderResources(0, r.atlasSRV)
			ctx.PSSetSamplers(0, r.sampler)
			ctx.DrawInstanced(4, uint32(len(glyphs)), 0, 0)
		}
	}

	return r.bundle.SwapChain.Present(1, 0)
}

// TrimMemory releases transient GPU pipeline memory when minimized.
func (r *Renderer) TrimMemory() {
	if r.bundle != nil {
		r.bundle.Trim()
	}
}

// Close releases all COM interfaces cleanly.
func (r *Renderer) Close() {
	comRelease(r.atlasSRV)
	r.atlasSRV = nil
	comRelease(r.atlasTex)
	r.atlasTex = nil
	comRelease(r.glyphBuf)
	r.glyphBuf = nil
	comRelease(r.glyphLayout)
	r.glyphLayout = nil
	comRelease(r.glyphPS)
	r.glyphPS = nil
	comRelease(r.glyphVS)
	r.glyphVS = nil
	comRelease(r.rectBuf)
	r.rectBuf = nil
	comRelease(r.bgLayout)
	r.bgLayout = nil
	comRelease(r.bgPS)
	r.bgPS = nil
	comRelease(r.bgVS)
	r.bgVS = nil
	comRelease(r.sampler)
	r.sampler = nil
	comRelease(r.rastState)
	r.rastState = nil
	comRelease(r.blendState)
	r.blendState = nil
	comRelease(r.viewportCB)
	r.viewportCB = nil
	comRelease(r.rtv)
	r.rtv = nil
	if r.bundle != nil {
		r.bundle.Close()
		r.bundle = nil
	}
}

var _ ui.Renderer = (*Renderer)(nil)

const fallbackBGShaderHLSL = `
cbuffer ViewportCB : register(b0) {
    float2 viewportSize;
    float2 _pad;
};
struct VSInput {
    uint vertexID : SV_VertexID;
    float2 pos          : INST_POS;
    float2 size         : INST_SIZE;
    float4 color        : INST_COLOR;
    float  cornerRadius : INST_RADIUS;
};
struct PSInput {
    float4 position     : SV_Position;
    float4 color        : COLOR0;
    float2 localPos     : TEXCOORD0;
    float2 rectSize     : TEXCOORD1;
    float  cornerRadius : TEXCOORD2;
};
PSInput VSMain(VSInput input) {
    float2 unit = float2(input.vertexID & 1, (input.vertexID >> 1) & 1);
    float2 pixelPos = input.pos + unit * input.size;
    float2 ndc = (pixelPos / viewportSize) * float2(2.0, -2.0) + float2(-1.0, 1.0);
    PSInput output;
    output.position     = float4(ndc, 0.0, 1.0);
    output.color        = input.color;
    output.localPos     = unit * input.size;
    output.rectSize     = input.size;
    output.cornerRadius = input.cornerRadius;
    return output;
}
float4 PSMain(PSInput input) : SV_Target {
    if (input.cornerRadius <= 0.001) {
        return input.color;
    }
    float2 halfSize = input.rectSize * 0.5;
    float2 p = abs(input.localPos - halfSize) - (halfSize - input.cornerRadius);
    float dist = length(max(p, 0.0)) + min(max(p.x, p.y), 0.0) - input.cornerRadius;
    float alpha = 1.0 - smoothstep(-0.75, 0.75, dist);
    return float4(input.color.rgb, input.color.a * alpha);
}
`

const fallbackGlyphShaderHLSL = `
cbuffer ViewportCB : register(b0) {
    float2 viewportSize;
    float  gammaPower;
    float  _pad;
};
Texture2D<float> glyphAtlas : register(t0);
SamplerState     linearSamp : register(s0);
struct VSInput {
    uint vertexID : SV_VertexID;
    float2 pos   : INST_POS;
    float2 size  : INST_SIZE;
    float4 uv    : INST_UV;
    float4 color : INST_COLOR;
};
struct PSInput {
    float4 position : SV_Position;
    float2 uv       : TEXCOORD0;
    float4 color    : COLOR0;
};
PSInput VSMain(VSInput input) {
    float2 unit = float2(input.vertexID & 1, (input.vertexID >> 1) & 1);
    float2 pixelPos = input.pos + unit * input.size;
    float2 ndc = (pixelPos / viewportSize) * float2(2.0, -2.0) + float2(-1.0, 1.0);
    PSInput output;
    output.position = float4(ndc, 0.0, 1.0);
    output.uv       = lerp(input.uv.xy, input.uv.zw, unit);
    output.color    = input.color;
    return output;
}
float4 PSMain(PSInput input) : SV_Target {
    float coverage = glyphAtlas.Sample(linearSamp, input.uv);
    float g = (gammaPower > 0.1) ? gammaPower : 1.0;
    coverage = pow(saturate(coverage), 1.0 / g);
    return float4(input.color.rgb, input.color.a * coverage);
}
`
