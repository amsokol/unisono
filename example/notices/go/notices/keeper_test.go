package notices

import (
	"strconv"
	"sync"
	"testing"
)

// Else one of them would write over what the other has done.
func TestWhatTwoCopiesChangeAtTheSameTimeIsAllThere(t *testing.T) {
	t.Parallel()
	const copies, changes = 4, 50
	folder := t.TempDir()
	var all sync.WaitGroup
	for copy := range copies {
		kept, err := openKeeper(folder)
		if err != nil {
			t.Fatal(err)
		}
		all.Go(func() {
			for change := range changes {
				wanted := wish{strconv.Itoa(copy), strconv.Itoa(change)}
				has, err := kept.change(func(now *state) (bool, error) {
					now.Wishes = append(now.Wishes, wanted)
					return true, nil
				})
				if err != nil || !has {
					t.Error(has, err)
				}
			}
		})
	}
	all.Wait()
	kept, err := openKeeper(folder)
	if err != nil {
		t.Fatal(err)
	}
	now, err := kept.now()
	if err != nil {
		t.Fatal(err)
	}
	seen := map[wish]bool{}
	for _, one := range now.Wishes {
		seen[one] = true
	}
	if len(seen) != copies*changes || len(now.Wishes) != len(seen) {
		t.Errorf("%d wishes, and %d of them different", len(now.Wishes), len(seen))
	}
}
