package config

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
)

const (
	KubectlSourceManaged = "ManagedDir"
	KubectlSourcePath    = "SystemPath"
)

// DiscoveredKubectl describes a kubectl binary discovered in a probe directory or system PATH (v5.0 Section 5.5 & 6.2).
type DiscoveredKubectl struct {
	Version   string
	ExePath   string
	SourceDir string
	Source    string // "ManagedDir" | "SystemPath"
	SHA256    string // 64-char lowercase hex
	FileSize  int64
}

type probeCacheKey struct {
	path    string
	size    int64
	modUnix int64
}

var (
	probeCacheMu sync.Mutex
	probeCache   = make(map[probeCacheKey]string)
	shaCacheMu   sync.Mutex
	shaCache     = make(map[probeCacheKey]string)
	semverRe     = regexp.MustCompile(`(\d+\.\d+\.\d+)`)
)

// ResolveProbeDir expands %USERPROFILE% and resolves relative paths against exeDir.
func ResolveProbeDir(exeDir, dir string) string {
	dir = strings.TrimSpace(dir)
	if dir == "" {
		return ""
	}
	if strings.Contains(dir, "%USERPROFILE%") {
		if home, err := os.UserHomeDir(); err == nil && home != "" {
			dir = strings.ReplaceAll(dir, "%USERPROFILE%", home)
		}
	}
	if filepath.IsAbs(dir) {
		return filepath.Clean(dir)
	}
	return filepath.Clean(filepath.Join(exeDir, dir))
}

// ComputeFileSHA256Cached computes lowercase 64-char SHA-256 hex cached by (path, size, mtime) (v5.0 Section 5.5).
func ComputeFileSHA256Cached(filePath string) (string, error) {
	cleanPath := filepath.Clean(filePath)
	info, err := os.Stat(cleanPath)
	if err != nil {
		return "", err
	}
	key := probeCacheKey{
		path:    cleanPath,
		size:    info.Size(),
		modUnix: info.ModTime().UnixNano(),
	}
	shaCacheMu.Lock()
	if h, ok := shaCache[key]; ok {
		shaCacheMu.Unlock()
		return h, nil
	}
	shaCacheMu.Unlock()

	f, err := os.Open(cleanPath)
	if err != nil {
		return "", err
	}
	defer f.Close()

	hasher := sha256.New()
	if _, err := io.Copy(hasher, f); err != nil {
		return "", err
	}
	sum := hex.EncodeToString(hasher.Sum(nil))

	shaCacheMu.Lock()
	shaCache[key] = sum
	shaCacheMu.Unlock()
	return sum, nil
}

// ScanKubectlBinaries scans primaryDir and extraDirs (max depth 2) for both
// `<dir>/<ver>/kubectl.exe` and flat `<dir>/kubectl*.exe` binaries, plus system PATH (v5.0 Section 5.5).
func ScanKubectlBinaries(exeDir, primaryDir string, extraDirs []string) []DiscoveredKubectl {
	rawDirs := make([]string, 0, 1+len(extraDirs))
	if primaryDir != "" {
		rawDirs = append(rawDirs, primaryDir)
	}
	rawDirs = append(rawDirs, extraDirs...)

	seenVer := make(map[string]bool)
	seenPath := make(map[string]bool)
	var results []DiscoveredKubectl

	for _, rd := range rawDirs {
		absDir := ResolveProbeDir(exeDir, rd)
		if absDir == "" {
			continue
		}
		entries, err := os.ReadDir(absDir)
		if err != nil {
			continue
		}

		for _, e := range entries {
			full := filepath.Join(absDir, e.Name())
			if !e.IsDir() {
				if isKubectlExeName(e.Name()) {
					addDiscovered(&results, seenVer, seenPath, full, absDir, "", KubectlSourceManaged)
				}
				continue
			}
			subEntries, err := os.ReadDir(full)
			if err != nil {
				continue
			}
			for _, se := range subEntries {
				if se.IsDir() {
					continue
				}
				if isKubectlExeName(se.Name()) {
					addDiscovered(&results, seenVer, seenPath, filepath.Join(full, se.Name()), absDir, e.Name(), KubectlSourceManaged)
				}
			}
		}
	}

	// Also probe kubectl on system PATH (v5.0 Section 5.5)
	if pathExe, err := exec.LookPath("kubectl"); err == nil && pathExe != "" {
		if absExe, aerr := filepath.Abs(pathExe); aerr == nil {
			addDiscovered(&results, seenVer, seenPath, absExe, filepath.Dir(absExe), "", KubectlSourcePath)
		}
	}

	sort.SliceStable(results, func(i, j int) bool {
		return compareSemverDesc(results[i].Version, results[j].Version)
	})
	return results
}

func compareSemverDesc(a, b string) bool {
	pa := parseSemverTuple(a)
	pb := parseSemverTuple(b)
	for i := 0; i < 3; i++ {
		if pa[i] != pb[i] {
			return pa[i] > pb[i]
		}
	}
	return a < b
}

func parseSemverTuple(v string) [3]int {
	m := semverRe.FindStringSubmatch(v)
	if len(m) < 2 {
		return [3]int{-1, -1, -1}
	}
	parts := strings.Split(m[1], ".")
	var out [3]int
	for i := 0; i < 3 && i < len(parts); i++ {
		out[i], _ = strconv.Atoi(parts[i])
	}
	return out
}

func isKubectlExeName(name string) bool {
	lower := strings.ToLower(name)
	return strings.HasPrefix(lower, "kubectl") && strings.HasSuffix(lower, ".exe")
}

func addDiscovered(results *[]DiscoveredKubectl, seenVer, seenPath map[string]bool, exePath, sourceDir, parentDirName, source string) {
	cleanPath := filepath.Clean(exePath)
	lowerPath := strings.ToLower(cleanPath)
	if seenPath[lowerPath] {
		return
	}
	info, err := os.Stat(cleanPath)
	if err != nil || info.IsDir() {
		return
	}
	seenPath[lowerPath] = true

	ver := detectKubectlVersion(cleanPath, info, parentDirName)
	if seenVer[ver] {
		return
	}
	seenVer[ver] = true
	sum, _ := ComputeFileSHA256Cached(cleanPath)
	*results = append(*results, DiscoveredKubectl{
		Version:   ver,
		ExePath:   cleanPath,
		SourceDir: sourceDir,
		Source:    source,
		SHA256:    sum,
		FileSize:  info.Size(),
	})
}

func detectKubectlVersion(exePath string, info os.FileInfo, parentDirName string) string {
	key := probeCacheKey{
		path:    exePath,
		size:    info.Size(),
		modUnix: info.ModTime().UnixNano(),
	}
	probeCacheMu.Lock()
	if cached, ok := probeCache[key]; ok {
		probeCacheMu.Unlock()
		return cached
	}
	probeCacheMu.Unlock()

	ctx, cancel := context.WithTimeout(context.Background(), 2000*time.Millisecond)
	ver, err := ProbeKubectlVersion(ctx, exePath)
	cancel()

	if err != nil || ver == "" {
		base := filepath.Base(exePath)
		if m := semverRe.FindStringSubmatch(base); len(m) >= 2 {
			ver = m[1]
		} else if parentDirName != "" {
			if m := semverRe.FindStringSubmatch(parentDirName); len(m) >= 2 {
				ver = m[1]
			}
		}
	}
	if ver == "" {
		ver = fmt.Sprintf("custom (%s)", filepath.Base(exePath))
	}

	probeCacheMu.Lock()
	probeCache[key] = ver
	probeCacheMu.Unlock()
	return ver
}

// ImportKubectlBinaryStrict implements v5.0 Delta #4 & TC-06:
// runs `<srcPath> version --client` silently; if execution fails or version cannot be parsed,
// aborts import with an error without polluting the managed directory.
func ImportKubectlBinaryStrict(exeDir, primaryDir, srcPath string) (DiscoveredKubectl, error) {
	info, err := os.Stat(srcPath)
	if err != nil {
		return DiscoveredKubectl{}, fmt.Errorf("导入失败: %w", err)
	}
	if info.IsDir() {
		return DiscoveredKubectl{}, errors.New("导入失败：所选路径不是可执行文件")
	}

	ctx, cancel := context.WithTimeout(context.Background(), 2000*time.Millisecond)
	probed, perr := ProbeKubectlVersion(ctx, srcPath)
	cancel()
	if perr != nil || strings.TrimSpace(probed) == "" {
		return DiscoveredKubectl{}, errors.New("导入失败：无法识别 kubectl 版本（请确认所选为有效的 kubectl.exe）")
	}
	ver := strings.TrimPrefix(strings.TrimPrefix(strings.TrimSpace(probed), "v"), "V")

	safeVer := SanitizeSlug(ver)
	absPrimary := ResolveProbeDir(exeDir, primaryDir)
	if absPrimary == "" {
		absPrimary = filepath.Join(exeDir, "kubectl")
	}
	dstDir := filepath.Join(absPrimary, "v"+safeVer)
	if err := os.MkdirAll(dstDir, 0o755); err != nil {
		return DiscoveredKubectl{}, err
	}
	dstPath := filepath.Join(dstDir, "kubectl.exe")
	if err := copyFileAtomic(srcPath, dstPath); err != nil {
		return DiscoveredKubectl{}, err
	}
	sum, _ := ComputeFileSHA256Cached(dstPath)
	return DiscoveredKubectl{
		Version:   ver,
		ExePath:   dstPath,
		SourceDir: absPrimary,
		Source:    KubectlSourceManaged,
		SHA256:    sum,
		FileSize:  info.Size(),
	}, nil
}

// DeleteManagedKubectl deletes a managed kubectl binary inside managedRoot (never deletes SystemPath binaries).
func DeleteManagedKubectl(managedRoot, exePath string) error {
	cleanRoot := filepath.Clean(managedRoot)
	cleanExe := filepath.Clean(exePath)
	rel, err := filepath.Rel(cleanRoot, cleanExe)
	if err != nil || strings.HasPrefix(rel, "..") {
		return errors.New("仅允许删除受管探测目录内的 kubectl.exe，不能删除系统 PATH 文件")
	}
	if err := os.Remove(cleanExe); err != nil {
		return err
	}
	// Clean up empty parent version directory if it's a direct child of managedRoot
	parent := filepath.Dir(cleanExe)
	if parent != cleanRoot {
		_ = os.Remove(parent)
	}
	return nil
}

// ImportKubectlBinary detects the version of srcPath and copies it into <primaryDir>/<ver>/kubectl.exe.
func ImportKubectlBinary(exeDir, primaryDir, srcPath string) (DiscoveredKubectl, error) {
	return ImportKubectlBinaryWithVersion(exeDir, primaryDir, srcPath, "")
}

// ImportKubectlBinaryWithVersion copies srcPath to `<primaryDir>/<version>/kubectl.exe` with optional manualVersion.
func ImportKubectlBinaryWithVersion(exeDir, primaryDir, srcPath, manualVersion string) (DiscoveredKubectl, error) {
	info, err := os.Stat(srcPath)
	if err != nil {
		return DiscoveredKubectl{}, err
	}
	if info.IsDir() {
		return DiscoveredKubectl{}, errors.New("所选路径不是可执行文件")
	}

	ver := strings.TrimSpace(manualVersion)
	ver = strings.TrimPrefix(strings.TrimPrefix(ver, "v"), "V")
	if ver == "" {
		ctx, cancel := context.WithTimeout(context.Background(), 2000*time.Millisecond)
		probed, perr := ProbeKubectlVersion(ctx, srcPath)
		cancel()
		if perr == nil && probed != "" {
			ver = strings.TrimPrefix(strings.TrimPrefix(probed, "v"), "V")
		} else if m := semverRe.FindStringSubmatch(filepath.Base(srcPath)); len(m) >= 2 {
			ver = m[1]
		}
	}
	if ver == "" {
		return DiscoveredKubectl{}, errors.New("无法自动识别 kubectl 版本，请手动填写版本号后再导入")
	}

	safeVer := SanitizeSlug(ver)
	absPrimary := ResolveProbeDir(exeDir, primaryDir)
	if absPrimary == "" {
		absPrimary = filepath.Join(exeDir, "kubectl")
	}
	dstDir := filepath.Join(absPrimary, safeVer)
	if err := os.MkdirAll(dstDir, 0o755); err != nil {
		return DiscoveredKubectl{}, err
	}
	dstPath := filepath.Join(dstDir, "kubectl.exe")
	if err := copyFileAtomic(srcPath, dstPath); err != nil {
		return DiscoveredKubectl{}, err
	}
	sum, _ := ComputeFileSHA256Cached(dstPath)
	return DiscoveredKubectl{
		Version:   ver,
		ExePath:   dstPath,
		SourceDir: absPrimary,
		Source:    KubectlSourceManaged,
		SHA256:    sum,
		FileSize:  info.Size(),
	}, nil
}

// ResolveKubectlExe returns the path to the kubectl.exe matching requestedVersion (or default, or highest discovered),
// falling back to "kubectl" on PATH.
func ResolveKubectlExe(exeDir string, s Settings, requestedVersion string) string {
	ver := strings.TrimSpace(requestedVersion)
	if ver == "" || strings.EqualFold(ver, "default") {
		ver = strings.TrimSpace(s.DefaultKubectl)
	}
	if strings.EqualFold(ver, "system") {
		return "kubectl"
	}
	verClean := strings.TrimPrefix(strings.TrimPrefix(ver, "v"), "V")
	discovered := ScanKubectlBinaries(exeDir, s.KubectlDir, s.KubectlSearchDirs)
	if verClean == "" {
		if len(discovered) > 0 {
			return discovered[0].ExePath
		}
		return "kubectl"
	}
	for _, d := range discovered {
		dClean := strings.TrimPrefix(strings.TrimPrefix(d.Version, "v"), "V")
		if strings.EqualFold(dClean, verClean) {
			return d.ExePath
		}
	}
	return "kubectl"
}
