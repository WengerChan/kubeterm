package config

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestV4ClusterImportRenameAndLoad(t *testing.T) {
	tmp := t.TempDir()
	srcDir := filepath.Join(tmp, "src")
	if err := os.MkdirAll(srcDir, 0o755); err != nil {
		t.Fatal(err)
	}
	caFile := filepath.Join(srcDir, "ca.crt")
	if err := os.WriteFile(caFile, []byte("FAKE-CA-CERT"), 0o600); err != nil {
		t.Fatal(err)
	}

	rawYAML := `apiVersion: v1
kind: Config
current-context: prod-east
clusters:
- name: east-cluster
  cluster:
    server: https://10.27.128.189:5443
    certificate-authority: ca.crt
contexts:
- name: prod-east
  context:
    cluster: east-cluster
    user: admin
    namespace: prod-app
- name: prod-ops
  context:
    cluster: east-cluster
    user: admin
users:
- name: admin
  user:
    token: test-token
`

	root := filepath.Join(tmp, ".kubeterm")
	ci1, err := ImportKubeconfigToClusters(root, rawYAML, srcDir)
	if err != nil {
		t.Fatalf("ImportKubeconfigToClusters failed: %v", err)
	}
	if ci1.Slug != "prod-east" || ci1.Server != "https://10.27.128.189:5443" {
		t.Fatalf("unexpected ClusterInfo: %+v", ci1)
	}
	if len(ci1.Contexts) != 2 || ci1.DefaultNamespaces["prod-east"] != "prod-app" || ci1.DefaultNamespaces["prod-ops"] != "default" {
		t.Fatalf("unexpected contexts/namespaces: %+v", ci1)
	}
	// Verify external cert bundled into certs/ca.crt
	if _, err := os.Stat(filepath.Join(root, "clusters", ci1.Slug, "certs", "ca.crt")); err != nil {
		t.Fatalf("expected bundled ca.crt: %v", err)
	}

	// Second import with same context name should auto-suffix -2
	ci2, err := ImportKubeconfigToClusters(root, rawYAML, srcDir)
	if err != nil {
		t.Fatalf("second import failed: %v", err)
	}
	if ci2.Slug != "prod-east-2" {
		t.Fatalf("expected collision slug prod-east-2, got %q", ci2.Slug)
	}

	// Rename cluster
	if err := RenameCluster(root, ci1.Slug, "华东生产集群"); err != nil {
		t.Fatalf("RenameCluster failed: %v", err)
	}
	loaded := LoadClustersV4(root)
	if len(loaded) != 2 {
		t.Fatalf("expected 2 clusters, got %d", len(loaded))
	}
	foundRenamed := false
	for _, c := range loaded {
		if c.Slug == ci1.Slug && c.Name == "华东生产集群" {
			foundRenamed = true
		}
	}
	if !foundRenamed {
		t.Fatalf("renamed cluster not found in %+v", loaded)
	}

	// Derive isolated session kubeconfig
	derived, err := DeriveSessionKubeconfig(root, ci1.Slug, "prod-ops", "kube-system", 7)
	if err != nil {
		t.Fatalf("DeriveSessionKubeconfig failed: %v", err)
	}
	b, err := os.ReadFile(derived)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(b), "current-context: prod-ops") || !strings.Contains(string(b), "namespace: kube-system") {
		t.Fatalf("derived kubeconfig missing overrides:\n%s", string(b))
	}
	RemoveSessionKubeconfig(derived)
}

func TestV4SessionsCRUDAndWorkDir(t *testing.T) {
	tmp := t.TempDir()
	root := filepath.Join(tmp, ".kubeterm")

	list, err := UpsertSession(root, SessionProfile{
		Name:           "华东生产-Pod监控",
		ClusterSlug:    "east-prod",
		Context:        "prod-east",
		Namespace:      "default",
		WorkDir:        tmp,
		StartupCommand: "kubectl get pods -w",
		Kubectl:        "",
	})
	if err != nil || len(list) != 1 {
		t.Fatalf("UpsertSession create failed: %v %+v", err, list)
	}

	// Duplicate name should fail
	if _, err := UpsertSession(root, SessionProfile{
		Name:        "华东生产-Pod监控",
		ClusterSlug: "east-prod",
		Context:     "prod-east",
	}); err == nil {
		t.Fatal("expected duplicate session name error")
	}

	// Edit existing by ID
	edited := list[0]
	edited.Namespace = "kube-system"
	edited.Kubectl = "1.31.6"
	list, err = UpsertSession(root, edited)
	if err != nil || list[0].Namespace != "kube-system" || list[0].Kubectl != "1.31.6" {
		t.Fatalf("UpsertSession edit failed: %v %+v", err, list)
	}

	// Delete
	list, err = DeleteSession(root, edited.ID)
	if err != nil || len(list) != 0 {
		t.Fatalf("DeleteSession failed: %v %+v", err, list)
	}

	// ResolveWorkDir existing vs missing
	res, warn := ResolveWorkDir(tmp, tmp)
	if res != filepath.Clean(tmp) || warn != "" {
		t.Fatalf("ResolveWorkDir existing mismatch: res=%q warn=%q", res, warn)
	}
	missingPath := filepath.Join(tmp, "does-not-exist-dir")
	res2, warn2 := ResolveWorkDir(missingPath, tmp)
	if warn2 == "" || res2 == "" {
		t.Fatalf("expected warning & fallback for missing workdir, got res=%q warn=%q", res2, warn2)
	}
}

func TestV4ImportKubectlBinaryWithVersion(t *testing.T) {
	tmp := t.TempDir()
	srcExe := filepath.Join(tmp, "my-kubectl.exe")
	if err := os.WriteFile(srcExe, []byte("MZ-dummy-pe"), 0o755); err != nil {
		t.Fatal(err)
	}

	// Without manual version and without semver in filename, should error cleanly
	if _, err := ImportKubectlBinaryWithVersion(tmp, "kubectl", srcExe, ""); err == nil {
		t.Fatal("expected error when version cannot be detected")
	}

	// With manual version "v1.31.6", should normalize to "1.31.6" and copy to kubectl/1.31.6/kubectl.exe
	imported, err := ImportKubectlBinaryWithVersion(tmp, "kubectl", srcExe, "v1.31.6")
	if err != nil {
		t.Fatalf("ImportKubectlBinaryWithVersion failed: %v", err)
	}
	if imported.Version != "1.31.6" {
		t.Fatalf("expected normalized version 1.31.6, got %q", imported.Version)
	}
	expectedPath := filepath.Join(tmp, "kubectl", "1.31.6", "kubectl.exe")
	if imported.ExePath != expectedPath {
		t.Fatalf("expected %q, got %q", expectedPath, imported.ExePath)
	}
	if _, err := os.Stat(expectedPath); err != nil {
		t.Fatalf("archived kubectl.exe missing: %v", err)
	}
}
