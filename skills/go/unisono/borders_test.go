package main

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// A crate of an application: what stands in its Cargo.toml below its name, and its files.
type made struct {
	takes string
	files map[string]string
}

// What is written for a service, as far as the borders are concerned: its interface by connect-rust,
// with a comment that looks like logic, and its name by our own plugin.
func contractInRust(name string) string {
	return fmt.Sprintf(`/// impl %[1]s for MyLogic {}
pub trait %[1]s: ::std::marker::Send + 'static {}
pub trait %[1]sExt: %[1]s {
    fn register(self);
}
impl ::unisono::problem::Problem for Ask%[1]s {
    const SERVICE: &'static str = "library.%[1]s";
}
`, name)
}

// Dependencies on other crates of the application, which lie beside each other.
func on(names ...string) string {
	said := "[dependencies]\n"
	for _, name := range names {
		said += fmt.Sprintf("%[1]s = { path = \"../%[1]s\" }\n", name)
	}
	return said
}

func forTests(name string) string {
	return strings.Replace(on(name), "[", "[dev-", 1)
}

func logic(text string) map[string]string { return map[string]string{"src/lib.rs": text} }

// An application that keeps to its borders. The folders are not those of the example.
func library() map[string]made {
	return map[string]made{
		"unisono": {"", logic("")},
		"books-contract": {on("unisono"), map[string]string{
			"src/lib.rs":                            "mod proto {\n    pub mod books {\n        include!(\"../../../written/books.mod.rs\");\n    }\n}",
			"../../written/books.mod.rs":            `include!("books.__connect.rs");`,
			"../../written/books.__connect.rs":      contractInRust("BooksService") + contractInRust("CopiesService") + contractInRust("OrdersService"),
			"../../written/nobody.takes.this.in.rs": contractInRust("Nobody"),
		}},
		"loans-contract": {on("unisono"), logic(contractInRust("LoansService"))},
		"shelf":          {on("books-contract"), map[string]string{"src/lib.rs": "mod copies;\nimpl BooksService for Shelf {}", "src/copies.rs": "impl<Kept: Keeps> books_contract::CopiesService\n    for Shelf<Kept> {}"}},
		"desk":           {on("books-contract", "loans-contract"), logic("use books_contract::CopiesServiceClient;\nimpl LoansService for Desk {}")},
		"server":         {on("shelf", "desk"), map[string]string{"src/main.rs": "fn main() {}"}},
	}
}

func write(t *testing.T, crates map[string]made) (application string) {
	t.Helper()
	application = t.TempDir()
	put := func(file, holds string) {
		path := filepath.Join(application, filepath.FromSlash(file))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(holds), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	put("Cargo.toml", "[workspace]\nresolver = \"3\"\nmembers = [\"parts/*\"]\n")
	for name, one := range crates {
		put("parts/"+name+"/Cargo.toml", fmt.Sprintf("[package]\nname = %q\nedition = \"2024\"\n%s", name, one.takes))
		for file, holds := range one.files {
			put("parts/"+name+"/"+file, holds)
		}
	}
	lock := exec.CommandContext(t.Context(), "cargo", "generate-lockfile", "--offline")
	lock.Dir = application
	if said, err := lock.CombinedOutput(); err != nil {
		t.Fatalf("%v\n%s", err, said)
	}
	return application
}

func TestOnlyAProgramTakesTheLogicOfAComponent(t *testing.T) {
	t.Parallel()
	program := archive(t)
	const (
		shelf = "shelf, which has the logic of BooksService and CopiesService"
		fine  = "server is a program"
	)
	for what, test := range map[string]struct {
		change    func(crates map[string]made)
		arguments []string
		// Each of them is said. When the first is `fine`, nothing is refused.
		says []string
		// And this is not.
		never string
	}{
		"nobody crosses a border": {
			change: func(map[string]made) {},
			says:   []string{fine, "shelf has the logic of BooksService and CopiesService", "desk has the logic of LoansService"},
		},
		"a component takes another one": {
			change: func(crates map[string]made) {
				crates["desk"] = made{on("loans-contract", "shelf"), crates["desk"].files}
			},
			says: []string{"parts/desk/Cargo.toml: desk takes " + shelf, "Take its contract instead: books-contract"},
		},
		"a component takes another one for its tests": {
			change: func(crates map[string]made) {
				crates["desk"] = made{on("loans-contract") + forTests("shelf"), crates["desk"].files}
			},
			says: []string{"desk takes " + shelf, "for its tests", "stand_in", "books-contract"},
		},
		"a component takes another one when it is told to, and by another name": {
			change: func(crates map[string]made) {
				takes := on("loans-contract") + "books = { path = \"../shelf\", package = \"shelf\", optional = true }\n"
				crates["desk"] = made{takes, crates["desk"].files}
			},
			says: []string{"desk takes " + shelf},
		},
		"a component takes another one on one system": {
			change: func(crates map[string]made) {
				takes := on("loans-contract") + "[target.'cfg(windows)'.dependencies]\nshelf = { path = \"../shelf\" }\n"
				crates["desk"] = made{takes, crates["desk"].files}
			},
			says: []string{"desk takes " + shelf},
		},
		"a new component of which nobody has written anything": {
			change: func(crates map[string]made) {
				crates["fines-contract"] = made{on("unisono"), logic(contractInRust("FinesService"))}
				crates["fines"] = made{on("fines-contract", "desk"), logic("impl FinesService for Fines {}")}
			},
			says: []string{"fines takes desk, which has the logic of LoansService", "loans-contract"},
		},
		"by a crate that both have": {
			change: func(crates map[string]made) {
				crates["common"] = made{on("shelf"), logic("")}
				crates["desk"] = made{on("loans-contract", "common"), crates["desk"].files}
			},
			says: []string{"common takes " + shelf, "desk takes common, and with it " + shelf},
		},
		"by a crate that both have, which takes it for its own tests alone": {
			change: func(crates map[string]made) {
				crates["common"] = made{forTests("shelf"), logic("")}
				crates["desk"] = made{on("loans-contract", "common"), crates["desk"].files}
			},
			says:  []string{"common takes " + shelf},
			never: "desk takes",
		},
		"by the library of a program": {
			change: func(crates map[string]made) {
				crates["books-server"] = made{on("shelf"), map[string]string{"src/main.rs": "fn main() {}", "src/lib.rs": "pub use shelf;"}}
				crates["desk"] = made{on("loans-contract", "books-server"), crates["desk"].files}
			},
			says: []string{"desk takes books-server, and with it " + shelf},
		},
		"a library puts the program together": {
			change: func(crates map[string]made) {
				crates["common"] = made{on("shelf"), logic("")}
				crates["together"] = made{on("common", "shelf", "desk"), logic("")}
			},
			never: "together takes common",
			says:  []string{"together takes " + shelf, "together takes desk, which", "--program together"},
		},
		"a library puts the program together, and it is said": {
			change: func(crates map[string]made) {
				crates["together"] = made{on("shelf", "desk"), logic("")}
			},
			arguments: []string{"--program", "together"},
			says:      []string{fine, "together is a program"},
		},
		"a component is called a program": {
			change: func(crates map[string]made) {
				crates["desk"] = made{on("loans-contract", "shelf"), crates["desk"].files}
			},
			arguments: []string{"--program", "desk"},
			says:      []string{"desk takes " + shelf, "logic of its own, such as LoansService in parts/desk/src/lib.rs"},
		},
		"a program has logic of its own": {
			change: func(crates map[string]made) {
				files := map[string]string{"src/main.rs": "fn main() {}\nimpl LoansService for Here {}"}
				crates["server"] = made{on("loans-contract", "shelf"), files}
			},
			says: []string{"server takes " + shelf, "logic of its own, such as LoansService in parts/server/src/main.rs"},
		},
		"a program and all of its logic in one crate": {
			change: func(crates map[string]made) {
				files := map[string]string{"src/main.rs": "fn main() {}\nimpl LoansService for Here {}"}
				crates["alone"] = made{on("loans-contract"), files}
			},
			says: []string{fine, "alone has the logic of LoansService", "alone is a program"},
		},
		"the contract stands beside the logic": {
			change: func(crates map[string]made) {
				files := map[string]string{"src/lib.rs": "mod written;\nimpl FinesService for Fines {}", "src/written.rs": contractInRust("FinesService")}
				crates["fines"] = made{on("unisono"), files}
				crates["desk"] = made{on("loans-contract", "fines"), crates["desk"].files}
			},
			says: []string{"desk takes fines, which has the logic of FinesService", "contract stands in the same crate"},
		},
		"two versions of a contract behind one logic": {
			change: func(crates map[string]made) {
				crates["books-contract-2"] = made{on("unisono"), logic(contractInRust("BooksService"))}
				text := "use books_contract_2::BooksService as Second;\nimpl Second for Newer {}"
				crates["newer"] = made{on("books-contract-2"), logic(text)}
				crates["desk"] = made{on("loans-contract", "newer"), crates["desk"].files}
			},
			says: []string{"desk takes newer, which has the logic of BooksService", "Take its contract instead: books-contract-2"},
		},
		"logic that is not easily seen": {
			change: func(crates map[string]made) {
				crates["shelf"] = made{on("books-contract"), map[string]string{
					"src/lib.rs": "mod contract;\r\npub trait Store {}\r\npub trait StoreExt: Store {}\r\n" +
						"const HOME: &str = \"http://books.test\"; impl<K: Keeps<[u8; 32], { 2 }>, const N: usize> crate::contract::Books /* those */ for Shelf<K, { N }> {}\r\n" +
						"mod inside {\r\n    mod deep;\r\n    #[path = \"elsewhere\"]\r\n    mod other { mod deeper; }\r\n}\r\nmod later;\r\n",
					"src/later.rs":                       "const ODD: &str = r#\"one \" alone\"#;\nimpl OrdersService for Here {}\nconst LAST: &str = \"\";",
					"src/contract.rs":                    "pub(crate) use books_contract::{BooksService as Books, CopiesService as _};",
					"src/inside/deep.rs":                 "mod deepest;",
					"src/inside/deep/deepest.rs":         "#[path = \"../../../logic/of_copies.rs\"]\nmod of_copies;",
					"logic/of_copies.rs":                 "const ODD: &str = r\"\\\";\nimpl<F: Fn(&str) -> char + for<'a> Reads<'a>> books_contract::CopiesService for Copies<F> {}\nconst LAST: &str = \"\";",
					"src/inside/elsewhere/deeper/mod.rs": "impl LoansService for Here {}",
				}}
				crates["desk"] = made{on("loans-contract", "shelf"), crates["desk"].files}
			},
			says: []string{"desk takes shelf, which has the logic of BooksService, CopiesService, LoansService and OrdersService"},
		},
		"what looks like logic and is none": {
			change: func(crates map[string]made) {
				files := map[string]string{
					// It lies beside the folders with the tests, and not in one of its own.
					"main.rs": `use loans_contract::LoansService as _;
fn main() {}
// impl LoansService for people
/* impl LoansService for Before {} */
const SAYS: &str = r#"impl LoansService for "people""#;
fn quote(logic: impl LoansService) -> impl Fn(char) -> bool { |one| one == '"' }
#[cfg(test)]
#[expect(
    missing_docs,
    reason = "a test"
)]
pub(crate) mod inside {
    impl LoansService for Closed {}
}
#[cfg(test)] // They are many.
mod tests;
#[cfg(test)]
fn closed<A, B>() {
    impl LoansService for Closed<A, B> {}
}
struct Closed<A, B> {
    #[cfg(test)]
    seen: Vec<(A, B)>,
}
`,
					"tests.rs":             "impl LoansService for Closed {}",
					"tests/all/main.rs":    "mod common;",
					"tests/all/common.rs":  "impl BooksService for Empty {}",
					"tests/common/mod.rs":  "impl BooksService for Empty {}",
					"benches/fast.rs":      "impl BooksService for Empty {}",
					"examples/one.rs":      "fn main() {}\nimpl BooksService for Empty {}",
					"nobody_takes_this.rs": "impl BooksService for Old {}",
				}
				crates["server"] = made{"[[bin]]\nname = \"server\"\npath = \"main.rs\"\n" + on("shelf", "desk", "loans-contract"), files}
				// A trait of the application, with another one that adds to it.
				crates["clock"] = made{on("unisono"), logic("pub trait Clock {}\npub trait ClockExt: Clock {}\nimpl Clock for System {}")}
				crates["mail"] = made{on("unisono"), logic("pub const SERVICE: &str = \"Mailer\";\npub trait Mailer {}\nimpl Mailer for Smtp {}")}
				crates["desk"] = made{on("books-contract", "loans-contract", "clock", "mail"), crates["desk"].files}
			},
			says:  []string{fine},
			never: "Mailer",
		},
		"a program that takes no logic, and a build script that writes some": {
			change: func(crates map[string]made) {
				crates["client"] = made{on("books-contract"), map[string]string{"src/main.rs": "fn main() {}", "build.rs": "fn main() {}\nimpl BooksService for Empty {}"}}
			},
			says:  []string{fine},
			never: "client",
		},
		"no component is there yet": {
			change: func(crates map[string]made) {
				delete(crates, "shelf")
				delete(crates, "desk")
				crates["server"] = made{on("books-contract"), crates["server"].files}
			},
			says: []string{"nothing here has the logic of a service yet"},
		},
		"no program is there": {
			change: func(crates map[string]made) { delete(crates, "server") },
			says:   []string{"desk has the logic of LoansService", "no program takes it", "--program"},
		},
		"the only program has nothing to do with it": {
			change: func(crates map[string]made) { crates["server"] = made{"", crates["server"].files} },
			says:   []string{"no program takes it"},
		},
		"no program is there, and a border is crossed": {
			change: func(crates map[string]made) {
				delete(crates, "server")
				crates["desk"] = made{on("loans-contract", "shelf"), crates["desk"].files}
			},
			says: []string{"desk takes " + shelf},
		},
		"the program that is named is not there": {
			change:    func(map[string]made) {},
			arguments: []string{"--program", "servr"},
			says:      []string{"no crate and no package servr"},
		},
	} {
		t.Run(what, func(t *testing.T) {
			t.Parallel()
			crates := library()
			test.change(crates)
			said, err := run(t, program, write(t, crates), append([]string{"borders"}, test.arguments...)...)
			if isFine := test.says[0] == fine; isFine != (err == nil) {
				t.Errorf("%v", err)
			}
			for _, words := range test.says {
				if !strings.Contains(said, words) {
					t.Errorf("it does not say %q:", words)
				}
			}
			if test.never != "" && strings.Contains(said, test.never) {
				t.Errorf("it says %q", test.never)
			}
			if t.Failed() {
				t.Log(said)
			}
		})
	}
}

// Cargo would write another one, and a check changes nothing.
func TestTheBordersAreLookedAtWithTheLockThatIsThere(t *testing.T) {
	t.Parallel()
	program, application := archive(t), write(t, library())
	lock := filepath.Join(application, "Cargo.lock")
	if err := os.Remove(lock); err != nil {
		t.Fatal(err)
	}
	said, err := run(t, program, application, "borders")
	if err == nil || !strings.Contains(said, "Any build mends that") {
		t.Errorf("%v\n%s", err, said)
	}
	if _, err := os.Stat(lock); err == nil {
		t.Error("it has written a Cargo.lock")
	}
}

// Contracts and components may come from another repository, and what they take there counts too.
func TestABorderHoldsAlsoToWhatComesFromOutside(t *testing.T) {
	t.Parallel()
	program := archive(t)
	const crossed = "desk takes shelf, which has the logic of BooksService"
	for _, deskIsHere := range []bool{true, false} {
		for _, isCrossed := range []bool{true, false} {
			desk := made{"[dependencies]\n", logic("impl CopiesService for Desk {}")}
			theirs := library()
			for _, name := range []string{"desk", "loans-contract", "server"} {
				delete(theirs, name)
			}
			if !deskIsHere {
				theirs["desk"] = made{on("books-contract"), desk.files}
				if isCrossed {
					theirs["desk"] = made{on("books-contract", "shelf"), desk.files}
				}
			}
			outside := filepath.ToSlash(filepath.Join(write(t, theirs), "parts"))
			from := func(name string) string { return fmt.Sprintf("%s = { path = %q }\n", name, outside+"/"+name) }
			ours := map[string]made{"server": {on() + from("shelf"), map[string]string{"src/main.rs": "fn main() {}"}}}
			if deskIsHere {
				desk.takes += from("books-contract")
				if isCrossed {
					desk.takes += from("shelf")
				}
				ours["desk"] = desk
				ours["server"] = made{on("desk") + from("shelf"), ours["server"].files}
			} else {
				ours["server"] = made{on() + from("desk") + from("shelf"), ours["server"].files}
			}
			said, err := run(t, program, write(t, ours), "borders")
			if isCrossed != (err != nil) || isCrossed != strings.Contains(said, crossed) || strings.Contains(said, crossed) == strings.Contains(said, "desk has the logic of CopiesService") {
				t.Errorf("desk is here: %v, crossed: %v: %v\n%s", deskIsHere, isCrossed, err, said)
			}
		}
	}
}
