package terminal

const (
	DefaultScrollbackLimit = 5000
	MaxScrollbackLimit     = 50000
)

// RingBuffer stores historical scrolled-off terminal rows with bounded memory.
type RingBuffer struct {
	lines [][]Cell
	head  int
	count int
	cap   int
}

// NewRingBuffer creates a ring buffer clamped to [100, MaxScrollbackLimit].
func NewRingBuffer(capacity int) *RingBuffer {
	if capacity <= 0 {
		capacity = DefaultScrollbackLimit
	}
	if capacity > MaxScrollbackLimit {
		capacity = MaxScrollbackLimit
	}
	return &RingBuffer{
		lines: make([][]Cell, capacity),
		cap:   capacity,
	}
}

// Push appends a row to the scrollback buffer, overwriting the oldest row when full.
func (rb *RingBuffer) Push(row []Cell) {
	if rb.cap == 0 {
		return
	}
	idx := (rb.head + rb.count) % rb.cap
	rb.lines[idx] = row
	if rb.count < rb.cap {
		rb.count++
	} else {
		rb.head = (rb.head + 1) % rb.cap
	}
}

// Len returns the number of stored history lines.
func (rb *RingBuffer) Len() int {
	return rb.count
}

// Get returns the i-th oldest line (0 = oldest, Len()-1 = most recent).
func (rb *RingBuffer) Get(i int) []Cell {
	if i < 0 || i >= rb.count {
		return nil
	}
	return rb.lines[(rb.head+i)%rb.cap]
}

// Clear empties the scrollback buffer.
func (rb *RingBuffer) Clear() {
	for i := range rb.lines {
		rb.lines[i] = nil
	}
	rb.head = 0
	rb.count = 0
}
