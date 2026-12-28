package main

import (
	"strings"
	"testing"
)

// The plugins of others write the modules, so a name has to be the one that they give.
func TestANameThatRustKeepsForItself(t *testing.T) {
	t.Parallel()
	for name, expected := range map[string]string{
		"library.books.v1": "crate::proto::library::books::v1",
		"library.type.v1":  "crate::proto::library::r#type::v1",
		"library.gen.v1":   "crate::proto::library::r#gen::v1",
	} {
		if got := module("crate::proto", name); got != expected {
			t.Errorf("%s: %s", name, got)
		}
		if err := nameable(name); err != nil {
			t.Error(err)
		}
	}
	if nameable("library.self.v1") == nil {
		t.Error("no module of Rust is named self")
	}
}

// Other contracts use its messages, and there is nothing in it that a program carries out.
func TestAContractOfMessagesOnly(t *testing.T) {
	t.Parallel()
	for hasMethods, count := range map[bool]int{true: 1, false: 0} {
		written := crate("library.common.v1", hasMethods)
		for _, file := range []string{"library.common.v1.mod.rs", "contract.rs"} {
			if strings.Count(written, `include!("`+file+`")`) != count {
				t.Errorf("methods: %t, but %s stands in\n%s", hasMethods, file, written)
			}
		}
		if !strings.Contains(written, `include!("library.common.v1.validate.rs")`) {
			t.Errorf("the limits are not in\n%s", written)
		}
	}
}
