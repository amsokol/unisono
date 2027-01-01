// Package refused runs our plugins of buf and protoc, as `mise run lint:proto` and `mise run gen` do,
// on contracts that break a rule.
// That a good contract gives the right files is what `mise run gen:check` looks at.
package refused

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"testing"
)

// The root of the repository, where buf is run.
const root = "../.."

type object = map[string]any

// Every folder here holds a contract that breaks one rule, and what is said of it: a line for each
// place, and no other one.
func TestRefused(t *testing.T) {
	programs := t.TempDir()
	run(t, "go", "build", "-o", programs, "./buf/...", "./protoc/...")
	messages, err := filepath.Glob("*/message.txt")
	if err != nil || len(messages) == 0 {
		t.Fatalf("no contracts are found: %v", err)
	}
	for _, file := range messages {
		folder := filepath.Dir(file)
		t.Run(folder, func(t *testing.T) {
			t.Parallel()
			message, err := os.ReadFile(file)
			if err != nil {
				t.Fatal(err)
			}
			for who, refused := range refuse(t, filepath.ToSlash(filepath.Join("tests/refused", folder)), programs) {
				if !slices.EqualFunc(refused, lines(string(message)), strings.Contains) {
					t.Errorf("%s\nexpected: %s\nsaid:     %s", who, message, strings.Join(refused, "\n"))
				}
			}
		})
	}
}

// In the folder `breaking` a contract stands as it was and as it is, with a line for each change that
// breaks whoever calls. No other change may be named.
func TestBreaking(t *testing.T) {
	programs := t.TempDir()
	run(t, "go", "build", "-o", programs, "./buf/...")
	message, err := os.ReadFile("breaking/broken.txt")
	if err != nil {
		t.Fatal(err)
	}
	config := func(when string) string {
		return inline(t, object{
			"version":  "v2",
			"modules":  []object{{"path": "tests/refused/breaking/" + when}, {"path": "proto"}, {"path": ".cache/proto"}},
			"breaking": object{"use": []string{"UNISONO_BREAKING"}},
			"plugins":  []object{{"plugin": filepath.Join(programs, "buf-plugin-unisono")}},
		})
	}
	said, good := try(t, "buf", "breaking", "--config", config("is"), "--against", ".", "--against-config", config("was"))
	refused := lines(said)
	slices.Sort(refused)
	if good || !slices.EqualFunc(refused, lines(string(message)), strings.Contains) {
		t.Errorf("expected: %s\nsaid:     %s", message, strings.Join(refused, "\n"))
	}
}

// refuse gives what is said of a contract by the rules, a line for each place, or by each of the programs
// that write the files: these end at the first mistake, and what more is said is of their end.
func refuse(t *testing.T, folder, programs string) map[string][]string {
	t.Helper()
	protos, err := filepath.Glob(filepath.Join(root, folder, "*.proto"))
	if err != nil || len(protos) == 0 {
		t.Fatalf("no contract is found: %v", err)
	}
	var paths []string
	for _, file := range protos {
		paths = append(paths, "--path", folder+"/"+filepath.Base(file))
	}
	config := inline(t, object{
		"version": "v2",
		"modules": []object{{"path": folder}, {"path": "proto"}, {"path": ".cache/proto"}},
		"lint":    object{"use": []string{"UNISONO_CALLERS", "UNISONO_INPUT_LIMITS", "UNISONO_PERMISSIONS", "UNISONO_PRESENCE"}},
		"plugins": []object{{"plugin": filepath.Join(programs, "buf-plugin-unisono")}},
	})
	if said, good := try(t, "buf", append([]string{"lint", "--config", config}, paths...)...); !good {
		return map[string][]string{"buf lint": lines(said)}
	}
	refused := map[string][]string{}
	// Each runs alone, or one that lets the contract through would hide behind another.
	for program, one := range map[string]struct {
		opt string
		// What it cannot know of, and lets through.
		lets *regexp.Regexp
	}{
		// A method that streams can be described.
		"protoc-gen-unisono":    {"openapi=a.yaml,mcp=a.json", regexp.MustCompile(`/streaming$`)},
		"protoc-gen-unisono-go": {"paths=source_relative", regexp.MustCompile(`^$`)},
		// It takes the description for an agent as protoc-gen-unisono has written it, and looks by itself at each
		// method that tells an event, for a program listens to it.
		"protoc-gen-unisono-rust": {"tools=a", regexp.MustCompile(`/(event-told-twice|goes-on-.*|one-tool)$`)},
	} {
		template := inline(t, object{
			"version": "v2",
			"managed": object{"enabled": true, "override": []object{
				{"file_option": "go_package_prefix", "value": "example.com/generated"},
			}},
			"plugins": []object{
				{"local": filepath.Join(programs, program), "out": ".", "strategy": "all", "opt": one.opt},
			},
		})
		said, good := try(t, "buf", append([]string{
			"generate", "--config", config,
			"--template", template, "--output", t.TempDir(),
		}, paths...)...)
		if !one.lets.MatchString(folder) {
			refused[program] = []string{said}
		} else if !good {
			t.Errorf("%s cannot know of it, and says: %s", program, said)
		}
	}
	return refused
}

func lines(text string) []string {
	return strings.Split(strings.TrimSpace(text), "\n")
}

func inline(t *testing.T, value object) string {
	t.Helper()
	text, err := json.Marshal(value)
	if err != nil {
		t.Fatal(err)
	}
	return string(text)
}

func run(t *testing.T, program string, arguments ...string) {
	t.Helper()
	if said, good := try(t, program, arguments...); !good {
		t.Fatalf("%s: %s", program, said)
	}
}

// try gives what a program says, and whether it ended well.
func try(t *testing.T, program string, arguments ...string) (string, bool) {
	t.Helper()
	command := exec.CommandContext(t.Context(), program, arguments...)
	command.Dir = root
	said, err := command.CombinedOutput()
	return string(said), err == nil
}
