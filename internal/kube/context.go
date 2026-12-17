package kube

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"

	"gopkg.in/yaml.v3"
)

// Status represents the active Kubernetes context and namespace parsed from kubeconfig.
type Status struct {
	CurrentContext string
	Namespace      string
	Contexts       []string
	ConfigPaths    []string
}

type kubeConfigFile struct {
	CurrentContext string `yaml:"current-context"`
	Contexts       []struct {
		Name    string `yaml:"name"`
		Context struct {
			Cluster   string `yaml:"cluster"`
			Namespace string `yaml:"namespace"`
			User      string `yaml:"user"`
		} `yaml:"context"`
	} `yaml:"contexts"`
}

// ConfigPaths resolves KUBECONFIG env var or falls back to ~/.kube/config.
func ConfigPaths() []string {
	if env := strings.TrimSpace(os.Getenv("KUBECONFIG")); env != "" {
		raw := filepath.SplitList(env)
		out := make([]string, 0, len(raw))
		for _, p := range raw {
			p = strings.TrimSpace(p)
			if p != "" {
				out = append(out, p)
			}
		}
		if len(out) > 0 {
			return out
		}
	}
	home, err := os.UserHomeDir()
	if err != nil || home == "" {
		return nil
	}
	return []string{filepath.Join(home, ".kube", "config")}
}

// ReadStatus parses kubeconfig files read-only without invoking kubectl.
func ReadStatus() (Status, error) {
	return ReadStatusFromPaths(ConfigPaths())
}

// ReadStatusFromPaths parses one or more kubeconfig YAML files in order.
func ReadStatusFromPaths(paths []string) (Status, error) {
	st := Status{
		Namespace:   "default",
		ConfigPaths: paths,
	}
	if len(paths) == 0 {
		return st, nil
	}

	seen := make(map[string]struct{})
	nsByCtx := make(map[string]string)

	for _, p := range paths {
		data, err := os.ReadFile(p)
		if err != nil {
			continue
		}
		var cfg kubeConfigFile
		if err := yaml.Unmarshal(data, &cfg); err != nil {
			continue
		}
		if st.CurrentContext == "" && cfg.CurrentContext != "" {
			st.CurrentContext = cfg.CurrentContext
		}
		for _, c := range cfg.Contexts {
			if c.Name == "" {
				continue
			}
			if _, exists := seen[c.Name]; !exists {
				seen[c.Name] = struct{}{}
				st.Contexts = append(st.Contexts, c.Name)
				nsByCtx[c.Name] = c.Context.Namespace
			}
		}
	}

	if st.CurrentContext != "" {
		if ns := strings.TrimSpace(nsByCtx[st.CurrentContext]); ns != "" {
			st.Namespace = ns
		}
	}
	return st, nil
}

// SwitchContext invokes `kubectl config use-context <name>` silently (CREATE_NO_WINDOW).
func SwitchContext(ctx context.Context, kubectlPath, contextName string) error {
	if kubectlPath == "" {
		kubectlPath = "kubectl"
	}
	cctx, cancel := context.WithTimeout(ctx, 3*time.Second)
	defer cancel()
	cmd := exec.CommandContext(cctx, kubectlPath, "config", "use-context", contextName)
	applyHiddenWindow(cmd)
	out, err := cmd.CombinedOutput()
	if err != nil {
		return fmt.Errorf("kubectl use-context failed: %w (%s)", err, strings.TrimSpace(string(out)))
	}
	return nil
}

// SwitchNamespace invokes `kubectl config set-context --current --namespace=<ns>` silently.
func SwitchNamespace(ctx context.Context, kubectlPath, namespace string) error {
	if kubectlPath == "" {
		kubectlPath = "kubectl"
	}
	cctx, cancel := context.WithTimeout(ctx, 3*time.Second)
	defer cancel()
	cmd := exec.CommandContext(cctx, kubectlPath, "config", "set-context", "--current", "--namespace="+namespace)
	applyHiddenWindow(cmd)
	out, err := cmd.CombinedOutput()
	if err != nil {
		return fmt.Errorf("kubectl set-context namespace failed: %w (%s)", err, strings.TrimSpace(string(out)))
	}
	return nil
}

// ListNamespaces fetches available Kubernetes namespaces silently (CREATE_NO_WINDOW).
func ListNamespaces(ctx context.Context, kubectlPath, kubeConfigPath string) ([]string, error) {
	if kubectlPath == "" {
		kubectlPath = "kubectl"
	}
	cctx, cancel := context.WithTimeout(ctx, 4*time.Second)
	defer cancel()
	cmd := exec.CommandContext(cctx, kubectlPath, "get", "ns", "-o", "name")
	if kubeConfigPath != "" {
		cmd.Env = append(os.Environ(), "KUBECONFIG="+kubeConfigPath)
	}
	applyHiddenWindow(cmd)
	out, err := cmd.Output()
	if err != nil {
		return nil, err
	}
	var res []string
	for _, line := range strings.Split(string(out), "\n") {
		name := strings.TrimSpace(strings.TrimPrefix(strings.TrimSpace(line), "namespace/"))
		if name != "" {
			res = append(res, name)
		}
	}
	return res, nil
}

// TestConnection runs `kubectl version --request-timeout=5s` silently to verify cluster reachability.
func TestConnection(ctx context.Context, kubectlPath, kubeConfigPath, contextName string) (string, error) {
	if kubectlPath == "" {
		kubectlPath = "kubectl"
	}
	cctx, cancel := context.WithTimeout(ctx, 6*time.Second)
	defer cancel()
	args := []string{"version", "--request-timeout=5s"}
	if contextName != "" {
		args = append([]string{"--context", contextName}, args...)
	}
	cmd := exec.CommandContext(cctx, kubectlPath, args...)
	if kubeConfigPath != "" {
		cmd.Env = append(os.Environ(), "KUBECONFIG="+kubeConfigPath)
	}
	applyHiddenWindow(cmd)
	out, err := cmd.CombinedOutput()
	if err != nil {
		return "", fmt.Errorf("%s", strings.TrimSpace(string(out)))
	}
	for _, line := range strings.Split(string(out), "\n") {
		if strings.Contains(line, "Server Version:") {
			return strings.TrimSpace(line), nil
		}
	}
	return "Connected (OK)", nil
}
