package signin

import (
	"cmp"
	"context"
	"crypto/tls"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"time"

	"go.opentelemetry.io/otel/attribute"
	"go.opentelemetry.io/otel/codes"
	"go.opentelemetry.io/otel/trace"
)

// client is the one that asks the issuer.
func client() *http.Client {
	return &http.Client{
		Timeout: 3 * time.Second,
		// Else an answer could send the secret of the program anywhere.
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		// That of Go would take a proxy from the environment, and it would choose who signs in.
		Transport: &http.Transport{IdleConnTimeout: 90 * time.Second, ForceAttemptHTTP2: true},
	}
}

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
	question, err := newQuestion(ctx, http.MethodGet, address, http.NoBody)
	if err != nil {
		return err
	}
	return ask(issuer, question, func(status int, said []byte) error {
		if status != http.StatusOK {
			return fmt.Errorf("%s answered %d", placeOf(question.URL), status)
		}
		if err := json.Unmarshal(said, into); err != nil {
			return fmt.Errorf("what %s answered is not what it should be", placeOf(question.URL))
		}
		return nil
	})
}

// mostOfAnAnswer is how much of it is read: an issuer has a few keys, and a token fits into a header.
const mostOfAnAnswer = 1 << 20

// newQuestion does not repeat an address that is wrong: it may be a secret that stands in the wrong place.
func newQuestion(ctx context.Context, method, address string, body io.Reader) (*http.Request, error) {
	question, err := http.NewRequestWithContext(ctx, method, address, body)
	if err != nil || question.URL.Host == "" || question.URL.Scheme != "https" && question.URL.Scheme != "http" {
		return nil, errors.New("an address of the issuer is none of http:// or https://")
	}
	return question, nil
}

// ask asks the issuer and reads its answer, as one step in the chain of the call that asks. The step says where the
// question went and how it ended, and nothing of what either side has said, nor what may be a secret in the address.
func ask(issuer *http.Client, question *http.Request, read func(status int, said []byte) error) error {
	port, err := strconv.Atoi(question.URL.Port())
	if err != nil {
		port = map[string]int{"http": 80, "https": 443}[question.URL.Scheme]
	}
	ctx, step := tracer(question.Context()).Start(question.Context(),
		question.Method+" "+cmp.Or(question.URL.EscapedPath(), "/"), trace.WithSpanKind(trace.SpanKindClient), trace.WithAttributes(
			attribute.String("http.request.method", question.Method),
			attribute.String("server.address", question.URL.Hostname()), attribute.Int("server.port", port)))
	defer step.End()
	status, said, err := answerTo(issuer, question.WithContext(ctx))
	if status != 0 {
		step.SetAttributes(attribute.Int("http.response.status_code", status))
	}
	why := kindOf(err)
	if err != nil {
		err = fmt.Errorf("%s: %w", placeOf(question.URL), withoutAnswer(err))
	} else if err = read(status, said); err != nil {
		why = "_OTHER"
	}
	if status >= http.StatusBadRequest {
		why = strconv.Itoa(status)
	}
	if err != nil {
		step.SetAttributes(attribute.String("error.type", why))
		step.SetStatus(codes.Error, "")
	}
	return err
}

func answerTo(issuer *http.Client, question *http.Request) (status int, said []byte, err error) {
	question.Header.Set("Accept", "application/json")
	answer, err := issuer.Do(question)
	if err != nil {
		return 0, nil, err
	}
	defer func() { _ = answer.Body.Close() }()
	said, err = io.ReadAll(io.LimitReader(answer.Body, mostOfAnAnswer))
	return answer.StatusCode, said, err
}

// kindOf says what kind of error keeps an answer from coming.
func kindOf(err error) string {
	var (
		late        net.Error
		way         *net.OpError
		certificate *tls.CertificateVerificationError
	)
	switch {
	case errors.As(err, &late) && late.Timeout():
		return "timeout"
	case errors.As(err, &way) && way.Op == "dial", errors.As(err, &certificate), errors.Is(err, http.ErrSchemeMismatch):
		return "connect"
	default:
		return "_OTHER"
	}
}

// tracer makes steps for whoever makes the step around them. When nobody does, nobody takes them either.
func tracer(ctx context.Context) trace.Tracer {
	return trace.SpanFromContext(ctx).TracerProvider().Tracer("github.com/amsokol/unisono/extensions/sign-in/go/signin")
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

// placeOf leaves out what may be a secret: a name with a password, and what stands behind the `?`.
func placeOf(address *url.URL) string { return address.Scheme + "://" + address.Host + address.Path }

// withoutAnswer gives of an error of net/http only what is said of the way to the issuer. In others it quotes what has
// come, and an issuer, or whoever sits in between, may send back what it was sent: the secret of the program.
func withoutAnswer(err error) error {
	for _, known := range []error{
		context.DeadlineExceeded, context.Canceled, http.ErrSchemeMismatch, io.ErrUnexpectedEOF, io.EOF,
	} {
		if errors.Is(err, known) {
			return known
		}
	}
	// It could not be reached, or has broken off.
	if way := (*net.OpError)(nil); errors.As(err, &way) {
		return way
	}
	// Its certificate is not good.
	if certificate := (*tls.CertificateVerificationError)(nil); errors.As(err, &certificate) {
		return certificate
	}
	return errors.New("its answer cannot be read")
}
