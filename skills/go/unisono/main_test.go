package main

import (
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"testing"
)

// What an archive of a release looks like, with the program where it stands there.
func archive(t *testing.T, files ...string) (program string) {
	t.Helper()
	// The program says its folder without links and, on Windows, without short names.
	folder, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	program = filepath.Join(folder, "bin", "unisono")
	if runtime.GOOS == "windows" {
		program += ".exe"
	}
	build := exec.CommandContext(t.Context(), "go", "build", "-o", program, ".")
	if said, err := build.CombinedOutput(); err != nil {
		t.Fatalf("%v\n%s", err, said)
	}
	put(t, filepath.Join(folder, "skills"), files...)
	return program
}

// Writes files that hold their own names.
func put(t *testing.T, folder string, files ...string) {
	t.Helper()
	for _, file := range files {
		path := filepath.Join(folder, filepath.FromSlash(file))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(file), 0o644); err != nil {
			t.Fatal(err)
		}
	}
}

// The files below a folder, by their names. What stands in each is what was put there.
func files(t *testing.T, folder string) string {
	t.Helper()
	var found []string
	err := filepath.WalkDir(folder, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return err
		}
		name, err := filepath.Rel(folder, path)
		if err != nil {
			return err
		}
		name = filepath.ToSlash(name)
		if holds, err := os.ReadFile(path); err != nil || string(holds) != name {
			t.Errorf("%s holds %q, %v", name, holds, err)
		}
		found = append(found, name)
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	return strings.Join(found, " ")
}

func run(t *testing.T, program, in string, arguments ...string) (said string, err error) {
	t.Helper()
	command := exec.CommandContext(t.Context(), program, arguments...)
	command.Dir = in
	written, err := command.CombinedOutput()
	return string(written), err
}

func TestTheSkillsOfThisVersionTakeThePlaceOfTheOldOnes(t *testing.T) {
	t.Parallel()
	program := archive(t, "unisono-component/SKILL.md", "unisono-component/example/a.rs.txt", "unisono-contract/SKILL.md")
	for _, where := range []string{"", "skills/of/another/agent"} {
		application := t.TempDir()
		arguments, into := []string{"skills"}, filepath.Join(application, ".claude", "skills")
		if where != "" {
			arguments, into = append(arguments, where), filepath.Join(application, filepath.FromSlash(where))
		}
		if said, err := run(t, program, application, arguments...); err != nil {
			t.Fatalf("where nothing is: %v\n%s", err, said)
		}
		const ours = "unisono-component/SKILL.md unisono-component/example/a.rs.txt unisono-contract/SKILL.md"
		if found := files(t, into); found != ours {
			t.Errorf("%q: %s", where, found)
		}

		// An older version had a skill and a file that are no more. The other two belong to the application.
		put(t, into, "unisono-gone/SKILL.md", "unisono-contract/gone.md", "of-the-application/SKILL.md", "unisonous/SKILL.md")
		said, err := run(t, program, application, arguments...)
		if err != nil {
			t.Fatalf("over an older version: %v\n%s", err, said)
		}
		if found := files(t, into); found != "of-the-application/SKILL.md "+ours+" unisonous/SKILL.md" {
			t.Errorf("%q: %s", where, found)
		}
		for _, line := range []string{"unisono-component", "unisono-contract", "unisono-gone is no more"} {
			if !strings.Contains(said, line) {
				t.Errorf("it does not say %q:\n%s", line, said)
			}
		}
	}
}

// The skills come by mise and the library by Go or Cargo, so one is easily brought up to date without the other.
func TestItSaysWhenTheLibraryIsOfAnotherVersion(t *testing.T) {
	t.Parallel()
	program := archive(t, "unisono-component/SKILL.md")
	version, err := run(t, program, t.TempDir(), "--version")
	if err != nil {
		t.Fatalf("%v\n%s", err, version)
	}
	// As Go writes it, and as Cargo does. Behind a plus stands that there are changes without a commit.
	inGo, _, _ := strings.Cut(strings.TrimSpace(strings.TrimPrefix(version, "unisono ")), "+")
	inRust := strings.TrimPrefix(inGo, "v")
	goMod := func(version string) string {
		return "module books\n\nrequire (\n\tgithub.com/amsokol/unisono/other v0.0.2\n\tgithub.com/amsokol/unisono " + version + "\n)\n"
	}
	cargoLock := func(version string) string {
		return "[[package]]\nname = \"unisono-auth\"\nversion = \"0.0.2\"\nsource = \"git+https://a.test#1\"\n\n" +
			"[[package]]\nname = \"unisono\"\nversion = \"" + version + "\"\nsource = \"git+https://a.test#1\"\n"
	}
	for what, one := range map[string]struct {
		files map[string]string
		says  []string
	}{
		"the same":               {files: map[string]string{"go.mod": goMod(inGo), "Cargo.lock": cargoLock(inRust)}},
		"an older one in Go":     {map[string]string{"go.mod": goMod("v0.0.1")}, []string{"go.mod has unisono 0.0.1"}},
		"an older one in Rust":   {map[string]string{"Cargo.lock": cargoLock("0.0.1")}, []string{"Cargo.lock has unisono 0.0.1"}},
		"lines end as elsewhere": {map[string]string{"Cargo.lock": strings.ReplaceAll(cargoLock("0.0.1"), "\n", "\r\n")}, []string{"Cargo.lock has unisono 0.0.1"}},
		"both, each in a folder": {
			map[string]string{"backend/go.mod": goMod("v0.0.1"), "desk/Cargo.lock": cargoLock("0.0.3")},
			[]string{filepath.FromSlash("backend/go.mod") + " has unisono 0.0.1", filepath.FromSlash("desk/Cargo.lock") + " has unisono 0.0.3"},
		},
		"what others have brought": {files: map[string]string{
			".cache/go.mod": goMod("v0.0.1"), "target/package/Cargo.lock": cargoLock("0.0.1"),
			"node_modules/a/go.mod": goMod("v0.0.1"), "vendor/a/go.mod": goMod("v0.0.1"),
		}},
		"the library from a folder": {files: map[string]string{
			"go.mod":     goMod("v0.0.1") + "\nreplace github.com/amsokol/unisono => ../unisono\n",
			"Cargo.lock": strings.ReplaceAll(cargoLock("0.0.1"), "source = \"git+https://a.test#1\"\n", ""),
		}},
		"a go.mod that nobody can read": {files: map[string]string{"go.mod": "<<<<<<< HEAD\n" + goMod("v0.0.1")}},
	} {
		application := t.TempDir()
		for file, holds := range one.files {
			path := filepath.Join(application, filepath.FromSlash(file))
			if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(path, []byte(holds), 0o644); err != nil {
				t.Fatal(err)
			}
		}
		said, err := run(t, program, application, "skills")
		if err != nil {
			t.Errorf("%s: it is only to be said: %v\n%s", what, err, said)
		}
		var says []string
		for line := range strings.Lines(said) {
			if other, isOne := strings.CutPrefix(strings.TrimSpace(line), "the skills are of "+inRust+", and "); isOne {
				says = append(says, other)
			}
		}
		if !slices.Equal(says, one.says) || strings.Count(said, "has unisono") != len(one.says) {
			t.Errorf("%s: %q\n%s", what, says, said)
		}
	}
}

// mise links the folder of a version, and somebody else perhaps the program.
func TestItFindsItsSkillsThroughALink(t *testing.T) {
	t.Parallel()
	program := archive(t, "unisono-component/SKILL.md")
	folder, name := filepath.Dir(filepath.Dir(program)), filepath.Base(program)
	links := t.TempDir()
	linked := filepath.Join(links, "linked")
	if runtime.GOOS == "windows" {
		junction := exec.CommandContext(t.Context(), "cmd", "/c", "mklink", "/J", linked, folder)
		if said, err := junction.CombinedOutput(); err != nil {
			t.Fatalf("%v\n%s", err, said)
		}
	} else if err := os.Symlink(folder, linked); err != nil {
		t.Fatal(err)
	}
	// The link goes first, and not what it leads to.
	t.Cleanup(func() {
		if err := os.Remove(linked); err != nil {
			t.Error(err)
		}
	})
	programs := []string{filepath.Join(linked, "bin", name)}
	// Not everyone may make this one on Windows.
	if err := os.Symlink(program, filepath.Join(links, name)); err == nil {
		programs = append(programs, filepath.Join(links, name))
	}
	for _, program := range programs {
		application := t.TempDir()
		if said, err := run(t, program, application, "skills"); err != nil {
			t.Errorf("%s: %v\n%s", program, err, said)
		}
		if found := files(t, filepath.Join(application, ".claude", "skills")); found != "unisono-component/SKILL.md" {
			t.Errorf("%s: %s", program, found)
		}
	}
}

// Without its skills it would only take out those of the application.
func TestAProgramWithoutItsSkillsChangesNothing(t *testing.T) {
	t.Parallel()
	for what, program := range map[string]string{
		"no folder":    archive(t),
		"no skill":     archive(t, "README.md"),
		"another name": archive(t, "component/SKILL.md"),
	} {
		application := t.TempDir()
		into := filepath.Join(application, ".claude", "skills")
		put(t, into, "unisono-component/SKILL.md")
		said, err := run(t, program, application, "skills")
		if err == nil || !strings.Contains(said, filepath.Join(filepath.Dir(filepath.Dir(program)), "skills")) {
			t.Errorf("%s: %v\n%s", what, err, said)
		}
		if found := files(t, into); found != "unisono-component/SKILL.md" {
			t.Errorf("%s: %s", what, found)
		}
	}
}

// It takes out folders, so a mistake in the name must not lead it anywhere.
func TestNothingOutsideOfTheApplicationIsChanged(t *testing.T) {
	t.Parallel()
	program := archive(t, "unisono-component/SKILL.md")
	outside := t.TempDir()
	put(t, filepath.Join(outside, "skills"), "unisono-gone/SKILL.md")
	application := filepath.Join(outside, "application")
	if err := os.Mkdir(application, 0o755); err != nil {
		t.Fatal(err)
	}
	folders := []string{"../skills", filepath.Join(outside, "skills")}
	// Not everyone may make a link on Windows.
	if err := os.Symlink("../skills", filepath.Join(application, "link")); err == nil {
		folders = append(folders, "link")
	}
	for _, folder := range folders {
		if said, err := run(t, program, application, "skills", folder); err == nil {
			t.Errorf("%s: %s", folder, said)
		}
		if found := files(t, filepath.Join(outside, "skills")); found != "unisono-gone/SKILL.md" {
			t.Errorf("%s: %s", folder, found)
		}
	}
}

func TestWhatItIsNotAskedForItDoesNotGuess(t *testing.T) {
	t.Parallel()
	program := archive(t, "unisono-component/SKILL.md")
	for _, arguments := range [][]string{
		{},
		{"skill"},
		{"skills", "a", "b"},
		{"skills", "--into"},
		{"skills", ""},
		{"borders", "library"},
		{"borders", "--program"},
		{"borders", "--program", ""},
		{"borders", "--programs", "library"},
	} {
		application := t.TempDir()
		said, err := run(t, program, application, arguments...)
		if err == nil || !strings.Contains(said, "unisono skills [<folder>]") {
			t.Errorf("%q: %v\n%s", arguments, err, said)
		}
		if found := files(t, application); found != "" {
			t.Errorf("%q has written %s", arguments, found)
		}
	}
	if said, err := run(t, program, t.TempDir(), "--version"); err != nil || !strings.HasPrefix(said, "unisono ") {
		t.Errorf("%v\n%s", err, said)
	}
}
