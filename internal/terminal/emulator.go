package terminal

import (
	"fmt"
	"strings"
	"sync"

	"github.com/mattn/go-runewidth"
)

// CursorStyle controls the visual shape of the terminal cursor.
type CursorStyle uint8

const (
	CursorBlock CursorStyle = iota
	CursorBar
	CursorUnderline
)

// Selection represents a mouse text selection in viewport coordinates (row, col).
type Selection struct {
	Active   bool
	StartRow int
	StartCol int
	EndRow   int
	EndCol   int
}

// Normalized returns (r0, c0, r1, c1) with start <= end.
func (s Selection) Normalized() (int, int, int, int) {
	r0, c0, r1, c1 := s.StartRow, s.StartCol, s.EndRow, s.EndCol
	if r0 > r1 || (r0 == r1 && c0 > c1) {
		return r1, c1, r0, c0
	}
	return r0, c0, r1, c1
}

// Contains reports whether (row, col) is inside the active selection.
func (s Selection) Contains(row, col int) bool {
	if !s.Active {
		return false
	}
	r0, c0, r1, c1 := s.Normalized()
	if row < r0 || row > r1 {
		return false
	}
	if row == r0 && col < c0 {
		return false
	}
	if row == r1 && col > c1 {
		return false
	}
	return true
}

// Snapshot is an immutable view of the visible terminal screen for lock-free rendering.
type Snapshot struct {
	Cols          int
	Rows          int
	Lines         [][]Cell
	CursorRow     int
	CursorCol     int
	CursorVisible bool
	CursorStyle   CursorStyle
	Selection     Selection
	ScrollOffset  int
	InAltScreen   bool
	Title         string
	SyncUpdating  bool
}

type savedCursor struct {
	row  int
	col  int
	fg   Color
	bg   Color
	attr AttrFlags
}

// Emulator implements a thread-safe VT100/xterm terminal state machine.
type Emulator struct {
	mu sync.RWMutex

	primary    *Grid
	alt        *Grid
	inAlt      bool
	scrollback *RingBuffer
	parser     vtParser

	curRow      int
	curCol      int
	wrapPending bool
	curFG       Color
	curBG       Color
	curAttr     AttrFlags

	savedPrimary savedCursor
	savedAlt     savedCursor

	cursorVisible  bool
	cursorStyle    CursorStyle
	appCursorKeys  bool // DECCKM (?1)
	bracketedPaste bool // DECSET 2004
	syncUpdating   bool // DECSET 2026
	win32InputMode bool // DECSET 9001

	scrollOffset int
	selection    Selection
	title        string

	// Optional callbacks (invoked outside lock or queued safely)
	onReply func([]byte)
	onTitle func(string)
}

// NewEmulator creates a terminal emulator with cols x rows and scrollback capacity.
func NewEmulator(cols, rows, scrollbackLimit int) *Emulator {
	e := &Emulator{
		primary:       NewGrid(cols, rows),
		alt:           NewGrid(cols, rows),
		scrollback:    NewRingBuffer(scrollbackLimit),
		curFG:         DefaultColor(),
		curBG:         DefaultColor(),
		cursorVisible: true,
		cursorStyle:   CursorBlock,
		title:         "KubeTerm",
	}
	return e
}

// SetCallbacks sets optional reply (for DSR 6n) and window title change callbacks.
func (e *Emulator) SetCallbacks(onReply func([]byte), onTitle func(string)) {
	e.mu.Lock()
	defer e.mu.Unlock()
	e.onReply = onReply
	e.onTitle = onTitle
}

// Write parses raw ANSI/VT bytes emitted by ConPTY and updates the screen buffer.
func (e *Emulator) Write(data []byte) {
	e.mu.Lock()
	oldTitle := e.title
	e.parser.feed(e, data)
	newTitle := e.title
	titleCb := e.onTitle
	e.mu.Unlock()

	if titleCb != nil && newTitle != oldTitle {
		titleCb(newTitle)
	}
}

func (e *Emulator) activeGrid() *Grid {
	if e.inAlt {
		return e.alt
	}
	return e.primary
}

func (e *Emulator) resetLocked() {
	e.inAlt = false
	e.primary.ClearAll(DefaultColor(), DefaultColor())
	e.alt.ClearAll(DefaultColor(), DefaultColor())
	e.curRow = 0
	e.curCol = 0
	e.wrapPending = false
	e.curFG = DefaultColor()
	e.curBG = DefaultColor()
	e.curAttr = 0
	e.cursorVisible = true
	e.appCursorKeys = false
	e.bracketedPaste = false
	e.syncUpdating = false
	e.win32InputMode = false
	e.scrollOffset = 0
	e.parser.reset()
}

// Resize resizes both primary and alternate grids.
func (e *Emulator) Resize(cols, rows int) {
	e.mu.Lock()
	defer e.mu.Unlock()
	if cols < 1 {
		cols = 1
	}
	if rows < 1 {
		rows = 1
	}
	e.primary.Resize(cols, rows)
	e.alt.Resize(cols, rows)
	if e.curRow >= rows {
		e.curRow = rows - 1
	}
	if e.curCol >= cols {
		e.curCol = cols - 1
	}
	e.wrapPending = false
	e.selection.Active = false
}

func (e *Emulator) handleC0(b byte) {
	switch b {
	case '\r':
		e.curCol = 0
		e.wrapPending = false
	case '\n', '\v', '\f':
		e.indexDown()
	case '\b':
		e.wrapPending = false
		if e.curCol > 0 {
			e.curCol--
		}
	case '\t':
		e.wrapPending = false
		g := e.activeGrid()
		next := ((e.curCol / 8) + 1) * 8
		if next >= g.Cols {
			next = g.Cols - 1
		}
		e.curCol = next
	case 0x07:
		// BEL ignored visually
	}
}

func (e *Emulator) putRune(r rune) {
	g := e.activeGrid()
	w := runewidth.RuneWidth(r)
	if w <= 0 {
		// Combining mark: ignore zero-width overflow without shifting columns
		return
	}
	if w > 2 {
		w = 2
	}

	if e.wrapPending {
		e.curCol = 0
		e.wrapPending = false
		e.indexDown()
	}

	// If a wide character does not fit on the last column, wrap to next line.
	if w == 2 && e.curCol == g.Cols-1 {
		g.Cells[e.curRow][e.curCol] = BlankCell(e.curFG, e.curBG)
		e.curCol = 0
		e.indexDown()
	}

	// Clean up broken wide char if overwriting its second half.
	if g.Cells[e.curRow][e.curCol].Width == 0 && e.curCol > 0 {
		g.Cells[e.curRow][e.curCol-1] = BlankCell(e.curFG, e.curBG)
	}
	if g.Cells[e.curRow][e.curCol].Width == 2 && e.curCol+1 < g.Cols {
		g.Cells[e.curRow][e.curCol+1] = BlankCell(e.curFG, e.curBG)
	}

	g.Cells[e.curRow][e.curCol] = Cell{
		Rune:  r,
		Width: uint8(w),
		FG:    e.curFG,
		BG:    e.curBG,
		Attr:  e.curAttr,
	}

	if w == 2 && e.curCol+1 < g.Cols {
		if g.Cells[e.curRow][e.curCol+1].Width == 2 && e.curCol+2 < g.Cols {
			g.Cells[e.curRow][e.curCol+2] = BlankCell(e.curFG, e.curBG)
		}
		g.Cells[e.curRow][e.curCol+1] = Cell{
			Rune:  0,
			Width: 0,
			FG:    e.curFG,
			BG:    e.curBG,
			Attr:  e.curAttr,
		}
	}

	if e.curCol+w >= g.Cols {
		e.curCol = g.Cols - 1
		e.wrapPending = true
	} else {
		e.curCol += w
	}
}

func (e *Emulator) indexDown() {
	g := e.activeGrid()
	e.wrapPending = false
	if e.curRow == g.ScrollBottom {
		evicted := g.ScrollUp(1, DefaultColor(), e.curBG)
		if !e.inAlt && g.ScrollTop == 0 {
			for _, row := range evicted {
				e.scrollback.Push(row)
			}
			if e.scrollOffset > 0 {
				e.scrollOffset++
				if e.scrollOffset > e.scrollback.Len() {
					e.scrollOffset = e.scrollback.Len()
				}
			}
		}
		return
	}
	if e.curRow < g.Rows-1 {
		e.curRow++
	}
}

func (e *Emulator) reverseIndex() {
	g := e.activeGrid()
	e.wrapPending = false
	if e.curRow == g.ScrollTop {
		g.ScrollDown(1, DefaultColor(), e.curBG)
		return
	}
	if e.curRow > 0 {
		e.curRow--
	}
}

func (e *Emulator) saveCursor() {
	sc := savedCursor{
		row:  e.curRow,
		col:  e.curCol,
		fg:   e.curFG,
		bg:   e.curBG,
		attr: e.curAttr,
	}
	if e.inAlt {
		e.savedAlt = sc
	} else {
		e.savedPrimary = sc
	}
}

func (e *Emulator) restoreCursor() {
	sc := e.savedPrimary
	if e.inAlt {
		sc = e.savedAlt
	}
	g := e.activeGrid()
	e.curRow = clampInt(sc.row, 0, g.Rows-1)
	e.curCol = clampInt(sc.col, 0, g.Cols-1)
	e.curFG = sc.fg
	e.curBG = sc.bg
	e.curAttr = sc.attr
	e.wrapPending = false
}

func (e *Emulator) handleOSC(payload string) {
	codeStr, rest, ok := strings.Cut(payload, ";")
	if !ok {
		return
	}
	if codeStr == "0" || codeStr == "2" {
		if rest != "" {
			e.title = rest
		}
	}
}

func (e *Emulator) handleCSI(private, interm, final byte, params []int) {
	g := e.activeGrid()
	p0 := func(def int) int {
		if len(params) == 0 || params[0] == 0 {
			return def
		}
		return params[0]
	}
	pAt := func(idx, def int) int {
		if idx >= len(params) || params[idx] == 0 {
			return def
		}
		return params[idx]
	}

	if private == '?' {
		switch final {
		case 'h':
			for _, mode := range params {
				e.setPrivateMode(mode, true)
			}
		case 'l':
			for _, mode := range params {
				e.setPrivateMode(mode, false)
			}
		}
		return
	}

	switch final {
	case 'A': // CUU
		e.wrapPending = false
		e.curRow = clampInt(e.curRow-p0(1), 0, g.Rows-1)
	case 'B': // CUD
		e.wrapPending = false
		e.curRow = clampInt(e.curRow+p0(1), 0, g.Rows-1)
	case 'C': // CUF
		e.wrapPending = false
		e.curCol = clampInt(e.curCol+p0(1), 0, g.Cols-1)
	case 'D': // CUB
		e.wrapPending = false
		e.curCol = clampInt(e.curCol-p0(1), 0, g.Cols-1)
	case 'E': // CNL
		e.wrapPending = false
		e.curCol = 0
		e.curRow = clampInt(e.curRow+p0(1), 0, g.Rows-1)
	case 'F': // CPL
		e.wrapPending = false
		e.curCol = 0
		e.curRow = clampInt(e.curRow-p0(1), 0, g.Rows-1)
	case 'G': // CHA
		e.wrapPending = false
		e.curCol = clampInt(p0(1)-1, 0, g.Cols-1)
	case 'd': // VPA
		e.wrapPending = false
		e.curRow = clampInt(p0(1)-1, 0, g.Rows-1)
	case 'H', 'f': // CUP / HVP
		e.wrapPending = false
		row := pAt(0, 1) - 1
		col := pAt(1, 1) - 1
		e.curRow = clampInt(row, 0, g.Rows-1)
		e.curCol = clampInt(col, 0, g.Cols-1)
	case 'J': // ED
		mode := 0
		if len(params) > 0 {
			mode = params[0]
		}
		switch mode {
		case 0: // cursor to end
			g.ClearRowRange(e.curRow, e.curCol, g.Cols, DefaultColor(), e.curBG)
			for r := e.curRow + 1; r < g.Rows; r++ {
				g.ClearRow(r, DefaultColor(), e.curBG)
			}
		case 1: // start to cursor
			for r := 0; r < e.curRow; r++ {
				g.ClearRow(r, DefaultColor(), e.curBG)
			}
			g.ClearRowRange(e.curRow, 0, e.curCol+1, DefaultColor(), e.curBG)
		case 2: // entire screen
			g.ClearAll(DefaultColor(), e.curBG)
		case 3: // screen + scrollback
			g.ClearAll(DefaultColor(), e.curBG)
			if !e.inAlt {
				e.scrollback.Clear()
				e.scrollOffset = 0
			}
		}
	case 'K': // EL
		mode := 0
		if len(params) > 0 {
			mode = params[0]
		}
		switch mode {
		case 0:
			g.ClearRowRange(e.curRow, e.curCol, g.Cols, DefaultColor(), e.curBG)
		case 1:
			g.ClearRowRange(e.curRow, 0, e.curCol+1, DefaultColor(), e.curBG)
		case 2:
			g.ClearRow(e.curRow, DefaultColor(), e.curBG)
		}
	case 'X': // ECH
		n := p0(1)
		g.ClearRowRange(e.curRow, e.curCol, e.curCol+n, DefaultColor(), e.curBG)
	case 'L': // IL
		g.InsertLines(e.curRow, p0(1), DefaultColor(), e.curBG)
	case 'M': // DL
		g.DeleteLines(e.curRow, p0(1), DefaultColor(), e.curBG)
	case '@': // ICH
		g.InsertChars(e.curRow, e.curCol, p0(1), DefaultColor(), e.curBG)
	case 'P': // DCH
		g.DeleteChars(e.curRow, e.curCol, p0(1), DefaultColor(), e.curBG)
	case 'S': // SU
		evicted := g.ScrollUp(p0(1), DefaultColor(), e.curBG)
		if !e.inAlt && g.ScrollTop == 0 {
			for _, row := range evicted {
				e.scrollback.Push(row)
			}
		}
	case 'T': // SD
		g.ScrollDown(p0(1), DefaultColor(), e.curBG)
	case 'r': // DECSTBM
		top := pAt(0, 1) - 1
		bottom := pAt(1, g.Rows) - 1
		top = clampInt(top, 0, g.Rows-1)
		bottom = clampInt(bottom, 0, g.Rows-1)
		if top < bottom {
			g.ScrollTop = top
			g.ScrollBottom = bottom
		} else {
			g.ScrollTop = 0
			g.ScrollBottom = g.Rows - 1
		}
		e.curRow = 0
		e.curCol = 0
		e.wrapPending = false
	case 's':
		e.saveCursor()
	case 'u':
		e.restoreCursor()
	case 'm':
		e.handleSGR(params)
	case 'q':
		if interm == ' ' {
			switch p0(0) {
			case 0, 1, 2:
				e.cursorStyle = CursorBlock
			case 3, 4:
				e.cursorStyle = CursorUnderline
			case 5, 6:
				e.cursorStyle = CursorBar
			}
		}
	case 'n': // DSR
		if len(params) > 0 && params[0] == 6 && e.onReply != nil {
			reply := fmt.Sprintf("\x1b[%d;%dR", e.curRow+1, e.curCol+1)
			go e.onReply([]byte(reply))
		}
	}
}

func (e *Emulator) setPrivateMode(mode int, enabled bool) {
	switch mode {
	case 1: // DECCKM
		e.appCursorKeys = enabled
	case 25: // DECTCEM
		e.cursorVisible = enabled
	case 47, 1047: // Alternate screen without cursor save
		if enabled && !e.inAlt {
			e.inAlt = true
			e.alt.ClearAll(DefaultColor(), DefaultColor())
			e.scrollOffset = 0
			e.selection.Active = false
		} else if !enabled && e.inAlt {
			e.inAlt = false
			e.selection.Active = false
		}
	case 1049: // Alternate screen with cursor save/restore
		if enabled && !e.inAlt {
			e.saveCursor()
			e.inAlt = true
			e.alt.ClearAll(DefaultColor(), DefaultColor())
			e.curRow = 0
			e.curCol = 0
			e.wrapPending = false
			e.scrollOffset = 0
			e.selection.Active = false
		} else if !enabled && e.inAlt {
			e.inAlt = false
			e.restoreCursor()
			e.selection.Active = false
		}
	case 2004: // Bracketed paste
		e.bracketedPaste = enabled
	case 2026: // Synchronized output
		e.syncUpdating = enabled
	case 9001: // win32-input-mode
		e.win32InputMode = enabled
	}
}

func (e *Emulator) handleSGR(params []int) {
	if len(params) == 0 {
		e.curFG = DefaultColor()
		e.curBG = DefaultColor()
		e.curAttr = 0
		return
	}
	for i := 0; i < len(params); i++ {
		p := params[i]
		switch {
		case p == 0:
			e.curFG = DefaultColor()
			e.curBG = DefaultColor()
			e.curAttr = 0
		case p == 1:
			e.curAttr |= AttrBold
		case p == 2:
			e.curAttr |= AttrDim
		case p == 3:
			e.curAttr |= AttrItalic
		case p == 4:
			e.curAttr |= AttrUnderline
		case p == 7:
			e.curAttr |= AttrInverse
		case p == 9:
			e.curAttr |= AttrStrikethrough
		case p == 22:
			e.curAttr &^= (AttrBold | AttrDim)
		case p == 23:
			e.curAttr &^= AttrItalic
		case p == 24:
			e.curAttr &^= AttrUnderline
		case p == 27:
			e.curAttr &^= AttrInverse
		case p == 29:
			e.curAttr &^= AttrStrikethrough
		case p >= 30 && p <= 37:
			e.curFG = IndexedColor(uint8(p - 30))
		case p == 39:
			e.curFG = DefaultColor()
		case p >= 40 && p <= 47:
			e.curBG = IndexedColor(uint8(p - 40))
		case p == 49:
			e.curBG = DefaultColor()
		case p >= 90 && p <= 97:
			e.curFG = IndexedColor(uint8(8 + p - 90))
		case p >= 100 && p <= 107:
			e.curBG = IndexedColor(uint8(8 + p - 100))
		case p == 38 || p == 48:
			isFG := p == 38
			if i+1 >= len(params) {
				continue
			}
			mode := params[i+1]
			if mode == 5 && i+2 < len(params) {
				col := IndexedColor(uint8(clampInt(params[i+2], 0, 255)))
				if isFG {
					e.curFG = col
				} else {
					e.curBG = col
				}
				i += 2
			} else if mode == 2 && i+4 < len(params) {
				r := uint8(clampInt(params[i+2], 0, 255))
				g := uint8(clampInt(params[i+3], 0, 255))
				b := uint8(clampInt(params[i+4], 0, 255))
				col := RGBColor(r, g, b)
				if isFG {
					e.curFG = col
				} else {
					e.curBG = col
				}
				i += 4
			}
		}
	}
}

// AppCursorKeys reports whether DECCKM (?1) is active.
func (e *Emulator) AppCursorKeys() bool {
	e.mu.RLock()
	defer e.mu.RUnlock()
	return e.appCursorKeys
}

// BracketedPaste reports whether DECSET 2004 is active.
func (e *Emulator) BracketedPaste() bool {
	e.mu.RLock()
	defer e.mu.RUnlock()
	return e.bracketedPaste
}

// Win32InputMode reports whether DECSET 9001 is active.
func (e *Emulator) Win32InputMode() bool {
	e.mu.RLock()
	defer e.mu.RUnlock()
	return e.win32InputMode
}

// ScrollViewport adjusts the scrollback viewport offset (positive = scroll up into history).
func (e *Emulator) ScrollViewport(delta int) {
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.inAlt {
		e.scrollOffset = 0
		return
	}
	e.scrollOffset = clampInt(e.scrollOffset+delta, 0, e.scrollback.Len())
}

// ResetScroll returns the viewport to the live bottom row.
func (e *Emulator) ResetScroll() {
	e.mu.Lock()
	defer e.mu.Unlock()
	e.scrollOffset = 0
}

// SetSelection updates the active text selection range.
func (e *Emulator) SetSelection(startRow, startCol, endRow, endCol int) {
	e.mu.Lock()
	defer e.mu.Unlock()
	e.selection = Selection{
		Active:   true,
		StartRow: startRow,
		StartCol: startCol,
		EndRow:   endRow,
		EndCol:   endCol,
	}
}

// ClearSelection clears the active text selection.
func (e *Emulator) ClearSelection() {
	e.mu.Lock()
	defer e.mu.Unlock()
	e.selection.Active = false
}

// HasSelection reports whether a non-empty selection is currently active.
func (e *Emulator) HasSelection() bool {
	e.mu.RLock()
	defer e.mu.RUnlock()
	return e.selection.Active
}

// SelectedText extracts the currently selected text from the visible viewport.
func (e *Emulator) SelectedText() string {
	snap := e.Snapshot()
	if !snap.Selection.Active {
		return ""
	}
	r0, c0, r1, c1 := snap.Selection.Normalized()
	r0 = clampInt(r0, 0, snap.Rows-1)
	r1 = clampInt(r1, 0, snap.Rows-1)

	var sb strings.Builder
	for r := r0; r <= r1; r++ {
		row := snap.Lines[r]
		startC := 0
		endC := len(row) - 1
		if r == r0 {
			startC = clampInt(c0, 0, len(row)-1)
		}
		if r == r1 {
			endC = clampInt(c1, 0, len(row)-1)
		}
		var lineBuf strings.Builder
		for c := startC; c <= endC; c++ {
			if row[c].Width == 0 {
				continue
			}
			ch := row[c].Rune
			if ch == 0 {
				ch = ' '
			}
			lineBuf.WriteRune(ch)
		}
		sb.WriteString(strings.TrimRight(lineBuf.String(), " "))
		if r < r1 {
			sb.WriteString("\r\n")
		}
	}
	return sb.String()
}

// CurrentLineBeforeCursor returns the visible text on the cursor row up to curCol.
// Used by the kubectl completion provider to extract the typed command prefix.
func (e *Emulator) CurrentLineBeforeCursor() string {
	e.mu.RLock()
	defer e.mu.RUnlock()
	if e.inAlt {
		return ""
	}
	g := e.primary
	if e.curRow < 0 || e.curRow >= g.Rows {
		return ""
	}
	row := g.Cells[e.curRow]
	limit := e.curCol
	if limit > len(row) {
		limit = len(row)
	}
	var sb strings.Builder
	for c := 0; c < limit; c++ {
		if row[c].Width == 0 {
			continue
		}
		ch := row[c].Rune
		if ch == 0 {
			ch = ' '
		}
		sb.WriteRune(ch)
	}
	return sb.String()
}

// Snapshot returns a thread-safe copy of the currently visible viewport for rendering.
func (e *Emulator) Snapshot() Snapshot {
	e.mu.RLock()
	defer e.mu.RUnlock()

	g := e.activeGrid()
	lines := make([][]Cell, g.Rows)
	sbLen := e.scrollback.Len()
	offset := e.scrollOffset
	if e.inAlt {
		offset = 0
	}

	for r := 0; r < g.Rows; r++ {
		var src []Cell
		if offset > 0 {
			histIdx := sbLen - offset + r
			if histIdx >= 0 && histIdx < sbLen {
				src = e.scrollback.Get(histIdx)
			} else {
				gridRow := r - offset
				if gridRow >= 0 && gridRow < g.Rows {
					src = g.Cells[gridRow]
				}
			}
		} else {
			src = g.Cells[r]
		}
		dst := makeBlankRow(g.Cols, DefaultColor(), DefaultColor())
		if src != nil {
			n := len(src)
			if n > g.Cols {
				n = g.Cols
			}
			copy(dst[:n], src[:n])
		}
		lines[r] = dst
	}

	return Snapshot{
		Cols:          g.Cols,
		Rows:          g.Rows,
		Lines:         lines,
		CursorRow:     e.curRow,
		CursorCol:     e.curCol,
		CursorVisible: e.cursorVisible && offset == 0,
		CursorStyle:   e.cursorStyle,
		Selection:     e.selection,
		ScrollOffset:  offset,
		InAltScreen:   e.inAlt,
		Title:         e.title,
		SyncUpdating:  e.syncUpdating,
	}
}

func clampInt(v, lo, hi int) int {
	if v < lo {
		return lo
	}
	if v > hi {
		return hi
	}
	return v
}
