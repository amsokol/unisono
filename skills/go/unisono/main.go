// unisono does two things for an application: it puts the skills of this version of the framework into
// it, which stand beside the program in the archive of a release, and it looks whether its components
// keep to their borders.
package main

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"

	"github.com/amsokol/unisono/protoc/version"
)

const usage = `unisono skills [<folder>]  puts the skills of this version into the folder, where agents find them,
                           and takes out those of another version. It lies below the one where
                           the command is run, and without it, it is .claude/skills. It says when a
                           go.mod or a Cargo.lock there has the library in another version.
unisono borders [--program <crate or import path>]…
                           fails when a crate, or a package of Go, takes the logic of a component
                           and is no program. A program is a crate with a binary, a package main,
                           or one that is named here because it puts a program together, and it has
                           no logic of its own then. It looks at the languages whose Cargo.toml,
                           go.mod or go.work is there, and asks cargo and go what there is.
unisono --version          says the version.`

// The skills of the framework begin with it, and those of an application do not.
const ours = "unisono-"

func main() {
	version.Answer()
	var err error
	switch arguments := os.Args[1:]; {
	case len(arguments) == 1 && arguments[0] == "skills":
		err = putSkills(filepath.Join(".claude", "skills"))
	case len(arguments) == 2 && arguments[0] == "skills" && isName(arguments[1]):
		err = putSkills(arguments[1])
	case len(arguments) > 0 && arguments[0] == "borders":
		var programs []string
		for named := range slices.Chunk(arguments[1:], 2) {
			if len(named) != 2 || named[0] != "--program" || !isName(named[1]) {
				stop()
			}
			programs = append(programs, named[1])
		}
		err = lookAtBorders(programs)
	default:
		stop()
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "unisono:", err)
		os.Exit(1)
	}
}

func isName(argument string) bool { return argument != "" && argument[0] != '-' }

func stop() {
	fmt.Fprintln(os.Stderr, usage)
	os.Exit(2)
}

func putSkills(into string) error {
	program, err := os.Executable()
	if err != nil {
		return err
	}
	// It may be called by a link to it. On Windows mise links a folder with a junction, and there Go
	// gives up. The skills are found through that one too, so the program is taken as it was called.
	if linked, err := filepath.EvalSymlinks(program); err == nil {
		program = linked
	}
	beside := filepath.Join(filepath.Dir(filepath.Dir(program)), "skills")
	from := os.DirFS(beside)
	skills, err := skillsIn(from)
	if err != nil {
		return err
	}
	if len(skills) == 0 {
		return fmt.Errorf("there are no skills in %s: they come with the program in the archive of a release", beside)
	}

	// Nothing outside of the application is changed, whatever is said, and wherever a link leads.
	application, err := os.OpenRoot(".")
	if err != nil {
		return err
	}
	if err := application.MkdirAll(into, 0o750); err != nil {
		return err
	}
	folder, err := application.OpenRoot(into)
	if err != nil {
		return err
	}
	before, err := skillsIn(folder.FS())
	if err != nil {
		return err
	}
	for _, skill := range before {
		// Whole, because a file in it may be no more.
		if err := folder.RemoveAll(skill); err != nil {
			return err
		}
		if !slices.Contains(skills, skill) {
			fmt.Println(filepath.Join(into, skill), "is no more")
		}
	}
	for _, skill := range skills {
		if err := copySkill(folder, from, skill); err != nil {
			return err
		}
		fmt.Println(filepath.Join(into, skill))
	}
	compareVersions()
	return nil
}

func copySkill(folder *os.Root, from fs.FS, skill string) error {
	return fs.WalkDir(from, skill, func(path string, entry fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if entry.IsDir() {
			return folder.MkdirAll(path, 0o750)
		}
		holds, err := fs.ReadFile(from, path)
		if err != nil {
			return err
		}
		return folder.WriteFile(path, holds, 0o644)
	})
}

// The folders with skills of the framework, and none when the folder is not there.
func skillsIn(folder fs.FS) ([]string, error) {
	entries, err := fs.ReadDir(folder, ".")
	if errors.Is(err, fs.ErrNotExist) {
		return nil, nil
	}
	var names []string
	for _, entry := range entries {
		if strings.HasPrefix(entry.Name(), ours) {
			names = append(names, entry.Name())
		}
	}
	return names, err
}
