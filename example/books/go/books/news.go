package books

import (
	"fmt"
	"strconv"
	"strings"
	"time"

	"connectrpc.com/connect/v2"
)

// usually is how many events are told at once when whoever calls does not say it. The contract tells of it.
const usually = 100

// news are events in the order in which they happened. The mark after one is its place here, and 0 stands before all.
type news[Event any] struct {
	// begun is when the program has started. All stands in memory, so the numbers begin anew then, and this tells the
	// marks and the events of now from those that somebody has from before.
	begun int64
	all   []Event
}

func newNews[Event any]() news[Event] { return news[Event]{begun: time.Now().UnixMilli()} }

// add tells of one more event, which gets this number, and gives it back.
func (n *news[Event]) add(event func(number string) Event) Event {
	one := event(n.mark(len(n.all) + 1))
	n.all = append(n.all, one)
	return one
}

// A question for what is new, as every contract has it.
type question interface {
	HasAfter() bool
	GetAfter() string
	HasLimit() bool
	GetLimit() int32
}

// since gives the events since the mark of the question that fit, and the mark behind them.
func (n *news[Event]) since(asked question, fits func(Event) bool) ([]Event, string, error) {
	mark := len(n.all)
	if !asked.HasAfter() {
		return nil, n.mark(mark), nil
	}
	after, is := n.place(asked.GetAfter())
	if !is {
		return nil, "", connect.NewError(connect.CodeOutOfRange, "Nobody knows any more what came after this mark.")
	}
	limit := usually
	if asked.HasLimit() {
		limit = int(asked.GetLimit())
	}
	var found []Event
	for place, one := range n.all[after:] {
		if !fits(one) {
			continue
		}
		found = append(found, one)
		if len(found) == limit {
			mark = after + place + 1
			break
		}
	}
	return found, n.mark(mark), nil
}

func (n *news[Event]) mark(place int) string { return fmt.Sprintf("%d-%d", n.begun, place) }

// place is the one that a mark names, when it is one of now.
func (n *news[Event]) place(mark string) (int, bool) {
	begun, place, _ := strings.Cut(mark, "-")
	number, err := strconv.Atoi(place)
	return number, err == nil && begun == strconv.FormatInt(n.begun, 10) && 0 <= number && number <= len(n.all)
}
