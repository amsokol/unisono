package main

import (
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

// What a crate carries out and what it does not. The first is called `Seen…`, the other `Hidden…`.
func TestTheCodeIsReadAsTheCompilerReadsIt(t *testing.T) {
	t.Parallel()
	for what, files := range map[string]map[string]string{
		"a comment in a comment": {
			"src/lib.rs": "/* before /* inside */ impl Hidden for X {} */ impl Seen1 for X {}\n/* a /* b */ text \" with one mark */ impl Seen2 for X {}",
		},
		"raw texts": {
			"src/lib.rs": `const A: &str = r"\"; impl Seen1 for X {}
const B: &str = r#"one " impl Hidden for X {}"#; impl Seen2 for X {}
const C: &[u8] = br##"one "# impl Hidden for X {}"##; impl Seen3 for X {}
const D: &str = r###"one "## impl Hidden for X {}"###; impl Seen4 for X {}
const E: &CStr = cr#"one " impl Hidden for X {}"#; impl Seen5 for X {}`,
		},
		"characters and lifetimes": {
			"src/lib.rs": `fn a<'a>(b: &'a str) { [b'\'', '\'', '"', '\\', 'a', '}', '\u{7d}'] } impl<'a> Seen1<'a> for X<'a> {}
const B: &str = "\" impl Hidden for X {}"; impl Seen2 for X {}`,
		},
		"what is only for a test": {
			"src/lib.rs": `#[cfg(test)] mod tests { impl Hidden for X {} }
#[cfg(all(test, unix))] mod one { impl Hidden for X {} }
#[cfg(all(feature = "slow", test))] mod two;
mod three;
#[test] fn four() { impl Hidden for X {} }
#[tokio::test(flavor = "current_thread")] async fn five() { impl Hidden for X {} }
struct X { #[cfg(test)] seen: u8 }
impl Seen1 for X {}`,
			"src/two.rs":   "impl Hidden for X {}",
			"src/three.rs": "//! Tests.\n#![cfg(test)]\nimpl Hidden for X {}",
		},
		"what is not only for a test": {
			"src/lib.rs": `#![warn(missing_docs)]
#[cfg(not(test))] mod one { impl Seen1 for X {} }
#[cfg(all(unix, not(test)))] mod two { impl Seen2 for X {} }
#[cfg(any(test, feature = "stand-ins"))] mod three { impl Seen3 for X {} }`,
		},
		"modules in files": {
			"src/lib.rs":          "mod one; mod r#type; pub(crate) mod inside { mod two; }",
			"src/one.rs":          "mod deep;",
			"src/one/deep.rs":     "impl Seen1 for X {}",
			"src/type/mod.rs":     "mod deep; impl Seen2 for X {}",
			"src/type/deep.rs":    "impl Seen3 for X {}",
			"src/inside/two.rs":   "impl Seen4 for X {}",
			"src/deep.rs":         "impl Hidden for X {}",
			"src/two.rs":          "impl Hidden for X {}",
			"src/one/type.rs":     "impl Hidden for X {}",
			"src/inside/other.rs": "impl Hidden for X {}",
		},
		"modules in other files": {
			"src/lib.rs": `#[path = "first.rs"] mod one; mod two;
#[path = r"raw/third.rs"] mod three;
#[path = "stand_ins.rs"] #[cfg(test)] mod tests; mod four;`,
			"src/first.rs":     "impl Seen1 for X {}",
			"src/one.rs":       "impl Hidden for X {}",
			"src/two.rs":       "impl Seen2 for X {}",
			"src/raw/third.rs": "mod deep;",
			"src/raw/deep.rs":  "impl Seen3 for X {}",
			"src/stand_ins.rs": "impl Hidden for X {}",
			"src/four.rs":      "impl Seen4 for X {}",
		},
		"modules in other files on some systems": {
			"src/lib.rs":     `#[cfg_attr(unix, path = "unix.rs")] #[cfg_attr(windows, path = "windows.rs")] mod system; mod after;`,
			"src/unix.rs":    "impl Seen1 for X {}",
			"src/windows.rs": "impl Seen2 for X {}",
			"src/system.rs":  "impl Seen3 for X {}",
			"src/after.rs":   "impl Seen4 for X {}",
		},
		"files that are taken in": {
			"src/lib.rs": `include!("lib.rs"); include!(r"../written/one.rs");
mod deep;
include!(concat!(env!("OUT_DIR"), "/nobody/knows.rs"));`,
			"src/deep.rs":       `include!(concat!(env!("CARGO_MANIFEST_DIR"), "/written/", "two.rs"));`,
			"written/one.rs":    "mod beside;",
			"written/beside.rs": "impl Seen1 for X {}",
			"written/two.rs":    "impl Seen2 for X {}",
		},
		"what no compiler takes": {
			"src/lib.rs": "impl Seen1 for X {}\nmacro_rules! a { (impl > $x:ty) => {}; (impl for) => {}; ($path:expr) => { include!($path); } }\n} ) impl Seen2 for X {}\n#[cfg(test)",
		},
	} {
		t.Run(what, func(t *testing.T) {
			t.Parallel()
			home, all := t.TempDir(), ""
			for name, holds := range files {
				file := filepath.Join(home, filepath.FromSlash(name))
				if err := os.MkdirAll(filepath.Dir(file), 0o755); err != nil {
					t.Fatal(err)
				}
				if err := os.WriteFile(file, []byte(holds), 0o644); err != nil {
					t.Fatal(err)
				}
				all += holds
			}
			found := code{home: home, carriesOut: map[string]string{}, otherNames: map[string][]string{}}
			if err := found.read(filepath.Join(home, "src", "lib.rs"), true); err != nil {
				t.Fatal(err)
			}
			seen := slices.Sorted(maps.Keys(found.carriesOut))
			if slices.Contains(seen, "Hidden") || len(seen) != strings.Count(all, "Seen") {
				t.Errorf("it sees %v", seen)
			}
		})
	}
}
