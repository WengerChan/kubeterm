package kube

import (
	"os"
	"path/filepath"
	"testing"
)

func TestReadStatusFromPaths(t *testing.T) {
	dir := t.TempDir()
	cfgPath := filepath.Join(dir, "config")
	sample := `apiVersion: v1
kind: Config
current-context: prod-cluster
contexts:
  - name: dev-cluster
    context:
      cluster: dev
      namespace: dev-ns
  - name: prod-cluster
    context:
      cluster: prod
      namespace: payments
`
	if err := os.WriteFile(cfgPath, []byte(sample), 0600); err != nil {
		t.Fatalf("write config: %v", err)
	}
	st, err := ReadStatusFromPaths([]string{cfgPath})
	if err != nil {
		t.Fatalf("ReadStatusFromPaths: %v", err)
	}
	if st.CurrentContext != "prod-cluster" {
		t.Errorf("got context %q, want prod-cluster", st.CurrentContext)
	}
	if st.Namespace != "payments" {
		t.Errorf("got namespace %q, want payments", st.Namespace)
	}
	if len(st.Contexts) != 2 {
		t.Errorf("got %d contexts, want 2", len(st.Contexts))
	}
}
