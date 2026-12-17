package completion

import (
	"strconv"
	"strings"
)

// Candidate represents a single completion item returned by `kubectl __complete`.
type Candidate struct {
	Value       string
	Description string
}

// Query represents a parsed kubectl command line ready for `__complete`.
type Query struct {
	Args   []string // arguments after kubectl (excluding current incomplete token)
	Prefix string   // current incomplete token (may be empty if line ends with space)
}

// ExtractKubectlQuery extracts a kubectl completion query from the text before the cursor.
// It strips shell prompts (e.g. `kubeterm $ ` or `~ # `) and recognizes `kubectl` and alias `k`.
func ExtractKubectlQuery(lineBeforeCursor string) (Query, bool) {
	cmdText := stripPrompt(lineBeforeCursor)
	if cmdText == "" {
		return Query{}, false
	}

	// If the command has a pipeline or separator, only inspect the last segment.
	if idx := strings.LastIndexAny(cmdText, "|;&"); idx >= 0 {
		cmdText = cmdText[idx+1:]
	}

	trailingSpace := len(cmdText) > 0 && (cmdText[len(cmdText)-1] == ' ' || cmdText[len(cmdText)-1] == '\t')
	trimmed := strings.TrimSpace(cmdText)
	if trimmed == "" {
		return Query{}, false
	}

	fields := strings.Fields(trimmed)
	if len(fields) == 0 {
		return Query{}, false
	}

	cmd := fields[0]
	if cmd != "kubectl" && cmd != "kubectl.exe" && cmd != "k" {
		return Query{}, false
	}

	rest := fields[1:]
	if trailingSpace {
		return Query{
			Args:   rest,
			Prefix: "",
		}, true
	}
	if len(rest) == 0 {
		// User only typed "kubectl" or "k" without space yet
		return Query{}, false
	}
	return Query{
		Args:   rest[:len(rest)-1],
		Prefix: rest[len(rest)-1],
	}, true
}

func stripPrompt(line string) string {
	// Look for common ash/bash prompt terminators ("$ " or "# ").
	if idx := strings.LastIndex(line, "$ "); idx >= 0 {
		return line[idx+2:]
	}
	if idx := strings.LastIndex(line, "# "); idx >= 0 {
		return line[idx+2:]
	}
	return line
}

// ParseCompleteOutput parses stdout from `kubectl __complete`.
// Each candidate line has the format `<value>\t<description>` or `<value>`.
// The final line starts with `:` followed by a Cobra ShellCompDirective integer.
func ParseCompleteOutput(stdout string) (candidates []Candidate, directive int) {
	lines := strings.Split(strings.ReplaceAll(stdout, "\r\n", "\n"), "\n")
	for _, raw := range lines {
		line := strings.TrimRight(raw, "\r")
		if line == "" {
			continue
		}
		if strings.HasPrefix(line, ":") {
			if v, err := strconv.Atoi(strings.TrimSpace(line[1:])); err == nil {
				directive = v
			}
			continue
		}
		val, desc, _ := strings.Cut(line, "\t")
		val = strings.TrimSpace(val)
		if val == "" {
			continue
		}
		candidates = append(candidates, Candidate{
			Value:       val,
			Description: strings.TrimSpace(desc),
		})
	}
	return candidates, directive
}
