//go:build windows

package main

import (
	"log"
	"os"
	"path/filepath"

	"kubeterm/internal/completion"
	"kubeterm/internal/config"
	"kubeterm/internal/highlight"
	"kubeterm/internal/terminal"
	"kubeterm/internal/ui"
	"kubeterm/internal/ui/d3d11"
)

func resolveAppDir() string {
	if exe, err := os.Executable(); err == nil {
		dir := filepath.Dir(exe)
		if _, err := os.Stat(filepath.Join(dir, "assets")); err == nil {
			return dir
		}
	}
	wd, _ := os.Getwd()
	return wd
}

func main() {
	appDir := resolveAppDir()
	assetsDir := filepath.Join(appDir, "assets")
	binDir := filepath.Join(assetsDir, "bin")

	// FR-P0-03: Clean up orphan derived .session-*.yaml kubeconfigs from crashed runs
	if removed := config.CleanupOrphanSessionConfigs(""); removed > 0 {
		log.Printf("Cleaned up %d orphan session kubeconfig file(s)", removed)
	}

	settings := config.LoadSettings()

	atlas, err := ui.NewGlyphAtlas(filepath.Join(assetsDir, "fonts"), 11.0, 96.0)
	if err != nil {
		log.Fatalf("init glyph atlas failed: %v", err)
	}
	defer atlas.Close()

	renderer := d3d11.NewRenderer(filepath.Join(assetsDir, "shaders"), atlas)

	// Prefer user override %USERPROFILE%\.kubeterm\highlights.json if present
	hlPath := filepath.Join(assetsDir, "highlights.json")
	userHL := filepath.Join(config.UserConfigDir(), "highlights.json")
	if _, err := os.Stat(userHL); err == nil {
		hlPath = userHL
	}
	hlEngine, err := highlight.LoadFile(hlPath)
	if err != nil {
		log.Printf("load highlights.json warning: %v (using defaults)", err)
		hlEngine = highlight.NewDefault()
	}

	compProvider := completion.NewProvider("kubectl")

	cfg := ui.AppConfig{
		AppDir:          appDir,
		BusyBoxPath:     filepath.Join(binDir, "busybox64u.exe"),
		ConPTYDir:       filepath.Join(binDir, "conpty"),
		InitScriptPath:  filepath.Join(assetsDir, "init.sh"),
		KubectlPath:     "kubectl",
		ScrollbackLimit: terminal.DefaultScrollbackLimit,
		InitialWidth:    1180,
		InitialHeight:   760,
		Settings:        settings,
	}

	if err := ui.RunApp(cfg, renderer, atlas, hlEngine, compProvider); err != nil {
		log.Fatalf("KubeTerm exited with error: %v", err)
	}
}
