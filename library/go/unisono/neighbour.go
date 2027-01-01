package unisono

import (
	"context"
	"errors"
	"fmt"
	"math"
	"net/http"
	"net/url"
	"strings"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"connectrpc.com/connect/v2/connectinprocess"
	"google.golang.org/protobuf/proto"

	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// Nearby is the way to a component of this program: through memory. What it is asked is copied and never
// packed, and it passes the same as a call over the network does.
//
// A client that connect-go has generated takes it: `booksv1.NewCopiesServiceClient(program.Nearby(copies))`.
func (p *Program) Nearby(component *Component) *connect.Client {
	entry := connect.NewServer()
	entry.SetUnknownHandler(func(ctx context.Context, spec connect.Spec, stream connect.ServerStream) error {
		// As soon as the answer is there the call is over, as it is over the network, where it has no more time either.
		inside, end := context.WithTimeout(alone{ctx}, component.program.bounds.atMost)
		defer end()
		if held, belongs := ctx.Value(placeKey{}).(*place); belongs {
			// Its work may go on when that of the call has ended, and is a part of it.
			inside = context.WithValue(inside, arrivalKey{}, &arrival{held: held})
		}
		info, _ := connect.CallInfoForServerContext(ctx)
		return component.call(inside, info, spec.Procedure, stream)
	})
	return connect.NewClient(connectinprocess.New(entry, connectinprocess.WithCopyFunc(copied)), p.out("", p.bounds.hold))
}

// copied refuses what no protocol would carry. Else a test with a neighbour in memory would pass, and the
// same call break as soon as the neighbour lives elsewhere.
func copied(to, from any) error {
	if message, isMessage := from.(proto.Message); isMessage {
		if place := notText(message.ProtoReflect()); place != nil {
			return connect.Errorf(connect.CodeInternal, "%s is not written in UTF-8.", strings.Join(place, "."))
		}
	}
	return connectinprocess.ProtoCopy(to, from)
}

// alone is the time and the end of a context, and nothing of what it holds. Else a neighbour in the same
// program would learn who calls, and whatever else the logic keeps there, past the sign-in, and one in
// another program would not.
type alone struct{ context.Context }

func (alone) Value(any) any { return nil }

// AfterFunc spares a goroutine for each context that is made of this one: package context looks for it.
func (a alone) AfterFunc(do func()) (stop func() bool) { return context.AfterFunc(a.Context, do) }

// A Way changes how [Program.At] calls a component in another program.
type Way func(*way) error

type way struct {
	mcp        string
	compressed bool
}

// OverMCP calls the neighbour over MCP, which its program answers at this address below its own: `/mcp`,
// when it does not say another one with [WithMCPAt].
func OverMCP(address string) Way {
	return func(to *way) error {
		if !isPath(address) {
			return noAddressForMCP(address)
		}
		to.mcp = address
		return nil
	}
}

// CompressedAnswers asks the neighbour for answers that are compressed with gzip, which it does from 1 KiB on. Take it
// where the way to the neighbour is slow, such as to a data centre far away: in a network of 1 Gbit/s and more a call
// mostly takes longer with it. Over MCP there is no such answer, so [Program.At] refuses both together.
func CompressedAnswers() Way {
	return func(to *way) error {
		to.compressed = true
		return nil
	}
}

// At is the way to a component in the program at this address, such as `http://127.0.0.1:9001`: over
// Connect, or over MCP with [OverMCP]. It asks nobody whether the neighbour is there: a call then ends with
// "unavailable". No answer is compressed but with [CompressedAnswers].
//
// It gives an error when it is no address that begins with `http://`, or when two ways do not go together.
func (p *Program) At(address string, ways ...Way) (*connect.Client, error) {
	there, err := url.Parse(address)
	if err != nil || there.Scheme != "http" || there.Hostname() == "" || there.User != nil || strings.ContainsAny(address, "?#") {
		return nil, noNeighbour(address)
	}
	var to way
	for _, one := range ways {
		if err := one(&to); err != nil {
			return nil, err
		}
	}
	if to.mcp != "" {
		if to.compressed {
			return nil, errors.New("over MCP no answer is compressed: take CompressedAnswers or OverMCP away")
		}
		transport := connectmcp.NewTransport(neighbours, strings.TrimSuffix(address, "/")+to.mcp, connectmcp.WithLargestAnswer(p.bounds.answerOverMCP()))
		return connect.NewClient(transport, p.out(address, p.bounds.hold)), nil
	}
	options := []connecthttp.Option{p.bounds.codecs(), p.bounds.largest()}
	if !to.compressed {
		// To ask for gzip is usual in connect-go, and most networks between two programs are faster.
		options = append(options, connecthttp.WithCompressors())
	}
	transport := connecthttp.NewTransport(neighbours, address, options...)
	return connect.NewClient(transport, p.out(address, nil)), nil
}

// noNeighbour leaves out what may be a secret: the error may stand in a log.
func noNeighbour(address string) error {
	if at := strings.LastIndex(address, "@"); at >= 0 {
		address = "…" + address[at:]
	}
	if end := strings.IndexAny(address, "?#"); end >= 0 {
		address = address[:end+1] + "…"
	}
	return fmt.Errorf("a neighbour is reached at http://…, and this is %q", address)
}

// neighbours calls the components of other programs. That of Go itself would ask a proxy that the
// environment names, go wherever an answer sends it, ask for answers that are compressed, and keep two connections for
// the next call.
var neighbours = &http.Client{
	Transport:     &http.Transport{MaxIdleConnsPerHost: math.MaxInt, IdleConnTimeout: 90 * time.Second, DisableCompression: true},
	CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
}
