package unisono

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"fmt"
	"math"
	"net"
	"net/http"
	"net/url"
	"strings"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"connectrpc.com/connect/v2/connectinprocess"

	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// Nearby is the way to a component of this program: through memory. What it is asked is copied and never
// packed, and it passes the same as a call over the network does. Of the context of whoever calls it learns nothing but
// what an extension has given to itself: [Outgoing.HandOver].
//
// A client that connect-go has generated takes it: `booksv1.NewCopiesServiceClient(program.Nearby(copies))`.
func (p *Program) Nearby(component *Component) *connect.Client {
	entry := connect.NewServer()
	entry.SetUnknownHandler(func(ctx context.Context, spec connect.Spec, stream connect.ServerStream) error {
		inside, end := context.Context(alone{ctx}), func() {}
		if method := component.program.methods[spec.Procedure]; method == nil || !method.streams {
			// As soon as the answer is there the call is over, as it is over the network, where it has no more time either.
			inside, end = context.WithTimeout(inside, component.program.bounds.atMost)
		}
		defer end()
		handed, _ := ctx.Value(handedKey{}).([]handed)
		for _, one := range handed {
			inside = context.WithValue(inside, one.key, one.value)
		}
		if heard, _ := ctx.Value(hearsKey{}).(*hearing); heard != nil {
			inside = context.WithValue(inside, arrivalKey{}, &arrival{heard: heard})
		} else if held, belongs := ctx.Value(placeKey{}).(*place); belongs {
			// Its work may go on when that of the call has ended, and is a part of it.
			inside = context.WithValue(inside, arrivalKey{}, &arrival{held: held})
		}
		info, _ := connect.CallInfoForServerContext(ctx)
		return component.call(inside, info, spec.Procedure, stream)
	})
	return connect.NewClient(connectinprocess.New(entry), p.out("", p.bounds.hold))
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
	// Of OverHTTP1, OverHTTP2 and OverGRPC the one that the program has said.
	over       string
	mcp        string
	compressed bool
}

const (
	overHTTP1 = "OverHTTP1"
	overHTTP2 = "OverHTTP2"
	overGRPC  = "OverGRPC"
)

// OverHTTP1 calls the neighbour over HTTP/1.1: each call that is on its way has a connection of its own. It is so too when
// a program chooses nothing.
func OverHTTP1() Way { return goesOver(overHTTP1) }

// OverHTTP2 calls the neighbour over HTTP/2, at `http://…` too. Many calls share a connection, and there is another one as
// soon as there are more of them than the neighbour allows on it.
func OverHTTP2() Way { return goesOver(overHTTP2) }

// OverGRPC calls the neighbour over gRPC in place of Connect, and so as with [OverHTTP2].
func OverGRPC() Way { return goesOver(overGRPC) }

func goesOver(one string) Way {
	return func(to *way) error {
		if to.over != "" && to.over != one {
			return twoWays(to.over, one)
		}
		to.over = one
		return nil
	}
}

func twoWays(one, other string) error {
	return fmt.Errorf("%s and %s do not go together: take one of them away", one, other)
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
// mostly takes longer with it. Over MCP there is no such answer.
func CompressedAnswers() Way {
	return func(to *way) error {
		to.compressed = true
		return nil
	}
}

// At is the way to a component in the program at this address, such as `http://127.0.0.1:9001`: over Connect, or over MCP
// with [OverMCP], or over gRPC with [OverGRPC]. It is HTTP/1.1, or HTTP/2 with [OverHTTP2]. At `https://…` the system
// says whether the certificate of the neighbour is good. It asks nobody whether the neighbour is there: a call then ends
// with "unavailable". No answer is compressed but with [CompressedAnswers].
//
// It gives an error when it is no address that begins with `http://` or `https://`, when the system does not say which
// certificates are good, as in a container that holds nothing but the program, or when two ways do not go together: of
// [OverHTTP1], [OverHTTP2] and [OverGRPC] there is one, and [OverMCP] goes with neither [OverGRPC] nor
// [CompressedAnswers].
func (p *Program) At(address string, ways ...Way) (*connect.Client, error) {
	there, err := url.Parse(address)
	if err != nil || there.Scheme != "http" && there.Scheme != "https" || there.Hostname() == "" || there.User != nil || strings.ContainsAny(address, "?#") {
		return nil, noNeighbour(address)
	}
	if there.Scheme == "https" {
		if err := missCertificates(); err != nil {
			return nil, fmt.Errorf("no neighbour can be called at https://…, because this system does not say which certificates are good: %w (on Linux the package ca-certificates does it)", err)
		}
	}
	var to way
	for _, one := range ways {
		if err := one(&to); err != nil {
			return nil, err
		}
	}
	client := byHTTP1
	if to.over == overHTTP2 || to.over == overGRPC {
		client = byHTTP2
	}
	if to.mcp != "" {
		if to.over == overGRPC {
			return nil, twoWays("OverMCP", overGRPC)
		}
		if to.compressed {
			return nil, twoWays("OverMCP", "CompressedAnswers")
		}
		transport := connectmcp.NewTransport(client, strings.TrimSuffix(address, "/")+to.mcp, connectmcp.WithLargestAnswer(p.bounds.answerOverMCP()))
		return connect.NewClient(transport, p.out(address, p.bounds.hold)), nil
	}
	options := []connecthttp.Option{p.bounds.codecs(), p.bounds.largest()}
	if !to.compressed {
		// To ask for gzip is usual in connect-go, and most networks between two programs are faster.
		options = append(options, connecthttp.WithCompressors())
	}
	if to.over == overGRPC {
		options = append(options, connecthttp.WithGRPC())
	}
	transport := connecthttp.NewTransport(client, address, options...)
	return connect.NewClient(transport, p.out(address, nil)), nil
}

// missCertificates gives an error when the system has none that are good.
func missCertificates() error {
	known, err := x509.SystemCertPool()
	if err == nil && known.Equal(x509.NewCertPool()) {
		err = errors.New("it has no list of them")
	}
	return err
}

// noNeighbour leaves out what may be a secret: the error may stand in a log.
func noNeighbour(address string) error {
	if at := strings.LastIndex(address, "@"); at >= 0 {
		address = "…" + address[at:]
	}
	if end := strings.IndexAny(address, "?#"); end >= 0 {
		address = address[:end+1] + "…"
	}
	return fmt.Errorf("a neighbour is reached at http://… or https://…, and this is %q", address)
}

// These call the components of other programs, over HTTP/1.1, where each call has a connection of its own, and over
// HTTP/2, where many calls share one.
var (
	byHTTP1 = calling((*http.Protocols).SetHTTP1)
	byHTTP2 = calling((*http.Protocols).SetHTTP2, (*http.Protocols).SetUnencryptedHTTP2)
)

// calling gives a client for neighbours that speaks these versions. That of Go itself would ask a proxy that the
// environment names, go wherever an answer sends it, ask for answers that are compressed, and keep two connections for
// the next call. A connection of HTTP/2 has to show that it lives: the calls on it would wait for minutes in vain.
func calling(speaks ...func(*http.Protocols, bool)) *http.Client {
	var versions http.Protocols
	for _, version := range speaks {
		version(&versions, true)
	}
	var agreed tls.Config
	if !versions.HTTP1() {
		agreed.VerifyConnection = speaksHTTP2
	}
	return &http.Client{
		Transport: eachCopy{&http.Transport{
			MaxIdleConnsPerHost: math.MaxInt, IdleConnTimeout: 90 * time.Second, DisableCompression: true, Protocols: &versions,
			DialContext: reach, TLSHandshakeTimeout: 10 * time.Second, TLSClientConfig: &agreed,
			HTTP2: &http.HTTP2Config{SendPingTimeout: 15 * time.Second, PingTimeout: 10 * time.Second},
		}},
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}
}

// speaksHTTP2 refuses a neighbour that does not say so. Go would speak HTTP/1.1 with it.
func speaksHTTP2(agreed tls.ConnectionState) error {
	if agreed.NegotiatedProtocol != "h2" {
		return noWay("the neighbour does not speak HTTP/2")
	}
	return nil
}

// reach waits for 5 seconds until somebody answers at the address. Whoever calls waits for longer, and would else hear
// only that their time is over. Over a connection that is silent the system asks whether anybody is there: after 25 seconds
// without an answer it has broken, as one of HTTP/2 has. Of a stream nobody else would notice it.
func reach(ctx context.Context, network, address string) (net.Conn, error) {
	asks := net.KeepAliveConfig{Enable: true, Idle: 15 * time.Second, Interval: 5 * time.Second, Count: 2}
	connection, err := (&net.Dialer{Timeout: 5 * time.Second, KeepAliveConfig: asks}).DialContext(ctx, network, address)
	if err != nil && ctx.Err() == nil {
		// To connect-go the time of the dialer would be that of the call.
		err = noWay(err.Error())
	}
	return connection, err
}
