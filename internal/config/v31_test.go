package config

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestSanitizeSlugWindowsSafe(t *testing.T) {
	if got := SanitizeSlug("prod/us-east:1 *test*"); got != "prod-us-east-1-test" {
		t.Fatalf("unexpected slug: %q", got)
	}
	if got := SanitizeSlug("CON"); got != "cluster-CON" {
		t.Fatalf("reserved Windows device name not guarded: %q", got)
	}
	if got := SanitizeSlug("..aux.."); got != "cluster-aux" {
		t.Fatalf("reserved Windows device name not guarded: %q", got)
	}
}

func TestInspectAndImportKubeconfigWithCertsAndConflicts(t *testing.T) {
	srcDir := t.TempDir()
	rootDir := t.TempDir()

	// Create fake external CA and client certs
	if err := os.WriteFile(filepath.Join(srcDir, "ca.crt"), []byte("FAKE-CA-CERT"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(srcDir, "client.crt"), []byte("FAKE-CLIENT-CERT"), 0o600); err != nil {
		t.Fatal(err)
	}

	rawYAML := `apiVersion: v1
kind: Config
current-context: prod-east
clusters:
  - name: c-prod
    cluster:
      server: https://10.0.0.1:6443
      certificate-authority: ./ca.crt
  - name: c-dev
    cluster:
      server: https://10.0.0.2:6443
contexts:
  - name: prod-east
    context:
      cluster: c-prod
      user: u-prod
      namespace: payments
  - name: dev-west
    context:
      cluster: c-dev
      user: u-dev
users:
  - name: u-prod
    user:
      client-certificate: ./client.crt
      client-key: ./missing.key
  - name: u-dev
    user:
      token: dev-token
`
	cands, err := InspectKubeconfig(rawYAML, srcDir)
	if err != nil {
		t.Fatalf("InspectKubeconfig failed: %v", err)
	}
	if len(cands) != 2 {
		t.Fatalf("expected 2 candidates, got %d", len(cands))
	}
	if len(cands[0].MissingCertPaths) != 1 || cands[0].MissingCertPaths[0] != "./missing.key" {
		t.Fatalf("expected missing.key warning, got %v", cands[0].MissingCertPaths)
	}

	// Import both contexts with external cert bundling
	cands[0].DisplayName = "华东生产"
	cands[0].KubectlVersion = "1.31.6"
	slugs, err := ImportKubeconfigContexts(rootDir, rawYAML, cands, ImportOptions{
		SourceDir:           srcDir,
		BundleExternalCerts: true,
		Conflict:            ConflictKeepBoth,
	})
	if err != nil {
		t.Fatalf("ImportKubeconfigContexts failed: %v", err)
	}
	if len(slugs) != 2 {
		t.Fatalf("expected 2 imported slugs, got %v", slugs)
	}

	// Verify ca.crt was copied and rewritten to certs/ca.crt
	kcBytes, err := os.ReadFile(filepath.Join(rootDir, "clusters", slugs[0], "kubeconfig.yaml"))
	if err != nil {
		t.Fatalf("read archived kubeconfig: %v", err)
	}
	if !strings.Contains(string(kcBytes), "certs/ca.crt") {
		t.Fatalf("expected rewritten relative cert path certs/ca.crt in:\n%s", string(kcBytes))
	}
	if _, err := os.Stat(filepath.Join(rootDir, "clusters", slugs[0], "certs", "ca.crt")); err != nil {
		t.Fatalf("expected bundled ca.crt to exist: %v", err)
	}

	// ConflictKeepBoth should produce <slug>-2
	slugs2, err := ImportKubeconfigContexts(rootDir, rawYAML, cands[:1], ImportOptions{
		SourceDir: srcDir,
		Conflict:  ConflictKeepBoth,
	})
	if err != nil || len(slugs2) != 1 || slugs2[0] != slugs[0]+"-2" {
		t.Fatalf("expected KeepBoth to create %s-2, got %v (err=%v)", slugs[0], slugs2, err)
	}

	// ConflictOverwrite should preserve custom kubectl version from connection.json
	cands[0].KubectlVersion = ""
	slugs3, err := ImportKubeconfigContexts(rootDir, rawYAML, cands[:1], ImportOptions{
		SourceDir: srcDir,
		Conflict:  ConflictOverwrite,
	})
	if err != nil || len(slugs3) != 1 || slugs3[0] != slugs[0] {
		t.Fatalf("expected Overwrite on %s, got %v (err=%v)", slugs[0], slugs3, err)
	}
	stored := LoadStoredClusters(rootDir)
	foundPreserved := false
	for _, st := range stored {
		if st.Slug == slugs[0] && st.Kubectl == "1.31.6" {
			foundPreserved = true
		}
	}
	if !foundPreserved {
		t.Fatalf("expected ConflictOverwrite to preserve bound kubectl 1.31.6 in stored clusters: %+v", stored)
	}
}

func TestScanKubectlBinariesFlatAndSubdirAndDedup(t *testing.T) {
	exeDir := t.TempDir()
	primary := filepath.Join(exeDir, "kubectl")
	extra := filepath.Join(exeDir, "bin", "kubectl")

	if err := os.MkdirAll(filepath.Join(primary, "1.34.0"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(extra, "1.31.6"), 0o755); err != nil {
		t.Fatal(err)
	}
	// Flat file in primary dir
	flat131 := filepath.Join(primary, "kubectl-1.31.6.exe")
	if err := os.WriteFile(flat131, []byte("FAKE"), 0o755); err != nil {
		t.Fatal(err)
	}
	// Subdir file in primary dir
	sub134 := filepath.Join(primary, "1.34.0", "kubectl.exe")
	if err := os.WriteFile(sub134, []byte("FAKE"), 0o755); err != nil {
		t.Fatal(err)
	}
	// Duplicate version in extra dir (should be deduped in favor of primary)
	dup131 := filepath.Join(extra, "1.31.6", "kubectl.exe")
	if err := os.WriteFile(dup131, []byte("FAKE"), 0o755); err != nil {
		t.Fatal(err)
	}

	found := ScanKubectlBinaries(exeDir, "kubectl", []string{"bin/kubectl"})
	if len(found) != 2 {
		t.Fatalf("expected 2 deduplicated versions (1.31.6 & 1.34.0), got %d: %+v", len(found), found)
	}
	byVer := map[string]DiscoveredKubectl{}
	for _, d := range found {
		byVer[d.Version] = d
	}
	if byVer["1.31.6"].ExePath != flat131 {
		t.Fatalf("expected primary dir to win dedup for 1.31.6, got %s", byVer["1.31.6"].ExePath)
	}
	if byVer["1.34.0"].ExePath != sub134 {
		t.Fatalf("expected subdir 1.34.0 match, got %s", byVer["1.34.0"].ExePath)
	}
}
