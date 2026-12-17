package highlight

import "testing"

func TestMatchLineK8sStatuses(t *testing.T) {
	eng := NewDefault()
	line := "default   nginx-abc   1/1   Running   0   5m   CrashLoopBackOff   Pending"
	spans := eng.MatchLine(line)
	if len(spans) != 3 {
		t.Fatalf("expected 3 highlight spans, got %d", len(spans))
	}
	matched := map[string]bool{}
	for _, sp := range spans {
		matched[line[sp.Start:sp.End]] = true
	}
	for _, want := range []string{"Running", "CrashLoopBackOff", "Pending"} {
		if !matched[want] {
			t.Errorf("expected %q to be highlighted", want)
		}
	}
}
