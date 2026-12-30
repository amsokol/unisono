package signin

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"sync"
	"testing"
	"testing/iotest"
	"testing/synctest"
	"time"

	"connectrpc.com/connect/v2"

	"github.com/amsokol/unisono/extensions/sign-in/go/signintest"
	"github.com/amsokol/unisono/library/go/unisono"
)

const (
	// What stands in it means something in a form.
	secret = "a+secret&of=the%20program ü"
	job    = "library-nightly"
)

// gives is an issuer of tokens without a network. Each token has the number of its question.
type gives struct {
	mu    sync.Mutex
	after time.Duration
	// answer gives the status and what is said, and nil lets it give a token for an hour.
	answer func(number int) (int, any)
	ways   []string
	asked  int
	heads  []http.Header
	forms  []string
}

func (g *gives) RoundTrip(question *http.Request) (*http.Response, error) {
	answer := httptest.NewRecorder()
	if question.Method == http.MethodGet {
		err := json.NewEncoder(answer).Encode(map[string]any{
			"issuer": "http://issuer.test", "token_endpoint": "http://issuer.test/token", "token_endpoint_auth_methods_supported": g.ways,
		})
		return answer.Result(), err
	}
	form, err := io.ReadAll(question.Body)
	if err != nil {
		return nil, err
	}
	g.mu.Lock()
	g.asked++
	number, after, say := g.asked, g.after, g.answer
	g.heads, g.forms = append(g.heads, question.Header), append(g.forms, string(form))
	g.mu.Unlock()
	select {
	case <-time.After(after):
	case <-question.Context().Done():
		return nil, question.Context().Err()
	}
	status, said := http.StatusOK, any(lasting(number, time.Hour))
	if say != nil {
		status, said = say(number)
	}
	if status == http.StatusTemporaryRedirect {
		answer.Header().Set("Location", "http://elsewhere.test/token")
	}
	answer.WriteHeader(status)
	err = json.NewEncoder(answer).Encode(said)
	return answer.Result(), err
}

func lasting(number int, lasts time.Duration) map[string]any {
	return map[string]any{"access_token": fmt.Sprintf("token-%d", number), "token_type": "bearer", "expires_in": int(lasts.Seconds())}
}

func (g *gives) set(after time.Duration, answer func(int) (int, any)) {
	g.mu.Lock()
	defer g.mu.Unlock()
	g.after, g.answer = after, answer
}

func (g *gives) expect(t *testing.T, asked int, when string) {
	t.Helper()
	g.mu.Lock()
	defer g.mu.Unlock()
	if g.asked != asked {
		t.Errorf("%s it was asked %d times", when, g.asked)
	}
}

func isAway(int) (int, any) { return http.StatusBadGateway, map[string]any{} }

func ownOf(from http.RoundTripper, options ...OwnTokenOption) *OwnToken {
	own := NewOwnToken("http://issuer.test", job, secret, options...)
	own.issuer.Transport = from
	return own
}

func (o *OwnToken) expect(t *testing.T, number int, when string) {
	t.Helper()
	token, err := o.Get(t.Context())
	if number == 0 {
		if connect.CodeOf(err) != connect.CodeUnavailable {
			t.Errorf("%s: %v, %v", when, token.Header(), err)
		}
		return
	}
	if err != nil || token.Header() != fmt.Sprintf("Bearer token-%d", number) {
		t.Errorf("%s: %s, %v", when, token.Header(), err)
	}
}

func TestManyCallsAtOnceAskTheIssuerOnce(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		issuer := &gives{after: time.Second}
		own := ownOf(issuer)
		together := func(number int) {
			begun := time.Now()
			var all sync.WaitGroup
			for range 100 {
				all.Go(func() { own.expect(t, number, "together") })
			}
			all.Wait()
			if took := time.Since(begun); took > time.Second {
				t.Errorf("they waited %s", took)
			}
		}
		together(1)
		issuer.expect(t, 1, "in the end")

		// One that is away is asked once for all, and then after a pause.
		issuer.set(time.Second, isAway)
		time.Sleep(time.Hour)
		together(0)
		own.expect(t, 0, "at once again")
		issuer.expect(t, 2, "while it is away")
		time.Sleep(pause)
		issuer.set(0, nil)
		own.expect(t, 3, "when it is back")
	})
}

// Whoever waits may hang up.
func TestACallerWhoDoesNotWaitBreaksNothingOff(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		issuer := &gives{after: 2 * time.Second}
		own := ownOf(issuer)
		for range 3 {
			ctx, end := context.WithTimeout(t.Context(), time.Second/2)
			if _, err := own.Get(ctx); !errors.Is(err, context.DeadlineExceeded) || connect.CodeOf(err) != connect.CodeUnknown {
				t.Errorf("it is told that there is no token, and not that the call is over: %v", err)
			}
			end()
		}
		own.expect(t, 1, "for all others")
		issuer.expect(t, 1, "in the end")
	})
}

// It is asked for in the second half of the life of the old one, and nobody waits for it.
func TestANewTokenIsThereBeforeTheOldOneEnds(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		issuer := &gives{}
		own := ownOf(issuer)
		own.expect(t, 1, "at first")
		time.Sleep(30*time.Minute - time.Second)
		own.expect(t, 1, "in the first half")
		synctest.Wait()
		issuer.expect(t, 1, "in the first half")
		issuer.set(2*time.Second, nil)
		time.Sleep(time.Second)
		begun := time.Now()
		for range 10 {
			own.expect(t, 1, "in the second half")
		}
		if time.Since(begun) > 0 {
			t.Error("somebody has waited")
		}
		time.Sleep(2 * time.Second)
		synctest.Wait()
		own.expect(t, 2, "then")
		issuer.expect(t, 2, "in the end")

		// An issuer that is away stops nobody whose token still holds.
		issuer.set(0, isAway)
		time.Sleep(54*time.Minute - 3*time.Second)
		// Whoever is the one to ask may hang up, and it goes on.
		ctx, hangUp := context.WithCancel(t.Context())
		if token, err := own.Get(ctx); err != nil || token.Header() != "Bearer token-2" {
			t.Errorf("%v, %v", token.Header(), err)
		}
		hangUp()
		synctest.Wait()
		own.expect(t, 2, "while it holds")
		synctest.Wait()
		issuer.expect(t, 3, "in the pause")
		time.Sleep(3 * time.Second)
		own.expect(t, 0, "when it holds no longer")
	})
}

func TestANewTokenComesAlsoWhenWhoeverAskedHasGone(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		issuer := &gives{after: time.Second}
		own := ownOf(issuer)
		own.expect(t, 1, "at first")
		time.Sleep(30 * time.Minute)
		ctx, hangUp := context.WithCancel(t.Context())
		if _, err := own.Get(ctx); err != nil {
			t.Error(err)
		}
		hangUp()
		time.Sleep(time.Second)
		synctest.Wait()
		own.expect(t, 2, "then")
	})
}

// It holds from when it was made, and somebody still has to read it when it has arrived.
func TestHowLongATokenIsUsedBeginsWithTheQuestion(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		issuer := &gives{}
		issuer.set(2*time.Second, func(number int) (int, any) { return http.StatusOK, lasting(number, 10*time.Second) })
		own := ownOf(issuer)
		own.expect(t, 1, "at first")
		time.Sleep(7*time.Second - time.Millisecond)
		own.expect(t, 1, "for nine tenths")
		time.Sleep(time.Millisecond)
		own.expect(t, 2, "then")
		issuer.set(2*time.Second, func(number int) (int, any) { return http.StatusOK, lasting(number, 3*time.Second) })
		time.Sleep(10 * time.Second)
		own.expect(t, 0, "one that holds for too short a time")

		issuer.set(0, func(number int) (int, any) { return http.StatusOK, lasting(number, 1000*time.Hour) })
		time.Sleep(pause)
		own.expect(t, 4, "one that holds for long")
		time.Sleep(12 * time.Hour)
		own.expect(t, 4, "within a day")
		synctest.Wait()
		own.expect(t, 5, "after half of it")
	})
}

// A service that takes none would otherwise turn each call into a question.
func TestATokenThatWasRefusedIsThrownAwayOnce(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		issuer := &gives{}
		own := ownOf(issuer)
		first, err := own.Get(t.Context())
		if err != nil {
			t.Fatal(err)
		}
		own.Forget(first)
		own.expect(t, 1, "within a second")
		time.Sleep(pause)
		own.Forget(first)
		own.expect(t, 2, "then")
		time.Sleep(pause)
		own.Forget(first)
		own.expect(t, 2, "when others say the same")
	})
}

// A neighbour may refuse for other reasons too, and hear of a new token while it still answers.
func TestOnlyTheTokenThatANeighbourHasRefusedIsThrownAway(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		own := ownOf(&gives{})
		ends := func(ended func(unisono.End), code connect.Code) {
			ended(unisono.End{Err: connect.NewError(code, "")})
		}
		own.expect(t, 1, "at first")
		time.Sleep(pause)
		refused, late := own.goesOut(), own.goesOut()
		own.goesOut()(unisono.End{})
		ends(own.goesOut(), connect.CodePermissionDenied)
		own.expect(t, 1, "after other errors")
		ends(refused, connect.CodeUnauthenticated)
		own.expect(t, 2, "after it was refused")
		time.Sleep(pause)
		ends(late, connect.CodeUnauthenticated)
		own.expect(t, 2, "for the old one was refused")
	})
}

// By OAuth 2.0 an issuer has to take it in the header, and by OAuth 2.1 in the message.
func TestTheSecretGoesAsTheIssuerTakesIt(t *testing.T) {
	t.Parallel()
	for what, one := range map[string]struct {
		ways         []string
		options      []OwnTokenOption
		inTheMessage bool
	}{
		"it does not say how":   {nil, nil, false},
		"in the header":         {[]string{"client_secret_basic"}, nil, false},
		"either way":            {[]string{"client_secret_basic", "client_secret_post"}, nil, true},
		"nobody asks where":     {nil, []OwnTokenOption{GivenOutAt("http://tokens.test/here")}, true},
		"and in no other place": {[]string{"private_key_jwt"}, nil, false},
	} {
		issuer := &gives{ways: one.ways}
		ownOf(issuer, one.options...).expect(t, 1, what)
		form, err := url.ParseQuery(issuer.forms[0])
		client, said, inTheHeader := (&http.Request{Header: issuer.heads[0]}).BasicAuth()
		if err != nil || form.Get("grant_type") != "client_credentials" || inTheHeader == one.inTheMessage {
			t.Errorf("%s: %v, %v", what, form, err)
		}
		if one.inTheMessage {
			client, said = form.Get("client_id"), form.Get("client_secret")
		} else {
			client, _ = url.QueryUnescape(client)
			said, _ = url.QueryUnescape(said)
			if len(form) != 1 {
				t.Errorf("%s: %v", what, form)
			}
		}
		if client != job || said != secret {
			t.Errorf("%s: %q, %q", what, client, said)
		}
	}
}

// The program would call with it, and learn only from its neighbours that it is none.
func TestWhatIsNoTokenIsNotTaken(t *testing.T) {
	t.Parallel()
	changed := func(name string, value any) map[string]any {
		given := lasting(1, time.Hour)
		given[name] = value
		return given
	}
	for what, one := range map[string]struct {
		status int
		said   any
		why    string
	}{
		"refused":           {http.StatusUnauthorized, map[string]any{"error": "invalid_client", "error_description": secret}, "the issuer answered 401 invalid_client"},
		"refused by a page": {http.StatusForbidden, secret, "the issuer answered 403 "},
		"refused with it":   {http.StatusUnauthorized, map[string]any{"error": secret}, "the issuer answered 401 "},
		"sent elsewhere":    {http.StatusTemporaryRedirect, lasting(1, time.Hour), "the issuer answered 307 "},
		"no object":         {http.StatusOK, []string{"token"}, "the issuer's answer is none of OAuth 2"},
		"a text":            {http.StatusOK, changed("expires_in", "3600"), "the issuer's answer is none of OAuth 2"},
		"another kind":      {http.StatusOK, changed("token_type", "mac"), "of another kind than Bearer"},
		"empty":             {http.StatusOK, changed("access_token", ""), "is empty"},
		"two lines":         {http.StatusOK, changed("access_token", "a\nb"), "fits into no header"},
		"no end":            {http.StatusOK, changed("expires_in", nil), "`expires_in`"},
		"over at once":      {http.StatusOK, changed("expires_in", 1), "too short a time"},
	} {
		issuer := &gives{answer: func(int) (int, any) { return one.status, one.said }}
		_, err := ownOf(issuer).Get(t.Context())
		var said *connect.Error
		if !errors.As(err, &said) || said.Code() != connect.CodeUnavailable || said.Unwrap() == nil {
			t.Errorf("%s: %v", what, err)
			continue
		}
		if why := said.Unwrap().Error(); !strings.Contains(why, one.why) || strings.Contains(why, "secret") || strings.Contains(said.Message(), "issuer") {
			t.Errorf("%s: %s: %s", what, said.Message(), why)
		}
		issuer.expect(t, 1, what)
	}
}

// net/http quotes in some of its errors what has come. An issuer, or whoever sits in between, may send back what it
// was sent.
func TestWhatTheIssuerAnswersIsRepeatedNowhere(t *testing.T) {
	t.Parallel()
	for what, answer := range map[string]string{
		"an address that is none": "HTTP/1.1 302 Found\r\nLocation: http://a.test/%zz?client_secret=verysecret\r\nContent-Length: 0\r\n\r\n",
		"no HTTP":                 "verysecret\r\n\r\n",
		"no status":               "HTTP/1.1 verysecret\r\n\r\n",
		"no header":               "HTTP/1.1 200 OK\r\nverysecret\r\n\r\n",
		"no length":               "HTTP/1.1 200 OK\r\nContent-Length: verysecret\r\n\r\n",
		"no form of sending":      "HTTP/1.1 200 OK\r\nTransfer-Encoding: verysecret\r\n\r\n",
		"no parts":                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nverysecret\r\n",
	} {
		listener, err := (&net.ListenConfig{}).Listen(t.Context(), "tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = listener.Close() })
		go func() {
			for {
				connection, err := listener.Accept()
				if err != nil {
					return
				}
				_, _ = http.ReadRequest(bufio.NewReader(connection))
				_, _ = io.WriteString(connection, answer)
				_ = connection.Close()
			}
		}()
		_, err = NewOwnToken("", job, "verysecret", GivenOutAt("http://"+listener.Addr().String()+"/token")).Get(t.Context())
		if why := errors.Unwrap(asError(t, err)); why == nil || strings.Contains(why.Error(), "verysecret") {
			t.Errorf("%s: %v", what, why)
		}
	}
}

// cuts is an issuer whose answer breaks off with this error.
type cuts struct{ io.Reader }

func (c cuts) RoundTrip(*http.Request) (*http.Response, error) {
	return &http.Response{StatusCode: http.StatusOK, Body: io.NopCloser(c.Reader)}, nil
}

func TestWhatIsWrongWithTheEndOfAnAnswerIsRepeatedNowhere(t *testing.T) {
	t.Parallel()
	issuer := &http.Client{Transport: cuts{iotest.ErrReader(errors.New("verysecret"))}}
	if err := readFrom(t.Context(), issuer, "http://issuer.test/a", nil); err == nil || err.Error() != "http://issuer.test/a: its answer cannot be read" {
		t.Error(err)
	}
}

func TestNoTokenHasNoHeader(t *testing.T) {
	t.Parallel()
	if header := (Token{}).Header(); header != "" {
		t.Error(header)
	}
}

func asError(t *testing.T, err error) *connect.Error {
	t.Helper()
	var said *connect.Error
	if !errors.As(err, &said) {
		t.Fatalf("no error of Connect: %v", err)
	}
	return said
}

// It changes the log of all, so nothing runs beside it.
func TestNeitherTheSecretNorATokenIsWrittenAnywhere(t *testing.T) { //nolint:paralleltest // See above.
	var text bytes.Buffer
	before := slog.Default()
	slog.SetDefault(slog.New(slog.NewJSONHandler(&text, nil)))
	defer slog.SetDefault(before)
	issuer := &gives{answer: func(int) (int, any) {
		return http.StatusUnauthorized, map[string]any{"error": "invalid_client", "error_description": secret}
	}}
	refused := ownOf(issuer)
	refused.expect(t, 0, "when it is refused")
	own := ownOf(&gives{})
	token, err := own.Get(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	caller := &Caller{ID: "anna", Claims: map[string]any{"email": secret}}
	// A type of the application has it in a field that fmt does not ask for its String.
	type job struct {
		name  string
		token Token
	}
	type visit struct{ by *Caller }
	slog.InfoContext(t.Context(), "all of it", "own", own, "token", token, "caller", caller, "value", *caller, "job", job{"a", token}, "visit", visit{caller})
	for _, form := range []string{"%v", "%+v", "%#v", "%s"} {
		fmt.Fprintf(&text, form+form+form+form+form+form, own, token, caller, *caller, []any{token, own, caller, *caller}, job{"a", token})
	}
	fmt.Fprintf(&text, "%v%+v%#v", visit{caller}, visit{caller}, visit{caller})
	issued := &publishes{keys: []*signintest.Key{current()}, after: 100 * time.Millisecond}
	signIn, err := New(Settings{Issuer: "http://issuer.test", Audience: "library", MCPAddress: "http://a.test/mcp", Keys: "http://issuer.test/keys"})
	if err != nil {
		t.Fatal(err)
	}
	signIn.tokens.keys.issuer.Transport = issued
	header := "Bearer " + current().Sign(map[string]any{"iss": "http://issuer.test", "aud": "library", "exp": time.Now().Unix() + 60, "sub": "anna"})
	call := &unisono.Call{Method: &unisono.Method{}, Header: &connect.Header{}, ResponseHeader: &connect.Header{}}
	call.Header.Set("Authorization", header)
	hurried, end := context.WithTimeout(t.Context(), time.Millisecond)
	defer end()
	if _, err := signIn.InterceptHead(hurried, call); !errors.Is(err, context.DeadlineExceeded) || strings.Contains(text.String(), "refused") {
		t.Errorf("a call that is over is said to be refused: %v, %s", err, text.String())
	}
	known, err := signIn.InterceptHead(t.Context(), call)
	if err != nil {
		t.Fatal(err)
	}
	slog.InfoContext(known, "the context", "ctx", known)
	fmt.Fprint(&text, known, own.During(known))
	if strings.Contains(text.String(), header) || strings.Contains(text.String(), "eyJ") {
		t.Errorf("the context says the token: %s", text.String())
	}
	if said := text.String(); strings.Contains(said, "secret") || strings.Contains(said, "token-1") || !strings.Contains(said, "invalid_client") {
		t.Error(said)
	}
}
