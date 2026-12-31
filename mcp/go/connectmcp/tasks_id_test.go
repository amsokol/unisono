package connectmcp

import (
	"strings"
	"testing"
	"time"
)

func TestAnIDIsReadAsItWasWritten(t *testing.T) {
	t.Parallel()
	for _, id := range []taskID{
		{"Bind", 1_798_646_400, "7"},
		{"Bind", 1_798_646_400, "7/b"},
		{"library.Bind", 1_798_646_400, "a number. With words"},
		{"Bind", 0, "номер"},
		{"Bind", lastSecond, "7"},
	} {
		written := id.String()
		// It stands in a header too, and some clients take no spaces and no other letters.
		if strings.ContainsFunc(written, func(one rune) bool { return one <= ' ' || one > '~' }) {
			t.Errorf("not for a header: %s", written)
		}
		if read, isOne := readTaskID(written); !isOne || *read != id {
			t.Errorf("%s: %v", written, read)
		}
	}
	// The same as in Rust, so that a program in one language answers for the task of one in the other.
	if written := (&taskID{"OrderBook", 1_798_646_400, "order-1"}).String(); written != "OrderBook.1798646400.b3JkZXItMQ" {
		t.Error(written)
	}
	// These two letters are others in the Base64 that is not for addresses.
	if written := (&taskID{"OrderBook", 1_798_646_400, "order?1>~"}).String(); written != "OrderBook.1798646400.b3JkZXI_MT5-" {
		t.Error(written)
	}
	for _, wrong := range []string{
		"", "Bind", "Bind.1", "Bind.1.7/b", "Bind.1.-w", "Bind.-1.Nw", "Bind.soon.Nw",
		// Another text for the same number.
		"Bind.1.Nx",
		// No calendar has these.
		"Bind.999999999999999.Nw", "Bind.18446744073709551615.Nw",
	} {
		if read, isOne := readTaskID(wrong); isOne {
			t.Errorf("%s: %v", wrong, read)
		}
	}
}

// Its beginning stays the same however often somebody asks.
func TestATaskKnowsWhenItWasBegun(t *testing.T) {
	t.Parallel()
	id, _ := readTaskID("Bind.1600000000.Nw")
	now := time.Date(2026, time.December, 31, 23, 0, 0, 999, time.FixedZone("", 3600))
	task := id.task(now)
	if task["createdAt"] != "2020-09-13T12:26:40Z" || task["lastUpdatedAt"] != "2026-12-31T22:00:00Z" || task["pollIntervalMs"] != int64(30_000) {
		t.Errorf("%v", task)
	}
}

func TestWhatTakesLongIsAskedForLessOften(t *testing.T) {
	t.Parallel()
	for age, seconds := range map[time.Duration]time.Duration{-1: 2, 0: 2, 59: 2, 60: 10, 599: 10, 600: 30, 1_000_000: 30} {
		if wait := askAgain(age * time.Second); wait != seconds*time.Second {
			t.Errorf("after %d seconds: %v", age, wait)
		}
	}
}
