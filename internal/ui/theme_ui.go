//go:build windows

package ui

// UITokens centralizes v5.0 minimalist flat UI Chrome color & geometry tokens (PRD v5.0 Section 4).
type UITokens struct {
	WindowBg      uint32
	SurfaceCard   uint32
	SurfaceSubtle uint32
	InputBg       uint32
	BorderDefault uint32
	AccentBlue    uint32
	ActionModify  uint32
	ActionDanger  uint32
	ActionOk      uint32
	TextPrimary   uint32
	TextMuted     uint32
	TextInverse   uint32
}

// DefaultUITokens returns the v5.0 minimalist flat UI Chrome tokens (COLORREF = 0x00BBGGRR).
func DefaultUITokens() UITokens {
	return UITokens{
		WindowBg:      rgbRef(0x18, 0x1B, 0x22),
		SurfaceCard:   rgbRef(0x21, 0x25, 0x2E),
		SurfaceSubtle: rgbRef(0x13, 0x16, 0x1C),
		InputBg:       rgbRef(0x15, 0x18, 0x1F),
		BorderDefault: rgbRef(0x32, 0x38, 0x46),
		AccentBlue:    rgbRef(0x3B, 0x82, 0xF6), // Active tab blue border & primary focus
		ActionModify:  rgbRef(0x61, 0xAF, 0xEF), // Matches modify.svg accent
		ActionDanger:  rgbRef(0xE0, 0x6C, 0x75), // Matches delete.svg red
		ActionOk:      rgbRef(0x2E, 0xA0, 0x43), // TEST OK green
		TextPrimary:   rgbRef(0xE6, 0xEC, 0xF5),
		TextMuted:     rgbRef(0x8B, 0x95, 0xA7),
		TextInverse:   rgbRef(0xFF, 0xFF, 0xFF),
	}
}
