package config

import (
	"os"
	"path/filepath"
	"strconv"
	"strings"
)

// Theme defines a complete terminal & UI color scheme.
type Theme struct {
	Name       string
	Background [4]float32
	Foreground [4]float32
	Cursor     [4]float32
	Selection  [4]float32
	TabBarBG   [4]float32
	StatusBG   [4]float32
	Accent     [4]float32
	ANSI16     [16][3]uint8
}

// BuiltinThemes returns the 5 curated built-in themes from PRD v3.0.
func BuiltinThemes() []Theme {
	return []Theme{
		{
			Name:       "Tokyo Night",
			Background: hexRGBA("#1A1B26"),
			Foreground: hexRGBA("#C0CAF5"),
			Cursor:     hexRGBA("#7AA2F7"),
			Selection:  [4]float32{0.200, 0.275, 0.486, 0.65},
			TabBarBG:   hexRGBA("#16161E"),
			StatusBG:   hexRGBA("#16161E"),
			Accent:     hexRGBA("#7AA2F7"),
			ANSI16: [16][3]uint8{
				hexRGB("#15161E"), hexRGB("#F7768E"), hexRGB("#9ECE6A"), hexRGB("#E0AF68"),
				hexRGB("#7AA2F7"), hexRGB("#BB9AF7"), hexRGB("#7DCFFF"), hexRGB("#A9B1D6"),
				hexRGB("#414868"), hexRGB("#F7768E"), hexRGB("#9ECE6A"), hexRGB("#E0AF68"),
				hexRGB("#7AA2F7"), hexRGB("#BB9AF7"), hexRGB("#7DCFFF"), hexRGB("#C0CAF5"),
			},
		},
		{
			Name:       "Catppuccin Mocha",
			Background: hexRGBA("#1E1E2E"),
			Foreground: hexRGBA("#CDD6F4"),
			Cursor:     hexRGBA("#F5E0DC"),
			Selection:  [4]float32{0.345, 0.357, 0.439, 0.65},
			TabBarBG:   hexRGBA("#181825"),
			StatusBG:   hexRGBA("#181825"),
			Accent:     hexRGBA("#89B4FA"),
			ANSI16: [16][3]uint8{
				hexRGB("#45475A"), hexRGB("#F38BA8"), hexRGB("#A6E3A1"), hexRGB("#F9E2AF"),
				hexRGB("#89B4FA"), hexRGB("#F5C2E7"), hexRGB("#94E2D5"), hexRGB("#BAC2DE"),
				hexRGB("#585B70"), hexRGB("#F38BA8"), hexRGB("#A6E3A1"), hexRGB("#F9E2AF"),
				hexRGB("#89B4FA"), hexRGB("#F5C2E7"), hexRGB("#94E2D5"), hexRGB("#A6ADC8"),
			},
		},
		{
			Name:       "Dracula",
			Background: hexRGBA("#282A36"),
			Foreground: hexRGBA("#F8F8F2"),
			Cursor:     hexRGBA("#BD93F9"),
			Selection:  [4]float32{0.267, 0.278, 0.353, 0.75},
			TabBarBG:   hexRGBA("#21222C"),
			StatusBG:   hexRGBA("#21222C"),
			Accent:     hexRGBA("#BD93F9"),
			ANSI16: [16][3]uint8{
				hexRGB("#21222C"), hexRGB("#FF5555"), hexRGB("#50FA7B"), hexRGB("#F1FA8C"),
				hexRGB("#BD93F9"), hexRGB("#FF79C6"), hexRGB("#8BE9FD"), hexRGB("#F8F8F2"),
				hexRGB("#6272A4"), hexRGB("#FF6E6E"), hexRGB("#69FF94"), hexRGB("#FFFFA5"),
				hexRGB("#D6ACFF"), hexRGB("#FF92DF"), hexRGB("#A4FFFF"), hexRGB("#FFFFFF"),
			},
		},
		{
			Name:       "One Dark",
			Background: hexRGBA("#1C2027"),
			Foreground: hexRGBA("#ABB2BF"),
			Cursor:     hexRGBA("#61AFEF"),
			Selection:  [4]float32{0.231, 0.427, 0.678, 0.65},
			TabBarBG:   hexRGBA("#15181E"),
			StatusBG:   hexRGBA("#15181E"),
			Accent:     hexRGBA("#61AFEF"),
			ANSI16: [16][3]uint8{
				hexRGB("#1E222A"), hexRGB("#E06C75"), hexRGB("#98C379"), hexRGB("#E5C07B"),
				hexRGB("#61AFEF"), hexRGB("#C678DD"), hexRGB("#56B6C2"), hexRGB("#ABB2BF"),
				hexRGB("#5C6370"), hexRGB("#F44747"), hexRGB("#4EC9B0"), hexRGB("#FFCB6B"),
				hexRGB("#82AAFF"), hexRGB("#C792EA"), hexRGB("#89DDFF"), hexRGB("#FFFFFF"),
			},
		},
		{
			Name:       "GitHub Light",
			Background: hexRGBA("#FFFFFF"),
			Foreground: hexRGBA("#24292F"),
			Cursor:     hexRGBA("#0969DA"),
			Selection:  [4]float32{0.035, 0.412, 0.855, 0.25},
			TabBarBG:   hexRGBA("#F6F8FA"),
			StatusBG:   hexRGBA("#F6F8FA"),
			Accent:     hexRGBA("#0969DA"),
			ANSI16: [16][3]uint8{
				hexRGB("#24292F"), hexRGB("#CF222E"), hexRGB("#116329"), hexRGB("#4D2D00"),
				hexRGB("#0969DA"), hexRGB("#8250DF"), hexRGB("#1B7C83"), hexRGB("#6E7781"),
				hexRGB("#57606A"), hexRGB("#A40E26"), hexRGB("#1A7F37"), hexRGB("#633C01"),
				hexRGB("#218BFF"), hexRGB("#A475F9"), hexRGB("#3192AA"), hexRGB("#8C959F"),
			},
		},
		{
			Name:       "Paper",
			Background: hexRGBA("#FBFBF8"),
			Foreground: hexRGBA("#2B2D30"),
			Cursor:     hexRGBA("#2563EB"),
			Selection:  [4]float32{0.145, 0.388, 0.922, 0.22},
			TabBarBG:   hexRGBA("#F2F2EC"),
			StatusBG:   hexRGBA("#F2F2EC"),
			Accent:     hexRGBA("#2563EB"),
			ANSI16: [16][3]uint8{
				hexRGB("#2B2D30"), hexRGB("#C83E3B"), hexRGB("#2E7D32"), hexRGB("#9A6700"),
				hexRGB("#2563EB"), hexRGB("#7C3AED"), hexRGB("#0E7490"), hexRGB("#5F6672"),
				hexRGB("#6E7681"), hexRGB("#B91C1C"), hexRGB("#15803D"), hexRGB("#A16207"),
				hexRGB("#1D4ED8"), hexRGB("#6D28D9"), hexRGB("#0891B2"), hexRGB("#9CA3AF"),
			},
		},
	}
}

// AllThemes returns built-in themes plus any custom *.xresources files under <userConfigDir>/schemes/.
func AllThemes(userConfigDir string) []Theme {
	themes := BuiltinThemes()
	if userConfigDir == "" {
		userConfigDir = UserConfigDir()
	}
	schemesDir := filepath.Join(userConfigDir, "schemes")
	entries, err := os.ReadDir(schemesDir)
	if err != nil {
		return themes
	}
	for _, e := range entries {
		if e.IsDir() || !strings.HasSuffix(strings.ToLower(e.Name()), ".xresources") {
			continue
		}
		if t, ok := ParseXResourcesFile(filepath.Join(schemesDir, e.Name())); ok {
			themes = append(themes, t)
		}
	}
	return themes
}

// FindTheme looks up a theme by name (case-insensitive), falling back to Tokyo Night.
func FindTheme(name, userConfigDir string) Theme {
	all := AllThemes(userConfigDir)
	for _, t := range all {
		if strings.EqualFold(t.Name, name) {
			return t
		}
	}
	return all[0]
}

// ParseXResourcesFile parses a standard *.xresources color scheme file.
func ParseXResourcesFile(path string) (Theme, bool) {
	data, err := os.ReadFile(path)
	if err != nil {
		return Theme{}, false
	}
	base := strings.TrimSuffix(filepath.Base(path), filepath.Ext(path))
	t := BuiltinThemes()[0]
	t.Name = base
	matched := false

	for _, rawLine := range strings.Split(string(data), "\n") {
		line := strings.TrimSpace(rawLine)
		if line == "" || strings.HasPrefix(line, "!") || strings.HasPrefix(line, "#") {
			continue
		}
		key, val, ok := strings.Cut(line, ":")
		if !ok {
			continue
		}
		key = strings.ToLower(strings.TrimSpace(strings.TrimPrefix(key, "*")))
		key = strings.TrimPrefix(key, ".")
		val = strings.TrimSpace(val)
		if !strings.HasPrefix(val, "#") || len(val) < 7 {
			continue
		}
		switch key {
		case "background":
			t.Background = hexRGBA(val)
			t.TabBarBG = darkenRGBA(t.Background, 0.85)
			t.StatusBG = t.TabBarBG
			matched = true
		case "foreground":
			t.Foreground = hexRGBA(val)
			matched = true
		case "cursorcolor":
			t.Cursor = hexRGBA(val)
			t.Accent = t.Cursor
			matched = true
		default:
			if strings.HasPrefix(key, "color") {
				if idx, err := strconv.Atoi(strings.TrimPrefix(key, "color")); err == nil && idx >= 0 && idx < 16 {
					t.ANSI16[idx] = hexRGB(val)
					matched = true
				}
			}
		}
	}
	return t, matched
}

func hexRGB(hex string) [3]uint8 {
	s := strings.TrimPrefix(strings.TrimSpace(hex), "#")
	if len(s) < 6 {
		return [3]uint8{255, 255, 255}
	}
	r, _ := strconv.ParseUint(s[0:2], 16, 8)
	g, _ := strconv.ParseUint(s[2:4], 16, 8)
	b, _ := strconv.ParseUint(s[4:6], 16, 8)
	return [3]uint8{uint8(r), uint8(g), uint8(b)}
}

func hexRGBA(hex string) [4]float32 {
	c := hexRGB(hex)
	return [4]float32{float32(c[0]) / 255.0, float32(c[1]) / 255.0, float32(c[2]) / 255.0, 1.0}
}

func darkenRGBA(c [4]float32, factor float32) [4]float32 {
	return [4]float32{c[0] * factor, c[1] * factor, c[2] * factor, c[3]}
}
