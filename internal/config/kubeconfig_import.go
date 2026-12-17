package config

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"gopkg.in/yaml.v3"
)

// ConflictStrategy controls how duplicate cluster slugs are handled during import (FR-SET-04).
type ConflictStrategy int

const (
	ConflictKeepBoth  ConflictStrategy = iota // Append -2, -3, ...
	ConflictOverwrite                         // Replace kubeconfig.yaml + certs/, preserve connection.json metadata
)

// ImportCandidate represents a single parsed Kubernetes context ready for preview & import (FR-SET-02).
type ImportCandidate struct {
	ContextName      string
	DisplayName      string
	ClusterServer    string
	Namespace        string
	KubectlVersion   string
	EnvTag           string
	ReadOnly         bool
	MissingCertPaths []string
}

// ImportOptions controls external cert bundling and slug collision behavior.
type ImportOptions struct {
	SourceDir           string // Base directory for relative cert paths when importing from file; empty for pasted YAML
	BundleExternalCerts bool   // Copy external certs into clusters/<slug>/certs/ and rewrite YAML paths
	Conflict            ConflictStrategy
}

type rawKubeconfig struct {
	APIVersion     string                   `yaml:"apiVersion,omitempty"`
	Kind           string                   `yaml:"kind,omitempty"`
	CurrentContext string                   `yaml:"current-context,omitempty"`
	Preferences    map[string]any           `yaml:"preferences,omitempty"`
	Clusters       []rawNamedCluster        `yaml:"clusters"`
	Contexts       []rawNamedContext        `yaml:"contexts"`
	Users          []rawNamedUser           `yaml:"users"`
}

type rawNamedCluster struct {
	Name    string         `yaml:"name"`
	Cluster map[string]any `yaml:"cluster"`
}

type rawNamedContext struct {
	Name    string         `yaml:"name"`
	Context map[string]any `yaml:"context"`
}

type rawNamedUser struct {
	Name string         `yaml:"name"`
	User map[string]any `yaml:"user"`
}

var winReservedDeviceNames = map[string]bool{
	"CON": true, "PRN": true, "AUX": true, "NUL": true,
	"COM1": true, "COM2": true, "COM3": true, "COM4": true, "COM5": true,
	"COM6": true, "COM7": true, "COM8": true, "COM9": true,
	"LPT1": true, "LPT2": true, "LPT3": true, "LPT4": true, "LPT5": true,
	"LPT6": true, "LPT7": true, "LPT8": true, "LPT9": true,
}

// SanitizeSlug converts a cluster/context name into a safe Windows directory name (FR-SET-04).
func SanitizeSlug(name string) string {
	name = strings.TrimSpace(name)
	var b strings.Builder
	prevDash := false
	for _, r := range name {
		bad := r < 0x20 || strings.ContainsRune(`\/:*?"<>| `, r)
		if bad {
			if !prevDash && b.Len() > 0 {
				b.WriteByte('-')
				prevDash = true
			}
			continue
		}
		b.WriteRune(r)
		prevDash = false
	}
	slug := strings.Trim(b.String(), ".-")
	if slug == "" {
		slug = "cluster"
	}
	upper := strings.ToUpper(slug)
	base := upper
	if dot := strings.IndexByte(base, '.'); dot >= 0 {
		base = base[:dot]
	}
	if winReservedDeviceNames[base] {
		slug = "cluster-" + slug
	}
	return slug
}

// InspectKubeconfig parses raw kubeconfig YAML and extracts all valid contexts for preview (FR-SET-02).
func InspectKubeconfig(rawYAML string, sourceDir string) ([]ImportCandidate, error) {
	var cfg rawKubeconfig
	if err := yaml.Unmarshal([]byte(rawYAML), &cfg); err != nil {
		return nil, fmt.Errorf("YAML 解析失败: %w", err)
	}
	if len(cfg.Contexts) == 0 {
		return nil, errors.New("未在 kubeconfig 中找到任何有效 context")
	}
	if len(cfg.Clusters) == 0 {
		return nil, errors.New("未在 kubeconfig 中找到任何有效 cluster 定义")
	}

	clusterMap := make(map[string]map[string]any, len(cfg.Clusters))
	for _, c := range cfg.Clusters {
		clusterMap[c.Name] = c.Cluster
	}
	userMap := make(map[string]map[string]any, len(cfg.Users))
	for _, u := range cfg.Users {
		userMap[u.Name] = u.User
	}

	out := make([]ImportCandidate, 0, len(cfg.Contexts))
	for _, ctxItem := range cfg.Contexts {
		if ctxItem.Name == "" {
			continue
		}
		cName := strVal(ctxItem.Context["cluster"])
		uName := strVal(ctxItem.Context["user"])
		ns := strVal(ctxItem.Context["namespace"])
		if ns == "" {
			ns = "default"
		}
		cl := clusterMap[cName]
		us := userMap[uName]
		server := ""
		if cl != nil {
			server = strVal(cl["server"])
		}

		var missing []string
		for _, field := range []string{"certificate-authority"} {
			if cl != nil {
				if p := strVal(cl[field]); p != "" {
					resolved := resolveCertPath(p, sourceDir)
					if _, err := os.Stat(resolved); err != nil {
						missing = append(missing, p)
					}
				}
			}
		}
		for _, field := range []string{"client-certificate", "client-key"} {
			if us != nil {
				if p := strVal(us[field]); p != "" {
					resolved := resolveCertPath(p, sourceDir)
					if _, err := os.Stat(resolved); err != nil {
						missing = append(missing, p)
					}
				}
			}
		}

		envTag := "dev"
		lower := strings.ToLower(ctxItem.Name)
		if strings.Contains(lower, "prod") || strings.Contains(lower, "prd") {
			envTag = "prod"
		} else if strings.Contains(lower, "stag") {
			envTag = "staging"
		}

		out = append(out, ImportCandidate{
			ContextName:      ctxItem.Name,
			DisplayName:      ctxItem.Name,
			ClusterServer:    server,
			Namespace:        ns,
			EnvTag:           envTag,
			MissingCertPaths: missing,
		})
	}
	if len(out) == 0 {
		return nil, errors.New("未解析到命名有效的 context")
	}
	return out, nil
}

// ImportKubeconfigContexts archives selected contexts into <kubetermRoot>/clusters/<slug>/
// with self-contained external cert bundling and conflict resolution (FR-SET-01..04).
func ImportKubeconfigContexts(kubetermRoot, rawYAML string, selected []ImportCandidate, opts ImportOptions) ([]string, error) {
	if len(selected) == 0 {
		return nil, errors.New("未选择任何待导入的 Context")
	}
	if kubetermRoot == "" {
		kubetermRoot = UserConfigDir()
	}

	var baseCfg rawKubeconfig
	if err := yaml.Unmarshal([]byte(rawYAML), &baseCfg); err != nil {
		return nil, fmt.Errorf("YAML 解析失败: %w", err)
	}

	clusterMap := make(map[string]map[string]any, len(baseCfg.Clusters))
	for _, c := range baseCfg.Clusters {
		clusterMap[c.Name] = c.Cluster
	}
	userMap := make(map[string]map[string]any, len(baseCfg.Users))
	for _, u := range baseCfg.Users {
		userMap[u.Name] = u.User
	}
	ctxMap := make(map[string]rawNamedContext, len(baseCfg.Contexts))
	for _, c := range baseCfg.Contexts {
		ctxMap[c.Name] = c
	}

	clustersRoot := filepath.Join(kubetermRoot, "clusters")
	if err := os.MkdirAll(clustersRoot, 0o700); err != nil {
		return nil, err
	}

	var importedSlugs []string
	for _, cand := range selected {
		rawCtx, ok := ctxMap[cand.ContextName]
		if !ok {
			continue
		}
		baseName := cand.DisplayName
		if baseName == "" {
			baseName = cand.ContextName
		}
		slug := SanitizeSlug(baseName)
		targetDir := filepath.Join(clustersRoot, slug)

		preserveExistingMeta := false
		if _, err := os.Stat(targetDir); err == nil {
			if opts.Conflict == ConflictKeepBoth {
				for n := 2; ; n++ {
					trySlug := fmt.Sprintf("%s-%d", slug, n)
					tryDir := filepath.Join(clustersRoot, trySlug)
					if _, serr := os.Stat(tryDir); os.IsNotExist(serr) {
						slug = trySlug
						targetDir = tryDir
						break
					}
				}
			} else {
				preserveExistingMeta = true
			}
		}

		if err := os.MkdirAll(targetDir, 0o700); err != nil {
			return importedSlugs, err
		}

		cName := strVal(rawCtx.Context["cluster"])
		uName := strVal(rawCtx.Context["user"])

		clCopy := cloneMap(clusterMap[cName])
		usCopy := cloneMap(userMap[uName])
		ctxCopy := cloneMap(rawCtx.Context)
		if cand.Namespace != "" {
			ctxCopy["namespace"] = cand.Namespace
		}

		if opts.BundleExternalCerts {
			certsDir := filepath.Join(targetDir, "certs")
			bundleCertField(clCopy, "certificate-authority", opts.SourceDir, certsDir)
			bundleCertField(usCopy, "client-certificate", opts.SourceDir, certsDir)
			bundleCertField(usCopy, "client-key", opts.SourceDir, certsDir)
		}

		singleCfg := rawKubeconfig{
			APIVersion:     "v1",
			Kind:           "Config",
			CurrentContext: cand.ContextName,
			Clusters:       []rawNamedCluster{{Name: cName, Cluster: clCopy}},
			Contexts:       []rawNamedContext{{Name: cand.ContextName, Context: ctxCopy}},
			Users:          []rawNamedUser{{Name: uName, User: usCopy}},
		}
		yamlBytes, err := yaml.Marshal(&singleCfg)
		if err != nil {
			return importedSlugs, err
		}
		if err := os.WriteFile(filepath.Join(targetDir, "kubeconfig.yaml"), yamlBytes, 0o600); err != nil {
			return importedSlugs, err
		}

		// Write connection.json (preserving user customizations on ConflictOverwrite)
		connPath := filepath.Join(targetDir, "connection.json")
		profile := ClusterProfile{
			Slug:      slug,
			Name:      baseName,
			Context:   cand.ContextName,
			Namespace: cand.Namespace,
			Kubectl:   cand.KubectlVersion,
			Env:       cand.EnvTag,
			ReadOnly:  cand.ReadOnly,
		}
		if profile.Namespace == "" {
			profile.Namespace = "default"
		}
		if profile.Env == "" {
			profile.Env = "dev"
		}
		if preserveExistingMeta {
			if oldData, err := os.ReadFile(connPath); err == nil {
				var oldProfile ClusterProfile
				if json.Unmarshal(oldData, &oldProfile) == nil {
					if oldProfile.Name != "" {
						profile.Name = oldProfile.Name
					}
					if oldProfile.Env != "" {
						profile.Env = oldProfile.Env
					}
					if oldProfile.Kubectl != "" {
						profile.Kubectl = oldProfile.Kubectl
					}
					profile.ReadOnly = oldProfile.ReadOnly
				}
			}
		}
		if connBytes, err := json.MarshalIndent(profile, "", "  "); err == nil {
			_ = os.WriteFile(connPath, connBytes, 0o600)
		}

		importedSlugs = append(importedSlugs, slug)
	}
	return importedSlugs, nil
}

// LoadStoredClusters scans <kubetermRoot>/clusters/*/connection.json.
func LoadStoredClusters(kubetermRoot string) []ClusterProfile {
	if kubetermRoot == "" {
		kubetermRoot = UserConfigDir()
	}
	root := filepath.Join(kubetermRoot, "clusters")
	entries, err := os.ReadDir(root)
	if err != nil {
		return nil
	}
	var out []ClusterProfile
	for _, e := range entries {
		if !e.IsDir() {
			continue
		}
		data, err := os.ReadFile(filepath.Join(root, e.Name(), "connection.json"))
		if err != nil {
			continue
		}
		var cp ClusterProfile
		if json.Unmarshal(data, &cp) == nil {
			if cp.Slug == "" {
				cp.Slug = e.Name()
			}
			out = append(out, cp)
		}
	}
	return out
}

// DeleteStoredCluster removes <kubetermRoot>/clusters/<slug>/ cleanly (FR-SET-05).
func DeleteStoredCluster(kubetermRoot, slug string) error {
	if slug == "" || strings.ContainsAny(slug, `/\`) {
		return errors.New("invalid cluster slug")
	}
	if kubetermRoot == "" {
		kubetermRoot = UserConfigDir()
	}
	return os.RemoveAll(filepath.Join(kubetermRoot, "clusters", slug))
}

func bundleCertField(m map[string]any, key, sourceDir, certsDir string) {
	if m == nil {
		return
	}
	rawPath := strVal(m[key])
	if rawPath == "" {
		return
	}
	resolved := resolveCertPath(rawPath, sourceDir)
	if info, err := os.Stat(resolved); err != nil || info.IsDir() {
		return
	}
	if err := os.MkdirAll(certsDir, 0o700); err != nil {
		return
	}
	base := filepath.Base(resolved)
	dst := filepath.Join(certsDir, base)
	if err := copyFileAtomic(resolved, dst); err == nil {
		m[key] = "certs/" + base
	}
}

func resolveCertPath(p, sourceDir string) string {
	if filepath.IsAbs(p) || sourceDir == "" {
		return p
	}
	return filepath.Join(sourceDir, p)
}

func cloneMap(src map[string]any) map[string]any {
	dst := make(map[string]any, len(src))
	for k, v := range src {
		dst[k] = v
	}
	return dst
}

func strVal(v any) string {
	if v == nil {
		return ""
	}
	if s, ok := v.(string); ok {
		return strings.TrimSpace(s)
	}
	return strings.TrimSpace(fmt.Sprint(v))
}
