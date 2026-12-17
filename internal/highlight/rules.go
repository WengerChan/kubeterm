package highlight

import (
	"encoding/json"
	"fmt"
	"os"
	"regexp"
	"strconv"
	"strings"
)

// RGBA represents a normalized color in [0.0, 1.0].
type RGBA [4]float32

// RuleConfig mirrors an entry in highlights.json.
type RuleConfig struct {
	Name    string `json:"name"`
	Pattern string `json:"pattern"`
	Color   string `json:"color"`
}

type fileConfig struct {
	Rules []RuleConfig `json:"rules"`
}

type compiledRule struct {
	name  string
	regex *regexp.Regexp
	color RGBA
}

// Span marks a [Start, End) byte range in a line to highlight with Color.
type Span struct {
	Start int
	End   int
	Color RGBA
}

// Engine applies read-only semantic keyword highlighting during frame rendering.
type Engine struct {
	rules []compiledRule
}

// DefaultRules returns the built-in Kubernetes status, IPv4, and timestamp rules from FR-P1-02.
func DefaultRules() []RuleConfig {
	return []RuleConfig{
		{
			Name:    "k8s-healthy",
			Pattern: `\b(Running|Succeeded|Completed|Ready|Active|Bound)\b`,
			Color:   "#4EC9B0",
		},
		{
			Name:    "k8s-warning",
			Pattern: `\b(Pending|ContainerCreating|Terminating|Init:\d+/\d+|Warning)\b`,
			Color:   "#E5C07B",
		},
		{
			Name:    "k8s-error",
			Pattern: `\b(CrashLoopBackOff|OOMKilled|ImagePullBackOff|ErrImagePull|Error|Failed|Evicted|NotReady|BackOff)\b`,
			Color:   "#F44747",
		},
		{
			Name:    "k8s-ipv4",
			Pattern: `\b(?:\d{1,3}\.){3}\d{1,3}\b`,
			Color:   "#56B6C2",
		},
		{
			Name:    "k8s-rfc3339",
			Pattern: `\b\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})\b`,
			Color:   "#7F848E",
		},
	}
}

// NewDefault creates a highlight Engine using the built-in K8s rules.
func NewDefault() *Engine {
	eng, _ := Compile(DefaultRules())
	return eng
}

// LoadFile loads highlight rules from a JSON file, falling back to DefaultRules if missing.
func LoadFile(path string) (*Engine, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		if os.IsNotExist(err) {
			return NewDefault(), nil
		}
		return nil, err
	}
	var cfg fileConfig
	if err := json.Unmarshal(data, &cfg); err != nil {
		return nil, fmt.Errorf("parse highlights.json: %w", err)
	}
	if len(cfg.Rules) == 0 {
		return NewDefault(), nil
	}
	return Compile(cfg.Rules)
}

// Compile compiles RuleConfigs into an Engine.
func Compile(configs []RuleConfig) (*Engine, error) {
	rules := make([]compiledRule, 0, len(configs))
	for _, rc := range configs {
		re, err := regexp.Compile(rc.Pattern)
		if err != nil {
			return nil, fmt.Errorf("compile rule %q: %w", rc.Name, err)
		}
		col, err := parseHexColor(rc.Color)
		if err != nil {
			return nil, fmt.Errorf("parse color for rule %q: %w", rc.Name, err)
		}
		rules = append(rules, compiledRule{
			name:  rc.Name,
			regex: re,
			color: col,
		})
	}
	return &Engine{rules: rules}, nil
}

// MatchLine returns byte-offset spans matching highlight rules on a single line.
func (e *Engine) MatchLine(line string) []Span {
	if e == nil || len(e.rules) == 0 || line == "" {
		return nil
	}
	var spans []Span
	for _, r := range e.rules {
		locs := r.regex.FindAllStringIndex(line, -1)
		for _, loc := range locs {
			spans = append(spans, Span{
				Start: loc[0],
				End:   loc[1],
				Color: r.color,
			})
		}
	}
	return spans
}

// MatchColumns maps regex matches in a line of text directly to column overrides.
func (e *Engine) MatchColumns(line string, colCount int, colToByteStart []int) map[int]RGBA {
	spans := e.MatchLine(line)
	if len(spans) == 0 {
		return nil
	}
	overrides := make(map[int]RGBA)
	for col := 0; col < colCount && col < len(colToByteStart); col++ {
		bOff := colToByteStart[col]
		if bOff < 0 {
			continue
		}
		for _, sp := range spans {
			if bOff >= sp.Start && bOff < sp.End {
				overrides[col] = sp.Color
				break
			}
		}
	}
	return overrides
}

func parseHexColor(hex string) (RGBA, error) {
	s := strings.TrimPrefix(strings.TrimSpace(hex), "#")
	if len(s) != 6 && len(s) != 8 {
		return RGBA{}, fmt.Errorf("invalid hex color %q", hex)
	}
	r, err := strconv.ParseUint(s[0:2], 16, 8)
	if err != nil {
		return RGBA{}, err
	}
	g, err := strconv.ParseUint(s[2:4], 16, 8)
	if err != nil {
		return RGBA{}, err
	}
	b, err := strconv.ParseUint(s[4:6], 16, 8)
	if err != nil {
		return RGBA{}, err
	}
	var a uint64 = 255
	if len(s) == 8 {
		a, err = strconv.ParseUint(s[6:8], 16, 8)
		if err != nil {
			return RGBA{}, err
		}
	}
	return RGBA{
		float32(r) / 255.0,
		float32(g) / 255.0,
		float32(b) / 255.0,
		float32(a) / 255.0,
	}, nil
}
