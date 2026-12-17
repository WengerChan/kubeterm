package config

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"time"
)

// ClusterProfile mirrors a cluster connection profile with optional production/readonly guardrails (PRD v3.0).
type ClusterProfile struct {
	Slug      string `json:"slug"`
	Name      string `json:"name"`
	Context   string `json:"context"`
	Namespace string `json:"namespace"`
	Kubectl   string `json:"kubectl"`
	Env       string `json:"env"`      // "dev" | "staging" | "prod"
	ReadOnly  bool   `json:"readonly"` // blocks mutating kubectl commands when true
}

// Keybindings configures customizable shortcut labels.
type Keybindings struct {
	OpenSettings    string `json:"open_settings"`
	SearchTerminal  string `json:"search_terminal"`
	NewLocalTab     string `json:"new_local_tab"`
	CloseTab        string `json:"close_tab"`
	SplitHorizontal string `json:"split_horizontal"`
	LogFollowTab    string `json:"log_follow_tab"`
	ExportBuffer    string `json:"export_buffer"`
	ClosePane       string `json:"close_pane"`
}

// Settings holds user-configurable KubeTerm preferences persisted in %USERPROFILE%\.kubeterm\config.json.
type Settings struct {
	DefaultKubectl          string           `json:"default_kubectl"`
	KubectlDir              string           `json:"kubectl_dir"`
	KubectlSearchDirs       []string         `json:"kubectl_search_dirs"`
	Theme                   string           `json:"theme"`
	FontFamily              string           `json:"font_family"`
	FontPath                string           `json:"font"`
	FontSize                float64          `json:"font_size"`
	LineHeight              float64          `json:"line_height"`
	GammaBlend              bool             `json:"gamma_blend"`
	HighlightEnabled        bool             `json:"semantic_highlight"`
	CursorStyle             string           `json:"cursor_style"` // "block" | "beam" | "underline"
	CursorBlink             bool             `json:"cursor_blink"`
	ScrollbackLines         int              `json:"scrollback_lines"`
	KubectlMirror           string           `json:"kubectl_mirror"`
	CopyOnSelect            bool             `json:"copy_on_select"`
	MultilinePasteConfirm   bool             `json:"multiline_paste_confirm"`
	MultilinePasteThreshold int              `json:"multiline_paste_threshold"`
	BracketedPaste          bool             `json:"bracketed_paste"`
	ProdGuardEnabled        bool             `json:"prod_danger_confirm"`
	DangerKeywords          []string         `json:"danger_keywords"`
	RestoreLayout           bool             `json:"restore_layout"`
	AuditLog                bool             `json:"audit_log"`
	Keybindings             Keybindings      `json:"keybindings"`
	Clusters                []ClusterProfile `json:"clusters"`
}

// DefaultSettings returns v3.0 production defaults.
func DefaultSettings() Settings {
	return Settings{
		DefaultKubectl:          "system",
		KubectlDir:              "kubectl",
		KubectlSearchDirs:       []string{"assets/bin/kubectl", "bin/kubectl"},
		Theme:                   "Tokyo Night",
		FontFamily:              "Consolas",
		FontPath:                "",
		FontSize:                11.5,
		LineHeight:              1.2,
		GammaBlend:              true,
		HighlightEnabled:        true,
		CursorStyle:             "block",
		CursorBlink:             true,
		ScrollbackLines:         10000,
		KubectlMirror:           "https://dl.k8s.io/release",
		CopyOnSelect:            false,
		MultilinePasteConfirm:   true,
		MultilinePasteThreshold: 2,
		BracketedPaste:          true,
		ProdGuardEnabled:        true,
		DangerKeywords:          []string{"delete", "drain", "cordon", "taint", "rollout undo", "scale --replicas=0"},
		RestoreLayout:           true,
		AuditLog:                false,
		Keybindings: Keybindings{
			OpenSettings:    "Ctrl+,",
			SearchTerminal:  "Ctrl+Shift+F",
			NewLocalTab:     "Ctrl+Shift+T",
			CloseTab:        "Ctrl+Shift+W",
			SplitHorizontal: "Ctrl+Shift+D",
			LogFollowTab:    "Ctrl+Shift+L",
			ExportBuffer:    "Ctrl+Shift+E",
			ClosePane:       "Ctrl+Shift+Q",
		},
	}
}

// UserConfigDir returns %USERPROFILE%\.kubeterm (or ~/.kubeterm).
func UserConfigDir() string {
	home, err := os.UserHomeDir()
	if err != nil || home == "" {
		return ".kubeterm"
	}
	return filepath.Join(home, ".kubeterm")
}

// LoadSettings reads %USERPROFILE%\.kubeterm\config.json, merging missing fields from DefaultSettings.
func LoadSettings() Settings {
	return LoadSettingsFromDir(UserConfigDir())
}

// LoadSettingsFromDir reads config.json from the given directory.
func LoadSettingsFromDir(dir string) Settings {
	s := DefaultSettings()
	path := filepath.Join(dir, "config.json")
	data, err := os.ReadFile(path)
	if err != nil {
		return s
	}
	_ = json.Unmarshal(data, &s)
	if s.FontSize < 8 || s.FontSize > 32 {
		s.FontSize = 11.5
	}
	if s.LineHeight < 1.0 || s.LineHeight > 1.8 {
		s.LineHeight = 1.2
	}
	if s.ScrollbackLines < 1000 || s.ScrollbackLines > 50000 {
		s.ScrollbackLines = 10000
	}
	if s.MultilinePasteThreshold <= 0 {
		s.MultilinePasteThreshold = 2
	}
	if len(s.DangerKeywords) == 0 {
		s.DangerKeywords = DefaultSettings().DangerKeywords
	}
	if s.Theme == "" {
		s.Theme = "Tokyo Night"
	}
	if s.KubectlDir == "" {
		s.KubectlDir = "kubectl"
	}
	if len(s.KubectlSearchDirs) == 0 {
		s.KubectlSearchDirs = []string{"assets/bin/kubectl", "bin/kubectl"}
	}
	return s
}

// SaveSettings atomically persists Settings to %USERPROFILE%\.kubeterm\config.json.
func SaveSettings(s Settings) error {
	return SaveSettingsToDir(UserConfigDir(), s)
}

// SaveSettingsToDir atomically persists Settings to <dir>/config.json.
func SaveSettingsToDir(dir string, s Settings) error {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return err
	}
	data, err := json.MarshalIndent(s, "", "  ")
	if err != nil {
		return err
	}
	dst := filepath.Join(dir, "config.json")
	tmp := dst + ".tmp"
	if err := os.WriteFile(tmp, data, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, dst)
}

// FindCluster returns the ClusterProfile matching the given context name, if configured.
func (s Settings) FindCluster(ctxName string) (ClusterProfile, bool) {
	for _, c := range s.Clusters {
		if strings.EqualFold(c.Context, ctxName) || strings.EqualFold(c.Name, ctxName) {
			return c, true
		}
	}
	return ClusterProfile{}, false
}

// IsProdContext reports whether a Kubernetes context should activate production guardrails.
func (s Settings) IsProdContext(ctxName string) bool {
	if !s.ProdGuardEnabled {
		return false
	}
	if strings.EqualFold(os.Getenv("KUBETERM_ENV"), "prod") {
		return true
	}
	if c, ok := s.FindCluster(ctxName); ok {
		return strings.EqualFold(c.Env, "prod")
	}
	lower := strings.ToLower(ctxName)
	return strings.Contains(lower, "prod") || strings.Contains(lower, "prd")
}

// IsReadOnlyContext reports whether a context has readonly write-protection enabled.
func (s Settings) IsReadOnlyContext(ctxName string) bool {
	if c, ok := s.FindCluster(ctxName); ok {
		return c.ReadOnly
	}
	return false
}

// InstalledKubectl describes a local kubectl binary discovered under assets/bin/kubectl/<ver>/.
type InstalledKubectl struct {
	Version string
	Path    string
	Size    int64
	ModTime time.Time
}

// ScanInstalledKubectl discovers locally installed kubectl.exe binaries under <binDir>/kubectl/<version>/.
func ScanInstalledKubectl(binDir string) []InstalledKubectl {
	root := filepath.Join(binDir, "kubectl")
	entries, err := os.ReadDir(root)
	if err != nil {
		return nil
	}
	var out []InstalledKubectl
	for _, e := range entries {
		if !e.IsDir() {
			continue
		}
		exe := filepath.Join(root, e.Name(), "kubectl.exe")
		info, err := os.Stat(exe)
		if err != nil {
			continue
		}
		out = append(out, InstalledKubectl{
			Version: e.Name(),
			Path:    exe,
			Size:    info.Size(),
			ModTime: info.ModTime(),
		})
	}
	return out
}

// ProbeKubectlVersion runs `<kubectlPath> version --client --output=json` silently to detect its gitVersion.
func ProbeKubectlVersion(ctx context.Context, kubectlPath string) (string, error) {
	if kubectlPath == "" {
		kubectlPath = "kubectl"
	}
	cctx, cancel := context.WithTimeout(ctx, 4*time.Second)
	defer cancel()
	cmd := exec.CommandContext(cctx, kubectlPath, "version", "--client", "--output=json")
	applyHiddenWindow(cmd)
	out, err := cmd.Output()
	if err != nil {
		return "", err
	}
	var parsed struct {
		ClientVersion struct {
			GitVersion string `json:"gitVersion"`
		} `json:"clientVersion"`
	}
	if err := json.Unmarshal(out, &parsed); err != nil {
		return "", err
	}
	ver := strings.TrimPrefix(parsed.ClientVersion.GitVersion, "v")
	if ver == "" {
		return "", fmt.Errorf("empty clientVersion.gitVersion")
	}
	return ver, nil
}

// EnsureViTool ensures <binDir>/tools/vi.exe exists by copying busybox64u.exe (FR-FIX-01).
func EnsureViTool(busyboxPath string) (string, error) {
	if busyboxPath == "" {
		return "", fmt.Errorf("busybox path is empty")
	}
	binDir := filepath.Dir(busyboxPath)
	toolsDir := filepath.Join(binDir, "tools")
	viPath := filepath.Join(toolsDir, "vi.exe")

	if info, err := os.Stat(viPath); err == nil && info.Size() > 0 {
		return toolsDir, nil
	}
	if err := os.MkdirAll(toolsDir, 0o755); err != nil {
		return "", fmt.Errorf("create tools dir %s: %w", toolsDir, err)
	}
	if err := copyFileAtomic(busyboxPath, viPath); err != nil {
		return "", fmt.Errorf("copy busybox to %s: %w", viPath, err)
	}
	return toolsDir, nil
}

func copyFileAtomic(src, dst string) error {
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()

	tmp := dst + ".tmp"
	out, err := os.OpenFile(tmp, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0o755)
	if err != nil {
		return err
	}
	if _, err := io.Copy(out, in); err != nil {
		_ = out.Close()
		_ = os.Remove(tmp)
		return err
	}
	if err := out.Close(); err != nil {
		_ = os.Remove(tmp)
		return err
	}
	return os.Rename(tmp, dst)
}

var sessionFilePattern = regexp.MustCompile(`^\.session-(\d+)(?:-[^.]+)?\.yaml$`)

// CleanupOrphanSessionConfigs scans %USERPROFILE%\.kubeterm\clusters\*\.session-*.yaml
// and removes any file whose owning PID is no longer alive (FR-P0-03).
func CleanupOrphanSessionConfigs(baseDir string) (removed int) {
	if baseDir == "" {
		baseDir = UserConfigDir()
	}
	clustersDir := filepath.Join(baseDir, "clusters")
	entries, err := os.ReadDir(clustersDir)
	if err != nil {
		return 0
	}
	for _, entry := range entries {
		if !entry.IsDir() {
			continue
		}
		dirPath := filepath.Join(clustersDir, entry.Name())
		files, err := os.ReadDir(dirPath)
		if err != nil {
			continue
		}
		for _, f := range files {
			if f.IsDir() {
				continue
			}
			m := sessionFilePattern.FindStringSubmatch(f.Name())
			if len(m) < 2 {
				continue
			}
			pid, err := strconv.Atoi(m[1])
			if err != nil || pid <= 0 {
				continue
			}
			if !isProcessAlive(pid) {
				if os.Remove(filepath.Join(dirPath, f.Name())) == nil {
					removed++
				}
			}
		}
	}
	return removed
}

// CreateSessionKubeconfig creates a per-tab derived `.session-<pid>-t<tabID>.yaml` copy.
func CreateSessionKubeconfig(baseDir, clusterName string, tabID int, sourceKubeconfig string) (string, error) {
	if sourceKubeconfig == "" {
		return "", nil
	}
	data, err := os.ReadFile(sourceKubeconfig)
	if err != nil {
		return "", err
	}
	if baseDir == "" {
		baseDir = UserConfigDir()
	}
	if clusterName == "" {
		clusterName = "default"
	}
	safeCluster := sanitizePathComponent(clusterName)
	dir := filepath.Join(baseDir, "clusters", safeCluster)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return "", err
	}
	dst := filepath.Join(dir, fmt.Sprintf(".session-%d-t%d.yaml", os.Getpid(), tabID))
	if err := os.WriteFile(dst, data, 0o600); err != nil {
		return "", err
	}
	return dst, nil
}

// RemoveSessionKubeconfig deletes a tab's derived session kubeconfig file.
func RemoveSessionKubeconfig(path string) {
	if path != "" {
		_ = os.Remove(path)
	}
}

func sanitizePathComponent(s string) string {
	var b strings.Builder
	for _, r := range s {
		if (r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (r >= '0' && r <= '9') || r == '-' || r == '_' {
			b.WriteRune(r)
		} else {
			b.WriteByte('_')
		}
	}
	if b.Len() == 0 {
		return "default"
	}
	return b.String()
}

// MatchDangerousCommand checks whether a pending command line contains high-risk K8s mutations.
func MatchDangerousCommand(lineBeforeCursor string, keywords ...string) (string, bool) {
	cmd := stripShellPrompt(lineBeforeCursor)
	if cmd == "" {
		return "", false
	}
	if len(keywords) == 0 {
		keywords = DefaultSettings().DangerKeywords
	}
	for _, seg := range strings.FieldsFunc(cmd, func(r rune) bool { return r == '|' || r == ';' || r == '&' }) {
		rest, ok := extractKubectlSubcommand(seg)
		if !ok {
			continue
		}
		lowerRest := strings.ToLower(rest)
		for _, kw := range keywords {
			kw = strings.ToLower(strings.TrimSpace(kw))
			if kw == "" {
				continue
			}
			if lowerRest == kw || strings.HasPrefix(lowerRest, kw+" ") {
				return strings.TrimSpace(cmd), true
			}
		}
	}
	return "", false
}

var readOnlyBlockedSubcommands = map[string]bool{
	"apply": true, "create": true, "delete": true, "edit": true, "patch": true,
	"replace": true, "scale": true, "rollout": true, "drain": true, "cordon": true,
	"uncordon": true, "taint": true, "label": true, "annotate": true, "set": true,
}

// MatchReadOnlyViolation reports whether a command violates readonly cluster mode.
func MatchReadOnlyViolation(lineBeforeCursor string) (string, bool) {
	cmd := stripShellPrompt(lineBeforeCursor)
	if cmd == "" {
		return "", false
	}
	for _, seg := range strings.FieldsFunc(cmd, func(r rune) bool { return r == '|' || r == ';' || r == '&' }) {
		rest, ok := extractKubectlSubcommand(seg)
		if !ok {
			continue
		}
		fields := strings.Fields(rest)
		if len(fields) > 0 && readOnlyBlockedSubcommands[strings.ToLower(fields[0])] {
			return strings.TrimSpace(cmd), true
		}
	}
	return "", false
}

func extractKubectlSubcommand(seg string) (string, bool) {
	fields := strings.Fields(seg)
	if len(fields) < 2 {
		return "", false
	}
	exe := strings.ToLower(fields[0])
	if exe != "kubectl" && exe != "kubectl.exe" && exe != "k" {
		return "", false
	}
	i := 1
	for i < len(fields) && strings.HasPrefix(fields[i], "-") {
		flag := fields[i]
		i++
		if !strings.Contains(flag, "=") && i < len(fields) && !strings.HasPrefix(fields[i], "-") {
			if flag == "-n" || flag == "--namespace" || flag == "--context" || flag == "--kubeconfig" || flag == "-s" || flag == "--server" {
				i++
			}
		}
	}
	if i >= len(fields) {
		return "", false
	}
	return strings.Join(fields[i:], " "), true
}

func stripShellPrompt(line string) string {
	if idx := strings.LastIndex(line, "$ "); idx >= 0 {
		return strings.TrimSpace(line[idx+2:])
	}
	if idx := strings.LastIndex(line, "# "); idx >= 0 {
		return strings.TrimSpace(line[idx+2:])
	}
	return strings.TrimSpace(line)
}

// AppendAuditLog writes a timestamped command audit record to %USERPROFILE%\.kubeterm\logs\audit-YYYYMMDD.log.
func AppendAuditLog(ctxName, namespace, cmdLine string) {
	dir := filepath.Join(UserConfigDir(), "logs")
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return
	}
	name := fmt.Sprintf("audit-%s.log", time.Now().Format("20060102"))
	f, err := os.OpenFile(filepath.Join(dir, name), os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return
	}
	defer f.Close()
	_, _ = fmt.Fprintf(f, "%s [ctx=%s ns=%s] %s\n", time.Now().Format(time.RFC3339), ctxName, namespace, strings.TrimSpace(cmdLine))
}
