// protoc-gen-unisono writes the two descriptions of a contract: for those who call it over Connect,
// in OpenAPI, and for those who call it over MCP, as a server of MCP lists its tools.
//
// `opt: name=books` names the files: books.openapi.yaml and books.mcp.json.
package main

import (
	"errors"
	"fmt"
	"os"
	"strings"

	"github.com/amsokol/unisono/protoc/contract"
	"github.com/amsokol/unisono/protoc/version"
)

func main() {
	version.Answer()
	if err := contract.Answer(os.Stdin, os.Stdout, write); err != nil {
		fmt.Fprintln(os.Stderr, "protoc-gen-unisono:", err)
		os.Exit(1)
	}
}

func write(c *contract.Contract) (map[string]string, error) {
	name, found := strings.CutPrefix(c.Parameter, "name=")
	if !found || name == "" {
		return nil, errors.New("say how to name the files, such as `opt: name=books`")
	}
	addresses, err := openAPI(c, name)
	if err != nil {
		return nil, err
	}
	agents, err := tools(c)
	if err != nil {
		return nil, err
	}
	return map[string]string{
		name + ".openapi.yaml": string(addresses),
		name + ".mcp.json":     string(agents),
	}, nil
}
