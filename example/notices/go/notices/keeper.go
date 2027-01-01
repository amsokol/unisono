package notices

import (
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"sync"
)

// state is all that the component keeps. What a listener has done stands beside its mark, so both are kept together or
// neither of them is.
type state struct {
	// Marks say how far each listener has come, by its name. Each has one of its own: with the same one for two of them
	// the one would pass over what the other has not heard yet.
	Marks   map[string]string `json:"marks"`
	Wishes  []wish            `json:"wishes"`
	Letters []written         `json:"letters"`
}

// wish is that of somebody who waits for a book.
type wish struct {
	Reader string `json:"reader"`
	BookID string `json:"book_id"`
}

// written is a letter to a reader, as the contract has it in JSON.
type written struct {
	Reader string          `json:"reader"`
	Letter json.RawMessage `json:"letter"`
}

// keeper keeps the state in a folder, and several copies of the program may have the same one. Each new state is a file with
// the next number, and a file with the same name can be made only once. So when two of them change something at the same
// time, one comes too late: it reads what the other has made of it, and decides again.
//
// The files stay, and each of them holds everything: that is enough to show it. A component that runs for long takes a
// database, where a transaction does the same.
type keeper struct {
	folder string

	mu sync.Mutex
	// The last state that this copy knows, and its number.
	number int
	last   []byte
}

func openKeeper(folder string) (*keeper, error) {
	if folder == "" {
		return nil, errors.New("the folder for what the notices keep is not said")
	}
	return &keeper{folder: folder, last: []byte("{}")}, os.MkdirAll(folder, 0o700)
}

func (k *keeper) file(number int) string {
	return filepath.Join(k.folder, fmt.Sprintf("%d.json", number))
}

// now gives how things stand. Whoever gets it may change it: it is theirs.
func (k *keeper) now() (*state, error) {
	k.mu.Lock()
	defer k.mu.Unlock()
	return k.read()
}

func (k *keeper) read() (*state, error) {
	for {
		next, err := os.ReadFile(k.file(k.number + 1))
		if errors.Is(err, fs.ErrNotExist) {
			break
		}
		if err != nil {
			return nil, err
		}
		k.number, k.last = k.number+1, next
	}
	now := &state{Marks: map[string]string{}}
	return now, json.Unmarshal(k.last, now)
}

// change lets somebody change the state, and keeps it when they say that they have. They are asked again when another copy of
// the program was faster.
func (k *keeper) change(by func(now *state) (bool, error)) (bool, error) {
	k.mu.Lock()
	defer k.mu.Unlock()
	for {
		now, err := k.read()
		if err != nil {
			return false, err
		}
		if has, err := by(now); err != nil || !has {
			return false, err
		}
		switch err := k.write(now); {
		case errors.Is(err, fs.ErrExist):
		case err != nil:
			return false, err
		default:
			return true, nil
		}
	}
}

// write makes the next file, whole or not at all.
func (k *keeper) write(now *state) (err error) {
	text, err := json.Marshal(now)
	if err != nil {
		return err
	}
	file, err := os.CreateTemp(k.folder, "new-*")
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, os.Remove(file.Name())) }()
	_, err = file.Write(text)
	if err := errors.Join(err, file.Sync(), file.Close()); err != nil {
		return err
	}
	// It fails when there is a file with this name, and replaces none.
	return os.Link(file.Name(), k.file(k.number+1))
}
