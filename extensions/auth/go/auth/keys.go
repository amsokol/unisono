package auth

import (
	"context"
	"crypto/rsa"
	"encoding/base64"
	"encoding/json"
	"errors"
	"log/slog"
	"math/big"
	"net/http"
	"sync"
	"time"

	"github.com/amsokol/unisono/extensions/internal/go/question"
)

const (
	// readAgain is after how long the keys are read again, so that one which the issuer took back stops working.
	readAgain = 5 * time.Minute
	// atMost is after how long they are not used any more, when they could not be read again for so long.
	atMost = time.Hour
	// pause is the time between two questions, so that tokens with made-up keys do not turn into load on the
	// issuer, nor a program with many calls keeps it from coming back.
	pause = time.Second
)

// keySet has the public keys with which the issuer signs its tokens. They are kept in memory and read again when
// a token names one that is not known, which is how a new key of the issuer gets here.
type keySet struct {
	issuer    *http.Client
	published place

	mu     sync.RWMutex
	keys   map[string]*rsa.PublicKey
	readAt time.Time
	failed bool

	// turn has one place. Who holds it reads the keys; the others wait for the result.
	turn chan struct{}
	// next is when they may be read again. It belongs to whoever has the turn.
	next time.Time
}

// newKeySet has those of the issuer. Without an address for them the issuer is asked for it.
func newKeySet(settings Settings) *keySet {
	published := place{address: settings.Keys}
	if settings.Keys == "" {
		published.saidBy = settings.Issuer
	}
	return &keySet{issuer: question.Client(), published: published, turn: make(chan struct{}, 1)}
}

var errNotOfTheIssuer = notValid("its key is not one of the issuer")

// find gives the key with this id. The error says that the issuer has none, or that nobody can say so now.
func (k *keySet) find(ctx context.Context, id string) (*rsa.PublicKey, error) {
	key, age, err := k.lookUp(id)
	switch {
	case err == nil && age < readAgain:
		return key, nil
	case err == nil:
		// The key is still good, so only one caller waits for the reading, and nobody else.
		select {
		case k.turn <- struct{}{}:
			k.read(ctx)
		default:
			return key, nil
		}
	default:
		if turnOf(ctx, k.turn) != nil {
			return nil, errUnavailable
		}
		// When someone else has read them while this caller waited, it is too early to do so again.
		k.read(ctx)
	}
	key, _, err = k.lookUp(id)
	return key, err
}

// lookUp gives the key with its age, from memory.
func (k *keySet) lookUp(id string) (*rsa.PublicKey, time.Duration, error) {
	k.mu.RLock()
	defer k.mu.RUnlock()
	age := time.Since(k.readAt)
	if k.readAt.IsZero() || age >= atMost {
		return nil, 0, errUnavailable
	}
	if key, known := k.keys[id]; known {
		return key, age, nil
	}
	// It may be a new one that could not be read.
	if k.failed {
		return nil, 0, errUnavailable
	}
	return nil, 0, errNotOfTheIssuer
}

// read reads the keys, when the time for it has come, and gives the turn back. Whoever waits for it may hang up,
// and it goes on for all others.
func (k *keySet) read(ctx context.Context) {
	if time.Now().Before(k.next) {
		<-k.turn
		return
	}
	done := make(chan struct{})
	go func() {
		defer close(done)
		defer func() { <-k.turn }()
		k.readNow(context.WithoutCancel(ctx))
	}()
	select {
	case <-done:
	case <-ctx.Done():
	}
}

func (k *keySet) readNow(ctx context.Context) {
	keys, err := k.fetch(ctx)
	k.next = time.Now().Add(pause)
	k.mu.Lock()
	defer k.mu.Unlock()
	if k.failed = err != nil; k.failed {
		slog.WarnContext(ctx, "the keys of the issuer cannot be read", "part", "unisono/auth", "why", err)
		return
	}
	k.keys, k.readAt = keys, time.Now()
}

func (k *keySet) fetch(ctx context.Context) (map[string]*rsa.PublicKey, error) {
	address, _, err := k.published.find(ctx, k.issuer, "jwks_uri", func(said *described) string { return said.Keys })
	if err != nil {
		return nil, err
	}
	var said struct {
		Keys *[]json.RawMessage `json:"keys"`
	}
	if err := readFrom(ctx, k.issuer, address, &said); err != nil {
		return nil, err
	}
	if said.Keys == nil {
		return nil, errors.New("the issuer names no keys")
	}
	keys := map[string]*rsa.PublicKey{}
	for _, one := range *said.Keys {
		// One by one: an issuer also publishes keys of kinds that this program does not know.
		if id, key := signingKey(one); key != nil {
			keys[id] = key
		}
	}
	return keys, nil
}

// signingKey reads one as RFC 7517 and RFC 7518 have it, and gives nil when it is of another kind.
func signingKey(published []byte) (string, *rsa.PublicKey) {
	var said struct {
		ID       string `json:"kid"`
		Kind     string `json:"kty"`
		Use      string `json:"use"`
		Modulus  string `json:"n"`
		Exponent string `json:"e"`
	}
	// The issuer may leave out what a key is for.
	if json.Unmarshal(published, &said) != nil || said.Kind != "RSA" || said.ID == "" || said.Use != "" && said.Use != "sig" {
		return "", nil
	}
	modulus, err := base64.RawURLEncoding.DecodeString(said.Modulus)
	exponent, wrong := base64.RawURLEncoding.DecodeString(said.Exponent)
	if err != nil || wrong != nil || len(exponent) == 0 || len(exponent) > 4 {
		return "", nil
	}
	key := &rsa.PublicKey{N: new(big.Int).SetBytes(modulus), E: int(new(big.Int).SetBytes(exponent).Int64())}
	// RFC 7518 has the smallest. A very large one would take long to check a token with.
	if size := key.N.BitLen(); size < 2048 || size > 8192 {
		return "", nil
	}
	return said.ID, key
}
