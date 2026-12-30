package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
)

// A crate as Cargo tells of it, https://doc.rust-lang.org/cargo/commands/cargo-metadata.html, and
// what stands in it.
type crate struct {
	ID       string
	Name     string
	Manifest string `json:"manifest_path"`
	Targets  []struct {
		Kind []string
		Path string `json:"src_path"`
	}

	takes     []taken
	isProgram bool
	// The services of the contracts that stand in it.
	contracts []string
	// The services that it carries out, each with the file where it does.
	logic map[string]string
}

// A crate that another one takes: for its code, or only for its tests, examples and build script.
type taken struct {
	*crate
	forCode bool
}

// Fails when anybody but a program can use the logic of a component, and else says what it has found.
//
// A crate has logic when its code carries out a service of a contract. A program is a crate with a
// binary, or one that is named here, and it has no logic of its own when it takes that of others. So
// nobody has to tell of a new component, and no name and no folder says what one is.
func lookAtBorders(programs []string) error {
	crates, root, err := readCrates()
	if err != nil {
		return err
	}
	for _, name := range programs {
		named := slices.IndexFunc(crates, func(one *crate) bool { return one.Name == name })
		if named < 0 {
			return fmt.Errorf("--program: there is no crate %s that knows a contract", name)
		}
		crates[named].isProgram = true
	}
	var logic, together []string
	crossed := false
	for _, one := range crates {
		if one.hasLogic() {
			logic = append(logic, one.Name+" has the logic of "+one.services())
		}
		borders := one.borders(root, crates)
		if one.isProgram && (one.hasLogic() || len(borders) > 0) {
			together = append(together, one.Name+" is a program")
		}
		if one.isProgram && !one.hasLogic() {
			continue
		}
		for _, line := range borders {
			crossed = true
			fmt.Fprintf(os.Stderr, "%s: %s\n", within(root, one.Manifest), line)
		}
	}
	// Where nothing is found, nothing is held either.
	switch {
	case crossed:
		return errors.New("only a program takes the logic of a component. All others know its contract")
	case len(logic) == 0:
		return errors.New("no crate has the logic of a service yet, so there is no border to look at")
	case len(together) == 0:
		return fmt.Errorf("%s, and no program takes it. When a library puts the program together, name it with --program", strings.Join(logic, ", "))
	}
	fmt.Println(strings.Join(append(logic, together...), "\n"))
	return nil
}

// Asks Cargo for the crates, and gives those that can have to do with a contract, by their names, and
// the folder of the workspace.
func readCrates() (crates []*crate, root string, err error) {
	// With every feature, or it does not tell of a dependency that is optional.
	command := exec.Command("cargo", "metadata", "--format-version", "1", "--all-features", "--locked")
	var wrong bytes.Buffer
	command.Stderr = &wrong
	written, err := command.Output()
	if err != nil {
		// What it advises then is for whoever has said --locked themselves.
		if bytes.Contains(wrong.Bytes(), []byte("--locked")) {
			return nil, "", errors.New("the Cargo.lock is not up to date. Any build mends that, such as cargo check")
		}
		return nil, "", fmt.Errorf("cargo metadata: %w\n%s", err, wrong.Bytes())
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
		return nil, "", fmt.Errorf("cargo metadata: %w", err)
	}
	byID, takenBy := map[string]*crate{}, map[*crate][]*crate{}
	for _, one := range told.Packages {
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
			one.takes = append(one.takes, taken{other, forCode})
			takenBy[other] = append(takenBy[other], one)
		}
	}
	// Every contract is made with the framework, and whoever carries one out takes the contract. All
	// others are most of the code, and nobody reads them.
	for next := 0; next < len(crates); next++ {
		for _, one := range takenBy[crates[next]] {
			if !slices.Contains(crates, one) {
				crates = append(crates, one)
			}
		}
	}
	slices.SortFunc(crates, func(one, other *crate) int { return strings.Compare(one.Name, other.Name) })
	return crates, told.Root, search(crates)
}

// Finds the contracts and the logic in the code of the libraries and the binaries. Tests, benchmarks
// and examples carry out services too, but for themselves alone.
func search(crates []*crate) error {
	codes, isService := make([]code, len(crates)), map[string]bool{}
	for number, one := range crates {
		found := code{home: filepath.Dir(one.Manifest), carriesOut: map[string]string{}, otherNames: map[string][]string{}}
		for _, target := range one.Targets {
			switch target.Kind[0] {
			case "bench", "custom-build", "example", "test":
				continue
			case "bin":
				one.isProgram = true
			}
			if err := found.read(target.Path, true); err != nil {
				return err
			}
		}
		codes[number], one.contracts = found, found.services
		for _, name := range found.services {
			isService[name] = true
		}
	}
	for number, one := range crates {
		one.logic = map[string]string{}
		for name, file := range codes[number].carriesOut {
			for _, name := range append(codes[number].otherNames[name], name) {
				if isService[name] {
					one.logic[name] = file
				}
			}
		}
	}
	return nil
}

// What of the logic of others this crate can use, whoever hands it on, and what to do instead.
func (one *crate) borders(root string, crates []*crate) (lines []string) {
	for _, other := range crates {
		if other == one || !other.hasLogic() {
			continue
		}
		by := slices.IndexFunc(one.takes, func(by taken) bool { return by.crate == other })
		if by < 0 {
			by = slices.IndexFunc(one.takes, func(by taken) bool { return slices.Contains(by.usable(), other) })
		}
		if by < 0 {
			continue
		}
		line, way := one.Name+" takes ", one.takes[by]
		if way.crate != other {
			line += way.Name + ", and with it "
		}
		line += fmt.Sprintf("%s, which has the logic of %s", other.Name, other.services())
		if !way.forCode {
			line += ", for its tests, its examples or its build"
		}
		lines = append(lines, line+". "+one.advice(root, way, other))
	}
	return lines
}

func (one *crate) advice(root string, way taken, other *crate) string {
	if one.isProgram && one.hasLogic() {
		name := one.names()[0]
		return fmt.Sprintf("As a program it may, but it has logic of its own, such as %s in %s: put that into a crate of its own.",
			name, within(root, one.logic[name]))
	}
	var contracts []string
	for _, one := range other.usable() {
		if slices.ContainsFunc(one.contracts, func(name string) bool { return other.logic[name] != "" }) {
			contracts = append(contracts, one.Name)
		}
	}
	says := "Take its contract instead: " + list(contracts) + "."
	if slices.Contains(contracts, other.Name) {
		says = "Its contract stands in the same crate: put it into one of its own, and take that."
	}
	if !way.forCode {
		says += " In a test `stand_in` answers in its place."
	}
	if !one.hasLogic() {
		says += " When this crate only puts a program together, say it with --program " + one.Name + "."
	}
	return says
}

// The crate itself and all others whose code comes with it.
func (one *crate) usable() []*crate {
	all := []*crate{one}
	for next := 0; next < len(all); next++ {
		for _, other := range all[next].takes {
			if other.forCode && !slices.Contains(all, other.crate) {
				all = append(all, other.crate)
			}
		}
	}
	return all
}

func (one *crate) hasLogic() bool { return len(one.logic) > 0 }

func (one *crate) names() (names []string) {
	for name := range one.logic {
		names = append(names, name)
	}
	slices.Sort(names)
	return names
}

func (one *crate) services() string { return list(one.names()) }

// a, b and c
func list(names []string) string {
	if len(names) < 2 {
		return strings.Join(names, "")
	}
	last := len(names) - 1
	return strings.Join(names[:last], ", ") + " and " + names[last]
}

// A path as it is said to a person.
func within(root, path string) string {
	if inside, err := filepath.Rel(root, path); err == nil {
		path = inside
	}
	return filepath.ToSlash(path)
}
