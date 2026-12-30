// protoc-gen-unisono writes the two descriptions of a contract: for those who call it over Connect,
// in OpenAPI, and for those who call it over MCP, as a server of MCP lists its tools and events.
//
// Each is written when `opt` names its file, seen from the folder in `out`:
//
//   - openapi=books.openapi.yaml: the one in OpenAPI, in YAML.
//   - mcp=books.mcp.json: the tools and events for MCP, in JSON. protoc-gen-unisono-rust is told where it is.
package main

import (
	"errors"
	"fmt"
	"os"
	"strings"

	"github.com/amsokol/unisono/protoc/contract"
	"github.com/amsokol/unisono/protoc/description"
	"github.com/amsokol/unisono/protoc/version"
)

func main() {
	version.Answer()
	if err := contract.Answer(os.Stdin, os.Stdout, write); err != nil {
		fmt.Fprintln(os.Stderr, "protoc-gen-unisono:", err)
		os.Exit(1)
	}
}

// The files that the plugin is told to write.
type files struct {
	openapi, mcp string
}

func read(parameter string) (files, error) {
	var says files
	for option := range strings.SplitSeq(parameter, ",") {
		key, file, _ := strings.Cut(strings.TrimSpace(option), "=")
		var place *string
		switch key {
		case "":
			continue
		case "openapi":
			place = &says.openapi
		case "mcp":
			place = &says.mcp
		default:
			return says, fmt.Errorf("there is no option %q, only openapi and mcp", key)
		}
		if file == "" {
			return says, fmt.Errorf("say which file it is, such as `opt: %s=<file>`", key)
		}
		if *place != "" {
			return says, fmt.Errorf("%s is one file, and both %q and %q are named", key, *place, file)
		}
		*place = file
	}
	if says.openapi == "" && says.mcp == "" {
		return says, errors.New("say what to write, such as `opt: [openapi=books.openapi.yaml, mcp=books.mcp.json]`")
	}
	if says.openapi == says.mcp {
		return says, fmt.Errorf("openapi and mcp are two files, and both are called %q", says.mcp)
	}
	return says, nil
}

func write(c *contract.Contract) (map[string]string, error) {
	says, err := read(c.Parameter)
	if err != nil {
		return nil, err
	}
	if _, err := c.Package(); err != nil {
		return nil, err
	}
	written := map[string]string{}
	if says.openapi != "" {
		yaml, err := description.OpenAPI(c)
		if err != nil {
			return nil, err
		}
		written[says.openapi] = string(yaml)
	}
	if says.mcp != "" {
		json, err := description.Tools(c)
		if err != nil {
			return nil, err
		}
		written[says.mcp] = string(json)
	}
	return written, nil
}
