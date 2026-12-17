//go:build windows

package main

import (
	"io"
	"log"
	"os"
	"path/filepath"
	"strings"
	"time"

	"kubeterm/internal/config"
	"kubeterm/internal/pty"
)

func main() {
	exeDir, _ := os.Getwd()
	binDir := filepath.Join(exeDir, "assets", "bin")
	busybox := filepath.Join(binDir, "busybox64u.exe")
	conptyDir := filepath.Join(binDir, "conpty")
	initSh := filepath.Join(exeDir, "assets", "init.sh")

	// FR-FIX-01: Auto-provision assets/bin/tools/vi.exe from busybox64u.exe
	toolsDir, err := config.EnsureViTool(busybox)
	if err != nil {
		log.Printf("EnsureViTool warning: %v", err)
	}
	pathParts := []string{}
	if toolsDir != "" {
		pathParts = append(pathParts, toolsDir)
	}
	pathParts = append(pathParts, binDir, os.Getenv("PATH"))

	// FR-FIX-02: Standardized SHELL & KUBE_EDITOR=vi.exe
	env := map[string]string{
		"SHELL":       busybox,
		"KUBE_EDITOR": "vi.exe",
		"EDITOR":      "vi.exe",
		"TERM":        "xterm-256color",
		"COLORTERM":   "truecolor",
		"LANG":        "C.UTF-8",
		"LC_ALL":      "C.UTF-8",
		"PATH":        strings.Join(pathParts, ";"),
	}
	if _, err := os.Stat(initSh); err == nil {
		env["ENV"] = initSh
	}

	sess, err := pty.StartSession(pty.SessionConfig{
		ShellPath: busybox,
		Args:      []string{"sh", "-l"},
		WorkDir:   exeDir,
		Cols:      120,
		Rows:      36,
		ConPTYDir: conptyDir,
		Env:       env,
	})
	if err != nil {
		log.Fatalf("start ConPTY session failed: %v", err)
	}
	defer sess.Close()

	log.Printf("BusyBox ConPTY started, root PID=%d, bundledConPTY=%v", sess.PID(), sess.UsingBundledConPTY())
	go func() { _, _ = io.Copy(os.Stdout, sess) }()

	smokeCmds := []string{
		"echo '中文UTF8测试_OK'\r",
		"echo \"SHELL=$SHELL KUBE_EDITOR=$KUBE_EDITOR\"\r",
		"which vi.exe\r",
		"echo '/bin/sh' | awk '{print \"PATH_CHECK:\" $1}'\r",
		"kubectl version --client\r",
		"exit\r",
	}
	for _, cmd := range smokeCmds {
		time.Sleep(400 * time.Millisecond)
		if _, err := sess.Write([]byte(cmd)); err != nil {
			log.Fatalf("write failed: %v", err)
		}
	}

	code, err := sess.Wait()
	log.Printf("Session exited: code=%d err=%v", code, err)
}
