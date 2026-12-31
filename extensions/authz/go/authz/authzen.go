package authz

import (
	"cmp"
	"context"
	"encoding/json/jsontext"
	"encoding/json/v2"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"unicode"

	"go.opentelemetry.io/otel/trace"

	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/extensions/internal/go/question"
	"github.com/amsokol/unisono/library/go/unisono"
)

// Settings say whom to ask. The first two every program has to say.
type Settings struct {
	// Address is where whoever decides is asked, by AuthZEN 1.0: `https://rights.example`. What the standard has behind
	// it, `/access/v1/evaluation`, is added here. One at `http://` is for a network that is trusted: whoever listens
	// there reads who does what, and could answer.
	Address string
	// Everything is what a permission is about when the contract names no thing for it, as AuthZEN wants one in each
	// question. The program names itself, or what it is a part of: `authz.Thing{Type: "application", ID: "library"}`.
	Everything Thing
	// Own is how the program says to whoever decides who it is, and nil when they do not want to know that.
	Own *auth.OwnToken
}

// A service is one that answers by AuthZEN.
type service struct {
	client     *http.Client
	address    string
	everything Thing
	own        *auth.OwnToken
}

func newService(settings Settings) (*service, error) {
	read, err := url.Parse(settings.Address)
	if err != nil || read.Scheme != "https" && read.Scheme != "http" || read.Hostname() == "" ||
		read.User != nil || strings.ContainsAny(settings.Address, "?#") {
		// It is not repeated: a password may stand in it.
		return nil, errors.New("the address of whoever decides looks like https://rights.example, " +
			"with no name before the host and nothing behind ? or #")
	}
	if settings.Everything.Type == "" || settings.Everything.ID == "" {
		return nil, errors.New("a permission for everything needs a kind and a number of what that is, " +
			`such as "application" and "library"`)
	}
	return &service{
		client: question.Client(), address: strings.TrimRight(settings.Address, "/"),
		everything: settings.Everything, own: settings.Own,
	}, nil
}

// These are the words of the standard.
type (
	subject struct {
		Type       string             `json:"type"`
		ID         string             `json:"id"`
		Properties *subjectProperties `json:"properties,omitempty"`
	}
	subjectProperties struct {
		// Client is the program that the caller uses.
		Client string `json:"client"`
	}
	resource struct {
		Type string `json:"type"`
		ID   string `json:"id"`
	}
	action struct {
		Name       string           `json:"name"`
		Properties actionProperties `json:"properties"`
	}
	actionProperties struct {
		// To is what the caller wants of what the permission is about: to `call` it, or only to `see` that it is there.
		To string `json:"to"`
	}
	evaluation struct {
		Subject  *subject  `json:"subject,omitempty"`
		Action   *action   `json:"action,omitempty"`
		Resource *resource `json:"resource,omitempty"`
	}
	evaluations struct {
		evaluation `json:",inline"`

		Evaluations []evaluation `json:"evaluations"`
	}
	answer struct {
		// Decision is nil when nothing was decided.
		Decision *bool          `json:"decision"`
		Context  jsontext.Value `json:"context"`
	}
	answers struct {
		Evaluations []answer `json:"evaluations"`
	}
)

func (s *service) evaluationOf(asked *Question) evaluation {
	who := &subject{Type: "user", ID: asked.Caller.ID}
	if asked.Caller.Client != "" {
		who.Properties = &subjectProperties{Client: asked.Caller.Client}
	}
	what := &action{Name: asked.Permission, Properties: actionProperties{To: "call"}}
	if asked.IsToSee {
		what.Properties.To = "see"
	}
	on := cmp.Or(asked.On, s.everything)
	return evaluation{Subject: who, Action: what, Resource: &resource{Type: on.Type, ID: on.ID}}
}

// errNotKnown tells that whoever decides answers one question at a time.
var errNotKnown = errors.New("it knows no list of questions")

func (s *service) decide(ctx context.Context, questions []Question) ([]decision, error) {
	if len(questions) > 1 {
		said, err := s.askAtOnce(ctx, questions)
		if !errors.Is(err, errNotKnown) {
			return said, err
		}
	}
	return s.askEach(ctx, questions)
}

// askAtOnce asks in one message. The questions are of one caller and about everything, so only what they want
// differs.
func (s *service) askAtOnce(ctx context.Context, questions []Question) ([]decision, error) {
	all := evaluations{evaluation: s.evaluationOf(&questions[0])}
	all.Action = nil
	for _, one := range questions {
		all.Evaluations = append(all.Evaluations, evaluation{Action: s.evaluationOf(&one).Action})
	}
	var said answers
	if err := s.ask(ctx, "/access/v1/evaluations", all, &said); err != nil {
		return nil, err
	}
	decisions := make([]decision, 0, len(said.Evaluations))
	for _, one := range said.Evaluations {
		decided, err := one.decision()
		if err != nil {
			return nil, err
		}
		decisions = append(decisions, decided)
	}
	return decisions, nil
}

// atOnce is how many questions go to whoever takes only one in a message, side by side.
const atOnce = 8

func (s *service) askEach(ctx context.Context, questions []Question) ([]decision, error) {
	ctx, stop := context.WithCancelCause(ctx)
	defer stop(nil)
	decisions, places := make([]decision, len(questions)), make(chan struct{}, atOnce)
	var all sync.WaitGroup
	for place, one := range questions {
		places <- struct{}{}
		all.Go(func() {
			defer func() { <-places }()
			var (
				said answer
				err  = s.ask(ctx, "/access/v1/evaluation", s.evaluationOf(&one), &said)
			)
			if err == nil {
				decisions[place], err = said.decision()
			}
			if err != nil {
				// Without this one there is no list, so the others need not be asked. The first error is kept.
				stop(err)
			}
		})
	}
	all.Wait()
	return decisions, context.Cause(ctx)
}

func (a answer) decision() (decision, error) {
	if a.Decision == nil {
		return decision{}, errors.New("an answer has no `decision`")
	}
	if len(a.Context) == 0 || a.Context.Kind() == jsontext.KindNull {
		return decision{isYes: *a.Decision}, nil
	}
	if err := a.Context.Compact(); err != nil {
		return decision{}, err
	}
	return decision{isYes: *a.Decision, why: shortened(string(a.Context))}, nil
}

// ask sends one message, and reads what comes back into said.
func (s *service) ask(ctx context.Context, path string, asked, said any) error {
	body, err := json.Marshal(asked)
	if err != nil {
		return err
	}
	header := http.Header{"Content-Type": {"application/json"}}
	if trace, known := unisono.TraceOf(ctx); known {
		header.Set("X-Request-ID", trace.ID)
	}
	var token auth.Token
	if s.own != nil {
		if token, err = s.own.Get(ctx); err != nil {
			return err
		}
		header.Set("Authorization", token.Header())
	}
	tracer := trace.SpanFromContext(ctx).TracerProvider().Tracer("github.com/amsokol/unisono/extensions/authz/go/authz")
	message := question.Question{Method: http.MethodPost, Address: s.address + path, Header: header, Body: body}
	return message.Ask(ctx, s.client, tracer, func(place string, status int, come []byte) error {
		if status == http.StatusUnauthorized && s.own != nil {
			s.own.Forget(token)
		}
		if _, secret, has := strings.Cut(token.Header(), " "); has && strings.Contains(string(come), secret) {
			// What they say comes into the log.
			return fmt.Errorf("%s answered %d and sent back the token of the program", place, status)
		}
		switch status {
		case http.StatusOK:
			if json.Unmarshal(come, said) != nil {
				return fmt.Errorf("the answer of %s is none of AuthZEN, where `decision` is true or false", place)
			}
			return nil
		case http.StatusNotFound, http.StatusMethodNotAllowed, http.StatusNotImplemented:
			if _, isList := said.(*answers); isList {
				return errNotKnown
			}
		}
		return errors.New(strings.TrimRight(fmt.Sprintf("%s answered %d: %s", place, status, shortened(string(come))), ": "))
	})
}

// longest is how many bytes of what somebody else has said come into the log.
const longest = 300

func shortened(text string) string {
	return strings.TrimSpace(strings.Map(func(one rune) rune {
		if !unicode.IsPrint(one) {
			return ' '
		}
		return one
	}, strings.ToValidUTF8(text[:min(len(text), longest)], "")))
}
