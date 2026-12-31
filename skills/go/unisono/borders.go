package main

import (
	"errors"
	"fmt"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
)

// A part of an application that takes others and is taken by them: a crate in Rust, a package in Go.
type part struct {
	*language
	// What it is taken by.
	name string
	// The file or the folder where somebody finds what it takes.
	place string

	takes     []taken
	isProgram bool
	// The services of the contracts that stand in it.
	contracts []string
	// The services that it carries out, each with the file where it does.
	logic map[string]string
}

// A part that another one takes: for its code, or only for its tests and the like.
type taken struct {
	*part
	forCode bool
}

// What is said in another way of a crate and of a package.
type language struct {
	called, forTests, standIn string
	files                     []string
	read                      func() ([]*part, error)
}

var languages = []*language{
	{
		called:   "crate",
		forTests: ", for its tests, its examples or its build",
		standIn:  "`stand_in` answers in its place",
		files:    []string{"Cargo.toml"},
		read:     readCrates,
	},
	{
		called:   "package",
		forTests: ", for its tests",
		standIn:  "a type of its own answers in its place, with `Unimplemented…Handler` for the rest",
		files:    []string{"go.mod", "go.work"},
		read:     readPackages,
	},
}

// Fails when anybody but a program can use the logic of a component, and else says what it has found.
//
// A crate or a package has logic when its code carries out a service of a contract. A program is one
// with a binary, or one that is named here, and it has no logic of its own when it takes that of
// others. So nobody has to tell of a new component, and no name says what one is.
//
// In Go what lies in the folders below a package with logic belongs to it, unless it has logic too.
func lookAtBorders(programs []string) error {
	var all []*part
	isThere := false
	for _, one := range languages {
		if !slices.ContainsFunc(one.files, liesAbove) {
			continue
		}
		isThere = true
		parts, err := one.read()
		if err != nil {
			return err
		}
		for _, part := range parts {
			part.language = one
		}
		all = append(all, parts...)
	}
	if !isThere {
		return errors.New("there is neither a Cargo.toml nor a go.mod here")
	}
	for _, name := range programs {
		named := slices.IndexFunc(all, func(one *part) bool { return one.name == name })
		if named < 0 {
			return fmt.Errorf("--program: no crate and no package %s knows a contract", name)
		}
		all[named].isProgram = true
	}
	for _, one := range all {
		one.gather()
	}
	var found, alone []string
	crossed := false
	for _, in := range languages {
		var logic, together []string
		for _, one := range all {
			if one.language != in {
				continue
			}
			if one.hasLogic() {
				logic = append(logic, one.name+" has the logic of "+one.services())
			}
			borders := one.borders(all)
			if one.isProgram && (one.hasLogic() || len(borders) > 0) {
				together = append(together, one.name+" is a program")
			}
			if one.isProgram && !one.hasLogic() {
				continue
			}
			for _, line := range borders {
				crossed = true
				fmt.Fprintf(os.Stderr, "%s: %s\n", one.place, line)
			}
		}
		if len(together) == 0 {
			alone = append(alone, logic...)
		}
		found = append(append(found, logic...), together...)
	}
	// Where nothing is found, nothing is held either.
	switch {
	case crossed:
		return errors.New("only a program takes the logic of a component. All others know its contract")
	case len(found) == 0:
		return errors.New("nothing here has the logic of a service yet, so there is no border to look at")
	case len(alone) > 0:
		return fmt.Errorf("%s, and no program takes it. When a library puts the program together, name it with --program", strings.Join(alone, ", "))
	}
	fmt.Println(strings.Join(found, "\n"))
	return nil
}

// Whether a file lies in the folder where the command is run, or in one above it, where Cargo and Go
// find it too.
func liesAbove(file string) bool {
	folder, err := filepath.Abs(".")
	for err == nil {
		if _, err := os.Stat(filepath.Join(folder, file)); err == nil {
			return true
		}
		above := filepath.Dir(folder)
		if above == folder {
			break
		}
		folder = above
	}
	return false
}

// What lies in the folders below a package is its own, and whoever takes the package gets it too. A
// program only puts it together. The name of a crate has no folders.
func (one *part) gather() {
	if one.isProgram {
		return
	}
	for _, other := range one.usable() {
		if one.holds(other) {
			maps.Copy(one.logic, other.logic)
		}
	}
}

func (one *part) holds(other *part) bool { return strings.HasPrefix(other.name, one.name+"/") }

// What of the logic of others this one can use, whoever hands it on, and what to do instead.
func (one *part) borders(all []*part) (lines []string) {
	ways := map[*part]taken{}
	for _, other := range all {
		// The store of a component and its tests lie below it and may know it. One that lies there and has
		// logic of its own is another component.
		isWithin := one.holds(other) && !one.isProgram || other.holds(one) && !one.hasLogic()
		if other == one || !other.hasLogic() || isWithin {
			continue
		}
		by := slices.IndexFunc(one.takes, func(by taken) bool { return by.part == other })
		if by < 0 {
			by = slices.IndexFunc(one.takes, func(by taken) bool { return slices.Contains(by.usable(), other) })
		}
		if by >= 0 {
			ways[other] = one.takes[by]
		}
	}
	for _, other := range all {
		way, isTaken := ways[other]
		// What holds it is said, and it comes with that.
		if !isTaken || slices.ContainsFunc(all, func(outer *part) bool { return ways[outer].part != nil && outer.holds(other) }) {
			continue
		}
		line := one.name + " takes "
		if way.part != other {
			line += way.name + ", and with it "
		}
		line += fmt.Sprintf("%s, which has the logic of %s in %s", other.name, other.services(), list(other.where()))
		if !way.forCode {
			line += one.forTests
		}
		lines = append(lines, line+". "+one.advice(way, other))
	}
	return lines
}

func (one *part) advice(way taken, other *part) string {
	if one.isProgram && one.hasLogic() {
		name := one.names()[0]
		return fmt.Sprintf("As a program it may, but it has logic of its own, such as %s in %s: put that into a %s of its own.",
			name, one.logic[name], one.called)
	}
	var contracts []string
	stands := "Take its contract instead: "
	for _, part := range other.usable() {
		if slices.ContainsFunc(part.contracts, func(name string) bool { return other.logic[name] != "" }) {
			contracts = append(contracts, part.name)
			if part.hasLogic() {
				stands = ""
			}
		}
	}
	says := stands + list(contracts) + "."
	if stands == "" {
		says = fmt.Sprintf("Its contract stands in the same %s: put it into one of its own, and take that.", one.called)
	}
	if !way.forCode {
		says += " In a test " + one.standIn + "."
	}
	if !one.hasLogic() {
		says += fmt.Sprintf(" When this %s only puts a program together, say it with --program %s.", one.called, one.name)
	}
	return says
}

// The part itself and all others whose code comes with it.
func (one *part) usable() []*part {
	all := []*part{one}
	for next := 0; next < len(all); next++ {
		for _, other := range all[next].takes {
			if other.forCode && !slices.Contains(all, other.part) {
				all = append(all, other.part)
			}
		}
	}
	return all
}

func (one *part) hasLogic() bool { return len(one.logic) > 0 }

func (one *part) names() []string { return slices.Sorted(maps.Keys(one.logic)) }

func (one *part) services() string { return list(one.names()) }

// The files with its logic.
func (one *part) where() []string {
	return slices.Compact(slices.Sorted(maps.Values(one.logic)))
}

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
