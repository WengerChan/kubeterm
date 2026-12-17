package terminal

import "fmt"

// Modifier bitmask for keyboard input encoding.
type Modifiers uint8

const (
	ModShift Modifiers = 1 << iota
	ModAlt
	ModCtrl
)

// Common Win32 Virtual-Key codes (subset used by terminal key encoding).
const (
	VKBack   uint32 = 0x08
	VKTab    uint32 = 0x09
	VKReturn uint32 = 0x0D
	VKEscape uint32 = 0x1B
	VKPrior  uint32 = 0x21 // Page Up
	VKNext   uint32 = 0x22 // Page Down
	VKEnd    uint32 = 0x23
	VKHome   uint32 = 0x24
	VKLeft   uint32 = 0x25
	VKUp     uint32 = 0x26
	VKRight  uint32 = 0x27
	VKDown   uint32 = 0x28
	VKInsert uint32 = 0x2D
	VKDelete uint32 = 0x2E
	VKF1     uint32 = 0x70
	VKF2     uint32 = 0x71
	VKF3     uint32 = 0x72
	VKF4     uint32 = 0x73
	VKF5     uint32 = 0x74
	VKF6     uint32 = 0x75
	VKF7     uint32 = 0x76
	VKF8     uint32 = 0x77
	VKF9     uint32 = 0x78
	VKF10    uint32 = 0x79
	VKF11    uint32 = 0x7A
	VKF12    uint32 = 0x7B
)

// EncodeKey translates a Win32 virtual key + modifier state into an xterm/VT byte sequence.
// Returns nil if the key should be handled by WM_CHAR instead.
func EncodeKey(vk uint32, mods Modifiers, appCursor bool) []byte {
	csiMod := xtermModParam(mods)

	// Arrow keys (respecting DECCKM when unmodified)
	switch vk {
	case VKUp:
		return encodeCursorKey('A', csiMod, appCursor)
	case VKDown:
		return encodeCursorKey('B', csiMod, appCursor)
	case VKRight:
		return encodeCursorKey('C', csiMod, appCursor)
	case VKLeft:
		return encodeCursorKey('D', csiMod, appCursor)
	case VKHome:
		return encodeCursorKey('H', csiMod, appCursor)
	case VKEnd:
		return encodeCursorKey('F', csiMod, appCursor)
	case VKInsert:
		return encodeTildeKey(2, csiMod)
	case VKDelete:
		return encodeTildeKey(3, csiMod)
	case VKPrior:
		return encodeTildeKey(5, csiMod)
	case VKNext:
		return encodeTildeKey(6, csiMod)
	case VKBack:
		if mods&ModAlt != 0 {
			return []byte{0x1B, 0x7F}
		}
		if mods&ModCtrl != 0 {
			return []byte{0x08}
		}
		return []byte{0x7F}
	case VKTab:
		if mods&ModShift != 0 {
			return []byte("\x1b[Z")
		}
		return []byte{'\t'}
	case VKReturn:
		if mods&ModAlt != 0 {
			return []byte("\x1b\r")
		}
		return []byte{'\r'}
	case VKEscape:
		return []byte{0x1B}
	case VKF1:
		return encodeSS3OrCSI('P', csiMod)
	case VKF2:
		return encodeSS3OrCSI('Q', csiMod)
	case VKF3:
		return encodeSS3OrCSI('R', csiMod)
	case VKF4:
		return encodeSS3OrCSI('S', csiMod)
	case VKF5:
		return encodeTildeKey(15, csiMod)
	case VKF6:
		return encodeTildeKey(17, csiMod)
	case VKF7:
		return encodeTildeKey(18, csiMod)
	case VKF8:
		return encodeTildeKey(19, csiMod)
	case VKF9:
		return encodeTildeKey(20, csiMod)
	case VKF10:
		return encodeTildeKey(21, csiMod)
	case VKF11:
		return encodeTildeKey(23, csiMod)
	case VKF12:
		return encodeTildeKey(24, csiMod)
	}

	// Ctrl+A .. Ctrl+Z (when Shift is not held for terminal shortcuts)
	if mods&ModCtrl != 0 && mods&ModAlt == 0 && vk >= 'A' && vk <= 'Z' {
		return []byte{byte(vk - 'A' + 1)}
	}
	return nil
}

// EncodeChar encodes a Unicode rune (from WM_CHAR or IME) with optional Alt prefix.
func EncodeChar(r rune, mods Modifiers) []byte {
	if r == 0 {
		return nil
	}
	if mods&ModAlt != 0 && mods&ModCtrl == 0 {
		return append([]byte{0x1B}, []byte(string(r))...)
	}
	return []byte(string(r))
}

// EncodePaste wraps pasted text in bracketed paste markers when DECSET 2004 is enabled.
func EncodePaste(text string, bracketed bool) []byte {
	if !bracketed {
		return []byte(text)
	}
	out := make([]byte, 0, len(text)+12)
	out = append(out, "\x1b[200~"...)
	out = append(out, text...)
	out = append(out, "\x1b[201~"...)
	return out
}

func xtermModParam(m Modifiers) int {
	v := 1
	if m&ModShift != 0 {
		v += 1
	}
	if m&ModAlt != 0 {
		v += 2
	}
	if m&ModCtrl != 0 {
		v += 4
	}
	return v
}

func encodeCursorKey(final byte, mod int, appCursor bool) []byte {
	if mod > 1 {
		return []byte(fmt.Sprintf("\x1b[1;%d%c", mod, final))
	}
	if appCursor {
		return []byte{0x1B, 'O', final}
	}
	return []byte{0x1B, '[', final}
}

func encodeSS3OrCSI(final byte, mod int) []byte {
	if mod > 1 {
		return []byte(fmt.Sprintf("\x1b[1;%d%c", mod, final))
	}
	return []byte{0x1B, 'O', final}
}

func encodeTildeKey(code, mod int) []byte {
	if mod > 1 {
		return []byte(fmt.Sprintf("\x1b[%d;%d~", code, mod))
	}
	return []byte(fmt.Sprintf("\x1b[%d~", code))
}
