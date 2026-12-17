package config

import (
	"os"
	"path/filepath"
	"testing"
)

func TestEnsureViTool(t *testing.T) {
	dir := t.TempDir()
	bb := filepath.Join(dir, "busybox64u.exe")
	if err := os.WriteFile(bb, []byte("FAKE_BUSYBOX"), 0o755); err != nil {
		t.Fatalf("write fake busybox: %v", err)
	}
	toolsDir, err := EnsureViTool(bb)
	if err != nil {
		t.Fatalf("EnsureViTool failed: %v", err)
	}
	viData, err := os.ReadFile(filepath.Join(toolsDir, "vi.exe"))
	if err != nil {
		t.Fatalf("expected vi.exe to exist: %v", err)
	}
	if string(viData) != "FAKE_BUSYBOX" {
		t.Fatalf("unexpected vi.exe content: %q", string(viData))
	}
}

func TestCleanupOrphanSessionConfigs(t *testing.T) {
	base := t.TempDir()
	clusterDir := filepath.Join(base, "clusters", "prod")
	if err := os.MkdirAll(clusterDir, 0o755); err != nil {
		t.Fatalf("mkdir: %v", err)
	}
	orphan := filepath.Join(clusterDir, ".session-99999999-t1.yaml")
	if err := os.WriteFile(orphan, []byte("test"), 0o600); err != nil {
		t.Fatalf("write orphan: %v", err)
	}
	live, err := CreateSessionKubeconfig(base, "prod", 1, orphan)
	if err != nil {
		t.Fatalf("CreateSessionKubeconfig: %v", err)
	}

	removed := CleanupOrphanSessionConfigs(base)
	if removed != 1 {
		t.Fatalf("expected 1 orphan removed, got %d", removed)
	}
	if _, err := os.Stat(orphan); !os.IsNotExist(err) {
		t.Fatalf("orphan file should have been deleted")
	}
	if _, err := os.Stat(live); err != nil {
		t.Fatalf("live session file should remain: %v", err)
	}
}

func TestSaveAndLoadSettings(t *testing.T) {
	dir := t.TempDir()
	s := DefaultSettings()
	s.Theme = "Dracula"
	s.FontSize = 14.0
	s.GammaBlend = false
	s.Clusters = []ClusterProfile{
		{Slug: "prod-a", Name: "生产 A", Context: "prod", Namespace: "payments", Env: "prod", ReadOnly: true},
	}
	if err := SaveSettingsToDir(dir, s); err != nil {
		t.Fatalf("SaveSettingsToDir: %v", err)
	}
	loaded := LoadSettingsFromDir(dir)
	if loaded.Theme != "Dracula" || loaded.FontSize != 14.0 || loaded.GammaBlend != false {
		t.Fatalf("unexpected loaded settings: %+v", loaded)
	}
	if !loaded.IsProdContext("prod") || !loaded.IsReadOnlyContext("prod") {
		t.Fatalf("expected prod & readonly flags from saved cluster profile")
	}
}

func TestThemesAndXResources(t *testing.T) {
	dir := t.TempDir()
	schemes := filepath.Join(dir, "schemes")
	if err := os.MkdirAll(schemes, 0o755); err != nil {
		t.Fatalf("mkdir schemes: %v", err)
	}
	xres := "! Custom\n*background: #101010\n*foreground: #EEEEEE\n*color1: #FF0000\n"
	if err := os.WriteFile(filepath.Join(schemes, "MyDark.xresources"), []byte(xres), 0o644); err != nil {
		t.Fatalf("write xresources: %v", err)
	}
	all := AllThemes(dir)
	if len(all) != len(BuiltinThemes())+1 {
		t.Fatalf("expected 5 builtin + 1 custom theme, got %d", len(all))
	}
	found := FindTheme("MyDark", dir)
	if found.Name != "MyDark" || found.ANSI16[1] != [3]uint8{255, 0, 0} {
		t.Fatalf("unexpected custom theme: %+v", found)
	}
}

func TestMatchDangerousAndReadOnlyCommands(t *testing.T) {
	cases := []struct {
		line string
		want bool
	}{
		{"kubeterm $ kubectl delete pod nginx", true},
		{"kubeterm $ k -n prod drain node-1", true},
		{"kubeterm $ kubectl cordon worker-2", true},
		{"kubeterm $ kubectl rollout undo deploy/api", true},
		{"kubeterm $ kubectl scale --replicas=0 deploy/api", true},
		{"kubeterm $ kubectl get pods -A", false},
	}
	for _, tc := range cases {
		_, got := MatchDangerousCommand(tc.line)
		if got != tc.want {
			t.Errorf("MatchDangerousCommand(%q) = %v, want %v", tc.line, got, tc.want)
		}
	}

	if _, bad := MatchReadOnlyViolation("kubeterm $ k apply -f app.yaml"); !bad {
		t.Errorf("expected apply to be blocked in readonly mode")
	}
	if _, bad := MatchReadOnlyViolation("kubeterm $ kubectl get pods"); bad {
		t.Errorf("expected get pods to be allowed in readonly mode")
	}
}
