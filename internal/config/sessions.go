package config

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"

	"gopkg.in/yaml.v3"
)

// SessionProfile represents a reusable session template stored in %USERPROFILE%\.kubeterm\sessions.json (PRD v4.0 FR-SES-01).
type SessionProfile struct {
	ID             string `json:"id"`
	Name           string `json:"name"`
	ClusterSlug    string `json:"cluster_slug"`
	Context        string `json:"context"`
	Namespace      string `json:"namespace"`
	WorkDir        string `json:"work_dir"`
	StartupCommand string `json:"startup_command"`
	Kubectl        string `json:"kubectl"` // empty means follow global default_kubectl
}

// ClusterInfo represents a streamlined v4.0 cluster record (no env/readonly fields; FR-CLU-01).
type ClusterInfo struct {
	Slug              string
	Name              string
	Server            string
	UserName          string
	Contexts          []string
	DefaultNamespaces map[string]string
	KubeconfigPath    string
}

type clusterMeta struct {
	Slug string `json:"slug,omitempty"`
	Name string `json:"name"`
}

// ImportKubeconfigToClusters validates rawYAML, bundles external certs into clusters/<slug>/certs/,
// auto-suffixes colliding slugs (-2, -3...), and writes kubeconfig.yaml + streamlined connection.json (FR-CLU-02).
func ImportKubeconfigToClusters(kubetermRoot, rawYAML, sourceDir string) (ClusterInfo, error) {
	if kubetermRoot == "" {
		kubetermRoot = UserConfigDir()
	}
	var cfg rawKubeconfig
	if err := yaml.Unmarshal([]byte(rawYAML), &cfg); err != nil {
		return ClusterInfo{}, fmt.Errorf("YAML 解析失败: %w", err)
	}
	if len(cfg.Clusters) == 0 {
		return ClusterInfo{}, errors.New("kubeconfig 缺少有效的 clusters 定义")
	}
	if len(cfg.Contexts) == 0 {
		return ClusterInfo{}, errors.New("kubeconfig 缺少有效的 contexts 定义")
	}

	primaryName := strings.TrimSpace(cfg.CurrentContext)
	if primaryName == "" {
		primaryName = strings.TrimSpace(cfg.Contexts[0].Name)
	}
	if primaryName == "" {
		primaryName = "cluster"
	}

	clustersRoot := filepath.Join(kubetermRoot, "clusters")
	if err := os.MkdirAll(clustersRoot, 0o700); err != nil {
		return ClusterInfo{}, err
	}

	baseSlug := SanitizeSlug(primaryName)
	slug := baseSlug
	targetDir := filepath.Join(clustersRoot, slug)
	if _, err := os.Stat(targetDir); err == nil {
		for n := 2; ; n++ {
			trySlug := fmt.Sprintf("%s-%d", baseSlug, n)
			tryDir := filepath.Join(clustersRoot, trySlug)
			if _, serr := os.Stat(tryDir); os.IsNotExist(serr) {
				slug = trySlug
				targetDir = tryDir
				break
			}
		}
	}

	if err := os.MkdirAll(targetDir, 0o700); err != nil {
		return ClusterInfo{}, err
	}

	// Self-contained external cert bundling into clusters/<slug>/certs/
	certsDir := filepath.Join(targetDir, "certs")
	for i := range cfg.Clusters {
		bundleCertField(cfg.Clusters[i].Cluster, "certificate-authority", sourceDir, certsDir)
	}
	for i := range cfg.Users {
		bundleCertField(cfg.Users[i].User, "client-certificate", sourceDir, certsDir)
		bundleCertField(cfg.Users[i].User, "client-key", sourceDir, certsDir)
	}

	if cfg.APIVersion == "" {
		cfg.APIVersion = "v1"
	}
	if cfg.Kind == "" {
		cfg.Kind = "Config"
	}
	if cfg.CurrentContext == "" {
		cfg.CurrentContext = primaryName
	}

	outYAML, err := yaml.Marshal(&cfg)
	if err != nil {
		return ClusterInfo{}, err
	}
	kcPath := filepath.Join(targetDir, "kubeconfig.yaml")
	if err := os.WriteFile(kcPath, outYAML, 0o600); err != nil {
		return ClusterInfo{}, err
	}

	meta := clusterMeta{Slug: slug, Name: primaryName}
	if b, err := json.MarshalIndent(meta, "", "  "); err == nil {
		_ = os.WriteFile(filepath.Join(targetDir, "connection.json"), b, 0o600)
	}

	return parseClusterDir(slug, targetDir)
}

// LoadClustersV4 scans <kubetermRoot>/clusters/*/ and returns streamlined ClusterInfo records (FR-CLU-01).
func LoadClustersV4(kubetermRoot string) []ClusterInfo {
	if kubetermRoot == "" {
		kubetermRoot = UserConfigDir()
	}
	root := filepath.Join(kubetermRoot, "clusters")
	entries, err := os.ReadDir(root)
	if err != nil {
		return nil
	}
	var out []ClusterInfo
	for _, e := range entries {
		if !e.IsDir() {
			continue
		}
		ci, err := parseClusterDir(e.Name(), filepath.Join(root, e.Name()))
		if err != nil {
			continue
		}
		out = append(out, ci)
	}
	sort.Slice(out, func(i, j int) bool {
		return strings.ToLower(out[i].Name) < strings.ToLower(out[j].Name)
	})
	return out
}

func parseClusterDir(slug, dir string) (ClusterInfo, error) {
	kcPath := filepath.Join(dir, "kubeconfig.yaml")
	data, err := os.ReadFile(kcPath)
	if err != nil {
		return ClusterInfo{}, err
	}
	var cfg rawKubeconfig
	if err := yaml.Unmarshal(data, &cfg); err != nil {
		return ClusterInfo{}, err
	}

	name := slug
	if metaBytes, err := os.ReadFile(filepath.Join(dir, "connection.json")); err == nil {
		var meta clusterMeta
		if json.Unmarshal(metaBytes, &meta) == nil && strings.TrimSpace(meta.Name) != "" {
			name = strings.TrimSpace(meta.Name)
		}
	}

	server := ""
	if len(cfg.Clusters) > 0 {
		server = strVal(cfg.Clusters[0].Cluster["server"])
	}

	contexts := make([]string, 0, len(cfg.Contexts))
	defNS := make(map[string]string, len(cfg.Contexts))
	for _, c := range cfg.Contexts {
		if c.Name == "" {
			continue
		}
		contexts = append(contexts, c.Name)
		ns := strVal(c.Context["namespace"])
		if ns == "" {
			ns = "default"
		}
		defNS[c.Name] = ns
	}

	userName := ""
	for _, c := range cfg.Contexts {
		if c.Name == cfg.CurrentContext || userName == "" {
			if u := strVal(c.Context["user"]); u != "" {
				userName = u
				if c.Name == cfg.CurrentContext {
					break
				}
			}
		}
	}
	return ClusterInfo{
		Slug:              slug,
		Name:              name,
		Server:            server,
		UserName:          userName,
		Contexts:          contexts,
		DefaultNamespaces: defNS,
		KubeconfigPath:    kcPath,
	}, nil
}

// RenameCluster updates only the display name in clusters/<slug>/connection.json (FR-CLU-01).
func RenameCluster(kubetermRoot, slug, newName string) error {
	newName = strings.TrimSpace(newName)
	if newName == "" {
		return errors.New("集群显示名称不能为空")
	}
	if slug == "" || strings.ContainsAny(slug, `/\`) {
		return errors.New("无效的集群目录标识")
	}
	if kubetermRoot == "" {
		kubetermRoot = UserConfigDir()
	}
	dir := filepath.Join(kubetermRoot, "clusters", slug)
	if _, err := os.Stat(dir); err != nil {
		return err
	}
	meta := clusterMeta{Slug: slug, Name: newName}
	b, err := json.MarshalIndent(meta, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(filepath.Join(dir, "connection.json"), b, 0o600)
}

// LoadSessions reads saved session templates from <kubetermRoot>/sessions.json (FR-SES-01).
func LoadSessions(kubetermRoot string) ([]SessionProfile, error) {
	if kubetermRoot == "" {
		kubetermRoot = UserConfigDir()
	}
	p := filepath.Join(kubetermRoot, "sessions.json")
	data, err := os.ReadFile(p)
	if err != nil {
		if os.IsNotExist(err) {
			return nil, nil
		}
		return nil, err
	}
	var sessions []SessionProfile
	if err := json.Unmarshal(data, &sessions); err != nil {
		return nil, err
	}
	return sessions, nil
}

// SaveSessions persists session templates atomically to <kubetermRoot>/sessions.json.
func SaveSessions(kubetermRoot string, sessions []SessionProfile) error {
	if kubetermRoot == "" {
		kubetermRoot = UserConfigDir()
	}
	if err := os.MkdirAll(kubetermRoot, 0o700); err != nil {
		return err
	}
	if sessions == nil {
		sessions = []SessionProfile{}
	}
	data, err := json.MarshalIndent(sessions, "", "  ")
	if err != nil {
		return err
	}
	dst := filepath.Join(kubetermRoot, "sessions.json")
	tmp := dst + ".tmp"
	if err := os.WriteFile(tmp, data, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, dst)
}

// UpsertSession creates or updates a SessionProfile with non-empty unique name validation (FR-SES-01/02).
func UpsertSession(kubetermRoot string, sp SessionProfile) ([]SessionProfile, error) {
	sp.Name = strings.TrimSpace(sp.Name)
	sp.Context = strings.TrimSpace(sp.Context)
	sp.Namespace = strings.TrimSpace(sp.Namespace)
	sp.WorkDir = strings.TrimSpace(sp.WorkDir)
	sp.StartupCommand = strings.TrimSpace(sp.StartupCommand)
	sp.Kubectl = strings.TrimSpace(sp.Kubectl)

	if sp.Name == "" {
		return nil, errors.New("会话名称不能为空")
	}
	if sp.Context == "" || sp.ClusterSlug == "" {
		return nil, errors.New("必须选择一个有效的集群 Context")
	}
	if sp.Namespace == "" {
		sp.Namespace = "default"
	}

	list, err := LoadSessions(kubetermRoot)
	if err != nil {
		return nil, err
	}

	foundIdx := -1
	for i, existing := range list {
		if sp.ID != "" && existing.ID == sp.ID {
			foundIdx = i
		} else if strings.EqualFold(existing.Name, sp.Name) {
			return nil, fmt.Errorf("会话名称 %q 已存在", sp.Name)
		}
	}

	if foundIdx >= 0 {
		list[foundIdx] = sp
	} else {
		if sp.ID == "" {
			baseID := SanitizeSlug(sp.Name)
			sp.ID = baseID
			for n := 2; sessionIDExists(list, sp.ID); n++ {
				sp.ID = fmt.Sprintf("%s-%d", baseID, n)
			}
		}
		list = append(list, sp)
	}

	if err := SaveSessions(kubetermRoot, list); err != nil {
		return nil, err
	}
	return list, nil
}

func sessionIDExists(list []SessionProfile, id string) bool {
	for _, s := range list {
		if s.ID == id {
			return true
		}
	}
	return false
}

// DeleteSession removes a SessionProfile by ID from sessions.json (FR-SES-02).
func DeleteSession(kubetermRoot, id string) ([]SessionProfile, error) {
	list, err := LoadSessions(kubetermRoot)
	if err != nil {
		return nil, err
	}
	out := make([]SessionProfile, 0, len(list))
	for _, s := range list {
		if s.ID != id {
			out = append(out, s)
		}
	}
	if err := SaveSessions(kubetermRoot, out); err != nil {
		return nil, err
	}
	return out, nil
}

// ResolveWorkDir expands %USERPROFILE% and ~, falling back to user home with a warning if missing (FR-SES-03).
func ResolveWorkDir(workDir, fallbackDir string) (resolved string, warning string) {
	home, _ := os.UserHomeDir()
	if fallbackDir == "" {
		fallbackDir = home
	}
	wd := strings.TrimSpace(workDir)
	if wd == "" {
		return fallbackDir, ""
	}
	if home != "" {
		if strings.Contains(wd, "%USERPROFILE%") {
			wd = strings.ReplaceAll(wd, "%USERPROFILE%", home)
		}
		if wd == "~" {
			wd = home
		} else if strings.HasPrefix(wd, "~/") || strings.HasPrefix(wd, `~\`) {
			wd = filepath.Join(home, wd[2:])
		}
	}
	wd = filepath.Clean(wd)
	if info, err := os.Stat(wd); err == nil && info.IsDir() {
		return wd, ""
	}
	fb := home
	if fb == "" {
		fb = fallbackDir
	}
	return fb, fmt.Sprintf("工作目录不存在: %s（已回退至 %s）", wd, fb)
}

// DeriveSessionKubeconfig creates an isolated .session-<pid>-<tabID>.yaml inside clusters/<slug>/
// with current-context and namespace bound to the SessionProfile (FR-SES-03).
func DeriveSessionKubeconfig(kubetermRoot, clusterSlug, contextName, namespace string, tabID int) (string, error) {
	if kubetermRoot == "" {
		kubetermRoot = UserConfigDir()
	}
	clusterDir := filepath.Join(kubetermRoot, "clusters", clusterSlug)
	srcPath := filepath.Join(clusterDir, "kubeconfig.yaml")
	data, err := os.ReadFile(srcPath)
	if err != nil {
		return "", fmt.Errorf("未找到集群 kubeconfig (%s): %w", clusterSlug, err)
	}

	var cfg rawKubeconfig
	if err := yaml.Unmarshal(data, &cfg); err != nil {
		return "", err
	}
	if contextName != "" {
		cfg.CurrentContext = contextName
	}
	if namespace != "" {
		for i := range cfg.Contexts {
			if cfg.Contexts[i].Name == cfg.CurrentContext {
				if cfg.Contexts[i].Context == nil {
					cfg.Contexts[i].Context = map[string]any{}
				}
				cfg.Contexts[i].Context["namespace"] = namespace
				break
			}
		}
	}
	outBytes, err := yaml.Marshal(&cfg)
	if err != nil {
		return "", err
	}
	dst := filepath.Join(clusterDir, fmt.Sprintf(".session-%d-%d.yaml", os.Getpid(), tabID))
	if err := os.WriteFile(dst, outBytes, 0o600); err != nil {
		return "", err
	}
	return dst, nil
}


// CountSessionsForCluster returns how many saved sessions reference clusterSlug (v5.0 Section 5.4).
func CountSessionsForCluster(kubetermRoot, clusterSlug string) int {
	list, err := LoadSessions(kubetermRoot)
	if err != nil {
		return 0
	}
	count := 0
	for _, s := range list {
		if s.ClusterSlug == clusterSlug {
			count++
		}
	}
	return count
}
