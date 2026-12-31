package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
)

// A crate as Cargo tells of it, https://doc.rust-lang.org/cargo/commands/cargo-metadata.html.
type crate struct {
	ID       string
	Name     string
	Manifest string `json:"manifest_path"`
	Targets  []struct {
		Kind []string
		Path string `json:"src_path"`
	}

	part *part
}

// Asks Cargo for the crates, and gives those that can have to do with a contract, by their names.
func readCrates() ([]*part, error) {
	// With every feature, or it does not tell of a dependency that is optional.
	command := exec.Command("cargo", "metadata", "--format-version", "1", "--all-features", "--locked")
	var wrong bytes.Buffer
	command.Stderr = &wrong
	written, err := command.Output()
	if err != nil {
		// What it advises then is for whoever has said --locked themselves.
		if bytes.Contains(wrong.Bytes(), []byte("--locked")) {
			return nil, errors.New("the Cargo.lock is not up to date. Any build mends that, such as cargo check")
		}
		return nil, fmt.Errorf("cargo metadata: %w\n%s", err, wrong.Bytes())
	}
	var told struct {
		Packages []*crate
		Root     string `json:"workspace_root"`
		Resolve  struct {
			Nodes []struct {
				ID   string
				Deps []struct {
					ID    string `json:"pkg"`
					Kinds []struct {
						// Empty when it is for the code.
						Kind string
					} `json:"dep_kinds"`
				}
			}
		}
	}
	if err := json.Unmarshal(written, &told); err != nil {
		return nil, fmt.Errorf("cargo metadata: %w", err)
	}
	var crates []*crate
	byID, takenBy := map[string]*crate{}, map[*crate][]*crate{}
	for _, one := range told.Packages {
		one.part = &part{name: one.Name, place: within(told.Root, one.Manifest), logic: map[string]string{}}
		byID[one.ID] = one
		if one.Name == "unisono" {
			crates = append(crates, one)
		}
	}
	for _, node := range told.Resolve.Nodes {
		one := byID[node.ID]
		for _, dep := range node.Deps {
			other, forCode := byID[dep.ID], false
			for _, kind := range dep.Kinds {
				forCode = forCode || kind.Kind == ""
			}
			one.part.takes = append(one.part.takes, taken{other.part, forCode})
			takenBy[other] = append(takenBy[other], one)
		}
	}
	crates = whoKnow(crates, takenBy)
	slices.SortFunc(crates, func(one, other *crate) int { return strings.Compare(one.Name, other.Name) })
	if err := search(crates, told.Root); err != nil {
		return nil, err
	}
	var parts []*part
	for _, one := range crates {
		parts = append(parts, one.part)
	}
	return parts, nil
}

// Every contract is made with the framework, and whoever carries one out takes the contract. So these
// are all that take what of the framework a contract is made with, or one that does. All others are
// most of the code, and nobody reads them.
func whoKnow[One comparable](those []One, takenBy map[One][]One) []One {
	for next := 0; next < len(those); next++ {
		for _, one := range takenBy[those[next]] {
			if !slices.Contains(those, one) {
				those = append(those, one)
			}
		}
	}
	return those
}

// Finds the contracts and the logic in the code of the libraries and the binaries. Tests, benchmarks
// and examples carry out services too, but for themselves alone.
func search(crates []*crate, root string) error {
	codes, isService := make([]code, len(crates)), map[string]bool{}
	for number, one := range crates {
		found := code{home: filepath.Dir(one.Manifest), carriesOut: map[string]string{}, otherNames: map[string][]string{}}
		for _, target := range one.Targets {
			switch target.Kind[0] {
			case "bench", "custom-build", "example", "test":
				continue
			case "bin":
				one.part.isProgram = true
			}
			if err := found.read(target.Path, true); err != nil {
				return err
			}
		}
		codes[number], one.part.contracts = found, found.services
		for _, name := range found.services {
			isService[name] = true
		}
	}
	for number, one := range crates {
		for name, file := range codes[number].carriesOut {
			for _, name := range append(codes[number].otherNames[name], name) {
				if isService[name] {
					one.part.logic[name] = within(root, file)
				}
			}
		}
	}
	return nil
}
