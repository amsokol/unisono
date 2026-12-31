// Package version says to which version of the framework a plugin belongs.
package version

import (
	"fmt"
	"os"
	"path"
	"runtime/debug"
)

// Answer says the version and ends the program, when `--version` is all that it is asked.
func Answer() {
	if len(os.Args) != 2 || os.Args[1] != "--version" {
		return
	}
	name, version := Own()
	if version == "" {
		fmt.Fprintln(os.Stderr, "this program was built without its version")
		os.Exit(1)
	}
	fmt.Println(name, version)
	os.Exit(0)
}

// Own gives the name of this program and its version, such as `v1.2.3`, which is empty when it was built without one.
//
// No number stands in the code: Go writes into every program the tag of git that it is built from,
// and between two tags the commit.
func Own() (name, version string) {
	info, known := debug.ReadBuildInfo()
	if !known {
		return "", ""
	}
	return path.Base(info.Path), info.Main.Version
}
