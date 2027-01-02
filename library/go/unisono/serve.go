package unisono

import (
	"context"
	"io"
	"log/slog"
	"net"
	"net/http"
	"reflect"
	"sync"
	"sync/atomic"
	"time"
)

// Serve answers with these routes, which [Program.Open] gives, until ctx ends: over HTTP/1.1 and HTTP/2, both without
// TLS, at one address. The calls that have begun may then finish, also those whose callers have hung up, for as long as
// [WithTimeToFinish] has it, and then the subscribers do all that was published: when the program answers at several
// addresses, the last one to end waits for them. They do not hear of the end of ctx. A program lets the system end it so:
//
//	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
//	defer stop()
//	// What it prepares takes the same ctx, and stops with it.
//	return program.Serve(ctx, listener, routes)
//
// How many connections there are is the work of a proxy, such as Envoy, and so is keeping off whoever is slow at an
// address of the application's own. A program that strangers can reach needs one beside it.
//
// It closes the listener. It gives an error when that can give no connections any more. That the program has too many
// files open is none: it takes the next connection when one is closed.
func (p *Program) Serve(ctx context.Context, listener net.Listener, routes http.Handler) error {
	protocols := &http.Protocols{}
	protocols.SetHTTP1(true)
	protocols.SetUnencryptedHTTP2(true)
	callers := &callers{Listener: listener}
	server := &http.Server{
		Handler: p.serves(routes, &callers.atWork), Protocols: protocols, ConnContext: withCaller,
		ReadHeaderTimeout: p.bounds.toRest, IdleTimeout: p.bounds.toRest,
		// Over HTTP/2 the program can ask whether anybody is there.
		HTTP2:    &http.HTTP2Config{SendPingTimeout: 30 * time.Second, WriteByteTimeout: p.bounds.atMost},
		ErrorLog: slog.NewLogLogger(slog.Default().Handler().WithAttrs([]slog.Attr{slog.String("part", "net/http")}), slog.LevelWarn),
	}
	line := slog.With("part", "unisono/serve")
	line.InfoContext(ctx, "the program answers", "address", listener.Addr().String())
	p.serving.Add(1)
	served, why := make(chan struct{}), error(nil)
	go func() {
		defer close(served)
		why = server.Serve(callers)
	}()
	var broken error
	select {
	case <-served:
		broken = why
	case <-ctx.Done():
		line.InfoContext(ctx, "the program stops")
	}
	finishing, end := context.WithTimeout(context.WithoutCancel(ctx), p.bounds.toFinish)
	defer end()
	callers.stop()
	shut := make(chan struct{})
	go func() {
		defer close(shut)
		// Whoever begins with HTTP/2 only now would not hear of the end if it were said once.
		for isLeft := true; isLeft && finishing.Err() == nil; {
			until, end := context.WithTimeout(finishing, 200*time.Millisecond)
			isLeft = server.Shutdown(until) != nil
			end()
		}
	}()
	noneLeft(finishing, &callers.atWork)
	// Until now what has come to this address may have published something.
	isLast := p.serving.Add(-1) == 0
	areDone := noneLeft(finishing, &p.places.calls)
	if !areDone {
		line.WarnContext(ctx, "calls did not finish in time")
	}
	// Calls that come to another address may publish on and on.
	if isLast {
		if err := p.Finish(finishing); err != nil && areDone {
			line.WarnContext(ctx, "the program did not finish in time", "why", err.Error())
		}
	}
	// Until then somebody listens here, for the other addresses may have published something.
	<-shut
	// What has not finished in time is broken off.
	callers.breakOff()
	_ = server.Close()
	// Only now the listener is closed for certain.
	<-served
	return broken
}

// noneLeft waits until none of these is at work any more, and tells whether it has come to that.
func noneLeft(ctx context.Context, atWork *atomic.Int64) bool {
	again := time.NewTicker(10 * time.Millisecond)
	defer again.Stop()
	for atWork.Load() > 0 {
		select {
		case <-again.C:
		case <-ctx.Done():
			return atWork.Load() == 0
		}
	}
	return true
}

// lasts takes a stream out of the calls that are waited for when the program stops: it ends after them.
func lasts(ctx context.Context) (ends func()) {
	one, is := ctx.Value(callerKey{}).(*caller)
	if !is {
		return func() {}
	}
	one.of.atWork.Add(-1)
	return func() { one.of.atWork.Add(1) }
}

// serves stands around all addresses of the program, its own and those of the application.
func (p *Program) serves(routes http.Handler, atWork *atomic.Int64) http.Handler {
	mux, isMux := routes.(*http.ServeMux)
	return http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		atWork.Add(1)
		defer atWork.Add(-1)
		if one, is := request.Context().Value(callerKey{}).(*caller); is && request.ProtoMajor == 2 {
			one.leavesFirst.Store(true)
		}
		defer func() {
			switch recover() {
			case nil:
				return
			case http.ErrAbortHandler:
			default:
				// net/http would write down what the panic says, which often quotes the value that the code stumbled over.
				logPanic(request.Context(), "method", request.Pattern)
			}
			// It ends the connection, and says nothing.
			panic(http.ErrAbortHandler)
		}()
		if !isMux {
			routes.ServeHTTP(writer, request)
			return
		}
		handler, pattern := mux.Handler(request)
		if pattern == "" && request.URL.Path == p.mcp {
			// It would refuse any verb but the two that are told to it: see handle.
			asked := *request
			asked.Method = http.MethodPost
			if agents, isOne := mux.Handler(&asked); isOne != "" {
				request.Pattern = isOne
				agents.ServeHTTP(writer, request)
				return
			}
		}
		if pattern == "" || reflect.TypeOf(handler) == redirects {
			// What the ServeMux refuses or sends elsewhere by itself nobody has to wait for.
			come, answer := p.newArrival(writer, request, light)
			writer, request = answer, come.with(request.Context())
		}
		routes.ServeHTTP(writer, request)
	})
}

// redirects is what sends a caller elsewhere, and reads nothing of what they say.
var redirects = reflect.TypeOf(http.RedirectHandler("/", http.StatusTemporaryRedirect))

// callers are those who have connected.
type callers struct {
	net.Listener

	// atWork counts the calls that are waited for when the program stops, those at the addresses of the application too.
	// net/http forgets one over HTTP/2 whose caller has hung up.
	atWork atomic.Int64

	mu     sync.Mutex
	silent map[*caller]struct{}
	// stops is so when the program is told to stop, and isOver when what is left is broken off.
	stops  bool
	isOver atomic.Bool
}

func (c *callers) Accept() (net.Conn, error) {
	connection, err := c.Listener.Accept()
	if err != nil {
		return nil, err
	}
	one := &caller{Conn: connection, of: c}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.stops {
		_ = connection.Close()
		return one, nil
	}
	if c.silent == nil {
		c.silent = map[*caller]struct{}{}
	}
	c.silent[one] = struct{}{}
	return one, nil
}

// stop lets those go who have said nothing yet. net/http would wait for each of them for five seconds, as if a call were
// on its way, and would not answer it any more.
func (c *callers) stop() {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.stops = true
	for one := range c.silent {
		_ = one.Close()
	}
}

// breakOff waits for nobody any more.
func (c *callers) breakOff() { c.isOver.Store(true) }

type caller struct {
	net.Conn

	of    *callers
	spoke atomic.Bool
	// leavesFirst is so when they have called over HTTP/2: there they hear that the program wants no more of them.
	leavesFirst atomic.Bool
}

type callerKey struct{}

func withCaller(ctx context.Context, connection net.Conn) context.Context {
	return context.WithValue(ctx, callerKey{}, connection)
}

func (c *caller) Read(into []byte) (int, error) {
	read, err := c.Conn.Read(into)
	if (read > 0 || err != nil) && !c.spoke.Swap(true) {
		c.of.mu.Lock()
		delete(c.of.silent, c)
		c.of.mu.Unlock()
	}
	return read, err
}

// ReadFrom lets the system send a file by itself, when it can.
func (c *caller) ReadFrom(file io.Reader) (int64, error) { return io.Copy(c.Conn, file) }

// toLeave is how long a caller over HTTP/2 has to take what is still on its way when the program stops, after the second
// that net/http gives them by itself.
const toLeave = 4 * time.Second

// Close lets them close the connection first. While they still say how far they have read, the system would throw away
// what they have not.
func (c *caller) Close() error {
	if c.leavesFirst.Load() && !c.of.isOver.Load() {
		_ = c.CloseWrite()
		_ = c.SetReadDeadline(time.Now().Add(toLeave))
		_, _ = io.Copy(io.Discard, c.Conn)
	}
	return c.Conn.Close()
}

// CloseWrite lets net/http say the last word before it closes the connection.
func (c *caller) CloseWrite() error {
	if closes, can := c.Conn.(interface{ CloseWrite() error }); can {
		return closes.CloseWrite()
	}
	return nil
}
