package signin

import (
	"context"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/golang-jwt/jwt/v5"
)

// Why a token is not taken.
var (
	errNoToken     = errors.New("no token")
	errUnavailable = errors.New("the keys of the issuer cannot be read")
)

// notValid is what is wrong with a token, in words that say nothing of the token: whoever sends one without
// being signed in must not write into the log.
type notValid string

func (n notValid) Error() string { return "the token is not valid: " + string(n) }

// wrongs are the errors of the library that say what it is. All others quote what they cannot read.
var wrongs = []struct {
	is   error
	said notValid
}{
	{jwt.ErrTokenExpired, "it has expired"},
	{jwt.ErrTokenNotValidYet, "it does not hold yet"},
	{jwt.ErrTokenInvalidAudience, "it is meant for somebody else"},
	{jwt.ErrTokenInvalidIssuer, "it is of another issuer"},
	{jwt.ErrTokenRequiredClaimMissing, "it does not say until when it holds, who has issued it or for whom"},
	{jwt.ErrTokenSignatureInvalid, "it is not signed by the issuer with RS256"},
}

// tokens checks them.
type tokens struct {
	keys   *keySet
	parser *jwt.Parser
}

// moment is by how much two clocks may differ.
const moment = time.Minute

func newTokens(settings Settings) *tokens {
	return &tokens{keys: newKeySet(settings), parser: jwt.NewParser(
		// Only this algorithm: with a choice, the public key could be used as the secret of another one.
		jwt.WithValidMethods([]string{"RS256"}),
		jwt.WithIssuer(settings.Issuer), jwt.WithAudience(settings.Audience), jwt.WithExpirationRequired(),
		jwt.WithLeeway(moment),
	)}
}

// check gives whoever has this token, and the header in which it came.
func (t *tokens) check(ctx context.Context, headers []string) (*Caller, string, error) {
	token, err := bearerToken(headers)
	if err != nil {
		return nil, "", err
	}
	read, err := t.parser.ParseWithClaims(token, jwt.MapClaims{}, func(token *jwt.Token) (any, error) {
		// Such a token wants more than this program knows of, and RFC 7515 has it refused.
		if _, wantsMore := token.Header["crit"]; wantsMore {
			return nil, notValid("it wants what nobody here knows")
		}
		id, _ := token.Header["kid"].(string)
		if id == "" {
			return nil, notValid("it names no key")
		}
		return t.keys.find(ctx, id)
	})
	if err != nil {
		return nil, "", whyNot(err)
	}
	claims, _ := read.Claims.(jwt.MapClaims)
	said := func(name string) string { text, _ := claims[name].(string); return text }
	caller := &Caller{ID: said("sub"), Client: said("azp"), Claims: claims}
	if caller.ID == "" {
		return nil, "", notValid("it names nobody")
	}
	if caller.Client == "" {
		caller.Client = said("client_id")
	}
	return caller, headers[0], nil
}

func whyNot(err error) error {
	if errors.Is(err, errUnavailable) {
		return errUnavailable
	}
	if said := notValid(""); errors.As(err, &said) {
		return said
	}
	for _, wrong := range wrongs {
		if errors.Is(err, wrong.is) {
			return wrong.said
		}
	}
	return notValid("it cannot be read")
}

// bearerToken is the token in the header `authorization`.
func bearerToken(headers []string) (string, error) {
	switch len(headers) {
	case 0:
		return "", errNoToken
	case 1:
		if scheme, token, has := strings.Cut(headers[0], " "); has && strings.EqualFold(scheme, "bearer") {
			return strings.TrimSpace(token), nil
		}
		return "", errNoToken
	default:
		return "", notValid(fmt.Sprintf("there are %d of them", len(headers)))
	}
}
