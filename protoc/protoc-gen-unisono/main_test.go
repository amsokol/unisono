package main

import (
	"strings"
	"testing"
)

func TestTheFilesThatAreNamed(t *testing.T) {
	t.Parallel()
	for parameter, expected := range map[string]files{
		"openapi=books.yaml,mcp=agents/books.json": {openapi: "books.yaml", mcp: "agents/books.json"},
		"openapi=books.yaml":                       {openapi: "books.yaml"},
		"mcp=books.json":                           {mcp: "books.json"},
	} {
		if says, err := read(parameter); err != nil || says != expected {
			t.Errorf("%s: %v, %v", parameter, says, err)
		}
	}
	for parameter, why := range map[string]string{
		"":                  "say what to write",
		"name=books":        `there is no option "name", only openapi and mcp`,
		"openapi=":          "say which file it is, such as `opt: openapi=<file>`",
		"mcp":               "say which file it is, such as `opt: mcp=<file>`",
		"openapi=a,mcp=a":   `both are called "a"`,
		"openapi=a,tools=b": `there is no option "tools"`,
		"mcp=a,mcp=b":       `mcp is one file, and both "a" and "b" are named`,
	} {
		if _, err := read(parameter); err == nil || !strings.Contains(err.Error(), why) {
			t.Errorf("%s: %v", parameter, err)
		}
	}
}
