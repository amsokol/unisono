package main

import (
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"unicode"
)

// What the code in Rust of a crate has to do with contracts.
type code struct {
	// The folder of its Cargo.toml.
	home string
	// The services of the contracts that stand in it, as protoc-gen-unisono-rust names them.
	services []string
	// The interfaces that it carries out, `impl LoansService for …`, each with the first file.
	carriesOut map[string]string
	// What an interface is called by `use … as …`.
	otherNames map[string][]string
	files      []string
}

var (
	// The words of Rust, comments and raw texts not counted.
	word = regexp.MustCompile(`(?s)^(?:[bc]?"(?:[^"\\]|\\.)*"|b?'(?:[^'\\]|\\[^']+|\\')'|'\w+|(?:r#)?\w+|\S)`)
	// How a raw text begins. It ends with as many `#`.
	raw = regexp.MustCompile(`^[bc]?r(#*)"`)
	// What an attribute says of code that is there only for a test, without the spaces.
	isForTests = regexp.MustCompile(`^(?:cfg\((?:test|all\((?:[^()]*,)?test[,)].*)\)|(?:\w+::)*test(?:\(.*)?)$`)
)

// The words of a file. A text is one word, and a comment is none.
func wordsOf(written string) (words []string) {
	for {
		written = strings.TrimLeftFunc(written, unicode.IsSpace)
		switch {
		case written == "":
			return words
		case strings.HasPrefix(written, "//"):
			_, written, _ = strings.Cut(written, "\n")
			continue
		case strings.HasPrefix(written, "/*"):
			written = behindComment(written)
			continue
		}
		end := len(word.FindString(written))
		if begin := raw.FindStringSubmatch(written); begin != nil {
			_, behind, _ := strings.Cut(written[len(begin[0]):], `"`+begin[1])
			end = len(written) - len(behind)
		}
		words, written = append(words, written[:end]), written[end:]
	}
}

// What comes after the comment that begins here. There may be others in it.
func behindComment(written string) string {
	depth := 0
	for place := 0; place+1 < len(written); place++ {
		switch written[place : place+2] {
		case "/*":
			depth++
			place++
		case "*/":
			depth--
			place++
			if depth == 0 {
				return written[place+1:]
			}
		}
	}
	return ""
}

// What a text says, and false for any other word.
func says(word string) (string, bool) {
	begin := strings.Index(word, `"`)
	if begin < 0 || strings.Contains(word[:begin], "'") {
		return "", false
	}
	return strings.Trim(strings.TrimRight(word[begin:], "#"), `"`), true
}

// Reads a file and all that it takes in, as the compiler does: by `mod`, by `#[path]` and by
// `include!`. So it finds the code wherever it lies, and none that belongs to something else. A file
// that is a folder of modules, as the one where a crate begins, has them beside it.
//
// It sees no code that a macro or a build script writes, and passes over what is there only for a test.
func (found *code) read(file string, isFolder bool) (wrong error) {
	if slices.Contains(found.files, file) {
		return nil
	}
	written, err := os.ReadFile(file) // #nosec G304 -- Cargo and the code say where the code is
	if errors.Is(err, fs.ErrNotExist) && len(found.files) > 0 {
		// The compiler would say so, unless the module is not for this system.
		return nil
	}
	if err != nil {
		return err
	}
	found.files = append(found.files, file)
	take := func(isFolder bool, path ...string) {
		wrong = errors.Join(wrong, found.read(filepath.Join(path...), isFolder))
	}
	words := wordsOf(string(written))
	at := func(place int) string {
		if place < 0 || place >= len(words) {
			return ""
		}
		return words[place]
	}
	beside := filepath.Dir(file)
	modules := []string{beside}
	if !isFolder {
		modules[0] = strings.TrimSuffix(file, ".rs")
	}
	// How many brackets were open where each module began that stands in this file.
	var depths []int
	depth := 0
	// Where the next module lies, when it is said. It may lie elsewhere only on some systems.
	var paths []string
	isElsewhere := false
	for place := 0; place < len(words); place++ {
		switch one := words[place]; {
		case one == "#" && at(place+1) == "!" && at(place+2) == "[":
			end := closes(words, place+2)
			if depth == 0 && isForTests.MatchString(strings.Join(words[place+3:end], "")) {
				return wrong
			}
			place = end
		case one == "#" && at(place+1) == "[":
			end := closes(words, place+1)
			said := words[place+2 : end]
			if isForTests.MatchString(strings.Join(said, "")) {
				place, paths, isElsewhere = ends(words, end+1), nil, false
				continue
			}
			for number := range said {
				path, isText := says(said[number])
				if isText && number >= 2 && said[number-1] == "=" && said[number-2] == "path" {
					paths, isElsewhere = append(paths, path), isElsewhere || number == 2
				}
			}
			place = end
		case one == "mod" && at(place+2) == ";":
			name := strings.TrimPrefix(at(place+1), "r#")
			inside := modules[len(modules)-1]
			for _, path := range paths {
				if len(depths) == 0 {
					take(true, beside, path)
				} else {
					take(true, inside, path)
				}
			}
			if !isElsewhere {
				take(false, inside, name+".rs")
				take(true, inside, name, "mod.rs")
			}
			paths, isElsewhere = nil, false
		case one == "mod" && at(place+2) == "{":
			name := strings.TrimPrefix(at(place+1), "r#")
			if isElsewhere {
				name = paths[0]
			}
			modules, depths = append(modules, filepath.Join(modules[len(modules)-1], name)), append(depths, depth)
			paths, isElsewhere = nil, false
		case one == "include" && at(place+1) == "!":
			path, from := "", beside
			for _, part := range words[place:closes(words, place+2)] {
				if part, _ := says(part); part == "CARGO_MANIFEST_DIR" {
					from = found.home
				} else {
					path += part
				}
			}
			// A macro may say it otherwise.
			if path != "" {
				take(true, from, path)
			}
		case one == "{":
			depth++
		case one == "}":
			depth--
			if last := len(depths) - 1; last >= 0 && depths[last] == depth {
				modules, depths = modules[:last+1], depths[:last]
			}
		case one == "impl":
			if name := carriedOut(words[place+1:]); name != "" && found.carriesOut[name] == "" {
				found.carriesOut[name] = file
			}
		case one == "as":
			found.otherNames[at(place+1)] = append(found.otherNames[at(place+1)], at(place-1))
		case one == "const" && at(place+1) == "SERVICE":
			for _, value := range words[place:ends(words, place)] {
				// With its package, as every contract has one.
				if name, _ := says(value); strings.Contains(name, ".") {
					found.services = append(found.services, name[strings.LastIndex(name, ".")+1:])
				}
			}
		}
	}
	return wrong
}

// Where the bracket at this place closes.
func closes(words []string, place int) int {
	for depth := 0; place < len(words); place++ {
		switch words[place] {
		case "(", "[", "{":
			depth++
		case ")", "]", "}":
			if depth--; depth == 0 {
				return place
			}
		}
	}
	return len(words)
}

// Where the item ends that begins at this place, with all that is said of it before.
func ends(words []string, place int) int {
	for ; place < len(words); place++ {
		switch words[place] {
		case "(", "[":
			place = closes(words, place)
		case "{":
			return closes(words, place)
		case ")", "]", "}":
			return place - 1
		case ";":
			return place
		}
	}
	return len(words)
}

// The interface that stands before the `for` of an `impl`, and none when there is none.
func carriedOut(words []string) string {
	pointed := 0
	for place := 0; place < len(words); place++ {
		switch words[place] {
		case "(", "[":
			place = closes(words, place)
		case "{":
			if pointed <= 0 {
				return ""
			}
			place = closes(words, place)
		case ")", "]", "}", ";":
			return ""
		case "<":
			pointed++
		case ">":
			if place == 0 || words[place-1] != "-" {
				pointed--
			}
		case "for":
			if pointed <= 0 && place > 0 {
				return words[place-1]
			}
		}
	}
	return ""
}
