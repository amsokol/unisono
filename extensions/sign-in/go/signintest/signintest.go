// Package signintest is an issuer of tokens made up for tests, which can also make the tokens that a real one never
// would.
package signintest

import (
	"crypto/rand"
	"crypto/rsa"
	"encoding/base64"
	"encoding/json"
	"math/big"
	"net/http"
	"net/http/httptest"
	"strconv"
	"sync"
	"testing"
	"time"

	"github.com/golang-jwt/jwt/v5"
)

// Person is whom the tokens of [Issuer.Claims] name.
const Person = "anna"

// A Key is a key pair with the id under which the issuer publishes it.
type Key struct {
	// ID is its id.
	ID      string
	private *rsa.PrivateKey
}

// NewKey makes a pair. That takes a while, so tests share one where they can.
func NewKey(id string) *Key {
	private, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		panic(err)
	}
	return &Key{id, private}
}

// Published is the public half, as the issuer publishes it.
func (k *Key) Published() map[string]any {
	inText := base64.RawURLEncoding.EncodeToString
	return map[string]any{
		"kty": "RSA", "use": "sig", "alg": "RS256", "kid": k.ID,
		"n": inText(k.private.N.Bytes()), "e": inText(big.NewInt(int64(k.private.E)).Bytes()),
	}
}

// Sign gives a token with these claims.
func (k *Key) Sign(claims map[string]any) string {
	return k.SignWith(map[string]any{"alg": "RS256", "kid": k.ID}, claims)
}

// SignWith gives a token with another header, signed in the way that its `alg` names.
func (k *Key) SignWith(header, claims map[string]any) string {
	name, _ := header["alg"].(string)
	token := jwt.NewWithClaims(jwt.GetSigningMethod(name), jwt.MapClaims(claims))
	token.Header = header
	var key any = k.private
	switch name {
	case "none":
		key = jwt.UnsafeAllowNoneSignatureType
	case "HS256":
		// As whoever knows only the public half would try it.
		key = k.private.N.Bytes()
	}
	signed, err := token.SignedString(key)
	if err != nil {
		panic(err)
	}
	return signed
}

// An Issuer gives out tokens, and says of itself what an issuer of OpenID Connect does.
type Issuer struct {
	// URL is its name in the tokens, and its address.
	URL string

	audience, client string

	mu             sync.Mutex
	keys           []map[string]any
	answersAfter   time.Duration
	knows          *program
	asked          int
	askedForTokens int
}

// program is one that gets tokens of its own.
type program struct {
	client, secret string
	key            *Key
	lasts          time.Duration
}

// Start starts an issuer that publishes no keys yet. Its tokens are meant for this audience and issued to this
// client. It ends with the test.
func Start(t testing.TB, audience, client string) *Issuer {
	t.Helper()
	issuer := &Issuer{audience: audience, client: client}
	routes := http.NewServeMux()
	server := httptest.NewServer(routes)
	t.Cleanup(server.Close)
	issuer.URL = server.URL + "/issuer"
	routes.HandleFunc("GET /issuer/.well-known/openid-configuration", func(writer http.ResponseWriter, _ *http.Request) {
		tell(writer, http.StatusOK, map[string]any{
			"issuer": issuer.URL, "jwks_uri": issuer.KeysURL(), "token_endpoint": issuer.TokensURL(),
			"token_endpoint_auth_methods_supported": []string{"client_secret_post"},
		})
	})
	routes.HandleFunc("GET /issuer/keys", issuer.giveKeys)
	routes.HandleFunc("POST /issuer/token", issuer.giveToken)
	return issuer
}

func tell(writer http.ResponseWriter, status int, said any) {
	writer.Header().Set("Content-Type", "application/json")
	writer.WriteHeader(status)
	_ = json.NewEncoder(writer).Encode(said)
}

// Publish lets it publish these keys from now on, as [Key.Published] gives them. With none it answers with an
// error, as when it is away.
func (i *Issuer) Publish(keys ...map[string]any) {
	i.mu.Lock()
	defer i.mu.Unlock()
	i.keys = keys
}

// AnswerAfter lets it take so long to answer from now on.
func (i *Issuer) AnswerAfter(wait time.Duration) {
	i.mu.Lock()
	defer i.mu.Unlock()
	i.answersAfter = wait
}

// Asked is how often it was asked for its keys.
func (i *Issuer) Asked() int {
	i.mu.Lock()
	defer i.mu.Unlock()
	return i.asked
}

// Know lets this program, and no other, get tokens of its own from now on, by the client credentials of OAuth 2.
// They are signed with the key, name the program as the one who calls, and hold for so long.
func (i *Issuer) Know(client, secret string, key *Key, lasts time.Duration) {
	i.mu.Lock()
	defer i.mu.Unlock()
	i.knows = &program{client, secret, key, lasts}
}

// KnowNobody lets no program get a token from now on: the issuer answers with an error, as when it is away.
func (i *Issuer) KnowNobody() {
	i.mu.Lock()
	defer i.mu.Unlock()
	i.knows = nil
}

// AskedForTokens is how often a program has asked for a token.
func (i *Issuer) AskedForTokens() int {
	i.mu.Lock()
	defer i.mu.Unlock()
	return i.askedForTokens
}

// TokensURL is the address of its tokens.
func (i *Issuer) TokensURL() string { return i.URL + "/token" }

// KeysURL is the address of its keys.
func (i *Issuer) KeysURL() string { return i.URL + "/keys" }

// Claims are those of a token that is good for a minute.
func (i *Issuer) Claims() map[string]any {
	return map[string]any{
		"iss": i.URL, "aud": []string{"another", i.audience}, "exp": time.Now().Add(time.Minute).Unix(),
		"sub": Person, "azp": i.client,
	}
}

// takes lets whoever asks wait so long, and no longer than they want to.
func takes(wait time.Duration, request *http.Request) {
	// Only when all of the question is read net/http learns that they have gone.
	_ = request.ParseForm()
	select {
	case <-time.After(wait):
	case <-request.Context().Done():
	}
}

func (i *Issuer) giveKeys(writer http.ResponseWriter, request *http.Request) {
	i.mu.Lock()
	i.asked++
	keys, wait := i.keys, i.answersAfter
	i.mu.Unlock()
	takes(wait, request)
	if len(keys) == 0 {
		writer.WriteHeader(http.StatusBadGateway)
		return
	}
	tell(writer, http.StatusOK, map[string]any{"keys": keys})
}

// giveToken answers a program that asks for a token of its own.
func (i *Issuer) giveToken(writer http.ResponseWriter, request *http.Request) {
	i.mu.Lock()
	i.askedForTokens++
	knows, wait, number := i.knows, i.answersAfter, i.askedForTokens
	i.mu.Unlock()
	takes(wait, request)
	switch {
	case knows == nil:
		writer.WriteHeader(http.StatusBadGateway)
	case request.PostFormValue("grant_type") != "client_credentials" || request.PostFormValue("client_id") != knows.client ||
		request.PostFormValue("client_secret") != knows.secret:
		// RFC 6749 lets it say more, and this one says what it must not.
		tell(writer, http.StatusUnauthorized, map[string]any{
			"error": "invalid_client", "error_description": "not the secret: " + request.PostFormValue("client_secret"),
		})
	default:
		token := knows.key.Sign(map[string]any{
			"iss": i.URL, "aud": i.audience, "exp": time.Now().Add(knows.lasts).Unix(),
			"sub": knows.client, "azp": knows.client,
			// No two are the same.
			"jti": strconv.Itoa(number),
		})
		tell(writer, http.StatusOK, map[string]any{
			"access_token": token, "token_type": "Bearer", "expires_in": int(knows.lasts.Seconds()),
		})
	}
}
