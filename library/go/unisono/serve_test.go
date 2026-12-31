package unisono_test

import (
	"bufio"
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"slices"
	"strings"
	"sync"
	"testing"
	"testing/synctest"
	"time"

	"connectrpc.com/connect/v2"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// How a program answers, until it is told to stop. The network is one in memory, so that the time is that of the test:
// it goes on by itself when everybody waits.

// aNetwork is a listener to which the test connects.
type aNetwork struct {
	come   chan net.Conn
	closed chan struct{}
}

func newNetwork() *aNetwork { return &aNetwork{make(chan net.Conn), make(chan struct{})} }

func (n *aNetwork) Accept() (net.Conn, error) {
	select {
	case one := <-n.come:
		if one == nil {
			return nil, noFileLeft{}
		}
		return one, nil
	case <-n.closed:
		return nil, net.ErrClosed
	}
}

func (n *aNetwork) Close() error {
	select {
	case <-n.closed:
		return net.ErrClosed
	default:
		close(n.closed)
		return nil
	}
}

// noFileLeft is what a listener says while the program has too many files open.
type noFileLeft struct{}

func (noFileLeft) Error() string   { return "too many open files" }
func (noFileLeft) Timeout() bool   { return false }
func (noFileLeft) Temporary() bool { return true }

func (*aNetwork) Addr() net.Addr { return &net.TCPAddr{IP: net.IPv4(192, 0, 2, 1), Port: 9000} }

// connect gives a connection, and an error when nobody listens any more.
func (n *aNetwork) connect(context.Context, string, string) (net.Conn, error) {
	here, there := net.Pipe()
	select {
	case n.come <- there:
		return here, nil
	case <-n.closed:
		return nil, net.ErrClosed
	}
}

// comes connects, and says this.
func (n *aNetwork) comes(t *testing.T, says string) net.Conn {
	t.Helper()
	call, err := n.connect(t.Context(), "", "")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = call.Close() })
	if _, err := io.WriteString(call, says); err != nil {
		t.Fatal(err)
	}
	return call
}

// client calls over it, with a connection for each call or with one for all.
func (n *aNetwork) client(t *testing.T, protocols *http.Protocols) *http.Client {
	t.Helper()
	transport := &http.Transport{DialContext: n.connect, Protocols: protocols}
	t.Cleanup(transport.CloseIdleConnections)
	return &http.Client{Transport: transport}
}

func onlyHTTP2() *http.Protocols {
	protocols := &http.Protocols{}
	protocols.SetUnencryptedHTTP2(true)
	return protocols
}

// serving is a program that answers. stop tells it to end, and ends gets how it has.
type serving struct {
	*aNetwork

	stop context.CancelFunc
	ends chan error
}

func served(t *testing.T, program *unisono.Program, routes http.Handler) serving {
	t.Helper()
	ctx, stop := context.WithCancel(t.Context())
	one := serving{newNetwork(), stop, make(chan error, 1)}
	hasEnded := make(chan struct{})
	go func() {
		defer close(hasEnded)
		one.ends <- program.Serve(ctx, one.aNetwork, routes)
	}()
	t.Cleanup(func() { stop(); <-hasEnded })
	return one
}

// endsAfter tells the program to stop, and holds it to the time.
func (s serving) endsAfter(t *testing.T, what string, expected time.Duration) {
	t.Helper()
	begun := time.Now()
	s.stop()
	if err := <-s.ends; err != nil {
		t.Errorf("%s: %v", what, err)
	}
	if took := time.Since(begun); took < expected || took > expected+time.Second {
		t.Errorf("%s: it ends after %s, and %s is expected", what, took, expected)
	}
}

func asksFor(path, id string) string {
	text := `{"id":"` + id + `"}`
	return fmt.Sprintf("POST %s HTTP/1.1\r\nHost: library.test\r\nContent-Type: %s\r\nContent-Length: %d\r\n\r\n%s", path, inJSON, len(text), text)
}

// slowRoutes puts the slow logic into a program with these options.
func slowRoutes(t *testing.T, options ...unisono.Option) (slow, *unisono.Program, *http.ServeMux) {
	t.Helper()
	logic, program := newSlow(), library(t, options...)
	routes, err := program.Open(component(t, program, logic.component))
	if err != nil {
		t.Fatal(err)
	}
	return logic, program, routes
}

// hears reads one answer from a connection that stays, and what has become of it when it does not come. Nothing in the
// network keeps an answer that nobody reads.
func hears(call net.Conn) <-chan string {
	heard := make(chan string, 1)
	go func() {
		answer, err := http.ReadResponse(bufio.NewReader(call), nil)
		if err != nil {
			heard <- err.Error()
			return
		}
		said, err := io.ReadAll(answer.Body)
		_ = answer.Body.Close()
		if err != nil {
			said = append(said, err.Error()...)
		}
		heard <- answer.Status + " " + string(said)
	}()
	return heard
}

// isLetGo tells whether the other side has closed the connection.
func isLetGo(call net.Conn) bool {
	_ = call.SetReadDeadline(time.Now().Add(time.Second))
	_, err := io.Copy(io.Discard, call)
	return !errors.Is(err, context.DeadlineExceeded) && !isLate(err)
}

func isLate(err error) bool {
	late := net.Error(nil)
	return errors.As(err, &late) && late.Timeout()
}

func TestACallThatHasBegunIsFinishedBeforeTheProgramEnds(t *testing.T) {
	t.Parallel()
	for _, hasGone := range []bool{false, true} {
		synctest.Test(t, func(t *testing.T) {
			logic, program, routes := slowRoutes(t)
			one := served(t, program, routes)
			call := one.comes(t, asksFor(takeCopy, "a-while"))
			work, heard := <-logic.begun, hears(call)
			if hasGone {
				_ = call.Close()
			}
			// It does not hear that the program stops.
			one.endsAfter(t, "a change", 200*time.Millisecond)
			if err := <-work.ended; err != nil {
				t.Errorf("%t: %v", hasGone, err)
			}
			if said := <-heard; strings.HasPrefix(said, "200 ") == hasGone {
				t.Errorf("%t: %s", hasGone, said)
			}
		})
	}
}

// The method that asks only reads, so it is over long before the change: its caller has hung up.
func TestTheProgramWaitsForAChangeOfANeighbour(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		logic, program := newSlow(), library(t)
		neighbour := program.Nearby(component(t, program, logic.component))
		routes, err := program.Open(component(t, program, changesInAReadOf{there: neighbour}.component))
		if err != nil {
			t.Fatal(err)
		}
		one := served(t, program, routes)
		call := one.comes(t, asksFor(getBook, "a-while"))
		work := <-logic.begun
		_ = call.Close()
		one.endsAfter(t, "a change of a neighbour", 200*time.Millisecond)
		if err := <-work.ended; err != nil {
			t.Error(err)
		}
	})
}

// It counts the lines of the log, and gives others some to count: it runs beside no other test.
func TestTheProgramEndsThoughWorkDoesNot(t *testing.T) {
	for _, one := range []struct {
		options []unisono.Option
		after   time.Duration
	}{
		{nil, 20 * time.Second},
		{[]unisono.Option{unisono.WithTimeToFinish(0)}, 0},
		{[]unisono.Option{unisono.WithTimeToFinish(5 * time.Second)}, 5 * time.Second},
		{[]unisono.Option{unisono.WithTimeToFinish(200 * time.Second)}, 200 * time.Second},
	} {
		synctest.Test(t, func(t *testing.T) {
			logic, program, routes := slowRoutes(t, one.options...)
			defer close(logic.goes)
			routes.HandleFunc("POST /deaf", func(http.ResponseWriter, *http.Request) { <-logic.goes })
			running := served(t, program, routes)
			_ = running.comes(t, asksFor(takeCopy, "deaf"))
			<-logic.begun
			breaksOff := hears(running.comes(t, asksFor("/deaf", "")))
			before := notInTime(t)
			running.endsAfter(t, one.after.String(), one.after)
			if said := <-breaksOff; said != io.ErrUnexpectedEOF.Error() {
				t.Errorf("%s: whoever waits still hears %s", one.after, said)
			}
			if more := notInTime(t) - before; more != 1 {
				t.Errorf("%s: the log has %d lines of it", one.after, more)
			}
		})
	}
}

// Whoever only stays connected is no call, however short the time is, and neither is whoever does not take their answer.
func TestTheLogSaysThatCallsDidNotFinishOnlyWhenThereWereSome(t *testing.T) {
	for _, path := range []string{"/here", "/much"} {
		synctest.Test(t, func(t *testing.T) {
			_, program, routes := slowRoutes(t, unisono.WithTimeToFinish(50*time.Millisecond))
			routes.HandleFunc("POST /here", func(http.ResponseWriter, *http.Request) {})
			routes.HandleFunc("POST /much", func(writer http.ResponseWriter, _ *http.Request) {
				_, _ = io.WriteString(writer, strings.Repeat("x", 1<<20))
			})
			one := served(t, program, routes)
			call := one.comes(t, asksFor(path, ""))
			if _, err := io.ReadFull(call, make([]byte, 10)); err != nil {
				t.Fatal(err)
			}
			before := notInTime(t)
			one.endsAfter(t, path, 0)
			if more := notInTime(t) - before; more != 0 {
				t.Errorf("%s: the log has %d lines of it", path, more)
			}
		})
	}
}

func notInTime(t *testing.T) int {
	t.Helper()
	return len(logged.lines(t, map[string]string{"level": "WARN", "part": "unisono/serve", "msg": "calls did not finish in time"}))
}

// changesInAReadOf reads by letting its neighbour change something.
type changesInAReadOf struct {
	booksv1.UnimplementedBooksServiceHandler

	there *connect.Client
}

func (c changesInAReadOf) component(server *connect.Server) {
	booksv1.RegisterBooksServiceHandler(server, c)
}

func (c changesInAReadOf) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	taken, err := booksv1.NewCopiesServiceClient(c.there).TakeCopy(ctx, wantedCopy(request.GetId()))
	return booksv1.GetBookResponse_builder{Book: taken.GetBook()}.Build(), err
}

// The kinds of frames of HTTP/2 that the tests look for.
const (
	frameData     = 0
	frameHeaders  = 1
	frameSettings = 4
	framePing     = 6
	frameGoAway   = 7
	frameWindow   = 8
	flagEnd       = 1
	flagHeaders   = 4
)

func frame(kind, flags byte, stream uint32, says string) string {
	head := binary.BigEndian.AppendUint32(nil, uint32(len(says))<<8|uint32(kind))
	return string(binary.BigEndian.AppendUint32(append(head, flags), stream)) + says
}

// greeted is how a caller begins over HTTP/2.
var greeted = "PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n" + frame(frameSettings, 0, 0, "")

// newerCall is a call over HTTP/2, the first of its connection.
func newerCall(path, id string) string {
	text := func(name, value string) string { return name + string(rune(len(value))) + value }
	// The numbers are those of HPACK: POST, http, the path, the host, and the form.
	head := "\x83\x86" + text("\x04", path) + text("\x01", "library.test") + text("\x0f\x10", inJSON)
	return greeted + frame(frameHeaders, flagHeaders, 1, head) + frame(frameData, flagEnd, 1, `{"id":"`+id+`"}`)
}

// frames reads what comes over HTTP/2 until the connection ends, and closes the list then. When it is polite it answers
// whether it is still there.
func frames(call net.Conn, isPolite bool) <-chan byte {
	kinds := make(chan byte, 100)
	go func() {
		defer close(kinds)
		for head := make([]byte, 9); ; {
			if _, err := io.ReadFull(call, head); err != nil {
				return
			}
			says := make([]byte, binary.BigEndian.Uint32(head)>>8)
			if _, err := io.ReadFull(call, says); err != nil {
				return
			}
			kinds <- head[3]
			if isPolite && head[3] == framePing && head[4] == 0 {
				_, _ = io.WriteString(call, frame(framePing, 1, 0, string(says)))
			}
		}
	}()
	return kinds
}

// Over HTTP/2 whoever has called closes the connection, or they could lose what is still on its way.
func TestAStopLosesNoAnswer(t *testing.T) {
	t.Parallel()
	for _, has := range []struct {
		closes   bool
		toFinish time.Duration
		expected time.Duration
	}{{true, 20 * time.Second, 700 * time.Millisecond}, {false, 20 * time.Second, 5 * time.Second}, {false, 2 * time.Second, 1800 * time.Millisecond}} {
		synctest.Test(t, func(t *testing.T) {
			logic, program, routes := slowRoutes(t, unisono.WithTimeToFinish(has.toFinish))
			one := served(t, program, routes)
			// Nobody says anything there, so nothing can be lost.
			_ = one.comes(t, "")
			_ = hears(one.comes(t, asksFor(getBook, "a-book")))
			call, err := one.connect(t.Context(), "", "")
			if err != nil {
				t.Fatal(err)
			}
			defer func() { _ = call.Close() }()
			come := frames(call, true)
			if _, err := io.WriteString(call, newerCall(getBook, "a-while")); err != nil {
				t.Fatal(err)
			}
			<-logic.begun
			<-logic.begun
			one.stop()
			var kinds []byte
			for !slices.Contains(kinds, frameGoAway) || !slices.Contains(kinds, frameData) {
				kind, more := <-come
				if !more {
					t.Fatalf("the connection ends after %v", kinds)
				}
				kinds = append(kinds, kind)
			}
			answered := time.Now()
			time.Sleep(700 * time.Millisecond)
			if _, err := io.WriteString(call, frame(frameWindow, 0, 0, "\x00\x00\x00\x01")); err != nil {
				t.Errorf("nobody reads any more: %v", err)
			}
			if has.closes {
				_ = call.Close()
			}
			if err := <-one.ends; err != nil {
				t.Error(err)
			}
			if took := time.Since(answered); took < has.expected-10*time.Millisecond || took > has.expected+600*time.Millisecond {
				t.Errorf("%+v: it ends %s after the answer", has, took)
			}
		})
	}
}

// Whoever has only connected has nothing to finish.
func TestNobodyWhoSaysNothingHoldsUpTheEnd(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		logic, program, routes := slowRoutes(t)
		one := served(t, program, routes)
		_ = one.comes(t, "")
		between := one.comes(t, asksFor(getBook, "a-book"))
		<-logic.begun
		<-hears(between)
		begun := time.Now()
		one.stop()
		if err := <-one.ends; err != nil {
			t.Error(err)
		}
		if took := time.Since(begun); took > 50*time.Millisecond {
			t.Errorf("it ends after %s", took)
		}
	})
}

// lastMoment is a network to which one more connects while it is closed.
type lastMoment struct {
	*aNetwork

	last net.Conn
}

func (l lastMoment) Close() error {
	select {
	case l.come <- l.last:
	case <-l.closed:
	}
	return l.aNetwork.Close()
}

func TestNobodyWhoComesAtTheLastMomentHoldsUpTheEnd(t *testing.T) {
	t.Parallel()
	for name, comes := range map[string]func(*testing.T, *aNetwork, context.CancelFunc) net.Listener{
		"says nothing": func(t *testing.T, network *aNetwork, stop context.CancelFunc) net.Listener {
			t.Helper()
			here, there := net.Pipe()
			t.Cleanup(func() { _ = here.Close() })
			time.AfterFunc(time.Second, stop)
			return lastMoment{network, there}
		},
		// It hears by GOAWAY that it is to leave, and does.
		"greets": func(t *testing.T, network *aNetwork, stop context.CancelFunc) net.Listener {
			t.Helper()
			go func() {
				call := network.comes(t, greeted[:10])
				time.Sleep(time.Second)
				stop()
				time.Sleep(10 * time.Millisecond)
				come := frames(call, true)
				_, _ = io.WriteString(call, greeted[10:])
				for kind := range come {
					if kind == frameGoAway {
						_ = call.Close()
					}
				}
			}()
			return network
		},
	} {
		synctest.Test(t, func(t *testing.T) {
			_, program, routes := slowRoutes(t)
			ctx, stop := context.WithCancel(t.Context())
			begun := time.Now()
			if err := program.Serve(ctx, comes(t, newNetwork(), stop), routes); err != nil {
				t.Error(err)
			}
			if took := time.Since(begun) - time.Second; took > time.Second {
				t.Errorf("%s: it ends after %s", name, took)
			}
		})
	}
}

// Whoever starts the program anew at the same address would hear that it is taken.
func TestTheAddressIsFreeWhenTheProgramHasEnded(t *testing.T) {
	t.Parallel()
	_, program, routes := slowRoutes(t)
	ctx, stop := context.WithCancel(t.Context())
	stop()
	for range 100 {
		network := newNetwork()
		if err := program.Serve(ctx, network, routes); err != nil {
			t.Fatal(err)
		}
		select {
		case <-network.closed:
		default:
			t.Fatal("the listener is still open")
		}
	}
}

// net/http waits for no one over HTTP/2 whose caller has gone.
func TestTheProgramWaitsForWorkOfTheApplicationWhoseCallerHasHungUp(t *testing.T) {
	t.Parallel()
	for _, protocol := range []string{"HTTP/1.1", "HTTP/2"} {
		synctest.Test(t, func(t *testing.T) {
			_, program, routes := slowRoutes(t)
			begun, isDone := make(chan struct{}), false
			routes.HandleFunc("POST /works", func(http.ResponseWriter, *http.Request) {
				close(begun)
				time.Sleep(5 * time.Second)
				isDone = true
			})
			one := served(t, program, routes)
			says := asksFor("/works", "")
			if protocol == "HTTP/2" {
				says = newerCall("/works", "")
			}
			call, err := one.connect(t.Context(), "", "")
			if err != nil {
				t.Fatal(err)
			}
			_ = frames(call, true)
			if _, err := io.WriteString(call, says); err != nil {
				t.Fatal(err)
			}
			<-begun
			_ = call.Close()
			synctest.Wait()
			one.endsAfter(t, protocol, 5*time.Second)
			if !isDone {
				t.Errorf("%s: the work is not done", protocol)
			}
		})
	}
}

// A goroutine that the program has begun by itself calls for no other call.
func TestTheProgramWaitsForACallOfItsOwn(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		logic, program := newSlow(), library(t)
		neighbour := component(t, program, logic.component)
		routes, err := program.Open(neighbour)
		if err != nil {
			t.Fatal(err)
		}
		one := served(t, program, routes)
		said := make(chan error, 1)
		go func() {
			_, err := booksv1.NewCopiesServiceClient(program.Nearby(neighbour)).TakeCopy(t.Context(), wantedCopy("a-while"))
			said <- err
		}()
		<-logic.begun
		one.endsAfter(t, "a call of its own", 200*time.Millisecond)
		if err := <-said; err != nil {
			t.Error(err)
		}
	})
}

// slowlyRead is a connection that brings a megabyte in a second. What a busy machine has slept too long it makes up for:
// otherwise it would be slower than the program waits.
type slowlyRead struct {
	net.Conn

	begun time.Time
	read  int
}

func (s *slowlyRead) Read(into []byte) (int, error) {
	read, err := s.Conn.Read(into)
	s.read += read
	time.Sleep(time.Until(s.begun.Add(time.Duration(s.read) * time.Second / (1 << 20))))
	return read, err
}

// The system throws away what is on its way when the program closes a connection on which its caller still says how far
// they have read. A network in memory does not, so this one is real.
func TestAStopDoesNotCutOffWhoeverReadsSlowly(t *testing.T) {
	t.Parallel()
	const much = 2 << 20
	for name, protocols := range map[string]*http.Protocols{"HTTP/1.1": nil, "HTTP/2": onlyHTTP2()} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			_, program, routes := slowRoutes(t)
			routes.HandleFunc("GET /much", func(writer http.ResponseWriter, _ *http.Request) {
				_, _ = io.WriteString(writer, strings.Repeat("x", much))
			})
			listener, err := (&net.ListenConfig{}).Listen(t.Context(), "tcp", "127.0.0.1:0")
			if err != nil {
				t.Fatal(err)
			}
			ctx, stop := context.WithCancel(t.Context())
			defer stop()
			ends := make(chan error, 1)
			go func() { ends <- program.Serve(ctx, listener, routes) }()
			transport := &http.Transport{Protocols: protocols, DialContext: func(ctx context.Context, network, address string) (net.Conn, error) {
				call, err := (&net.Dialer{}).DialContext(ctx, network, address)
				return &slowlyRead{Conn: call, begun: time.Now()}, err
			}}
			defer transport.CloseIdleConnections()
			answer, err := (&http.Client{Transport: transport}).Get("http://" + listener.Addr().String() + "/much")
			if err != nil {
				t.Fatal(err)
			}
			defer func() { _ = answer.Body.Close() }()
			stop()
			if read, err := io.Copy(io.Discard, answer.Body); err != nil || read != much {
				t.Errorf("%d of %d bytes, %v", read, much, err)
			}
			if err := soon(t, "the end of the program", ends); err != nil {
				t.Error(err)
			}
		})
	}
}

// takesFiles is a connection to which the system can send a file by itself, past the program.
type takesFiles struct {
	net.Conn

	taken chan struct{}
}

func (f takesFiles) ReadFrom(file io.Reader) (int64, error) {
	close(f.taken)
	return io.Copy(f.Conn, file)
}

func TestTheSystemSendsAFileByItself(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		_, program, routes := slowRoutes(t)
		routes.HandleFunc("POST /file", func(writer http.ResponseWriter, request *http.Request) {
			http.ServeContent(writer, request, "", time.Time{}, strings.NewReader(strings.Repeat("x", 10000)))
		})
		one := served(t, program, routes)
		here, there := net.Pipe()
		taken := make(chan struct{})
		one.come <- takesFiles{there, taken}
		go func() { _, _ = io.WriteString(here, asksFor("/file", "")) }()
		if said := <-hears(here); len(said) != len("200 OK ")+10000 {
			t.Error(said)
		}
		select {
		case <-taken:
		default:
			t.Error("the program copies it")
		}
		_ = here.Close()
	})
}

// stays calls over a connection again, and tells whether it is still there.
func (s serving) stays(t *testing.T, call net.Conn, logic slow) bool {
	t.Helper()
	if _, err := io.WriteString(call, asksFor(getBook, "a-book")); err != nil {
		return false
	}
	<-logic.begun
	return strings.HasPrefix(<-hears(call), "200 ")
}

func TestAConnectionWithoutACallIsLetGo(t *testing.T) {
	t.Parallel()
	for _, one := range []struct {
		options []unisono.Option
		rests   time.Duration
	}{
		{nil, 100 * time.Second},
		{[]unisono.Option{unisono.WithTimeToRest(10 * time.Second)}, 10 * time.Second},
		{[]unisono.Option{unisono.WithTimeToRest(time.Hour)}, time.Hour},
	} {
		synctest.Test(t, func(t *testing.T) {
			logic, program, routes := slowRoutes(t, one.options...)
			running := served(t, program, routes)
			ends := map[string]time.Duration{}
			var mu sync.Mutex
			begun := time.Now()
			for name, says := range map[string]string{"nothing": "", "a part of a head": "POST / HTTP/1.1\r\nhost: x\r\n", "polite": greeted, "silent": greeted} {
				call := running.comes(t, says)
				come := frames(call, name == "polite")
				go func() {
					for range come {
					}
					mu.Lock()
					defer mu.Unlock()
					ends[name] = time.Since(begun)
				}()
			}
			keeps := running.comes(t, "")
			for range 3 {
				time.Sleep(one.rests - time.Second)
				if !running.stays(t, keeps, logic) {
					t.Fatalf("%s: a connection between two calls is let go too early", one.rests)
				}
			}
			time.Sleep(one.rests + time.Second)
			if running.stays(t, keeps, logic) {
				t.Errorf("%s: a connection between two calls stays", one.rests)
			}
			mu.Lock()
			defer mu.Unlock()
			for name, least := range map[string]time.Duration{
				"nothing": one.rests, "a part of a head": one.rests, "polite": one.rests,
				// Whoever does not answer over HTTP/2 is not there any more.
				"silent": min(one.rests, 30*time.Second),
			} {
				if took, has := ends[name]; !has || took < least || took > least+20*time.Second {
					t.Errorf("%s: whoever says %s goes after %s", one.rests, name, took)
				}
			}
		})
	}
}

// The application answers at addresses of its own, for as long as it likes.
func TestAConnectionStaysWhileTheProgramIsAtWork(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		_, program, routes := slowRoutes(t, unisono.WithTimeToRest(time.Second), unisono.WithTimeForACall(time.Second, time.Second))
		routes.HandleFunc("POST /works", func(writer http.ResponseWriter, _ *http.Request) {
			time.Sleep(5 * time.Minute)
			_, _ = io.WriteString(writer, "done")
		})
		one := served(t, program, routes)
		for _, says := range []string{asksFor("/works", ""), ""} {
			if says == "" {
				answer, err := one.client(t, onlyHTTP2()).Post("http://library.test/works", inJSON, strings.NewReader("{}"))
				if err != nil {
					t.Fatal(err)
				}
				_ = answer.Body.Close()
				if answer.StatusCode != http.StatusOK {
					t.Errorf("over HTTP/2: %s", answer.Status)
				}
				continue
			}
			if said := <-hears(one.comes(t, says)); said != "200 OK done" {
				t.Error(said)
			}
		}
	})
}

// Whoever takes it slowly would not know what has become of their call.
func TestAnAnswerIsTakenInTheTimeForACall(t *testing.T) {
	t.Parallel()
	for waits, arrives := range map[time.Duration]bool{50 * time.Second: true, 70 * time.Second: false} {
		synctest.Test(t, func(t *testing.T) {
			_, program, routes := slowRoutes(t, unisono.WithTimeToRest(time.Second))
			one := served(t, program, routes)
			for path, text := range map[string]string{getBook: asksFor(getBook, "a-book"), "/mcp": strings.Replace(asksFor("/mcp", ""), `{"id":""}`, `{"id":1}`, 1)} {
				call := one.comes(t, text)
				begins := make([]byte, 10)
				if _, err := io.ReadFull(call, begins); err != nil {
					t.Fatal(err)
				}
				time.Sleep(waits)
				_ = call.SetReadDeadline(time.Now().Add(time.Second))
				rest, _ := io.ReadAll(call)
				if isWhole := strings.HasSuffix(string(rest), "}") || strings.HasSuffix(string(rest), "\n"); isWhole != arrives {
					t.Errorf("%s: after %s comes %q", path, waits, rest)
				}
			}
			// Over HTTP/2 it is the caller who says how much may come, and here nothing.
			call, err := one.connect(t.Context(), "", "")
			if err != nil {
				t.Fatal(err)
			}
			defer func() { _ = call.Close() }()
			come, begun := frames(call, true), time.Now()
			nothing := strings.Replace(newerCall(getBook, "a-book"), greeted, greeted[:24]+frame(frameSettings, 0, 0, "\x00\x04\x00\x00\x00\x00"), 1)
			if _, err := io.WriteString(call, nothing); err != nil {
				t.Fatal(err)
			}
			const reset = 3
			for kind := range come {
				if kind == reset {
					break
				}
			}
			if took := time.Since(begun); took < time.Minute || took > 61*time.Second {
				t.Errorf("over HTTP/2 the answer is given up after %s", took)
			}
		})
	}
}

// net/http would read up to 256 KB first, to keep the connection.
func TestNobodyWaitsForWhatIsNotRead(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		_, program, routes := slowRoutes(t)
		routes.Handle("/health/live", unisono.Live())
		routes.Handle("/health/ready", unisono.Ready(func(context.Context) error { return nil }))
		one := served(t, program, routes)
		for asks, says := range map[string]string{
			"POST /nowhere": "404 Not Found", "PUT " + getBook: "405 Method Not Allowed", "POST /library.shelves.v1.ShelvesService/GetShelf": "404 Not Found",
			"POST /library.books.v1.BooksService//GetBook": "307 Temporary Redirect", "GET /health/live": "200 OK", "GET /health/ready": "200 OK",
		} {
			call := one.comes(t, asks+" HTTP/1.1\r\nHost: library.test\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n{")
			begun := time.Now()
			if said := <-hears(call); !strings.HasPrefix(said, says) || time.Since(begun) > time.Second {
				t.Errorf("%s: %s after %s", asks, said, time.Since(begun))
			}
			if !isLetGo(call) {
				t.Errorf("%s: the connection waits for the rest", asks)
			}
		}
	})
}

// To an address of the application the size of a message of the program is nothing.
func TestTheApplicationTakesWhatItLikes(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		_, program, routes := slowRoutes(t, unisono.WithLargestMessage(10))
		routes.HandleFunc("POST /takes", func(writer http.ResponseWriter, request *http.Request) {
			read, err := io.Copy(io.Discard, request.Body)
			_, _ = fmt.Fprint(writer, read, " ", err)
		})
		one := served(t, program, routes)
		if said := <-hears(one.comes(t, asksFor("/takes", strings.Repeat("a", 1<<20)))); said != "200 OK 1048585 <nil>" {
			t.Error(said)
		}
	})
}

// The ServeMux would refuse them by itself, before anybody has signed in, and nobody would hear of it.
func TestAMessageToMCPIsFollowedWhateverItsVerb(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		noted := &seen{}
		program := around(t, follows{seen: noted}, strangers{})
		routes, err := program.Open(component(t, program, logic{}.books))
		if err != nil {
			t.Fatal(err)
		}
		routes.HandleFunc("GET /", func(writer http.ResponseWriter, _ *http.Request) { _, _ = io.WriteString(writer, "a page") })
		one := served(t, program, routes)
		const call = "%s %s HTTP/1.1\r\nHost: library.test\r\n%s\r\n"
		for _, of := range []struct {
			verb, path, headers, said string
			seen                      []string
		}{
			{"SAID-BY-A-STRANGER", "/mcp", "", "401 Unauthorized", []string{"/mcp unauthenticated"}},
			{"DELETE", "/mcp", "", "401 Unauthorized", []string{"/mcp unauthenticated"}},
			{"DELETE", "/mcp", "Authorization: Bearer anna\r\n", "405 Method Not Allowed", []string{"/mcp ok"}},
			{"DELETE", "/mcp/more", "", "405 Method Not Allowed", nil},
			{"DELETE", getBook, "", "405 Method Not Allowed", nil},
			{"GET", "/mcp/more", "", "200 OK a page", nil},
		} {
			if said := <-hears(one.comes(t, fmt.Sprintf(call, of.verb, of.path, of.headers))); !strings.HasPrefix(said, of.said) {
				t.Errorf("%s %s: %s", of.verb, of.path, said)
			}
			noted.expect(t, of.verb+" "+of.path, of.seen...)
		}
	})
}

// halfClosed tells whether the other side has said its last word before it closed the connection. Without that the
// system may throw the word away.
type halfClosed struct {
	net.Conn

	first chan string
}

func (h halfClosed) CloseWrite() error { h.first <- "the last word"; return nil }
func (h halfClosed) Close() error      { h.first <- "the end"; return h.Conn.Close() }

func TestTheLastWordArrives(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		_, program, routes := slowRoutes(t)
		one := served(t, program, routes)
		here, there := net.Pipe()
		first := make(chan string, 10)
		one.come <- halfClosed{there, first}
		go func() {
			_, _ = io.WriteString(here, "POST /nowhere HTTP/1.1\r\nHost: library.test\r\nContent-Length: 1000\r\n\r\n{")
		}()
		if said := <-hears(here); !strings.HasPrefix(said, "404 ") {
			t.Error(said)
		}
		if said := <-first; said != "the last word" {
			t.Errorf("first comes %s", said)
		}
	})
	// Over HTTP/2 too, for whoever does not hear GOAWAY and still reads.
	synctest.Test(t, func(t *testing.T) {
		logic, program, routes := slowRoutes(t)
		one := served(t, program, routes)
		here, there := net.Pipe()
		first := make(chan string, 10)
		one.come <- halfClosed{there, first}
		_ = frames(here, true)
		go func() { _, _ = io.WriteString(here, newerCall(getBook, "a-book")) }()
		<-logic.begun
		synctest.Wait()
		begun := time.Now()
		one.stop()
		if said := <-first; said != "the last word" || time.Since(begun) != time.Second {
			t.Errorf("first comes %s after %s", said, time.Since(begun))
		}
		if said := <-first; said != "the end" || time.Since(begun) != 5*time.Second {
			t.Errorf("then comes %s after %s", said, time.Since(begun))
		}
		_ = here.Close()
	})
}

// It answers those whom it has, and takes the next one when there is a file for them.
func TestAProgramWithTooManyFilesOpenGoesOn(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		logic, program, routes := slowRoutes(t)
		one := served(t, program, routes)
		one.come <- nil
		heard := hears(one.comes(t, asksFor(getBook, "a-book")))
		<-logic.begun
		if said := <-heard; !strings.HasPrefix(said, "200 ") {
			t.Error(said)
		}
		says := map[string]string{"level": "WARN", "part": "net/http", "msg": "http: Accept error: too many open files; retrying in 5ms"}
		if len(logged.lines(t, says)) == 0 {
			t.Error("the log says nothing of it")
		}
	})
}

// It reads nothing and still says that it is there.
func TestWhoeverTakesNothingOverHTTP2IsLetGo(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		_, program, routes := slowRoutes(t)
		one := served(t, program, routes)
		begun, call := time.Now(), one.comes(t, newerCall(getBook, "a-book"))
		var err error
		for err == nil && time.Since(begun) < time.Hour {
			time.Sleep(10 * time.Second)
			_, err = io.WriteString(call, frame(frameWindow, 0, 0, "\x00\x00\x00\x01"))
		}
		if took := time.Since(begun); took < time.Minute || took > 2*time.Minute {
			t.Errorf("the connection is let go after %s", took)
		}
	})
}

// What a panic says often quotes the value that the code stumbled over.
func TestAnAddressOfTheApplicationThatBreaksEndsItsConnectionAlone(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		_, program, routes := slowRoutes(t)
		routes.HandleFunc("POST /breaks/{shelf}", func(http.ResponseWriter, *http.Request) { panic(private) })
		routes.HandleFunc("POST /gives-up", func(http.ResponseWriter, *http.Request) { panic(http.ErrAbortHandler) })
		one := served(t, program, routes)
		for path, lines := range map[string]int{"/breaks/{shelf}": 1, "/gives-up": 0} {
			if said := <-hears(one.comes(t, asksFor(strings.Replace(path, "{shelf}", private, 1), ""))); said != io.ErrUnexpectedEOF.Error() {
				t.Errorf("%s: %s", path, said)
			}
			if found := logged.lines(t, map[string]string{"part": "unisono/panic", "method": "POST " + path}); len(found) != lines {
				t.Errorf("%s: %v", path, found)
			}
		}
	})
}

func TestAProgramSaysWhenNobodyCanConnectAnyMore(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		logic, program, routes := slowRoutes(t)
		one := served(t, program, routes)
		heard := hears(one.comes(t, asksFor(takeCopy, "a-while")))
		<-logic.begun
		begun := time.Now()
		_ = one.Close()
		if err := <-one.ends; !errors.Is(err, net.ErrClosed) {
			t.Errorf("it ends with %v", err)
		}
		if said := <-heard; !strings.HasPrefix(said, "200 ") || time.Since(begun) < 200*time.Millisecond {
			t.Errorf("the call that has begun gets %s", said)
		}
	})
}

func TestTheLogSaysWhereAProgramAnswersAndThatItStops(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		_, program, routes := slowRoutes(t)
		answers := map[string]string{"level": "INFO", "part": "unisono/serve", "msg": "the program answers", "address": "192.0.2.1:9000"}
		stops := map[string]string{"level": "INFO", "part": "unisono/serve", "msg": "the program stops"}
		first, second := len(logged.lines(t, answers)), len(logged.lines(t, stops))
		one := served(t, program, routes)
		one.endsAfter(t, "a program without a call", 0)
		if len(logged.lines(t, answers)) == first || len(logged.lines(t, stops)) == second {
			t.Error("the log does not say it")
		}
	})
}
