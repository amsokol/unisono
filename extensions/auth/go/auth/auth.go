// Package auth is the authentication: it says who calls. Each call brings a token of OAuth 2 that an issuer of
// OpenID Connect has given out, and it is checked here, in every program that a call goes through. An agent learns
// from the document of RFC 9728 where to get one. A call to a neighbour takes the token along, so the neighbour sees
// the same caller.
//
// The extension carries out one option, `(unisono.auth.v1.callers)`: every method says with it whom it lets in.
package auth

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"net/url"
	"slices"
	"strings"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	authv1 "github.com/amsokol/unisono/library/go/generated/unisono/auth/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// Settings say which tokens are good. The first three every program has to say.
type Settings struct {
	// Issuer is who issues the tokens, exactly as the tokens name it.
	Issuer string
	// Audience is for whom a token has to be meant.
	Audience string
	// MCPAddress is the whole address under which agents reach MCP: `https://library.example/mcp`.
	MCPAddress string
	// Keys is where the public keys of the issuer are read. Without it the issuer is asked, as OpenID Connect
	// Discovery has it.
	Keys string
}

// A Caller is who calls, as a valid token says it.
type Caller struct {
	// ID is by what the issuer knows them: `sub`.
	ID string
	// Client is the program that they use, `azp` or `client_id`, and "" when the token does not say it.
	Client string
	// Claims is everything that the token says, as encoding/json reads it. All who ask get the same map, so
	// nobody may change it.
	Claims map[string]any

	token Token
}

// IsSame tells whether both have come with the same token, and so are the same in all that it says. The same person with
// another token is not.
func (c *Caller) IsSame(other *Caller) bool {
	return c.token.Header() != "" && c.token.Header() == other.token.Header()
}

// String leaves out what the token says besides: it may be what no log may hold.
func (c Caller) String() string { return fmt.Sprintf("%s by %q", c.ID, c.Client) }

// GoString is for `%#v`.
func (c Caller) GoString() string { return c.String() }

// LogValue is for log/slog, which would write out every field.
func (c Caller) LogValue() slog.Value {
	return slog.GroupValue(slog.String("id", c.ID), slog.String("client", c.Client))
}

type callerKey struct{}

// CallerOf tells who has made the call, for a method whose contract lets no stranger in. It gives an error when
// nobody is known: the contract lets strangers in after all.
func CallerOf(ctx context.Context) (*Caller, error) {
	if caller, known := ctx.Value(callerKey{}).(*Caller); known {
		return caller, nil
	}
	return nil, connect.NewError(connect.CodeInternal, "The method does not know who calls.")
}

// Auth is the extension.
type Auth struct {
	unisono.BaseExtension

	tokens *tokens
	// The address of the document that tells an agent where to sign in, and the document.
	address  string
	document []byte
	// What a caller without a token is told, and one whose token is not good.
	noToken, notGood string
}

// New takes tokens as the settings say. The keys of the issuer are read when the first token comes, so the issuer
// need not be there yet. It gives an error when the settings cannot be used.
func New(settings Settings) (*Auth, error) {
	if settings.Issuer == "" || settings.Audience == "" {
		return nil, errors.New("the sign-in needs the name of the issuer and the audience of its tokens")
	}
	program, path, is := parts(settings.MCPAddress)
	if !is {
		return nil, fmt.Errorf("the address of MCP looks like https://library.example/mcp, and this is %q", settings.MCPAddress)
	}
	document, err := json.Marshal(map[string]any{
		"resource":                 program + path,
		"authorization_servers":    []string{settings.Issuer},
		"bearer_methods_supported": []string{"header"},
	})
	if err != nil {
		return nil, err
	}
	// RFC 9728 puts it between the host and the path.
	address := "/.well-known/oauth-protected-resource" + path
	// It says how to sign in and not what exactly was wrong; that is in the log.
	where := fmt.Sprintf("resource_metadata=%q", program+address)
	return &Auth{
		tokens: newTokens(settings), address: address, document: document,
		noToken: "Bearer " + where, notGood: `Bearer error="invalid_token", ` + where,
	}, nil
}

// Metadata is the one address that the extension needs, that of the document of RFC 9728: for MCP at `/mcp` it is
// `/.well-known/oauth-protected-resource/mcp`. The program opens it itself: `routes.Handle(signIn.Metadata())`.
func (a *Auth) Metadata() (pattern string, handler http.Handler) {
	return "GET " + a.address, http.HandlerFunc(func(writer http.ResponseWriter, _ *http.Request) {
		writer.Header().Set("Content-Type", "application/json")
		// Nothing is left to do for whoever does not take it.
		_, _ = writer.Write(a.document)
	})
}

// Options names the one that it carries out.
func (*Auth) Options() []protoreflect.ExtensionType {
	return []protoreflect.ExtensionType{authv1.E_Callers}
}

// Check refuses a method that does not say who may call it.
func (*Auth) Check(method *unisono.Method) error {
	if callers(method) == authv1.Callers_CALLERS_UNSPECIFIED {
		return errors.New("it does not say who may call it: (unisono.auth.v1.callers)")
	}
	return nil
}

func callers(method *unisono.Method) authv1.Callers {
	said, _ := proto.GetExtension(method.Options(), authv1.E_Callers).(authv1.Callers)
	return said
}

func letsStrangersIn(method *unisono.Method) bool {
	return callers(method) == authv1.Callers_CALLERS_ANYONE
}

// InterceptHead checks the token, and puts into the context who calls.
func (a *Auth) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	caller, err := a.tokens.check(ctx, call.Header.Values("Authorization"))
	if err == nil {
		return context.WithValue(ctx, callerKey{}, caller), nil
	}
	// When a program has nothing for strangers, they do not learn either what tools there are, and an agent
	// signs in at the beginning.
	isOpen := call.Method != nil && letsStrangersIn(call.Method) || slices.ContainsFunc(call.Open, letsStrangersIn)
	if errors.Is(err, errNoToken) && isOpen {
		return ctx, nil
	}
	return ctx, a.refuse(ctx, call, err)
}

func (a *Auth) refuse(ctx context.Context, call *unisono.Call, why error) error {
	// Whoever has hung up is not refused, and nothing is wrong with the issuer.
	if ctx.Err() != nil {
		return ctx.Err()
	}
	slog.InfoContext(ctx, "refused", "part", "unisono/auth", "method", call.Path, "why", why)
	challenge := a.notGood
	switch {
	case errors.Is(why, errUnavailable):
		return connect.NewError(connect.CodeUnavailable,
			"Nobody can say now whether the access token is valid, so nothing was done. Try again later.")
	case errors.Is(why, errNoToken):
		challenge = a.noToken
	}
	call.ResponseHeader.Set("WWW-Authenticate", challenge)
	return connect.NewError(connect.CodeUnauthenticated, "The call needs a valid access token. Sign in and repeat it.")
}

// FollowOut hears when a neighbour refuses the token of the program itself.
func (*Auth) FollowOut(ctx context.Context, _ *unisono.Outgoing) (context.Context, func(unisono.End)) {
	if own, has := ctx.Value(ownKey{}).(*OwnToken); has {
		return ctx, own.goesOut()
	}
	return ctx, nil
}

// Send takes along the token of the program, where the context says that it calls in its own name, or that of
// whoever has called.
func (*Auth) Send(ctx context.Context, header *connect.Header) error {
	if own, has := ctx.Value(ownKey{}).(*OwnToken); has {
		token, err := own.Get(ctx)
		if err != nil {
			return err
		}
		header.Set("Authorization", token.Header())
	} else if caller, known := ctx.Value(callerKey{}).(*Caller); known {
		header.Set("Authorization", caller.token.Header())
	}
	return nil
}

// parts are the program and the path in an address such as `https://library.example/mcp`.
func parts(address string) (program, path string, is bool) {
	read, err := url.Parse(address)
	if err != nil || read.Scheme != "https" && read.Scheme != "http" || read.Hostname() == "" ||
		read.User != nil || strings.ContainsAny(address, "?#%") {
		return "", "", false
	}
	path = strings.TrimRight(read.Path, "/")
	if path != "" {
		for name := range strings.SplitSeq(path[1:], "/") {
			if name == "" || name == "." || name == ".." || strings.ContainsFunc(name, isOdd) {
				return "", "", false
			}
		}
	}
	return read.Scheme + "://" + read.Host, path, !strings.ContainsFunc(read.Host, func(one rune) bool {
		return isOdd(one) && !strings.ContainsRune(":[]", one)
	})
}

func isOdd(one rune) bool {
	plain := 'a' <= one && one <= 'z' || 'A' <= one && one <= 'Z' || '0' <= one && one <= '9' ||
		strings.ContainsRune("-._~", one)
	return !plain
}
