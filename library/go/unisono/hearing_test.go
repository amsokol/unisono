package unisono

import (
	"math"
	"testing"
)

// A contract may allow as many events as there are numbers.
func TestAListenerAsksForMoreUpToTheMost(t *testing.T) {
	t.Parallel()
	for _, one := range []struct{ next, most, expected int32 }{
		{1, 1, 1},
		{1, 100, 2},
		{50, 100, 100},
		{51, 100, 100},
		{100, 100, 100},
		{math.MaxInt32, math.MaxInt32, math.MaxInt32},
		{1 << 30, math.MaxInt32, math.MaxInt32},
		{1 << 29, math.MaxInt32, 1 << 30},
	} {
		if more := more(one.next, one.most); more != one.expected {
			t.Errorf("after %d of at most %d come %d, and %d are expected", one.next, one.most, more, one.expected)
		}
	}
}
