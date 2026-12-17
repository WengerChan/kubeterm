package completion

import "testing"

func TestExtractKubectlQuery(t *testing.T) {
	q, ok := ExtractKubectlQuery("kubeterm $ k get po")
	if !ok {
		t.Fatalf("expected kubectl alias 'k' to match")
	}
	if len(q.Args) != 1 || q.Args[0] != "get" || q.Prefix != "po" {
		t.Fatalf("unexpected query: %+v", q)
	}

	q2, ok := ExtractKubectlQuery("kubeterm $ kubectl describe pod ")
	if !ok {
		t.Fatalf("expected trailing-space query to match")
	}
	if len(q2.Args) != 2 || q2.Args[0] != "describe" || q2.Args[1] != "pod" || q2.Prefix != "" {
		t.Fatalf("unexpected trailing-space query: %+v", q2)
	}

	if _, ok := ExtractKubectlQuery("kubeterm $ ls -la"); ok {
		t.Fatalf("non-kubectl command should not match")
	}
}

func TestParseCompleteOutput(t *testing.T) {
	out := "pods\tList pods\nservices\tList services\n:4\n"
	cands, dir := ParseCompleteOutput(out)
	if dir != 4 {
		t.Fatalf("got directive %d, want 4", dir)
	}
	if len(cands) != 2 || cands[0].Value != "pods" || cands[0].Description != "List pods" {
		t.Fatalf("unexpected candidates: %+v", cands)
	}
}
