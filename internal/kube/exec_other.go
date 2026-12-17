//go:build !windows

package kube

import "os/exec"

func applyHiddenWindow(_ *exec.Cmd) {}
