package auth

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"slices"
	"strings"

	"go.opentelemetry.io/otel/trace"

	"github.com/amsokol/unisono/extensions/internal/go/question"
)

// place is where the issuer has something: at an address, or where the document says it in which this issuer
// describes itself.
type place struct{ address, saidBy string }

// described is the document of OpenID Connect Discovery, as far as it is needed here.
type described struct {
	Issuer string `json:"issuer"`
	// Its public keys.
	Keys string `json:"jwks_uri"`
	// Where it gives out tokens.
	Tokens string `json:"token_endpoint"`
	// How a program that asks for one may prove who it is.
	Ways []string `json:"token_endpoint_auth_methods_supported"`
}

// takesTheSecretInTheMessage tells whether the secret of a program may stand in its message. If the issuer does
// not say how it takes one, it has to stand in the header: RFC 8414 has it so.
func (d *described) takesTheSecretInTheMessage() bool {
	return slices.Contains(d.Ways, "client_secret_post")
}

// find gives the address itself, and the document when it was read for it. What the document calls the address is
// for whoever mends it.
func (p place) find(ctx context.Context, issuer *http.Client, name string, of func(*described) string) (string, *described, error) {
	if p.saidBy == "" {
		return p.address, nil, nil
	}
	said := &described{}
	document := strings.TrimRight(p.saidBy, "/") + "/.well-known/openid-configuration"
	if err := readFrom(ctx, issuer, document, said); err != nil {
		return "", nil, err
	}
	if said.Issuer != p.saidBy {
		return "", nil, fmt.Errorf("the document of the issuer is that of another one, %q", said.Issuer)
	}
	address := of(said)
	if address == "" {
		return "", nil, fmt.Errorf("the document of the issuer has no such address: %s", name)
	}
	// Else whoever sits in between could change the keys, or read the secret of a program.
	if isSecure(said.Issuer) && !isSecure(address) {
		return "", nil, fmt.Errorf("the issuer is at https://, and what its document names is not: %q", address)
	}
	return address, said, nil
}

func isSecure(address string) bool {
	scheme, _, has := strings.Cut(address, "://")
	return has && strings.EqualFold(scheme, "https")
}

func readFrom(ctx context.Context, issuer *http.Client, address string, into any) error {
	asked := question.Question{Method: http.MethodGet, Address: address}
	return asked.Ask(ctx, issuer, tracer(ctx), func(place string, status int, said []byte) error {
		if status != http.StatusOK {
			return fmt.Errorf("%s answered %d", place, status)
		}
		if err := json.Unmarshal(said, into); err != nil {
			return fmt.Errorf("what %s answered is not what it should be", place)
		}
		return nil
	})
}

// tracer makes steps for whoever makes the step around them. When nobody does, nobody takes them either.
func tracer(ctx context.Context) trace.Tracer {
	return trace.SpanFromContext(ctx).TracerProvider().Tracer("github.com/amsokol/unisono/extensions/auth/go/auth")
}

// turnOf waits for the turn to ask the issuer. While another call asks, the wait for its answer is a step of this one:
// else nobody could see what it waited for.
func turnOf(ctx context.Context, turn chan struct{}) error {
	select {
	case turn <- struct{}{}:
		return nil
	default:
	}
	_, step := tracer(ctx).Start(ctx, "wait for the issuer")
	defer step.End()
	select {
	case turn <- struct{}{}:
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}
