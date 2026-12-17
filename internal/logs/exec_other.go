//go:build !windows

package logs

import "os/exec"

func applyHiddenWindow(_ *exec.Cmd) {}
