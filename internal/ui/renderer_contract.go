package ui

// RectInstance 对应 Pass 1 纯色矩形（单元格背景、选区、光标、弹层底板）的 GPU 实例数据（16-byte 对齐）。
type RectInstance struct {
	PosX, PosY     float32 // 像素坐标（左上角）
	Width, Height  float32 // 像素宽高
	R, G, B, A     float32 // RGBA 归一化颜色 [0.0, 1.0]
	CornerRadiusPx float32 // 圆角半径（普通单元格为 0，弹层/标签按钮 > 0）
	_              [3]float32
}

// GlyphInstance 对应 Pass 2 字形图集单次批量绘制的 GPU 实例数据（16-byte 对齐）。
type GlyphInstance struct {
	PosX, PosY    float32 // 目标像素坐标
	Width, Height float32 // 字形实际像素宽高
	U0, V0        float32 // 图集纹理 UV 左上角
	U1, V1        float32 // 图集纹理 UV 右下角
	R, G, B, A    float32 // 文字前景色
}

// ViewportCB 对应 HLSL 常量缓冲 cbuffer ViewportCB : register(b0)（16-byte 对齐）。
type ViewportCB struct {
	ViewportWidth  float32
	ViewportHeight float32
	GammaPower     float32 // 1.45 when gamma sharpening is enabled, 1.0 otherwise
	_              float32
}

// Renderer defines the GPU rendering contract implemented by internal/ui/d3d11.
type Renderer interface {
	Init(hwnd uintptr, width, height uint32, dpi float32) error
	Resize(width, height uint32, dpi float32) error
	CellSize() (cellW, cellH float32)
	SetGammaBlend(enabled bool)
	RenderFrame(clearRGBA [4]float32, rects []RectInstance, glyphs []GlyphInstance) error
	TrimMemory()
	Close()
}
