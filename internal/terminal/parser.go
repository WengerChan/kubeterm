package terminal

import (
	"strconv"
	"strings"
	"unicode/utf8"
)

type parserState uint8

const (
	stateGround parserState = iota
	stateEscape
	stateEscapeIntermediate
	stateCSIEntry
	stateCSIParam
	stateOSCString
	stateOSCEsc
)

type vtParser struct {
	state       parserState
	utf8Buf     [utf8.UTFMax]byte
	utf8Len     int
	csiPrivate  byte
	csiParams   strings.Builder
	oscBuf      strings.Builder
	escInterm   byte
}

func (p *vtParser) reset() {
	p.state = stateGround
	p.utf8Len = 0
	p.csiPrivate = 0
	p.csiParams.Reset()
	p.oscBuf.Reset()
	p.escInterm = 0
}

func (p *vtParser) feed(emu *Emulator, data []byte) {
	for _, b := range data {
		p.step(emu, b)
	}
}

func (p *vtParser) step(emu *Emulator, b byte) {
	// Any state can handle CAN (0x18) / SUB (0x1A) to abort sequence
	if b == 0x18 || b == 0x1A {
		p.state = stateGround
		p.utf8Len = 0
		return
	}

	switch p.state {
	case stateGround:
		if p.utf8Len > 0 {
			if b&0xC0 == 0x80 {
				p.utf8Buf[p.utf8Len] = b
				p.utf8Len++
				if utf8.FullRune(p.utf8Buf[:p.utf8Len]) {
					r, _ := utf8.DecodeRune(p.utf8Buf[:p.utf8Len])
					p.utf8Len = 0
					emu.putRune(r)
				} else if p.utf8Len == utf8.UTFMax {
					p.utf8Len = 0
					emu.putRune(utf8.RuneError)
				}
				return
			}
			// Invalid continuation: flush replacement and reprocess current byte
			p.utf8Len = 0
			emu.putRune(utf8.RuneError)
		}

		if b == 0x1B { // ESC
			p.state = stateEscape
			p.escInterm = 0
			return
		}
		if b < 0x20 {
			emu.handleC0(b)
			return
		}
		if b == 0x7F {
			return
		}
		if b < 0x80 {
			emu.putRune(rune(b))
			return
		}
		// Start of multi-byte UTF-8 rune
		p.utf8Buf[0] = b
		p.utf8Len = 1

	case stateEscape:
		switch b {
		case '[':
			p.state = stateCSIEntry
			p.csiPrivate = 0
			p.csiParams.Reset()
		case ']':
			p.state = stateOSCString
			p.oscBuf.Reset()
		case '(', ')', '*', '+', '#':
			p.escInterm = b
			p.state = stateEscapeIntermediate
		case '7': // DECSC
			emu.saveCursor()
			p.state = stateGround
		case '8': // DECRC
			emu.restoreCursor()
			p.state = stateGround
		case 'D': // IND
			emu.indexDown()
			p.state = stateGround
		case 'M': // RI
			emu.reverseIndex()
			p.state = stateGround
		case 'E': // NEL
			emu.curCol = 0
			emu.wrapPending = false
			emu.indexDown()
			p.state = stateGround
		case 'c': // RIS (full reset)
			emu.resetLocked()
			p.state = stateGround
		case '=', '>': // DECKPAM / DECKPNM
			p.state = stateGround
		default:
			p.state = stateGround
		}

	case stateEscapeIntermediate:
		// Consume charset designation final byte (e.g. ESC ( B)
		p.state = stateGround

	case stateCSIEntry:
		if b == '?' || b == '>' || b == '=' || b == '!' {
			p.csiPrivate = b
			p.state = stateCSIParam
			return
		}
		p.state = stateCSIParam
		p.stepCSIParam(emu, b)

	case stateCSIParam:
		p.stepCSIParam(emu, b)

	case stateOSCString:
		if b == 0x07 { // BEL terminates OSC
			emu.handleOSC(p.oscBuf.String())
			p.oscBuf.Reset()
			p.state = stateGround
			return
		}
		if b == 0x1B {
			p.state = stateOSCEsc
			return
		}
		if p.oscBuf.Len() < 4096 {
			p.oscBuf.WriteByte(b)
		}

	case stateOSCEsc:
		if b == '\\' { // ST (ESC \)
			emu.handleOSC(p.oscBuf.String())
		}
		p.oscBuf.Reset()
		p.state = stateGround
	}
}

func (p *vtParser) stepCSIParam(emu *Emulator, b byte) {
	if b >= 0x30 && b <= 0x3F {
		if p.csiParams.Len() < 128 {
			p.csiParams.WriteByte(b)
		}
		return
	}
	if b >= 0x20 && b <= 0x2F {
		// Intermediate byte (e.g. space in DECSCUSR `CSI Ps SP q`)
		p.escInterm = b
		return
	}
	if b >= 0x40 && b <= 0x7E {
		params := parseCSIParams(p.csiParams.String())
		emu.handleCSI(p.csiPrivate, p.escInterm, b, params)
		p.escInterm = 0
		p.state = stateGround
		return
	}
	// Unexpected control inside CSI
	if b < 0x20 {
		emu.handleC0(b)
		return
	}
	p.state = stateGround
}

func parseCSIParams(raw string) []int {
	if raw == "" {
		return nil
	}
	// Normalize colon sub-parameters (e.g. 38:2::r:g:b) to semicolon form for SGR handling.
	normalized := strings.ReplaceAll(raw, ":", ";")
	parts := strings.Split(normalized, ";")
	out := make([]int, len(parts))
	for i, part := range parts {
		if part == "" {
			out[i] = 0
			continue
		}
		v, err := strconv.Atoi(part)
		if err != nil {
			out[i] = 0
		} else {
			out[i] = v
		}
	}
	return out
}
