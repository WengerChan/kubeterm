package terminal

// ColorKind distinguishes default, indexed ANSI/256, and 24-bit TrueColor values.
type ColorKind uint8

const (
	ColorDefault ColorKind = iota
	ColorIndexed
	ColorRGB
)

// Color represents a terminal cell foreground or background color.
type Color struct {
	Kind    ColorKind
	Index   uint8
	R, G, B uint8
}

// DefaultColor returns the terminal default color.
func DefaultColor() Color {
	return Color{Kind: ColorDefault}
}

// IndexedColor returns an ANSI 16 or xterm 256 palette color.
func IndexedColor(idx uint8) Color {
	return Color{Kind: ColorIndexed, Index: idx}
}

// RGBColor returns a 24-bit TrueColor value.
func RGBColor(r, g, b uint8) Color {
	return Color{Kind: ColorRGB, R: r, G: g, B: b}
}

// ToRGBA converts a Color into normalized float32 RGBA in [0.0, 1.0].
func (c Color) ToRGBA(fallback [4]float32) [4]float32 {
	switch c.Kind {
	case ColorRGB:
		return [4]float32{float32(c.R) / 255.0, float32(c.G) / 255.0, float32(c.B) / 255.0, 1.0}
	case ColorIndexed:
		r, g, b := xterm256RGB(c.Index)
		return [4]float32{float32(r) / 255.0, float32(g) / 255.0, float32(b) / 255.0, 1.0}
	default:
		return fallback
	}
}

// SetANSI16Palette updates the active 16-color ANSI palette for live theme switching.
func SetANSI16Palette(p [16][3]uint8) {
	ansi16Palette = p
}

var ansi16Palette = [16][3]uint8{
	{0x1E, 0x22, 0x2A}, // 0 Black
	{0xE0, 0x6C, 0x75}, // 1 Red
	{0x98, 0xC3, 0x79}, // 2 Green
	{0xE5, 0xC0, 0x7B}, // 3 Yellow
	{0x61, 0xAF, 0xEF}, // 4 Blue
	{0xC6, 0x78, 0xDD}, // 5 Magenta
	{0x56, 0xB6, 0xC2}, // 6 Cyan
	{0xAB, 0xB2, 0xBF}, // 7 White
	{0x5C, 0x63, 0x70}, // 8 Bright Black
	{0xF4, 0x47, 0x47}, // 9 Bright Red
	{0x4E, 0xC9, 0xB0}, // 10 Bright Green
	{0xFF, 0xCB, 0x6B}, // 11 Bright Yellow
	{0x82, 0xAA, 0xFF}, // 12 Bright Blue
	{0xC7, 0x92, 0xEA}, // 13 Bright Magenta
	{0x89, 0xDD, 0xFF}, // 14 Bright Cyan
	{0xFF, 0xFF, 0xFF}, // 15 Bright White
}

func xterm256RGB(idx uint8) (uint8, uint8, uint8) {
	if idx < 16 {
		p := ansi16Palette[idx]
		return p[0], p[1], p[2]
	}
	if idx < 232 {
		v := idx - 16
		r := v / 36
		g := (v % 36) / 6
		b := v % 6
		conv := func(c uint8) uint8 {
			if c == 0 {
				return 0
			}
			return 55 + c*40
		}
		return conv(r), conv(g), conv(b)
	}
	gray := 8 + (idx-232)*10
	return gray, gray, gray
}

// AttrFlags holds SGR text attributes for a cell.
type AttrFlags uint16

const (
	AttrBold AttrFlags = 1 << iota
	AttrDim
	AttrItalic
	AttrUnderline
	AttrInverse
	AttrStrikethrough
)

// Cell represents a single terminal character cell.
// Width == 0 marks the trailing half of a 2-column CJK/wide character.
type Cell struct {
	Rune  rune
	Width uint8
	FG    Color
	BG    Color
	Attr  AttrFlags
}

// BlankCell returns a space cell with the given foreground/background colors.
func BlankCell(fg, bg Color) Cell {
	return Cell{
		Rune:  ' ',
		Width: 1,
		FG:    fg,
		BG:    bg,
	}
}

// Grid stores a 2D matrix of terminal cells with a configurable scroll region (DECSTBM).
type Grid struct {
	Cols         int
	Rows         int
	Cells        [][]Cell
	ScrollTop    int
	ScrollBottom int
}

// NewGrid initializes a blank terminal grid of cols x rows.
func NewGrid(cols, rows int) *Grid {
	if cols < 1 {
		cols = 1
	}
	if rows < 1 {
		rows = 1
	}
	g := &Grid{
		Cols:         cols,
		Rows:         rows,
		Cells:        make([][]Cell, rows),
		ScrollTop:    0,
		ScrollBottom: rows - 1,
	}
	for r := 0; r < rows; r++ {
		g.Cells[r] = makeBlankRow(cols, DefaultColor(), DefaultColor())
	}
	return g
}

func makeBlankRow(cols int, fg, bg Color) []Cell {
	row := make([]Cell, cols)
	blank := BlankCell(fg, bg)
	for c := 0; c < cols; c++ {
		row[c] = blank
	}
	return row
}

// ClearAll fills the entire grid with blank cells.
func (g *Grid) ClearAll(fg, bg Color) {
	for r := 0; r < g.Rows; r++ {
		g.Cells[r] = makeBlankRow(g.Cols, fg, bg)
	}
}

// ClearRow fills a single row with blank cells.
func (g *Grid) ClearRow(row int, fg, bg Color) {
	if row < 0 || row >= g.Rows {
		return
	}
	g.Cells[row] = makeBlankRow(g.Cols, fg, bg)
}

// ClearRowRange clears cells in [startCol, endCol) on row.
func (g *Grid) ClearRowRange(row, startCol, endCol int, fg, bg Color) {
	if row < 0 || row >= g.Rows {
		return
	}
	if startCol < 0 {
		startCol = 0
	}
	if endCol > g.Cols {
		endCol = g.Cols
	}
	blank := BlankCell(fg, bg)
	for c := startCol; c < endCol; c++ {
		g.Cells[row][c] = blank
	}
}

// ScrollUp scrolls the active scroll region up by n lines, returning scrolled-off top rows.
func (g *Grid) ScrollUp(n int, fg, bg Color) [][]Cell {
	if n <= 0 {
		return nil
	}
	top, bottom := g.ScrollTop, g.ScrollBottom
	if top < 0 {
		top = 0
	}
	if bottom >= g.Rows {
		bottom = g.Rows - 1
	}
	if top > bottom {
		return nil
	}
	regionHeight := bottom - top + 1
	if n > regionHeight {
		n = regionHeight
	}

	evicted := make([][]Cell, n)
	for i := 0; i < n; i++ {
		rowCopy := make([]Cell, g.Cols)
		copy(rowCopy, g.Cells[top+i])
		evicted[i] = rowCopy
	}
	for r := top; r <= bottom-n; r++ {
		g.Cells[r] = g.Cells[r+n]
	}
	for r := bottom - n + 1; r <= bottom; r++ {
		g.Cells[r] = makeBlankRow(g.Cols, fg, bg)
	}
	return evicted
}

// ScrollDown scrolls the active scroll region down by n lines.
func (g *Grid) ScrollDown(n int, fg, bg Color) {
	if n <= 0 {
		return
	}
	top, bottom := g.ScrollTop, g.ScrollBottom
	if top < 0 {
		top = 0
	}
	if bottom >= g.Rows {
		bottom = g.Rows - 1
	}
	if top > bottom {
		return
	}
	regionHeight := bottom - top + 1
	if n > regionHeight {
		n = regionHeight
	}
	for r := bottom; r >= top+n; r-- {
		g.Cells[r] = g.Cells[r-n]
	}
	for r := top; r < top+n; r++ {
		g.Cells[r] = makeBlankRow(g.Cols, fg, bg)
	}
}

// InsertLines inserts n blank lines at row within the scroll region.
func (g *Grid) InsertLines(row, n int, fg, bg Color) {
	if row < g.ScrollTop || row > g.ScrollBottom || n <= 0 {
		return
	}
	maxN := g.ScrollBottom - row + 1
	if n > maxN {
		n = maxN
	}
	for r := g.ScrollBottom; r >= row+n; r-- {
		g.Cells[r] = g.Cells[r-n]
	}
	for r := row; r < row+n; r++ {
		g.Cells[r] = makeBlankRow(g.Cols, fg, bg)
	}
}

// DeleteLines deletes n lines starting at row within the scroll region.
func (g *Grid) DeleteLines(row, n int, fg, bg Color) {
	if row < g.ScrollTop || row > g.ScrollBottom || n <= 0 {
		return
	}
	maxN := g.ScrollBottom - row + 1
	if n > maxN {
		n = maxN
	}
	for r := row; r <= g.ScrollBottom-n; r++ {
		g.Cells[r] = g.Cells[r+n]
	}
	for r := g.ScrollBottom - n + 1; r <= g.ScrollBottom; r++ {
		g.Cells[r] = makeBlankRow(g.Cols, fg, bg)
	}
}

// InsertChars shifts characters right at (row, col) by n columns.
func (g *Grid) InsertChars(row, col, n int, fg, bg Color) {
	if row < 0 || row >= g.Rows || col < 0 || col >= g.Cols || n <= 0 {
		return
	}
	if n > g.Cols-col {
		n = g.Cols - col
	}
	copy(g.Cells[row][col+n:], g.Cells[row][col:g.Cols-n])
	blank := BlankCell(fg, bg)
	for c := col; c < col+n; c++ {
		g.Cells[row][c] = blank
	}
}

// DeleteChars deletes n characters at (row, col) and shifts remaining cells left.
func (g *Grid) DeleteChars(row, col, n int, fg, bg Color) {
	if row < 0 || row >= g.Rows || col < 0 || col >= g.Cols || n <= 0 {
		return
	}
	if n > g.Cols-col {
		n = g.Cols - col
	}
	copy(g.Cells[row][col:], g.Cells[row][col+n:])
	blank := BlankCell(fg, bg)
	for c := g.Cols - n; c < g.Cols; c++ {
		g.Cells[row][c] = blank
	}
}

// Resize resizes the grid while preserving existing visible content from the top-left.
func (g *Grid) Resize(newCols, newRows int) {
	if newCols < 1 {
		newCols = 1
	}
	if newRows < 1 {
		newRows = 1
	}
	newCells := make([][]Cell, newRows)
	for r := 0; r < newRows; r++ {
		row := makeBlankRow(newCols, DefaultColor(), DefaultColor())
		if r < g.Rows {
			copyCols := newCols
			if g.Cols < copyCols {
				copyCols = g.Cols
			}
			copy(row[:copyCols], g.Cells[r][:copyCols])
			// Prevent dangling wide-character lead cell at the right edge.
			if copyCols > 0 && row[copyCols-1].Width == 2 && copyCols == newCols {
				row[copyCols-1] = BlankCell(DefaultColor(), DefaultColor())
			}
		}
		newCells[r] = row
	}
	g.Cols = newCols
	g.Rows = newRows
	g.Cells = newCells
	g.ScrollTop = 0
	g.ScrollBottom = newRows - 1
}
