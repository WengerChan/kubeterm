package logs

import (
	"bufio"
	"context"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"sync"
	"time"
)

// Options configures a Kubernetes pod log stream (FR-P1-04).
type Options struct {
	KubectlPath string
	KubeConfig  string
	Namespace   string
	Target      string // pod name or selector like "deploy/nginx"
	Container   string
	Previous    bool
	TailLines   int
}

// Streamer manages a background `kubectl logs -f` process with container switching,
// `--previous` toggle, and automatic reconnect on pod recreation.
type Streamer struct {
	mu       sync.Mutex
	opts     Options
	cancelFn context.CancelFunc
	paused   bool
}

// NewStreamer creates a new log streamer.
func NewStreamer(opts Options) *Streamer {
	if opts.KubectlPath == "" {
		opts.KubectlPath = "kubectl"
	}
	if opts.TailLines <= 0 {
		opts.TailLines = 200
	}
	return &Streamer{opts: opts}
}

// ListContainers discovers regular and init containers for the target pod (CREATE_NO_WINDOW).
func ListContainers(ctx context.Context, opts Options) ([]string, error) {
	if opts.KubectlPath == "" {
		opts.KubectlPath = "kubectl"
	}
	cctx, cancel := context.WithTimeout(ctx, 4*time.Second)
	defer cancel()

	args := []string{"get", "pod", opts.Target, "-o", "jsonpath={.spec.initContainers[*].name} {.spec.containers[*].name}"}
	if opts.Namespace != "" {
		args = append([]string{"-n", opts.Namespace}, args...)
	}
	cmd := exec.CommandContext(cctx, opts.KubectlPath, args...)
	if opts.KubeConfig != "" {
		cmd.Env = append(os.Environ(), "KUBECONFIG="+opts.KubeConfig)
	}
	applyHiddenWindow(cmd)

	out, err := cmd.Output()
	if err != nil {
		return nil, err
	}
	return strings.Fields(string(out)), nil
}

// Start begins streaming logs in a background goroutine, invoking onData with ANSI/text chunks.
// Automatically reconnects if the pod restarts or is recreated unless Previous is enabled.
func (s *Streamer) Start(onData func([]byte), onExit func(error)) {
	s.Stop()
	ctx, cancel := context.WithCancel(context.Background())

	s.mu.Lock()
	s.cancelFn = cancel
	opts := s.opts
	s.mu.Unlock()

	go func() {
		defer cancel()
		for {
			if ctx.Err() != nil {
				return
			}
			args := []string{"logs"}
			if opts.Namespace != "" {
				args = append(args, "-n", opts.Namespace)
			}
			args = append(args, opts.Target)
			if opts.Container != "" {
				args = append(args, "-c", opts.Container)
			}
			if opts.Previous {
				args = append(args, "--previous")
			} else {
				args = append(args, "-f")
			}
			args = append(args, fmt.Sprintf("--tail=%d", opts.TailLines))

			cmd := exec.CommandContext(ctx, opts.KubectlPath, args...)
			if opts.KubeConfig != "" {
				cmd.Env = append(os.Environ(), "KUBECONFIG="+opts.KubeConfig)
			}
			applyHiddenWindow(cmd)

			stdout, err := cmd.StdoutPipe()
			if err != nil {
				if onExit != nil {
					onExit(err)
				}
				return
			}
			cmd.Stderr = cmd.Stdout

			if err := cmd.Start(); err != nil {
				if onExit != nil {
					onExit(err)
				}
				return
			}

			reader := bufio.NewReader(stdout)
			buf := make([]byte, 8192)
			for {
				n, rerr := reader.Read(buf)
				if n > 0 && onData != nil {
					chunk := make([]byte, n)
					copy(chunk, buf[:n])
					onData(chunk)
				}
				if rerr != nil {
					break
				}
			}
			waitErr := cmd.Wait()
			if ctx.Err() != nil {
				return
			}
			if opts.Previous {
				if onExit != nil {
					onExit(waitErr)
				}
				return
			}
			// Pod may have been recreated: notify and retry after 1.5s
			if onData != nil {
				onData([]byte("\r\n\x1b[33m[KubeTerm Logs] 流已断开，1.5s 后自动重连以跟随重建的 Pod...\x1b[0m\r\n"))
			}
			select {
			case <-ctx.Done():
				return
			case <-time.After(1500 * time.Millisecond):
			}
		}
	}()
}

// UpdateOptions updates container or --previous flag and restarts the stream.
func (s *Streamer) UpdateOptions(mutate func(*Options), onData func([]byte), onExit func(error)) {
	s.mu.Lock()
	mutate(&s.opts)
	s.mu.Unlock()
	s.Start(onData, onExit)
}

// Options returns a copy of current stream options.
func (s *Streamer) Options() Options {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.opts
}

// Stop terminates any active background kubectl logs process.
func (s *Streamer) Stop() {
	s.mu.Lock()
	if s.cancelFn != nil {
		s.cancelFn()
		s.cancelFn = nil
	}
	s.mu.Unlock()
}
