package terminal

import (
	"strings"
	"testing"
)

func TestEmulatorTrueColorAndCJK(t *testing.T) {
	emu := NewEmulator(40, 10, 100)
	emu.Write([]byte("\x1b[38;2;10;20;30m中文AB\x1b[0m"))

	snap := emu.Snapshot()
	if snap.Lines[0][0].Rune != '中' || snap.Lines[0][0].Width != 2 {
		t.Fatalf("expected wide rune '中' at col 0, got %+v", snap.Lines[0][0])
	}
	if snap.Lines[0][1].Width != 0 {
		t.Fatalf("expected continuation cell at col 1, got %+v", snap.Lines[0][1])
	}
	if snap.Lines[0][4].Rune != 'A' {
		t.Fatalf("expected 'A' at col 4, got %q", snap.Lines[0][4].Rune)
	}
	if snap.Lines[0][0].FG != RGBColor(10, 20, 30) {
		t.Fatalf("unexpected TrueColor FG: %+v", snap.Lines[0][0].FG)
	}
}

func TestEmulatorAltScreenRestore(t *testing.T) {
	emu := NewEmulator(40, 10, 100)
	emu.Write([]byte("primary-line"))
	emu.Write([]byte("\x1b[?1049hALT-SCREEN\x1b[?1049l"))

	snap := emu.Snapshot()
	if snap.InAltScreen {
		t.Fatalf("expected primary screen after ?1049l")
	}
	if snap.Lines[0][0].Rune != 'p' {
		t.Fatalf("expected primary screen restored, got %q", snap.Lines[0][0].Rune)
	}
}

func TestEmulatorOSCTitleAndSyncUpdate(t *testing.T) {
	emu := NewEmulator(40, 10, 100)
	var gotTitle string
	emu.SetCallbacks(nil, func(title string) { gotTitle = title })
	emu.Write([]byte("\x1b]0;kubectl logs\x07\x1b[?2026hhello\x1b[?2026l"))

	if gotTitle != "kubectl logs" {
		t.Fatalf("got title %q, want %q", gotTitle, "kubectl logs")
	}
	if emu.Snapshot().SyncUpdating {
		t.Fatalf("expected SyncUpdating false after ?2026l")
	}
}

func TestEmulatorSearchAndExport(t *testing.T) {
	emu := NewEmulator(40, 3, 100)
	emu.Write([]byte("pod-1 Running\r\npod-2 CrashLoopBackOff\r\npod-3 Pending\r\npod-4 CrashLoopBackOff\r\n"))

	matches, err := emu.Search("crash", false, false)
	if err != nil {
		t.Fatalf("Search error: %v", err)
	}
	if len(matches) != 2 {
		t.Fatalf("expected 2 case-insensitive matches across scrollback+screen, got %d", len(matches))
	}

	reMatches, err := emu.Search(`pod-\d`, true, true)
	if err != nil {
		t.Fatalf("Regex Search error: %v", err)
	}
	if len(reMatches) != 4 {
		t.Fatalf("expected 4 regex matches, got %d", len(reMatches))
	}

	exported := emu.ExportBufferText()
	if !strings.Contains(exported, "pod-1 Running") || !strings.Contains(exported, "pod-4 CrashLoopBackOff") {
		t.Fatalf("exported buffer missing expected lines: %q", exported)
	}
}

func TestInputEncoding(t *testing.T) {
	if got := string(EncodeKey(VKUp, 0, true)); got != "\x1bOA" {
		t.Fatalf("DECCKM up got %q, want \\x1bOA", got)
	}
	if got := string(EncodeKey('C', ModCtrl, false)); got != "\x03" {
		t.Fatalf("Ctrl+C got %q, want \\x03", got)
	}
	if got := string(EncodePaste("abc", true)); got != "\x1b[200~abc\x1b[201~" {
		t.Fatalf("bracketed paste got %q", got)
	}
}
