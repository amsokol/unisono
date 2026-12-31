package unisono

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"connectrpc.com/connect/v2"

	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// cameKey is where a call over the network keeps whether it has come to its method. One through memory comes
// always.
type cameKey struct{}

func hasCome(ctx context.Context) {
	if came, has := ctx.Value(cameKey{}).(*atomic.Bool); has {
		came.Store(true)
	}
}

// followed lets the extensions follow a call also when connect-go refuses it by itself, before any interceptor
// hears of it, such as one in a form that it does not know.
func (p *Program) followed(path string, handler http.Handler) http.Handler {
	if len(p.extensions) == 0 {
		return handler
	}
	return http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		came := &atomic.Bool{}
		ctx, answer := context.WithValue(request.Context(), cameKey{}, came), &answered{ResponseWriter: writer}
		followers, said := newFollowers(ctx, path), broke()
		// Also when connect-go panics.
		defer func() {
			if came.Load() {
				return
			}
			call := &Call{
				Method: p.methods[path], Path: path, Protocol: protocolOf(request.Header),
				Header: headerOf(request.Header), ResponseHeader: &connect.Header{},
			}
			_ = orBroke(ctx, path, func() error { p.follow(ctx, call, followers); return nil })
			followers.ended(said)
		}()
		handler.ServeHTTP(answer, request.WithContext(ctx))
		said = answer.err()
	})
}

// gate lets the extensions follow and see who comes over MCP, before anything is read or told.
func (p *Program) gate(open []*Method, agents http.Handler) http.Handler {
	if len(p.extensions) == 0 {
		return agents
	}
	return http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		ctx, end := withTime(request)
		defer end()
		call := &Call{
			Open: open, Path: p.mcp, Verb: request.Method, Protocol: "mcp",
			Header: headerOf(request.Header), ResponseHeader: &connect.Header{},
		}
		followers := newFollowers(ctx, p.mcp)
		// When the SDK of MCP panics. Otherwise they have heard of the end by then.
		defer func() { followers.ended(broke()) }()
		inside := request.Context()
		said := orBroke(ctx, p.mcp, func() error {
			known := p.follow(ctx, call, followers)
			// The call of a tool is a step inside of this one, and learns nothing else of it.
			if trace, has := TraceOf(known); has {
				inside = withTrace(inside, trace)
			}
			known, err := p.enter(known, call)
			if err != nil {
				return goesOut(ctx, p.mcp, err)
			}
			inside = connectmcp.WithVisible(inside, func(_ context.Context, methods []string) ([]string, error) {
				return p.visible(known, methods)
			})
			if ctx.Err() != nil {
				return ended(ctx.Err())
			}
			return nil
		})
		for name, values := range call.ResponseHeader.All() {
			writer.Header()[http.CanonicalHeaderKey(name)] = values
		}
		if said != nil {
			// Nobody is there any more when it cannot be written.
			_ = protocols.Write(writer, request, said)
			followers.ended(said)
			return
		}
		answer := &answered{ResponseWriter: writer}
		agents.ServeHTTP(answer, withWhatIsLeft(ctx, request).WithContext(inside))
		switch {
		case request.Context().Err() != nil:
			said = ended(ctx.Err())
		case answer.status != http.StatusMethodNotAllowed:
			said = answer.err()
		default:
			// So MCP says that it sends nothing by itself, and every agent asks for that.
		}
		followers.ended(said)
	})
}

// visible asks each extension which of these methods whoever has sent the message gets to see. It is told what the
// extensions have found out of them.
func (p *Program) visible(ctx context.Context, paths []string) ([]string, error) {
	seen := make([]*Method, 0, len(paths))
	for _, path := range paths {
		seen = append(seen, p.methods[path])
	}
	if said := orBroke(ctx, p.mcp, func() error {
		for _, extension := range p.extensions {
			shown, err := extension.VisibleInMCP(ctx, slices.Clone(seen))
			if err != nil {
				return goesOut(ctx, p.mcp, err)
			}
			// What one has left out no other brings back.
			seen = slices.DeleteFunc(seen, func(method *Method) bool {
				return !slices.ContainsFunc(shown, func(shown *Method) bool { return shown.Path == method.Path })
			})
		}
		return nil
	}); said != nil {
		return nil, said
	}
	paths = make([]string, 0, len(seen))
	for _, method := range seen {
		paths = append(paths, method.Path)
	}
	return paths, nil
}

// timeHeader is the one by which whoever calls over Connect says how many milliseconds they wait. MCP has no
// word for it, so it takes the same. Connect knows no number of more than ten digits.
const timeHeader, timeDigits = "Connect-Timeout-Ms", 10

func withTime(request *http.Request) (context.Context, context.CancelFunc) {
	said := request.Header.Get(timeHeader)
	milliseconds, err := strconv.ParseInt(said, 10, 64)
	if err != nil || milliseconds < 0 || len(said) > timeDigits {
		return context.WithCancel(request.Context())
	}
	return context.WithTimeout(request.Context(), time.Duration(milliseconds)*time.Millisecond)
}

// withWhatIsLeft tells the tool how much of the time is left. The SDK of MCP would answer with nothing at all if
// the time of the whole message ended, and the tool says that it has taken too long.
func withWhatIsLeft(ctx context.Context, request *http.Request) *http.Request {
	until, limited := ctx.Deadline()
	if !limited {
		return request
	}
	changed := *request
	changed.Header = request.Header.Clone()
	changed.Header.Set(timeHeader, strconv.FormatInt(max(time.Until(until).Milliseconds(), 0), 10))
	return &changed
}

func headerOf(sent http.Header) *connect.Header {
	header := &connect.Header{}
	for name, values := range sent {
		header.SetValues(name, values)
	}
	return header
}

func protocolOf(header http.Header) string {
	switch form := header.Get("Content-Type"); {
	case strings.HasPrefix(form, "application/grpc-web"):
		return connect.ProtocolNameGRPCWeb
	case strings.HasPrefix(form, "application/grpc"):
		return connect.ProtocolNameGRPC
	default:
		return connect.ProtocolNameConnect
	}
}

// answered keeps what an answer says of an error.
type answered struct {
	http.ResponseWriter

	status int
	body   bytes.Buffer
	// It is longer than what is kept.
	isLong bool
}

// kept is how much of an answer is looked at: an error that is longer is known by its status alone.
const kept = 64 * 1024

func (a *answered) Unwrap() http.ResponseWriter { return a.ResponseWriter }

func (a *answered) WriteHeader(status int) {
	if a.status == 0 {
		a.status = status
	}
	a.ResponseWriter.WriteHeader(status)
}

func (a *answered) Write(part []byte) (int, error) {
	if a.status == 0 {
		a.status = http.StatusOK
	}
	if a.status != http.StatusOK {
		// With a part left out it could be read all the same, and say something else.
		if a.isLong = a.isLong || a.body.Len()+len(part) > kept; !a.isLong {
			a.body.Write(part)
		}
	}
	return a.ResponseWriter.Write(part)
}

// err is the error that stands in the answer.
func (a *answered) err() *connect.Error {
	for _, name := range []string{"Grpc-Status", http.TrailerPrefix + "Grpc-Status"} {
		if code, err := strconv.ParseUint(a.Header().Get(name), 10, 32); err == nil {
			if code == 0 {
				return nil
			}
			return connect.NewError(connect.Code(code), "")
		}
	}
	if a.status < http.StatusBadRequest {
		return nil
	}
	var said struct {
		Code    connect.Code `json:"code"`
		Message string       `json:"message"`
	}
	if err := json.Unmarshal(a.body.Bytes(), &said); err == nil && said.Code != 0 {
		return connect.NewError(said.Code, said.Message)
	}
	code := connect.CodeInternal
	switch {
	case a.status == http.StatusForbidden:
		code = connect.CodePermissionDenied
	case a.status < http.StatusInternalServerError:
		code = connect.CodeInvalidArgument
	}
	return connect.NewError(code, "")
}
