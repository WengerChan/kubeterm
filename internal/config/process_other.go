//go:build !windows

package config

import (
	"os"
	"os/exec"
	"syscall"
)

func isProcessAlive(pid int) bool {
	p, err := os.FindProcess(pid)
	if err != nil {
		return false
	}
	return p.Signal(syscall.Signal(0)) == nil
}

func applyHiddenWindow(_ *exec.Cmd) {}
