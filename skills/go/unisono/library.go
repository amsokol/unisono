package main

import (
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"

	"golang.org/x/mod/modfile"

	"github.com/amsokol/unisono/protoc/version"
)

// What Go takes the framework by.
const module = "github.com/amsokol/unisono"

// The crate `unisono` in a Cargo.lock. One that is taken from a folder has no source: whoever does that knows it. One
// that is taken by a commit has the number of the release before it.
var inCargoLock = regexp.MustCompile(`(?m)^name = "unisono"\r?\nversion = "([^"]+)"\r?\nsource = "git\+`)

// Folders that hold what others have brought or a tool has written, beside those whose name begins with a dot.
var ofOthers = []string{"node_modules", "target", "vendor"}

// Says when the application has the library in another version than these skills. That is no error: whoever takes a
// commit after the release has none of the same.
//
// What cannot be read it passes over: Go and Cargo tell of that themselves.
func compareVersions() {
	_, own := version.Own()
	// Behind a plus stands only that it was built from a folder with changes.
	own, _, _ = strings.Cut(strings.TrimPrefix(own, "v"), "+")
	application := os.DirFS(".")
	_ = fs.WalkDir(application, ".", func(path string, entry fs.DirEntry, err error) error {
		if err != nil {
			return fs.SkipDir
		}
		var others []string
		switch name := entry.Name(); {
		case entry.IsDir() && path != "." && (strings.HasPrefix(name, ".") || slices.Contains(ofOthers, name)):
			return fs.SkipDir
		case name == "go.mod":
			holds, _ := fs.ReadFile(application, path)
			others = versionsInGo(holds)
		case name == "Cargo.lock":
			holds, _ := fs.ReadFile(application, path)
			others = versionsInCargo(holds)
		}
		for _, other := range others {
			if other != own {
				fmt.Fprintf(os.Stderr, "the skills are of %s, and %s has unisono %s\n", own, filepath.FromSlash(path), other)
			}
		}
		return nil
	})
}

func versionsInGo(goMod []byte) []string {
	read, err := modfile.Parse("go.mod", goMod, nil)
	if err != nil || slices.ContainsFunc(read.Replace, func(one *modfile.Replace) bool { return one.Old.Path == module }) {
		return nil
	}
	for _, one := range read.Require {
		if one.Mod.Path == module {
			return []string{strings.TrimPrefix(one.Mod.Version, "v")}
		}
	}
	return nil
}

func versionsInCargo(lock []byte) []string {
	var versions []string
	for _, one := range inCargoLock.FindAllSubmatch(lock, -1) {
		versions = append(versions, string(one[1]))
	}
	return versions
}
