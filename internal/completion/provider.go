package completion

import (
	"bytes"
	"context"
	"os"
	"os/exec"
	"strings"
	"sync"
	"time"
)

const (
	defaultTimeout  = 800 * time.Millisecond
	defaultCacheTTL = 3 * time.Second
)

type cacheEntry struct {
	candidates []Candidate
	expiresAt  time.Time
}

// Provider asynchronously executes `kubectl __complete` with timeout, cancellation, and short TTL cache.
type Provider struct {
	kubectlPath string
	timeout     time.Duration
	cacheTTL    time.Duration

	mu       sync.Mutex
	cancelFn context.CancelFunc
	cache    map[string]cacheEntry
}

// NewProvider creates a completion provider using the given kubectl binary path (default "kubectl").
func NewProvider(kubectlPath string) *Provider {
	if kubectlPath == "" {
		kubectlPath = "kubectl"
	}
	return &Provider{
		kubectlPath: kubectlPath,
		timeout:     defaultTimeout,
		cacheTTL:    defaultCacheTTL,
		cache:       make(map[string]cacheEntry),
	}
}

// Cancel cancels any in-flight `kubectl __complete` background invocation.
func (p *Provider) Cancel() {
	p.mu.Lock()
	if p.cancelFn != nil {
		p.cancelFn()
		p.cancelFn = nil
	}
	p.mu.Unlock()
}

// QueryAsync runs `kubectl __complete <args...> "<prefix>"` in a background goroutine.
// kubeConfigPath optionally binds the request to a tab's derived session kubeconfig.
func (p *Provider) QueryAsync(q Query, kubeConfigPath string, onResult func(Query, []Candidate)) {
	cacheKey := kubeConfigPath + "\x02" + strings.Join(q.Args, "\x00") + "\x01" + q.Prefix

	p.mu.Lock()
	if entry, ok := p.cache[cacheKey]; ok && time.Now().Before(entry.expiresAt) {
		cached := append([]Candidate(nil), entry.candidates...)
		p.mu.Unlock()
		if onResult != nil {
			onResult(q, cached)
		}
		return
	}
	if p.cancelFn != nil {
		p.cancelFn()
	}
	ctx, cancel := context.WithTimeout(context.Background(), p.timeout)
	p.cancelFn = cancel
	p.mu.Unlock()

	go func() {
		defer cancel()
		args := make([]string, 0, 2+len(q.Args))
		args = append(args, "__complete")
		args = append(args, q.Args...)
		args = append(args, q.Prefix)

		cmd := exec.CommandContext(ctx, p.kubectlPath, args...)
		if kubeConfigPath != "" {
			cmd.Env = append(os.Environ(), "KUBECONFIG="+kubeConfigPath)
		}
		applyHiddenWindow(cmd)

		var stdout bytes.Buffer
		cmd.Stdout = &stdout
		err := cmd.Run()
		if ctx.Err() != nil {
			return
		}
		if err != nil && stdout.Len() == 0 {
			if onResult != nil {
				onResult(q, nil)
			}
			return
		}

		cands, _ := ParseCompleteOutput(stdout.String())
		if len(cands) > 12 {
			cands = cands[:12]
		}

		p.mu.Lock()
		p.cache[cacheKey] = cacheEntry{
			candidates: append([]Candidate(nil), cands...),
			expiresAt:  time.Now().Add(p.cacheTTL),
		}
		p.mu.Unlock()

		if onResult != nil {
			onResult(q, cands)
		}
	}()
}
