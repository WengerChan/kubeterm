package config

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestV5SHA256CacheAndStrictImportAndDelete(t *testing.T) {
	tmp := t.TempDir()
	dummyExe := filepath.Join(tmp, "not-kubectl.exe")
	if err := os.WriteFile(dummyExe, []byte("MZ-not-a-real-kubectl"), 0o755); err != nil {
		t.Fatal(err)
	}

	// SHA-256 cached calculation should return 64-char lowercase hex
	h1, err := ComputeFileSHA256Cached(dummyExe)
	if err != nil || len(h1) != 64 {
		t.Fatalf("ComputeFileSHA256Cached failed: h=%q err=%v", h1, err)
	}
	h2, err := ComputeFileSHA256Cached(dummyExe)
	if err != nil || h1 != h2 {
		t.Fatalf("expected deterministic cached SHA-256, got %q vs %q", h1, h2)
	}

	// v5.0 Delta #4 / TC-06: ImportKubectlBinaryStrict must reject non-kubectl executables
	if _, err := ImportKubectlBinaryStrict(tmp, "kubectl", dummyExe); err == nil {
		t.Fatal("expected ImportKubectlBinaryStrict to reject non-kubectl exe")
	}

	// DeleteManagedKubectl allows deleting inside managedRoot and blocks outside paths
	managedRoot := filepath.Join(tmp, "kubectl")
	verDir := filepath.Join(managedRoot, "v1.31.6")
	if err := os.MkdirAll(verDir, 0o755); err != nil {
		t.Fatal(err)
	}
	managedExe := filepath.Join(verDir, "kubectl.exe")
	if err := os.WriteFile(managedExe, []byte("MZ-dummy"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := DeleteManagedKubectl(managedRoot, dummyExe); err == nil {
		t.Fatal("expected DeleteManagedKubectl to block deletion outside managedRoot")
	}
	if err := DeleteManagedKubectl(managedRoot, managedExe); err != nil {
		t.Fatalf("DeleteManagedKubectl failed on managed exe: %v", err)
	}
	if _, err := os.Stat(managedExe); !os.IsNotExist(err) {
		t.Fatalf("expected managed exe to be deleted")
	}
}

func TestV5PaperThemeUserNameAndSessionCount(t *testing.T) {
	paper := FindTheme("Paper", "")
	if paper.Name != "Paper" {
		t.Fatalf("expected built-in Paper theme, got %q", paper.Name)
	}

	tmp := t.TempDir()
	root := filepath.Join(tmp, ".kubeterm")
	rawYAML := `apiVersion: v1
kind: Config
current-context: prod-ctx
clusters:
- name: prod-c
  cluster:
    server: https://10.0.239.131:5443
contexts:
- name: prod-ctx
  context:
    cluster: prod-c
    user: cluster-admin-user
    namespace: default
users:
- name: cluster-admin-user
  user:
    token: abc
`
	ci, err := ImportKubeconfigToClusters(root, rawYAML, "")
	if err != nil {
		t.Fatal(err)
	}
	if ci.UserName != "cluster-admin-user" {
		t.Fatalf("expected UserName cluster-admin-user, got %q", ci.UserName)
	}
	_, err = UpsertSession(root, SessionProfile{
		Name:        "Demo-PROD",
		ClusterSlug: ci.Slug,
		Context:     "prod-ctx",
		Namespace:   "default",
		WorkDir:     "~",
		Kubectl:     "v1.31.6",
	})
	if err != nil {
		t.Fatal(err)
	}
	if n := CountSessionsForCluster(root, ci.Slug); n != 1 {
		t.Fatalf("expected 1 session referencing cluster, got %d", n)
	}

	// Verify v5.0 minimalist prompt in assets/init.sh
	initData, err := os.ReadFile(filepath.Join("..", "..", "assets", "init.sh"))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(initData), `PS1='\w -> '`) {
		t.Fatalf("expected v5.0 PS1='\\w -> ' in assets/init.sh")
	}
}
