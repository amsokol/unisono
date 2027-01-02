package auth

import (
	"encoding/base64"
	"strings"
	"testing"
	"time"

	"github.com/amsokol/unisono/extensions/auth/go/authtest"
)

// Whoever sends a token without being signed in must not write into the log, so what is wrong is said in our own
// words. And no token that names no key is a question to the issuer.
func TestWhatIsWrongWithATokenIsSaidWithoutItsWords(t *testing.T) {
	t.Parallel()
	const odd = "somebody\nwrites"
	key, issuer := current(), &publishes{keys: []*authtest.Key{current()}}
	tokens := newTokens(Settings{Issuer: "http://issuer.test", Audience: "library", Keys: "http://issuer.test/keys"})
	tokens.keys.issuer.Transport = issuer
	now := time.Now().Unix()
	claims := func(name string, value any) map[string]any {
		all := map[string]any{"iss": "http://issuer.test", "aud": "library", "exp": now + 60, "sub": "anna"}
		if all[name] = value; value == nil {
			delete(all, name)
		}
		return all
	}
	head := func(name string, value any) string {
		return key.SignWith(map[string]any{"alg": "RS256", "kid": "current", name: value}, claims("sub", "anna"))
	}
	text := base64.RawURLEncoding.EncodeToString
	for what, one := range map[string]struct{ header, why string }{
		"no key":          {head("kid", ""), "it names no key"},
		"a number as key": {head("kid", 7), "it names no key"},
		"a key of nobody": {head("kid", odd), "its key is not one of the issuer"},
		"more":            {head("crit", []string{odd}), "it wants what nobody here knows"},
		"another way":     {text([]byte(`{"alg":"somebody\nwrites","kid":"current"}`)) + "." + text([]byte(`{}`)) + ".a", "it cannot be read"},
		"no JSON":         {text([]byte(odd)) + "." + text([]byte(odd)) + ".a", "it cannot be read"},
		"no token":        {odd, "it cannot be read"},
		"expired":         {key.Sign(claims("exp", now-90)), "it has expired"},
		"too early":       {key.Sign(claims("nbf", now+90)), "it does not hold yet"},
		"another reader":  {key.Sign(claims("aud", odd)), "it is meant for somebody else"},
		"another issuer":  {key.Sign(claims("iss", odd)), "it is of another issuer"},
		"no end":          {key.Sign(claims("exp", nil)), "it does not say until when it holds, who has issued it or for whom"},
		"a changed one":   {key.Sign(claims("sub", odd))[:100] + key.Sign(claims("sub", odd))[101:], "it "},
		"nobody":          {key.Sign(claims("sub", 7)), "it names nobody"},
	} {
		caller, err := tokens.check(t.Context(), []string{"Bearer " + one.header})
		if err == nil {
			t.Errorf("%s: %v", what, caller)
			continue
		}
		if said := err.Error(); !strings.HasPrefix(said, "the token is not valid: "+one.why) || strings.Contains(said, "writes") {
			t.Errorf("%s: %q", what, said)
		}
	}
	// The one for the key that nobody has comes in the pause.
	if asked := issuer.times(); asked != 1 {
		t.Errorf("the issuer was asked %d times", asked)
	}
	if _, err := tokens.check(t.Context(), []string{"Bearer a", "Bearer b"}); err == nil || err.Error() != "the token is not valid: there are 2 of them" {
		t.Error(err)
	}
}

func TestATokenSaysWhoCallsAndWithWhat(t *testing.T) {
	t.Parallel()
	key := current()
	tokens := newTokens(Settings{Issuer: "http://issuer.test", Audience: "library", Keys: "http://issuer.test/keys"})
	tokens.keys.issuer.Transport = &publishes{keys: []*authtest.Key{key}}
	for expected, more := range map[string]map[string]any{
		`anna by "an-agent"`: {"azp": "an-agent", "client_id": "another"}, `anna by "another"`: {"client_id": "another"}, `anna by ""`: {},
	} {
		more["iss"], more["aud"], more["exp"], more["sub"] = "http://issuer.test", "library", time.Now().Unix()+60, "anna"
		// The name of the scheme is written in any way, and the token goes on as it came.
		for _, scheme := range []string{"Bearer ", "bearer ", "BEARER  "} {
			header := scheme + key.Sign(more)
			caller, err := tokens.check(t.Context(), []string{header})
			if err != nil || caller.String() != expected || caller.token.Header() != header || caller.Claims["sub"] != "anna" {
				t.Errorf("%s: %v, %v", expected, caller, err)
			}
		}
	}
}

func TestTwoCallersAreTheSameWithTheSameTokenOnly(t *testing.T) {
	t.Parallel()
	key := current()
	tokens := newTokens(Settings{Issuer: "http://issuer.test", Audience: "library", Keys: "http://issuer.test/keys"})
	tokens.keys.issuer.Transport = &publishes{keys: []*authtest.Key{key}}
	comes := func(more map[string]any) *Caller {
		more["iss"], more["aud"], more["exp"], more["sub"] = "http://issuer.test", "library", time.Now().Unix()+60, "anna"
		token := "Bearer " + key.Sign(more)
		caller, err := tokens.check(t.Context(), []string{token})
		again, wrong := tokens.check(t.Context(), []string{token})
		if err != nil || wrong != nil || !caller.IsSame(again) {
			t.Errorf("with the same token %v is another one than %v: %v, %v", caller, again, err, wrong)
		}
		return caller
	}
	// Of her it is known what each token says, and only that.
	if comes(map[string]any{"scope": "to read"}).IsSame(comes(map[string]any{"scope": "to lend"})) {
		t.Error("with another token she is the same")
	}
	if (&Caller{ID: "anna"}).IsSame(&Caller{ID: "anna"}) {
		t.Error("two callers without a token are the same")
	}
}
