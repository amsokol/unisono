package programs

import (
	"flag"
	"fmt"

	"connectrpc.com/connect/v2"

	"github.com/amsokol/unisono/library/go/unisono"
)

// Way is what a program chooses for the way to its neighbours.
type Way struct{ over *string }

// WithWay lets a program take it.
func WithWay() Way {
	return Way{flag.String("over", "",
		"`what` the neighbours are called over: http1, http2, grpc or mcp; without it that is Connect over HTTP/1.1")}
}

// To is the one to the program at this address.
func (w Way) To(program *unisono.Program, address string) (*connect.Client, error) {
	var ways []unisono.Way
	switch *w.over {
	case "":
	case "http1":
		ways = append(ways, unisono.OverHTTP1())
	case "http2":
		ways = append(ways, unisono.OverHTTP2())
	case "grpc":
		ways = append(ways, unisono.OverGRPC())
	case "mcp":
		ways = append(ways, unisono.OverMCP("/mcp"))
	default:
		return nil, fmt.Errorf("--over is http1, http2, grpc or mcp, and this is %q", *w.over)
	}
	return program.At(address, ways...)
}
