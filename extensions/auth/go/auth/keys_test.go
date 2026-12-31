package auth

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"math/big"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"

	"github.com/amsokol/unisono/extensions/auth/go/authtest"
	"github.com/amsokol/unisono/extensions/internal/go/question"
)

// publishes answers for an issuer without a network, so that a test can let an hour pass.
type publishes struct {
	mu    sync.Mutex
	keys  []*authtest.Key
	after time.Duration
	asked int
}

func (p *publishes) set(after time.Duration, keys ...*authtest.Key) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.keys, p.after = keys, after
}

func (p *publishes) RoundTrip(question *http.Request) (*http.Response, error) {
	if question.URL.String() != "http://issuer.test/keys" {
		return nil, fmt.Errorf("there is no %s", question.URL)
	}
	p.mu.Lock()
	p.asked++
	keys, after := p.keys, p.after
	p.mu.Unlock()
	select {
	case <-time.After(after):
	case <-question.Context().Done():
		return nil, question.Context().Err()
	}
	answer := httptest.NewRecorder()
	if keys == nil {
		answer.WriteHeader(http.StatusBadGateway)
		return answer.Result(), nil
	}
	published := []map[string]any{}
	for _, key := range keys {
		published = append(published, key.Published())
	}
	err := json.NewEncoder(answer).Encode(map[string]any{"keys": published})
	return answer.Result(), err
}

func (p *publishes) times() int {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.asked
}

func keysOf(from http.RoundTripper) *keySet {
	keys := newKeySet(Settings{Issuer: "http://issuer.test", Keys: "http://issuer.test/keys"})
	keys.issuer.Transport = from
	return keys
}

var current, other = sync.OnceValue(func() *authtest.Key { return authtest.NewKey("current") }),
	sync.OnceValue(func() *authtest.Key { return authtest.NewKey("other") })

func (k *keySet) has(t *testing.T, id string) string {
	t.Helper()
	switch key, err := k.find(t.Context(), id); {
	case err == nil && key != nil:
		return "yes"
	case errors.Is(err, errNotOfTheIssuer):
		return "no"
	case errors.Is(err, errUnavailable):
		return "nobody knows"
	default:
		t.Fatalf("%v, %v", key, err)
		return ""
	}
}

func (k *keySet) expect(t *testing.T, id, expected, when string) {
	t.Helper()
	if said := k.has(t, id); said != expected {
		t.Errorf("%s, %s: %s", id, when, said)
	}
}

func TestMadeUpKeysDoNotTurnIntoLoadOnTheIssuer(t *testing.T) {
	t.Parallel()
	key := current()
	synctest.Test(t, func(t *testing.T) {
		issuer := &publishes{keys: []*authtest.Key{key}, after: time.Second}
		keys := keysOf(issuer)
		// The first question is allowed at once, and everyone who comes at the same time shares it.
		var all sync.WaitGroup
		for caller := range 100 {
			all.Go(func() {
				if caller%2 == 0 {
					keys.expect(t, "current", "yes", "at once")
				} else {
					keys.expect(t, fmt.Sprintf("made-up-%d", caller), "no", "at once")
				}
			})
		}
		all.Wait()
		// Later ones wait for the end of the pause.
		keys.expect(t, "made-up", "no", "later")
		if asked := issuer.times(); asked != 1 {
			t.Errorf("it was asked %d times", asked)
		}
		time.Sleep(time.Second)
		keys.expect(t, "made-up", "no", "after the pause")
		if asked := issuer.times(); asked != 2 {
			t.Errorf("it was asked %d times", asked)
		}
	})
}

// Whoever calls may hang up as soon as they have asked.
func TestCallersWhoDoNotWaitAreNoLoadOnTheIssuerEither(t *testing.T) {
	t.Parallel()
	key := current()
	synctest.Test(t, func(t *testing.T) {
		issuer := &publishes{keys: []*authtest.Key{key}, after: 2 * time.Second}
		keys := keysOf(issuer)
		for range 20 {
			ctx, end := context.WithTimeout(t.Context(), 50*time.Millisecond)
			if _, err := keys.find(ctx, "current"); !errors.Is(err, errUnavailable) {
				t.Error(err)
			}
			end()
		}
		// The question of the first of them goes on for all.
		keys.expect(t, "current", "yes", "at last")
		if asked := issuer.times(); asked != 1 {
			t.Errorf("it was asked %d times", asked)
		}
	})
}

func TestOnlyOneCallerWaitsWhileGoodKeysAreReadAgain(t *testing.T) {
	t.Parallel()
	key := current()
	synctest.Test(t, func(t *testing.T) {
		issuer := &publishes{keys: []*authtest.Key{key}}
		keys := keysOf(issuer)
		keys.expect(t, "current", "yes", "at first")
		issuer.set(2*time.Second, key)
		time.Sleep(5 * time.Minute)
		var waited atomic.Int64
		var all sync.WaitGroup
		for range 10 {
			all.Go(func() {
				begun := time.Now()
				keys.expect(t, "current", "yes", "when they are old")
				if time.Since(begun) > 0 {
					waited.Add(1)
				}
			})
		}
		all.Wait()
		if waited.Load() != 1 {
			t.Errorf("%d have waited", waited.Load())
		}
	})
}

func TestAKeyThatWasTakenBackStopsWorking(t *testing.T) {
	t.Parallel()
	kept, gone := current(), other()
	synctest.Test(t, func(t *testing.T) {
		issuer := &publishes{keys: []*authtest.Key{kept, gone}}
		keys := keysOf(issuer)
		keys.expect(t, "other", "yes", "at first")
		issuer.set(0, kept)
		time.Sleep(5*time.Minute - time.Second)
		keys.expect(t, "other", "yes", "a moment before they are read again")
		time.Sleep(time.Second)
		keys.expect(t, "other", "no", "when it was taken back")
		keys.expect(t, "current", "yes", "beside it")
	})
}

func TestKnownKeysOutliveAnIssuerThatDoesNotAnswerButNotForEver(t *testing.T) {
	t.Parallel()
	key := current()
	synctest.Test(t, func(t *testing.T) {
		issuer := &publishes{}
		keys := keysOf(issuer)
		keys.expect(t, "current", "nobody knows", "while the issuer is away")
		issuer.set(0, key)
		time.Sleep(time.Second)
		keys.expect(t, "current", "yes", "when it has come")
		issuer.set(0)
		time.Sleep(time.Hour - time.Second)
		keys.expect(t, "current", "yes", "an hour later")
		keys.expect(t, "other", "nobody knows", "for it may be new")
		time.Sleep(time.Second)
		keys.expect(t, "current", "nobody knows", "after more than an hour")
		issuer.set(0, key)
		time.Sleep(time.Second)
		keys.expect(t, "current", "yes", "when the issuer is back")
	})
}

// Whoever waits for the issuer waits no longer than for an answer that is of use to them.
func TestNobodyWaitsLongForAnIssuerThatDoesNotAnswer(t *testing.T) {
	t.Parallel()
	key := current()
	synctest.Test(t, func(t *testing.T) {
		keys, begun := keysOf(&publishes{keys: []*authtest.Key{key}, after: time.Hour}), time.Now()
		keys.expect(t, "current", "nobody knows", "at last")
		if waited := time.Since(begun); waited != 3*time.Second {
			t.Errorf("they have waited for %s", waited)
		}
	})
}

// RFC 7518 has it so, and Rust takes no others.
func TestAKeyThatIsTooShortOrTooLongIsNotTaken(t *testing.T) {
	t.Parallel()
	for bits, is := range map[int]bool{1024: false, 2047: false, 2048: true, 8192: true, 8193: false} {
		modulus := new(big.Int).SetBit(big.NewInt(1), bits-1, 1)
		published, err := json.Marshal(map[string]string{
			"kty": "RSA", "kid": "a", "e": "AQAB", "n": base64.RawURLEncoding.EncodeToString(modulus.Bytes()),
		})
		if err != nil {
			t.Fatal(err)
		}
		if _, key := signingKey(published); (key != nil) != is {
			t.Errorf("%d bits: %t", bits, key != nil)
		}
	}
}

// Something between the program and the issuer may answer in its place.
func TestAnAnswerThatIsNoneChangesNoKeys(t *testing.T) {
	t.Parallel()
	good, err := json.Marshal(map[string]any{"keys": []any{current().Published()}})
	if err != nil {
		t.Fatal(err)
	}
	for what, one := range map[string]struct {
		status int
		body   string
	}{
		"nothing": {http.StatusOK, ""}, "a page": {http.StatusOK, "<html>"}, "another document": {http.StatusOK, `{"issuer":"a"}`},
		"an error": {http.StatusInternalServerError, string(good)}, "a way elsewhere": {http.StatusFound, string(good)},
		"a large one": {http.StatusOK, `{"about":"` + strings.Repeat("a", question.MostOfAnAnswer) + `",` + string(good[1:])},
	} {
		answer := &answers{http.StatusOK, string(good)}
		keys := keysOf(answer)
		keys.expect(t, "current", "yes", "at first")
		*answer = answers{one.status, one.body}
		keys.next = time.Time{}
		keys.expect(t, "other", "nobody knows", what)
		keys.expect(t, "current", "yes", what)
	}
}

// answers says the same whatever it is asked.
type answers struct {
	status int
	body   string
}

func (a *answers) RoundTrip(question *http.Request) (*http.Response, error) {
	if question.URL.Path != "/keys" {
		return nil, fmt.Errorf("there is no %s", question.URL)
	}
	answer := httptest.NewRecorder()
	answer.Header().Set("Location", "/keys")
	answer.WriteHeader(a.status)
	_, err := answer.WriteString(a.body)
	return answer.Result(), err
}

// breaks gives no answer, as when nobody is there.
type breaks struct{ asked []string }

func (b *breaks) RoundTrip(question *http.Request) (*http.Response, error) {
	b.asked = append(b.asked, question.URL.String())
	return nil, &net.OpError{Op: "dial", Err: errors.New("nobody is there")}
}

func TestAnErrorOfTheIssuerSaysWhereItWasAndNoSecretOfTheAddress(t *testing.T) {
	t.Parallel()
	const address = "http://somebody:secret@issuer.test/keys?key=secret"
	for expected, from := range map[string]http.RoundTripper{
		"http://issuer.test/keys: dial: nobody is there":                 &breaks{},
		"http://issuer.test/keys answered 404":                           &answers{status: http.StatusNotFound},
		"what http://issuer.test/keys answered is not what it should be": &answers{status: http.StatusOK},
	} {
		if err := readFrom(t.Context(), &http.Client{Transport: from}, address, &described{}); err == nil || err.Error() != expected {
			t.Errorf("%s: %v", expected, err)
		}
	}
	const none = "the address is none of http:// or https://"
	for _, wrong := range []string{"http://secret\n", "secret", "secret://issuer.test/keys", "http:///secret", "http://issuer.test:secret/keys"} {
		if err := readFrom(t.Context(), &http.Client{}, wrong, &described{}); err == nil || err.Error() != none {
			t.Errorf("%q: %v", wrong, err)
		}
	}
}

// Whoever mends it learns what is wrong with the way there. What an issuer has answered is told nowhere.
func TestWhyTheIssuerCannotBeAskedIsSaid(t *testing.T) {
	t.Parallel()
	slow := http.HandlerFunc(func(_ http.ResponseWriter, asked *http.Request) { <-asked.Context().Done() })
	short := http.HandlerFunc(func(writer http.ResponseWriter, _ *http.Request) {
		writer.Header().Set("Content-Length", "9")
		_, _ = writer.Write([]byte("{"))
	})
	secure := httptest.NewUnstartedServer(slow)
	secure.Config.ErrorLog = slog.NewLogLogger(slog.DiscardHandler, 0)
	secure.StartTLS()
	defer secure.Close()
	hurried, end := context.WithTimeout(t.Context(), 50*time.Millisecond)
	defer end()
	for expected, address := range map[string]string{
		"dial tcp 127.0.0.1:1: ":                    "http://127.0.0.1:1",
		"tls: failed to verify certificate: ":       secure.URL,
		"server gave HTTP response to HTTPS client": strings.Replace(serverOf(t, short).URL, "http", "https", 1),
		"/a: unexpected EOF":                        serverOf(t, short).URL + "/a",
		"/b: context deadline exceeded":             serverOf(t, slow).URL + "/b",
	} {
		ctx := t.Context()
		if strings.HasSuffix(address, "/b") {
			ctx = hurried
		}
		if err := readFrom(ctx, question.Client(), address, &described{}); err == nil || !strings.Contains(err.Error(), expected) {
			t.Errorf("%s: %v", expected, err)
		}
	}
}

func serverOf(t *testing.T, handler http.Handler) *httptest.Server {
	t.Helper()
	server := httptest.NewServer(handler)
	t.Cleanup(server.Close)
	return server
}

// Some issuers have a slash at the end of their name.
func TestTheDocumentIsBelowTheNameOfTheIssuer(t *testing.T) {
	t.Parallel()
	for _, issuer := range []string{"http://issuer.test/a", "http://issuer.test/a/"} {
		from := &breaks{}
		_, _, err := place{saidBy: issuer}.find(t.Context(), &http.Client{Transport: from}, "", nil)
		if err == nil || len(from.asked) != 1 || from.asked[0] != "http://issuer.test/a/.well-known/openid-configuration" {
			t.Errorf("%s: %q, %v", issuer, from.asked, err)
		}
	}
}

// One that only the environment names would choose who signs in.
func TestNoProxyIsAskedForTheIssuer(t *testing.T) {
	t.Parallel()
	if transport, is := question.Client().Transport.(*http.Transport); !is || transport.Proxy != nil {
		t.Error("it is that of the environment")
	}
}

// OpenID Connect Discovery wants the names to be the same, to the letter.
func TestTheDocumentOfAnotherIssuerIsNotTaken(t *testing.T) {
	t.Parallel()
	issuer := authtest.Start(t, "test", "an-agent")
	issuer.Publish(current().Published())
	newKeySet(Settings{Issuer: issuer.URL}).expect(t, "current", "yes", "at the address that it names")
	newKeySet(Settings{Issuer: issuer.URL + "/"}).expect(t, "current", "nobody knows", "by another name")
	if issuer.Asked() != 1 {
		t.Error("the keys that it names are read")
	}
}

func TestWhatASecureIssuerNamesIsSecureToo(t *testing.T) {
	t.Parallel()
	for _, one := range []struct {
		issuer, address string
		isTaken         bool
	}{
		{"https://issuer.test", "https://issuer.test/keys", true},
		{"https://issuer.test", "HTTPS://keys.test", true},
		{"https://issuer.test", "http://issuer.test/keys", false},
		{"HTTPS://issuer.test", "http://issuer.test/keys", false},
		{"https://issuer.test", "/keys", false},
		{"http://issuer.test", "http://issuer.test/keys", true},
		{"http://issuer.test", "https://issuer.test/keys", true},
		{"http://issuer.test", "", false},
	} {
		says := says{described{Issuer: one.issuer, Keys: one.address}}
		address, _, err := place{saidBy: one.issuer}.find(t.Context(), &http.Client{Transport: says}, "jwks_uri",
			func(said *described) string { return said.Keys })
		if (err == nil) != one.isTaken || err == nil && address != one.address {
			t.Errorf("%s, %s: %q, %v", one.issuer, one.address, address, err)
		}
	}
}

// says answers with one thing whatever it is asked.
type says struct{ what any }

func (s says) RoundTrip(*http.Request) (*http.Response, error) {
	answer := httptest.NewRecorder()
	err := json.NewEncoder(answer).Encode(s.what)
	return answer.Result(), err
}
