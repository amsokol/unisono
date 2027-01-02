package unisono

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"mime"
	"net/http"
	"os"
	"slices"
	"strconv"
	"strings"
	"time"

	"connectrpc.com/connect/v2"

	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// An arrival is a call that comes over the network. One through memory has none, nil, unless there is more to know of it.
type arrival struct {
	request *http.Request
	writer  http.ResponseWriter
	// body is nil when nothing comes after the head.
	body *body
	// came tells whether it has come to its method.
	came bool
	// held is the place of the message in which a tool of MCP is called, or of the call that asks a neighbour.
	held *place
	// heard is the subscription of this program that asks, through memory.
	heard *hearing
	// toTake is how long whoever calls may take to read the answer, and zero for a stream, of which each message has its
	// time.
	toTake time.Duration
}

type arrivalKey struct{}

func arrivalOf(ctx context.Context) *arrival {
	come, _ := ctx.Value(arrivalKey{}).(*arrival)
	return come
}

// newArrival takes a call that brings no more than so many bytes. With the writer that it gives nobody waits for the
// rest of a call that is answered before it has come.
func (p *Program) newArrival(writer http.ResponseWriter, request *http.Request, most int) (*arrival, *answered) {
	return newArrival(writer, request, most, p.bounds.atMost)
}

func newArrival(writer http.ResponseWriter, request *http.Request, most int, toTake time.Duration) (*arrival, *answered) {
	come := &arrival{request: request, writer: writer, toTake: toTake}
	if request.Body != nil && request.Body != http.NoBody {
		come.body = &body{ReadCloser: http.MaxBytesReader(writer, request.Body, int64(most))}
	}
	return come, &answered{ResponseWriter: writer, begins: come.answers}
}

// A body knows whether all of it has been read.
type body struct {
	io.ReadCloser

	isRead bool
}

func (b *body) Read(into []byte) (int, error) {
	read, err := b.ReadCloser.Read(into)
	b.isRead = b.isRead || errors.Is(err, io.EOF)
	return read, err
}

// leaves gives the place of a message back.
func (a *arrival) leaves() {
	a.held.leave()
	a.held = nil
}

func (a *arrival) hasCome() {
	if a != nil {
		a.came = true
	}
}

// heardHere is the subscription of this program that asks, or nil.
func (a *arrival) heardHere() *hearing {
	if a == nil {
		return nil
	}
	return a.heard
}

// until gives what still comes so much time: the context of a call ends no reading. When all of it has come, net/http
// forgets the time by itself. It cannot be told when the application has put a writer of its own in between that has no
// Unwrap.
func (a *arrival) until(end time.Time) (told bool) {
	return a != nil && a.body != nil && http.NewResponseController(a.writer).SetReadDeadline(end) == nil
}

// aMoment is what a reading has more than its call. net/http takes one that ends in its time for a caller who has gone, so
// the context has to end first.
const aMoment = 50 * time.Millisecond

// inTimeOf gives what still comes no more time than the call has.
func (a *arrival) inTimeOf(ctx context.Context) {
	if end, limited := ctx.Deadline(); limited {
		a.until(end.Add(aMoment))
	}
}

// answers is told when the answer begins. Whoever does not take it does not keep the connection for that.
func (a *arrival) answers() {
	if a.toTake > 0 {
		_ = http.NewResponseController(a.writer).SetWriteDeadline(time.Now().Add(a.toTake))
	}
	a.letGo()
}

// breaksOff ends the writing of an answer at once.
func (a *arrival) breaksOff() { _ = http.NewResponseController(a.writer).SetWriteDeadline(time.Now()) }

// letGo ends the connection of a call that is answered before it has come as a whole. By itself the server would read
// up to 256 KB of the rest first, however long that takes, to keep the connection. It is kept when the rest is there
// already.
func (a *arrival) letGo() {
	if a.body == nil || a.body.isRead || a.request.ProtoMajor != 1 {
		return
	}
	// Whoever waits for leave to send the rest has sent none of it, and to read it would give them leave.
	if a.until(time.Now()) && a.request.Header.Get("Expect") == "" {
		_, _ = io.Copy(io.Discard, a.body)
	}
	if !a.body.isRead {
		a.writer.Header().Set("Connection", "close")
	}
}

// place gives the call one. The tool of a message has that of the message, and a neighbour in the same program that of
// the call which needs it.
func (a *arrival) place(ctx context.Context, places *places) (*place, error) {
	switch {
	case a == nil || a.heard != nil:
		return places.beside(), nil
	case a.held != nil:
		return a.held.also(), nil
	default:
		return places.take(ctx)
	}
}

// whole reads a message of MCP.
func (a *arrival) whole(ctx context.Context) ([]byte, error) {
	if a.body == nil {
		return nil, nil
	}
	a.inTimeOf(ctx)
	message, err := io.ReadAll(a.body)
	tooLarge := (*http.MaxBytesError)(nil)
	switch {
	case err == nil:
		return message, nil
	case errors.As(err, &tooLarge):
		return nil, errLargeForMCP
	case errors.Is(err, os.ErrDeadlineExceeded):
		return nil, tooSlow(ctx)
	default:
		return nil, ended(context.Canceled)
	}
}

var errLargeForMCP = connect.NewError(connect.CodeResourceExhausted, "The message is too large for MCP.")

// tooSlow is for a call whose reading has ended in its time. Whoever follows the call looks at the context, so it waits
// for that one, if ever it should be the later one.
func tooSlow(ctx context.Context) *connect.Error {
	<-ctx.Done()
	return connect.NewError(connect.CodeDeadlineExceeded, "The call took too long to arrive.")
}

// inTime gives a call over HTTP the time that it may take: what whoever calls gives it, and no more than the program
// has it. How long they wait connect-go reads itself.
func (p *Program) inTime(request *http.Request) (context.Context, context.CancelFunc) {
	name, limit := timeHeader, p.bounds.usually
	if protocolOf(request.Header) != connect.ProtocolNameConnect {
		name = "Grpc-Timeout"
	}
	if request.Header.Get(name) != "" {
		limit = p.bounds.atMost
	}
	return context.WithTimeout(request.Context(), limit)
}

// arrives lets a call come to its method. The extensions follow it also when connect-go refuses it by itself, before
// any interceptor hears of it, such as one in a form that it does not know.
func (p *Program) arrives(path string, handler http.Handler) http.Handler {
	return http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		ctx, end := p.inTime(request)
		defer end()
		come, answer := p.newArrival(writer, request, p.bounds.onItsWay())
		// connect-go may read before any code of this package does.
		come.inTimeOf(ctx)
		if method := p.methods[path]; method != nil && method.streams {
			// Only its beginning has the time of a call: see pass.
			ctx, come.toTake = request.Context(), 0
			defer lasts(ctx)()
		}
		ctx = context.WithValue(ctx, arrivalKey{}, come)
		followers, said := newFollowers(ctx, path), broke()
		// Also when connect-go panics.
		defer func() {
			if come.came {
				return
			}
			call := &Call{
				Method: p.methods[path], Path: path, Protocol: protocolOf(request.Header),
				Header: headerOf(request.Header), ResponseHeader: &connect.Header{},
			}
			_ = orBroke(ctx, path, func() error { p.follow(ctx, call, followers); return nil })
			followers.ended(said)
		}()
		handler.ServeHTTP(answer, come.with(ctx))
		said = answer.err()
	})
}

// with is the request with what stands around its body, and in this context.
func (a *arrival) with(ctx context.Context) *http.Request {
	request := a.request.WithContext(ctx)
	if a.body != nil {
		request.Body = a.body
	}
	return request
}

// gate lets the extensions follow and see who comes over MCP, before anything is read or told. The message has its
// place before it is read as JSON, which takes a hundred times the memory.
func (p *Program) gate(open []*Method, agents http.Handler) http.Handler {
	return http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		ctx, end := p.inTimeOfMessage(request)
		defer end()
		come, answer := p.newArrival(writer, request, p.bounds.messageOverMCP)
		call := &Call{
			Open: open, Path: p.mcp, Verb: request.Method, Protocol: connectmcp.Protocol,
			Header: headerOf(request.Header), ResponseHeader: &connect.Header{},
		}
		followers := newFollowers(ctx, p.mcp)
		// When the SDK of MCP panics. Otherwise they have heard of the end by then.
		defer func() { followers.ended(broke()) }()
		inside, message := request.Context(), io.ReadCloser(http.NoBody)
		// The rest MCP refuses by the head alone.
		isMessage := request.Method == http.MethodPost && isJSON(request.Header)
		said := orBroke(ctx, p.mcp, func() error {
			known := p.follow(ctx, call, followers)
			// The call of a tool is a step inside of this one, and learns nothing else of it.
			if trace, has := TraceOf(known); has {
				inside = WithTrace(inside, trace)
			}
			known, err := p.enter(known, call)
			if err != nil {
				return goesOut(ctx, p.mcp, err)
			}
			if whyOver(ctx) != nil {
				err := tooLate(ctx)
				p.refused(known, p.extensions, call, err)
				return err
			}
			if !isMessage {
				return nil
			}
			text, err := come.whole(ctx)
			if err == nil && bytes.HasPrefix(bytes.TrimSpace(text), []byte("[")) {
				// So it was before the version 2025-06-18, and all of them would have one place.
				err = connect.NewError(connect.CodeInvalidArgument, "A message of MCP is one call, and no list of them.")
			}
			if err == nil {
				come.held, err = p.places.take(ctx)
			}
			if err != nil {
				p.refused(known, p.extensions, call, err)
				return err
			}
			message = io.NopCloser(bytes.NewReader(text))
			inside = context.WithValue(inside, arrivalKey{}, &arrival{held: come.held})
			inside = connectmcp.WithLargestMessage(inside, p.bounds.messageOverMCP)
			inside = connectmcp.WithVisible(inside, p.asks(known, come.held))
			if cap(p.agents) > 0 {
				inside = connectmcp.WithEventStreams(inside, &eventStreams{p, func() {
					come.leaves()
					followers.ended(nil)
				}})
			}
			return nil
		})
		defer come.leaves()
		for name, values := range call.ResponseHeader.All() {
			writer.Header()[http.CanonicalHeaderKey(name)] = values
		}
		if said != nil {
			to := http.ResponseWriter(answer)
			if errors.Is(said, errLargeForMCP) {
				to = insteadOf{answer, http.StatusTooManyRequests, http.StatusRequestEntityTooLarge}
			}
			// Nobody is there any more when it cannot be written.
			_ = protocols.Write(to, request, said)
			followers.ended(said)
			return
		}
		asked := withWhatIsLeft(ctx, request).WithContext(inside)
		asked.Body = message
		agents.ServeHTTP(answer, asked)
		switch {
		case answer.status == http.StatusMethodNotAllowed:
			// So MCP says that it sends nothing by itself, and every agent asks for that.
		case isMessage && request.Context().Err() != nil:
			said = over(ctx)
		default:
			said = answer.err()
		}
		followers.ended(said)
	})
}

// isJSON tells whether MCP would read it.
func isJSON(header http.Header) bool {
	form, _, err := mime.ParseMediaType(header.Get("Content-Type"))
	return err == nil && form == "application/json"
}

// asks lets the server of MCP ask what whoever has sent the message gets to see, in the place of the message.
func (p *Program) asks(known context.Context, held *place) func(context.Context, []string) ([]string, error) {
	return func(_ context.Context, methods []string) ([]string, error) {
		seen, said, _ := carryOut(known, known, func() {}, p.mcp, held.also(), nil, func() ([]string, *connect.Error) {
			return p.visible(known, methods)
		})
		if said != nil {
			return nil, said
		}
		return seen, nil
	}
}

// visible asks each extension which of these methods whoever has sent the message gets to see. It is told what the
// extensions have found out of them.
func (p *Program) visible(ctx context.Context, paths []string) ([]string, *connect.Error) {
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
const timeHeader, timeDigits, longestTime = "Connect-Timeout-Ms", 10, 9_999_999_999

func (p *Program) inTimeOfMessage(request *http.Request) (context.Context, context.CancelFunc) {
	said, limit := request.Header.Get(timeHeader), p.bounds.usually
	if milliseconds, err := strconv.ParseInt(said, 10, 64); err == nil && milliseconds >= 0 && len(said) <= timeDigits {
		limit = min(time.Duration(milliseconds)*time.Millisecond, p.bounds.atMost)
	}
	return context.WithTimeout(request.Context(), limit)
}

// withWhatIsLeft tells the tool how much of the time is left. The SDK of MCP would answer with nothing at all if
// the time of the whole message ended, and the tool says that it has taken too long.
func withWhatIsLeft(ctx context.Context, request *http.Request) *http.Request {
	until, _ := ctx.Deadline()
	changed := *request
	changed.Header = request.Header.Clone()
	changed.Header.Set(timeHeader, strconv.FormatInt(min(max(time.Until(until).Milliseconds(), 0), longestTime), 10))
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

	// begins hears that the answer begins, before anything of it is written.
	begins func()
	status int
	body   bytes.Buffer
	// It is longer than what is kept.
	isLong bool
}

// kept is how much of an answer is looked at: an error that is longer is known by its status alone.
const kept = 64 * 1024

func (a *answered) Unwrap() http.ResponseWriter { return a.ResponseWriter }

// Flush sends what there is of a stream. connect-go asks for it by this name.
func (a *answered) Flush() {
	a.begin(http.StatusOK)
	_ = http.NewResponseController(a.ResponseWriter).Flush()
}

func (a *answered) WriteHeader(status int) {
	a.begin(status)
	a.ResponseWriter.WriteHeader(status)
}

func (a *answered) begin(status int) {
	if a.status != 0 {
		return
	}
	a.status = status
	if a.begins != nil {
		a.begins()
	}
}

func (a *answered) Write(part []byte) (int, error) {
	a.begin(http.StatusOK)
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
