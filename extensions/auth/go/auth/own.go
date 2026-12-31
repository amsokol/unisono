package auth

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"time"

	"connectrpc.com/connect/v2"

	"github.com/amsokol/unisono/extensions/internal/go/question"
	"github.com/amsokol/unisono/library/go/unisono"
)

// An OwnToken is the way in which a program calls others when no person is behind the call, such as in a job of the
// night. It gets tokens from the issuer by the client credentials of OAuth 2, and a new one before the old one
// ends.
//
// The issuer has to say how long a token holds, in `expires_in`. It is asked at most once a second.
//
//	own := auth.NewOwnToken("https://issuer.example", "library-nightly", secret)
//	loans.LendBook(own.During(ctx), wanted) // in the name of the program
type OwnToken struct {
	issuer         *http.Client
	place          place
	client, secret string

	mu   sync.Mutex
	kept *kept

	// turn has one place. Who holds it asks the issuer; the others wait for the result.
	turn chan struct{}
	// next is when it may be asked again, and failed why it gave none the last time. They belong to whoever has
	// the turn.
	next   time.Time
	failed error
}

// A Token is what a program shows to a service. Whoever writes it into a log writes no token.
type Token struct {
	// fmt does not ask a field of another type for its String, and writes an address of a pointer.
	header *string
}

func newToken(header string) Token { return Token{&header} }

// Header is the value of the header `authorization`, and "" when this is no token.
func (t Token) Header() string {
	if t.header == nil {
		return ""
	}
	return *t.header
}

// String says nothing of it.
func (Token) String() string { return "a token" }

// GoString says nothing of it either.
func (Token) GoString() string { return "a token" }

// kept is a token that the issuer has given out.
type kept struct {
	token Token
	// When it was asked for.
	asked time.Time
	// From then on a new one is asked for, while this one still holds.
	renewedFrom, usedUntil time.Time
}

// longest is after how long a new one is asked for, however long a token holds.
const longest = 24 * time.Hour

// An OwnTokenOption sets what an [OwnToken] has otherwise by itself.
type OwnTokenOption func(*OwnToken)

// GivenOutAt says where the tokens are given out, and the issuer is not asked where. The secret goes there in the
// message, as OAuth 2.1 has it, and not in the header.
func GivenOutAt(address string) OwnTokenOption {
	return func(own *OwnToken) { own.place = place{address: address} }
}

// NewOwnToken signs the program in at the issuer, which is named exactly as its tokens name it, as this client with
// this secret. The issuer is asked when the first token is needed, so it need not be there yet, and where it gives
// out tokens it says itself, as OpenID Connect Discovery has it. The secret goes there, so an issuer at `https://`
// may name nothing without it. One at `http://` is for a network that is trusted: whoever listens there reads the
// secret.
func NewOwnToken(issuer, clientID, secret string, options ...OwnTokenOption) *OwnToken {
	own := &OwnToken{
		issuer: question.Client(), place: place{saidBy: issuer}, client: clientID, secret: secret, turn: make(chan struct{}, 1),
	}
	for _, set := range options {
		set(own)
	}
	return own
}

type ownKey struct{}

// During gives a context in which the program calls in its own name: whatever calls a neighbour with it, also in the
// middle of the call of a person, takes the token of the program along and not that of the person. Each call gets
// one that still holds, however long the work goes on. When there is none, the call ends with "unavailable" and does
// not go out; nor does it when its context ends before there is one. When a neighbour refuses one before its time, as when the issuer has new keys, that call ends with
// "unauthenticated", and the next one gets a new token.
func (o *OwnToken) During(ctx context.Context) context.Context {
	return context.WithValue(ctx, ownKey{}, o)
}

// OwnTokenOf tells whether a call goes out in the name of the program, for an extension that follows it. The
// [Caller] in the same context has made the call in whose middle it is.
func OwnTokenOf(ctx context.Context) (*OwnToken, bool) {
	own, has := ctx.Value(ownKey{}).(*OwnToken)
	return own, has
}

// Client is as whom the program signs in.
func (o *OwnToken) Client() string { return o.client }

// String leaves out the secret.
func (o *OwnToken) String() string { return "the token of " + o.client }

// GoString leaves it out too.
func (o *OwnToken) GoString() string { return o.String() }

// Get gives a token that still holds, for a service that is no neighbour.
//
// The service gets the same token as the neighbours, and could call them with it in the name of the program. One
// that others run is asked with an OwnToken of another client, which the neighbours do not let in.
//
// The error is one of Connect, "unavailable", when there is none that holds and the issuer gives no new one, and that
// of the context when it ends before.
func (o *OwnToken) Get(ctx context.Context) (Token, error) {
	if token, isOld, has := o.lookUp(); has {
		if isOld {
			o.renew(ctx)
		}
		return token, nil
	}
	if err := turnOf(ctx, o.turn); err != nil {
		return Token{}, err
	}
	// Someone else may have got one while this caller waited, or have heard why there is none.
	if token, _, has := o.lookUp(); has {
		<-o.turn
		return token, nil
	}
	if failed := o.failed; failed != nil && time.Now().Before(o.next) {
		<-o.turn
		return Token{}, noToken(failed)
	}
	type answer struct {
		token Token
		err   error
	}
	// Whoever waits for it may hang up, and it goes on for all others.
	said := make(chan answer, 1)
	go func() {
		token, err := o.ask(context.WithoutCancel(ctx))
		said <- answer{token, err}
	}()
	select {
	case one := <-said:
		return one.token, one.err
	case <-ctx.Done():
		return Token{}, ctx.Err()
	}
}

// renew asks for a new token, when nobody does so already. The old one still holds, so nobody waits, and it is no part of
// the call that has noticed it but a chain of its own.
func (o *OwnToken) renew(ctx context.Context) {
	select {
	case o.turn <- struct{}{}:
	default:
		return
	}
	if time.Now().Before(o.next) {
		<-o.turn
		return
	}
	ofItsOwn, step := tracer(ctx).Start(context.Background(), "renew the token of the program")
	go func() {
		defer step.End()
		_, _ = o.ask(ofItsOwn)
	}()
}

// noToken can be tried again: the issuer is away, or its settings are mended meanwhile.
func noToken(why error) error {
	return connect.NewError(connect.CodeUnavailable, "The program cannot sign in now. Try again later.").
		WithCause(fmt.Errorf("the program gets no token of its own: %w", why))
}

// Forget throws this token away, because a service that is no neighbour has refused it before its time, as when the
// issuer has new keys. The next call gets a new one. One that is no longer kept changes nothing, so many may say the
// same. Nor does one that is younger than a second: the issuer has nothing better, and is not asked for each call
// that is refused.
func (o *OwnToken) Forget(refused Token) {
	o.throwAway(func(kept *kept) bool { return kept.token == refused })
}

func (o *OwnToken) throwAway(which func(*kept) bool) {
	o.mu.Lock()
	defer o.mu.Unlock()
	if o.kept != nil && time.Since(o.kept.asked) >= pause && which(o.kept) {
		o.kept = nil
	}
}

// goesOut follows a call to a neighbour that takes the token along.
func (o *OwnToken) goesOut() func(unisono.End) {
	begun := time.Now()
	return func(how unisono.End) {
		if how.Err != nil && how.Err.Code() == connect.CodeUnauthenticated {
			// One that was asked for later is not the one that was refused.
			o.throwAway(func(kept *kept) bool { return kept.asked.Before(begun) })
		}
	}
}

// lookUp gives the token that still holds, and whether it is time for a new one.
func (o *OwnToken) lookUp() (token Token, isOld, has bool) {
	o.mu.Lock()
	defer o.mu.Unlock()
	now := time.Now()
	if o.kept == nil || !now.Before(o.kept.usedUntil) {
		return Token{}, false, false
	}
	return o.kept.token, !now.Before(o.kept.renewedFrom), true
}

// ask asks the issuer, and gives the turn back.
func (o *OwnToken) ask(ctx context.Context) (Token, error) {
	defer func() { <-o.turn }()
	given, err := o.fetch(ctx)
	o.next, o.failed = time.Now().Add(pause), err
	if err != nil {
		slog.WarnContext(ctx, "the program gets no token of its own", "part", "unisono/auth", "why", err)
		return Token{}, noToken(err)
	}
	o.mu.Lock()
	defer o.mu.Unlock()
	o.kept = given
	return given.token, nil
}

// fetch gives a new token, or why there is none. Of what the issuer answers to the question nothing is repeated there
// but the name of its error: the rest may be a token, or the secret.
func (o *OwnToken) fetch(ctx context.Context) (*kept, error) {
	address, document, err := o.place.find(ctx, o.issuer, "token_endpoint", func(said *described) string { return said.Tokens })
	if err != nil {
		return nil, err
	}
	form := url.Values{"grant_type": {"client_credentials"}}
	// An issuer has to take it in the message by OAuth 2.1, and in the header by OAuth 2.0.
	inTheMessage := document == nil || document.takesTheSecretInTheMessage()
	if inTheMessage {
		form.Set("client_id", o.client)
		form.Set("client_secret", o.secret)
	}
	header := http.Header{"Content-Type": {"application/x-www-form-urlencoded"}}
	if !inTheMessage {
		who := url.QueryEscape(o.client) + ":" + url.QueryEscape(o.secret)
		header.Set("Authorization", "Basic "+base64.StdEncoding.EncodeToString([]byte(who)))
	}
	// It holds for so long from when it was made, which was not before this.
	asked := time.Now()
	var given *kept
	request := question.Question{Method: http.MethodPost, Address: address, Header: header, Body: []byte(form.Encode())}
	err = request.Ask(ctx, o.issuer, tracer(ctx), func(_ string, status int, said []byte) (err error) {
		if status != http.StatusOK {
			return fmt.Errorf("the issuer answered %d %s", status, refusal(said))
		}
		given, err = read(said, asked)
		return err
	})
	if err != nil {
		return nil, err
	}
	// Else the next one would be asked for at once.
	if given.usedUntil.Before(time.Now().Add(pause)) {
		return nil, errors.New("the token of the issuer holds for too short a time")
	}
	return given, nil
}

// read gives the token in this answer to a question of then.
func read(said []byte, asked time.Time) (*kept, error) {
	var given struct {
		Token string  `json:"access_token"`
		Kind  string  `json:"token_type"`
		Lasts *uint64 `json:"expires_in"`
	}
	if json.Unmarshal(said, &given) != nil {
		return nil, errors.New("the issuer's answer is none of OAuth 2, where `access_token` and `token_type` are texts " +
			"and `expires_in` is a whole number")
	}
	switch {
	case !strings.EqualFold(given.Kind, "bearer"):
		return nil, errors.New("the token of the issuer is of another kind than Bearer")
	case given.Token == "":
		return nil, errors.New("the token of the issuer is empty")
	case strings.ContainsFunc(given.Token, func(one rune) bool { return one <= ' ' || one > '~' }):
		return nil, errors.New("the token of the issuer fits into no header")
	case given.Lasts == nil:
		return nil, errors.New("the issuer does not say how long its token holds, `expires_in`")
	}
	lasts := longest
	if *given.Lasts < uint64(longest/time.Second) {
		lasts = time.Duration(*given.Lasts) * time.Second
	}
	return &kept{
		token: newToken("Bearer " + given.Token), asked: asked, renewedFrom: asked.Add(lasts / 2),
		// The way to the neighbour, and what the neighbour does with it, take a while.
		usedUntil: asked.Add(lasts * 9 / 10),
	}, nil
}

// refusal is the error that the issuer names, such as `invalid_client`.
func refusal(said []byte) string {
	var refused struct {
		Name string `json:"error"`
	}
	isNoName := func(one rune) bool { return (one < 'a' || one > 'z') && one != '_' }
	if json.Unmarshal(said, &refused) != nil || len(refused.Name) > 50 || strings.ContainsFunc(refused.Name, isNoName) {
		return ""
	}
	return refused.Name
}
