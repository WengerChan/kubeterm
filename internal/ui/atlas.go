package ui

import (
	"fmt"
	"image"
	"image/draw"
	"math"
	"os"
	"path/filepath"
	"sync"

	"golang.org/x/image/font"
	"golang.org/x/image/font/basicfont"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"
)

const (
	initialAtlasSize = 1024
	maxAtlasSize     = 2048
	glyphPadding     = 2
)

// GlyphMetric stores the rasterized atlas UV rectangle and draw offset for a rune.
type GlyphMetric struct {
	Width   float32
	Height  float32
	OffsetX float32
	OffsetY float32
	U0, V0  float32
	U1, V1  float32
	Empty   bool
}

// GlyphAtlas rasterizes glyphs on CPU into a single-channel R8_UNORM texture atlas (zero CGO).
type GlyphAtlas struct {
	mu sync.Mutex

	primaryData  []byte
	fallbackData []byte
	primaryFace  font.Face
	fallbackFace font.Face

	fontsDir   string
	fontPath   string
	fontSizePt float64
	lineHeight float64
	dpi        float64
	cellW      float32
	cellH      float32
	ascent     float32

	width   int
	height  int
	pixels  []byte // R8_UNORM row-major alpha buffer
	cursorX int
	cursorY int
	rowH    int

	cache   map[rune]GlyphMetric
	dirty   bool
	version uint64
}

// NewGlyphAtlas loads primary + CJK fallback OpenType fonts (or Windows system fallbacks) and initializes a 1024x1024 atlas.
func NewGlyphAtlas(fontsDir string, fontSizePt float64, dpi float32) (*GlyphAtlas, error) {
	if fontSizePt <= 0 {
		fontSizePt = 11.0
	}
	if dpi <= 0 {
		dpi = 96.0
	}

	a := &GlyphAtlas{
		fontsDir:   fontsDir,
		fontSizePt: fontSizePt,
		lineHeight: 1.2,
		dpi:        float64(dpi),
		width:      initialAtlasSize,
		height:     initialAtlasSize,
		pixels:     make([]byte, initialAtlasSize*initialAtlasSize),
		cache:      make(map[rune]GlyphMetric, 256),
		dirty:      true,
		version:    1,
	}

	primaryCandidates := []string{
		filepath.Join(fontsDir, "JetBrainsMono-Regular.ttf"),
		`C:\Windows\Fonts\CascadiaMono.ttf`,
		`C:\Windows\Fonts\consola.ttf`,
	}
	for _, p := range primaryCandidates {
		if data, err := os.ReadFile(p); err == nil {
			a.primaryData = data
			break
		}
	}

	fallbackCandidates := []string{
		filepath.Join(fontsDir, "NotoSansMonoCJKsc-Regular.otf"),
		`C:\Windows\Fonts\msyh.ttc`,
		`C:\Windows\Fonts\simhei.ttf`,
	}
	for _, p := range fallbackCandidates {
		if data, err := os.ReadFile(p); err == nil {
			a.fallbackData = data
			break
		}
	}

	if err := a.rebuildFacesLocked(float64(dpi)); err != nil {
		return nil, err
	}
	return a, nil
}


// UpdateTypography live-updates font file, font size, line height, and DPI, rebuilding the atlas cache.
func (a *GlyphAtlas) UpdateTypography(fontPath string, fontSizePt, lineHeight float64, dpi float32) error {
	a.mu.Lock()
	defer a.mu.Unlock()
	if fontSizePt < 8 {
		fontSizePt = 11.5
	}
	if lineHeight < 1.0 {
		lineHeight = 1.2
	}
	if dpi <= 0 {
		dpi = float32(a.dpi)
	}
	changed := math.Abs(fontSizePt-a.fontSizePt) > 0.05 || math.Abs(lineHeight-a.lineHeight) > 0.01 || math.Abs(float64(dpi)-a.dpi) > 0.5 || fontPath != a.fontPath
	if !changed {
		return nil
	}
	if fontPath != a.fontPath {
		a.fontPath = fontPath
		if fontPath != "" {
			if data, err := os.ReadFile(fontPath); err == nil {
				a.primaryData = data
			}
		} else {
			for _, p := range []string{
				filepath.Join(a.fontsDir, "JetBrainsMono-Regular.ttf"),
				`C:\Windows\Fonts\CascadiaMono.ttf`,
				`C:\Windows\Fonts\consola.ttf`,
			} {
				if data, err := os.ReadFile(p); err == nil {
					a.primaryData = data
					break
				}
			}
		}
	}
	a.fontSizePt = fontSizePt
	a.lineHeight = lineHeight
	a.dpi = float64(dpi)
	return a.rebuildFacesLocked(a.dpi)
}

// UpdateDPI rebuilds font faces and clears the glyph cache when Per-Monitor DPI changes.
func (a *GlyphAtlas) UpdateDPI(dpi float32) error {
	a.mu.Lock()
	defer a.mu.Unlock()
	if dpi <= 0 {
		dpi = 96.0
	}
	if math.Abs(float64(dpi)-a.dpi) < 0.5 {
		return nil
	}
	a.dpi = float64(dpi)
	return a.rebuildFacesLocked(a.dpi)
}

func (a *GlyphAtlas) rebuildFacesLocked(dpi float64) error {
	if a.primaryFace != nil {
		_ = a.primaryFace.Close()
		a.primaryFace = nil
	}
	if a.fallbackFace != nil {
		_ = a.fallbackFace.Close()
		a.fallbackFace = nil
	}

	opts := &opentype.FaceOptions{
		Size:    a.fontSizePt,
		DPI:     dpi,
		Hinting: font.HintingFull,
	}

	if len(a.primaryData) > 0 {
		if f, err := parseOpenTypeFont(a.primaryData); err == nil {
			if face, err := opentype.NewFace(f, opts); err == nil {
				a.primaryFace = face
			}
		}
	}
	if a.primaryFace == nil {
		a.primaryFace = basicfont.Face7x13
	}

	if len(a.fallbackData) > 0 {
		if f, err := parseOpenTypeFont(a.fallbackData); err == nil {
			if face, err := opentype.NewFace(f, opts); err == nil {
				a.fallbackFace = face
			}
		}
	}

	m := a.primaryFace.Metrics()
	adv, ok := a.primaryFace.GlyphAdvance('M')
	if !ok || adv <= 0 {
		adv = fixed.I(8)
	}
	a.cellW = float32(math.Ceil(float64(adv) / 64.0))
	a.ascent = float32(math.Ceil(float64(m.Ascent) / 64.0))
	baseH := float64(m.Height) / 64.0
	if a.lineHeight >= 1.0 {
		baseH *= (a.lineHeight / 1.15)
	}
	lineH := float32(math.Ceil(baseH))
	if lineH < a.ascent+2 {
		lineH = a.ascent + 4
	}
	a.cellH = lineH

	// Reset atlas packing
	a.width = initialAtlasSize
	a.height = initialAtlasSize
	a.pixels = make([]byte, a.width*a.height)
	a.cursorX = glyphPadding
	a.cursorY = glyphPadding
	a.rowH = 0
	a.cache = make(map[rune]GlyphMetric, 256)
	a.dirty = true
	a.version++
	return nil
}

func parseOpenTypeFont(data []byte) (*opentype.Font, error) {
	if f, err := opentype.Parse(data); err == nil {
		return f, nil
	}
	col, err := opentype.ParseCollection(data)
	if err != nil {
		return nil, err
	}
	return col.Font(0)
}

// CellSize returns the monospace single-column cell width and line height in pixels.
func (a *GlyphAtlas) CellSize() (float32, float32) {
	a.mu.Lock()
	defer a.mu.Unlock()
	return a.cellW, a.cellH
}

// Lookup returns the cached GlyphMetric for r, rasterizing and packing it on demand.
func (a *GlyphAtlas) Lookup(r rune) GlyphMetric {
	a.mu.Lock()
	defer a.mu.Unlock()

	if m, ok := a.cache[r]; ok {
		return m
	}
	m := a.rasterizeLocked(r)
	a.cache[r] = m
	return m
}

func (a *GlyphAtlas) rasterizeLocked(r rune) GlyphMetric {
	if r == ' ' || r == 0 {
		return GlyphMetric{Empty: true}
	}

	face := a.selectFaceLocked(r)
	bounds, mask, maskp, _, ok := face.Glyph(fixed.P(0, 0), r)
	if !ok {
		return GlyphMetric{Empty: true}
	}

	gw := bounds.Dx()
	gh := bounds.Dy()
	if gw <= 0 || gh <= 0 {
		return GlyphMetric{Empty: true}
	}

	// Ensure space in atlas, growing from 1024 -> 2048 if needed.
	if a.cursorX+gw+glyphPadding > a.width {
		a.cursorX = glyphPadding
		a.cursorY += a.rowH + glyphPadding
		a.rowH = 0
	}
	if a.cursorY+gh+glyphPadding > a.height {
		if a.width < maxAtlasSize {
			a.growLocked()
		} else {
			// Atlas full at 2048x2048: reset packing cleanly
			a.pixels = make([]byte, a.width*a.height)
			a.cursorX = glyphPadding
			a.cursorY = glyphPadding
			a.rowH = 0
			a.cache = make(map[rune]GlyphMetric, 256)
			a.version++
		}
	}

	dstImg := &image.Alpha{
		Pix:    a.pixels,
		Stride: a.width,
		Rect:   image.Rect(0, 0, a.width, a.height),
	}
	dstRect := image.Rect(a.cursorX, a.cursorY, a.cursorX+gw, a.cursorY+gh)
	draw.DrawMask(dstImg, dstRect, image.Opaque, image.Point{}, mask, maskp, draw.Src)

	u0 := float32(a.cursorX) / float32(a.width)
	v0 := float32(a.cursorY) / float32(a.height)
	u1 := float32(a.cursorX+gw) / float32(a.width)
	v1 := float32(a.cursorY+gh) / float32(a.height)

	a.cursorX += gw + glyphPadding
	if gh > a.rowH {
		a.rowH = gh
	}
	a.dirty = true

	return GlyphMetric{
		Width:   float32(gw),
		Height:  float32(gh),
		OffsetX: float32(bounds.Min.X),
		OffsetY: a.ascent + float32(bounds.Min.Y),
		U0:      u0,
		V0:      v0,
		U1:      u1,
		V1:      v1,
	}
}

func (a *GlyphAtlas) selectFaceLocked(r rune) font.Face {
	if a.fallbackFace != nil && r > 0x00FF {
		if _, ok := a.fallbackFace.GlyphAdvance(r); ok {
			return a.fallbackFace
		}
	}
	if _, ok := a.primaryFace.GlyphAdvance(r); ok {
		return a.primaryFace
	}
	if a.fallbackFace != nil {
		return a.fallbackFace
	}
	return a.primaryFace
}

func (a *GlyphAtlas) growLocked() {
	newW := a.width * 2
	newH := a.height * 2
	if newW > maxAtlasSize {
		newW = maxAtlasSize
	}
	if newH > maxAtlasSize {
		newH = maxAtlasSize
	}
	newPixels := make([]byte, newW*newH)
	for y := 0; y < a.height; y++ {
		copy(newPixels[y*newW:y*newW+a.width], a.pixels[y*a.width:(y+1)*a.width])
	}
	scaleX := float32(a.width) / float32(newW)
	scaleY := float32(a.height) / float32(newH)
	for k, m := range a.cache {
		if !m.Empty {
			m.U0 *= scaleX
			m.U1 *= scaleX
			m.V0 *= scaleY
			m.V1 *= scaleY
			a.cache[k] = m
		}
	}
	a.width = newW
	a.height = newH
	a.pixels = newPixels
	a.dirty = true
	a.version++
}

// TakePixels returns the current R8_UNORM buffer if dirty, clearing the dirty flag.
func (a *GlyphAtlas) TakePixels() (pixels []byte, width, height int, version uint64, dirty bool) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if !a.dirty {
		return nil, a.width, a.height, a.version, false
	}
	a.dirty = false
	cp := make([]byte, len(a.pixels))
	copy(cp, a.pixels)
	return cp, a.width, a.height, a.version, true
}

// Close releases underlying OpenType font faces.
func (a *GlyphAtlas) Close() {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.primaryFace != nil && a.primaryFace != basicfont.Face7x13 {
		_ = a.primaryFace.Close()
		a.primaryFace = nil
	}
	if a.fallbackFace != nil {
		_ = a.fallbackFace.Close()
		a.fallbackFace = nil
	}
}

var _ = fmt.Sprintf
