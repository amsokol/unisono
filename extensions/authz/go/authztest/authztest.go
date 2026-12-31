// Package authztest is somebody who decides who may do what, made up for tests. It speaks AuthZEN, and answers a
// question that is not one of that standard with an error.
package authztest

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"slices"
	"sync"
	"testing"
	"time"

	"github.com/amsokol/unisono/extensions/authz/go/authz"
)

// Rights are who may do what. At first nobody may do anything.
type Rights struct {
	// URL is where they are asked: [authz.Settings.Address].
	URL string

	mu    sync.Mutex
	given []right
	asked []Asked
	// What it does in place of an answer, and how long that takes.
	instead http.HandlerFunc
	wait    time.Duration
	isAlone bool
	// Whether everybody may do everything.
	isForAll bool
}

type right struct {
	person, permission string
	on                 authz.Thing
	// It is `call` or `see`.
	to string
}

// Asked is one message that has come: one question, or many at once.
type Asked struct {
	// Path is the address behind URL, such as `/access/v1/evaluation`.
	Path   string
	Header http.Header
	Body   string
}

// Start starts it, until the test ends.
func Start(t testing.TB) *Rights {
	t.Helper()
	rights := &Rights{}
	server := httptest.NewServer(rights)
	t.Cleanup(server.Close)
	rights.URL = server.URL
	return rights
}

// Give gives a person a permission on one thing, to call and to see. The one on everything is that on
// [authz.Settings.Everything].
func (r *Rights) Give(person, permission string, on authz.Thing) {
	r.GiveToCall(person, permission, on)
	r.GiveToSee(person, permission, on)
}

// GiveToCall gives one that is only to call: whoever has it does not find the method in a list by it.
func (r *Rights) GiveToCall(person, permission string, on authz.Thing) {
	r.give(right{person, permission, on, "call"})
}

// GiveToSee gives one that is only to see that a method is there.
func (r *Rights) GiveToSee(person, permission string, on authz.Thing) {
	r.give(right{person, permission, on, "see"})
}

func (r *Rights) give(right right) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.given = append(r.given, right)
}

// GiveAll gives everybody every permission on everything, for a test that is about something else.
func (r *Rights) GiveAll() {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.isForAll = true
}

// TakeAll takes every permission away.
func (r *Rights) TakeAll() {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.given, r.isForAll = nil, false
}

// OneByOne lets it answer one question at a time, as somebody does who knows only that part of the standard.
func (r *Rights) OneByOne() {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.isAlone = true
}

// AnswerWith lets it answer everything with this, and with nil as it did before.
func (r *Rights) AnswerWith(instead http.HandlerFunc) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.instead = instead
}

// AnswerAfter lets it take so long for each answer.
func (r *Rights) AnswerAfter(wait time.Duration) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.wait = wait
}

// Asked gives the messages that have come since the last time.
func (r *Rights) Asked() []Asked {
	r.mu.Lock()
	defer r.mu.Unlock()
	asked := r.asked
	r.asked = nil
	return asked
}

type entity struct {
	Type *string `json:"type"`
	ID   *string `json:"id"`
}

type question struct {
	Subject  *entity `json:"subject"`
	Resource *entity `json:"resource"`
	Action   *struct {
		Name       *string `json:"name"`
		Properties struct {
			To string `json:"to"`
		} `json:"properties"`
	} `json:"action"`
}

// isWhole tells whether it has all that the standard wants, and says whether it is to call or to see.
func (q question) isWhole() bool {
	return q.Subject != nil && q.Subject.Type != nil && q.Subject.ID != nil &&
		q.Resource != nil && q.Resource.Type != nil && q.Resource.ID != nil && q.Action != nil && q.Action.Name != nil && q.Action.Properties.To != ""
}

type decision struct {
	Decision bool `json:"decision"`
}

// ServeHTTP answers a question.
func (r *Rights) ServeHTTP(writer http.ResponseWriter, request *http.Request) {
	var body json.RawMessage
	if err := json.NewDecoder(request.Body).Decode(&body); err != nil {
		http.Error(writer, "this is no JSON", http.StatusBadRequest)
		return
	}
	r.mu.Lock()
	r.asked = append(r.asked, Asked{Path: request.URL.Path, Header: request.Header.Clone(), Body: string(body)})
	instead, wait, isAlone := r.instead, r.wait, r.isAlone
	r.mu.Unlock()
	select {
	case <-time.After(wait):
	case <-request.Context().Done():
		return
	}
	switch {
	case instead != nil:
		instead(writer, request)
	case request.Method != http.MethodPost || request.Header.Get("Content-Type") != "application/json":
		http.Error(writer, "a question comes with POST and as application/json", http.StatusBadRequest)
	case request.URL.Path == "/access/v1/evaluation":
		var one question
		if err := json.Unmarshal(body, &one); err != nil || !one.isWhole() {
			http.Error(writer, "a question has a subject, an action and a resource", http.StatusBadRequest)
			return
		}
		tell(writer, decision{r.may(one)})
	case request.URL.Path == "/access/v1/evaluations" && !isAlone:
		r.answerMany(writer, body)
	default:
		http.NotFound(writer, request)
	}
}

func (r *Rights) answerMany(writer http.ResponseWriter, body []byte) {
	var all struct {
		question
		Evaluations []question `json:"evaluations"`
	}
	if err := json.Unmarshal(body, &all); err != nil {
		http.Error(writer, "these are no questions", http.StatusBadRequest)
		return
	}
	var answers struct {
		Evaluations []decision `json:"evaluations"`
	}
	for _, one := range all.Evaluations {
		// What one does not say, stands above.
		if one.Subject == nil {
			one.Subject = all.Subject
		}
		if one.Resource == nil {
			one.Resource = all.Resource
		}
		if one.Action == nil {
			one.Action = all.Action
		}
		if !one.isWhole() {
			http.Error(writer, "a question has a subject, an action and a resource", http.StatusBadRequest)
			return
		}
		answers.Evaluations = append(answers.Evaluations, decision{r.may(one)})
	}
	tell(writer, answers)
}

func (r *Rights) may(one question) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.isForAll || *one.Subject.Type == "user" && slices.Contains(r.given, right{
		*one.Subject.ID, *one.Action.Name, authz.Thing{Type: *one.Resource.Type, ID: *one.Resource.ID}, one.Action.Properties.To,
	})
}

func tell(writer http.ResponseWriter, said any) {
	writer.Header().Set("Content-Type", "application/json")
	// Whoever has asked may be gone.
	_ = json.NewEncoder(writer).Encode(said)
}
