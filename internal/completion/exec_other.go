//go:build !windows

package completion

import "os/exec"

func applyHiddenWindow(_ *exec.Cmd) {}
