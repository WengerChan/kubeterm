package terminal

import (
	"regexp"
	"strings"
)

// SearchMatch identifies a single match across scrollback + active viewport.
// AbsLine is 0-indexed from the oldest scrollback line (0..scrollbackLen-1 = history, scrollbackLen.. = active screen).
type SearchMatch struct {
	AbsLine  int
	StartCol int
	EndCol   int // exclusive
}

// Search scans both scrollback history and visible screen lines for query matches (FR-P1-01).
func (e *Emulator) Search(query string, caseSensitive, useRegex bool) ([]SearchMatch, error) {
	if query == "" {
		return nil, nil
	}
	var re *regexp.Regexp
	var err error
	if useRegex {
		pattern := query
		if !caseSensitive {
			pattern = "(?i)" + pattern
		}
		re, err = regexp.Compile(pattern)
		if err != nil {
			return nil, err
		}
	}
	needle := query
	if !caseSensitive {
		needle = strings.ToLower(query)
	}

	e.mu.RLock()
	defer e.mu.RUnlock()

	g := e.activeGrid()
	sbLen := 0
	if !e.inAlt {
		sbLen = e.scrollback.Len()
	}
	totalLines := sbLen + g.Rows
	var matches []SearchMatch

	for absLine := 0; absLine < totalLines; absLine++ {
		var row []Cell
		if absLine < sbLen {
			row = e.scrollback.Get(absLine)
		} else {
			row = g.Cells[absLine-sbLen]
		}
		if len(row) == 0 {
			continue
		}
		lineText, colByByte := buildRowTextMap(row)
		if lineText == "" {
			continue
		}

		if useRegex {
			locs := re.FindAllStringIndex(lineText, -1)
			for _, loc := range locs {
				if loc[0] >= loc[1] {
					continue
				}
				sc := byteOffsetToCol(colByByte, loc[0])
				ec := byteOffsetToCol(colByByte, loc[1]-1) + 1
				matches = append(matches, SearchMatch{AbsLine: absLine, StartCol: sc, EndCol: ec})
			}
		} else {
			haystack := lineText
			if !caseSensitive {
				haystack = strings.ToLower(lineText)
			}
			searchFrom := 0
			for {
				idx := strings.Index(haystack[searchFrom:], needle)
				if idx < 0 {
					break
				}
				bStart := searchFrom + idx
				bEnd := bStart + len(needle)
				sc := byteOffsetToCol(colByByte, bStart)
				ec := byteOffsetToCol(colByByte, bEnd-1) + 1
				matches = append(matches, SearchMatch{AbsLine: absLine, StartCol: sc, EndCol: ec})
				searchFrom = bEnd
				if searchFrom >= len(haystack) {
					break
				}
			}
		}
	}
	return matches, nil
}

// ViewportTopAbsLine returns the absolute line index corresponding to visible viewport row 0.
func (e *Emulator) ViewportTopAbsLine() int {
	e.mu.RLock()
	defer e.mu.RUnlock()
	if e.inAlt {
		return 0
	}
	top := e.scrollback.Len() - e.scrollOffset
	if top < 0 {
		return 0
	}
	return top
}

// ScrollToAbsoluteLine adjusts scrollOffset so absLine is centered in the viewport if possible.
func (e *Emulator) ScrollToAbsoluteLine(absLine int) {
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.inAlt {
		return
	}
	sbLen := e.scrollback.Len()
	g := e.primary
	desiredTop := absLine - g.Rows/3
	if desiredTop < 0 {
		desiredTop = 0
	}
	if desiredTop > sbLen {
		desiredTop = sbLen
	}
	e.scrollOffset = sbLen - desiredTop
}

// ExportBufferText dumps all scrollback history and visible rows as plain UTF-8 text (FR-P1-04).
func (e *Emulator) ExportBufferText() string {
	e.mu.RLock()
	defer e.mu.RUnlock()

	var sb strings.Builder
	if !e.inAlt {
		for i := 0; i < e.scrollback.Len(); i++ {
			sb.WriteString(strings.TrimRight(rowToString(e.scrollback.Get(i)), " "))
			sb.WriteByte('\n')
		}
	}
	g := e.activeGrid()
	for r := 0; r < g.Rows; r++ {
		sb.WriteString(strings.TrimRight(rowToString(g.Cells[r]), " "))
		sb.WriteByte('\n')
	}
	return sb.String()
}

func rowToString(row []Cell) string {
	var b strings.Builder
	for _, c := range row {
		if c.Width == 0 {
			continue
		}
		ch := c.Rune
		if ch == 0 {
			ch = ' '
		}
		b.WriteRune(ch)
	}
	return b.String()
}

func buildRowTextMap(row []Cell) (string, []int) {
	var b strings.Builder
	colByByte := make([]int, 0, len(row))
	for col, c := range row {
		if c.Width == 0 {
			continue
		}
		ch := c.Rune
		if ch == 0 {
			ch = ' '
		}
		startLen := b.Len()
		b.WriteRune(ch)
		added := b.Len() - startLen
		for k := 0; k < added; k++ {
			colByByte = append(colByByte, col)
		}
	}
	return b.String(), colByByte
}

func byteOffsetToCol(colByByte []int, offset int) int {
	if len(colByByte) == 0 {
		return 0
	}
	if offset < 0 {
		return colByByte[0]
	}
	if offset >= len(colByByte) {
		return colByByte[len(colByByte)-1]
	}
	return colByByte[offset]
}
