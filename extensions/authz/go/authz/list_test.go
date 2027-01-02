package authz

import (
	"io"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"github.com/amsokol/unisono/extensions/auth/go/auth"
)

// A list that was not taken once may be taken later: there is another version of whoever decides, or they have learned the
// permission that they did not know.
func TestAListIsTriedAgainAfterAWhile(t *testing.T) {
	t.Parallel()
	var lists atomic.Int32
	decides := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		switch {
		case request.URL.Path == "/access/v1/evaluation":
			_, _ = io.WriteString(writer, `{"decision":true}`)
		case lists.Add(1) == 1:
			writer.WriteHeader(http.StatusNotFound)
		default:
			_, _ = io.WriteString(writer, `{"evaluations":[{"decision":true},{"decision":true}]}`)
		}
	}))
	defer decides.Close()
	service, err := newService(Settings{Address: decides.URL, Everything: Thing{Type: "application", ID: "library"}})
	if err != nil {
		t.Fatal(err)
	}
	asked := &Question{Caller: &auth.Caller{ID: "anna"}, Permissions: []string{"books.read", "loans.lend"}}
	expect := func(when string, answers int, all int32) {
		t.Helper()
		said, err := service.decide(t.Context(), asked, []string{"loans.lend"})
		if err != nil || !said["loans.lend"].isYes || len(said) != answers || lists.Load() != all {
			t.Errorf("%s: %v, %v, after %d lists", when, said, err, lists.Load())
		}
	}
	expect("the first time", 1, 1)
	expect("the next time", 1, 1)
	if left := time.Until(time.Unix(0, service.oneByOne.Load())); left > time.Minute || left < 50*time.Second {
		t.Errorf("a list is tried again in %s", left)
	}
	service.oneByOne.Store(time.Now().UnixNano())
	expect("after a minute", 2, 2)
	expect("and from then on", 2, 3)
}
