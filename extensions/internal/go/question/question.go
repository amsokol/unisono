// Package question is how our extensions ask a service that others run over HTTP: whom they ask, for how long, and what
// of it the chain of calls and the log get to know.
package question

import (
	"bytes"
	"cmp"
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"io"
	"maps"
	"net"
	"net/http"
	"net/url"
	"strconv"
	"time"

	"go.opentelemetry.io/otel/attribute"
	"go.opentelemetry.io/otel/codes"
	"go.opentelemetry.io/otel/trace"
)

// Longest is how long an answer may take. Then there is none.
const Longest = 3 * time.Second

// Client is one that asks a service on which it depends who may do what: the issuer of the tokens, or whoever decides.
func Client() *http.Client {
	return &http.Client{
		Timeout: Longest,
		// Else an answer could send the secret of the program anywhere.
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		// That of Go would take a proxy from the environment, and it could give any answer.
		// Without a number Go keeps two connections, and makes a new one for almost every question of many at once.
		Transport: &http.Transport{IdleConnTimeout: 90 * time.Second, MaxIdleConnsPerHost: 100, ForceAttemptHTTP2: true},
	}
}

// MostOfAnAnswer is how much of it is read: an issuer has a few keys, a token fits into a header, and a decision is one
// word.
const MostOfAnAnswer = 1 << 20

// A Question is what is asked, and where.
type Question struct {
	Method, Address string
	// Header has what goes along, and is nil when nothing does.
	Header http.Header
	Body   []byte
}

// Ask asks and reads the answer, as one step in the chain of the call that asks. The step says where the question went
// and how it ended, and nothing of what either side has said, nor what may be a secret in the address. An address that
// is wrong the error does not repeat: it may be a secret that stands in the wrong place. Whoever reads hears which place
// has answered, as an error may name it.
func (q *Question) Ask(ctx context.Context, client *http.Client, tracer trace.Tracer, read func(place string, status int, said []byte) error) error {
	question, err := http.NewRequestWithContext(ctx, q.Method, q.Address, bytes.NewReader(q.Body))
	if err != nil || question.URL.Host == "" || question.URL.Scheme != "https" && question.URL.Scheme != "http" {
		return errors.New("the address is none of http:// or https://")
	}
	maps.Copy(question.Header, q.Header)
	port, err := strconv.Atoi(question.URL.Port())
	if err != nil {
		port = map[string]int{"http": 80, "https": 443}[question.URL.Scheme]
	}
	ctx, step := tracer.Start(ctx,
		question.Method+" "+cmp.Or(question.URL.EscapedPath(), "/"), trace.WithSpanKind(trace.SpanKindClient), trace.WithAttributes(
			attribute.String("http.request.method", question.Method),
			attribute.String("server.address", question.URL.Hostname()), attribute.Int("server.port", port)))
	defer step.End()
	status, said, err := answerTo(client, question.WithContext(ctx))
	if status != 0 {
		step.SetAttributes(attribute.Int("http.response.status_code", status))
	}
	why, place := kindOf(err), placeOf(question.URL)
	if err != nil {
		err = fmt.Errorf("%s: %w", place, withoutAnswer(err))
	} else if err = read(place, status, said); err != nil {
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

func answerTo(client *http.Client, question *http.Request) (status int, said []byte, err error) {
	question.Header.Set("Accept", "application/json")
	answer, err := client.Do(question)
	if err != nil {
		return 0, nil, err
	}
	defer func() { _ = answer.Body.Close() }()
	said, err = io.ReadAll(io.LimitReader(answer.Body, MostOfAnAnswer))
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

// placeOf leaves out what may be a secret: a name with a password, and what stands behind the `?`.
func placeOf(address *url.URL) string { return address.Scheme + "://" + address.Host + address.Path }

// withoutAnswer gives of an error of net/http only what is said of the way there. In others it quotes what has
// come, and whoever answers, or sits in between, may send back what it was sent: the secret of the program.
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
