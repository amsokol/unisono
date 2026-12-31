// Package journal is the journal of the library: which method was called, by whom, and how it ended. It is an extension
// of the example itself: its option stands in `library/journal/v1/journal.proto`, and here is the code that
// carries it out. The framework knows of neither.
package journal

import (
	"context"
	"encoding/json"
	"log/slog"
	"os"
	"path/filepath"
	"sync"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	journalv1 "github.com/amsokol/unisono/example/journal/go/generated/library/journal/v1"
	"github.com/amsokol/unisono/extensions/sign-in/go/signin"
	"github.com/amsokol/unisono/library/go/unisono"
)

// Journal is the extension.
type Journal struct {
	unisono.BaseExtension

	mu   sync.Mutex
	file *os.File
}

// Open writes into this file, below what is there.
func Open(path string) (*Journal, error) {
	file, err := os.OpenFile(filepath.Clean(path), os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return nil, err
	}
	return &Journal{file: file}, nil
}

// Close closes the file, when the program has stopped.
func (j *Journal) Close() error { return j.file.Close() }

// Options names the one that it carries out.
func (*Journal) Options() []protoreflect.ExtensionType {
	return []protoreflect.ExtensionType{journalv1.E_Journaled}
}

type line struct {
	Event string `json:"event"`
	// Caller is nil when a stranger has called.
	Caller *string `json:"caller"`
	How    string  `json:"how"`
	Call   string  `json:"call,omitempty"`
}

// InterceptUnary writes a line for a call that its contract wants in the journal.
func (j *Journal) InterceptUnary(ctx context.Context, call *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
	answer, err := next(ctx, request)
	j.note(ctx, call, err)
	return answer, err
}

// Refused writes one also for a call that goes no further than its head, such as one that cannot be read.
func (j *Journal) Refused(ctx context.Context, call *unisono.Call, why error) { j.note(ctx, call, why) }

func (j *Journal) note(ctx context.Context, call *unisono.Call, err error) {
	if call.Method == nil {
		// A message to the address of MCP. What it asks of a method comes here by itself.
		return
	}
	event, _ := proto.GetExtension(call.Method.Options(), journalv1.E_Journaled).(string)
	if event == "" {
		return
	}
	line := line{Event: event, How: "ok"}
	if err != nil {
		line.How = connect.CodeOf(err).String()
	}
	if caller, err := signin.CallerOf(ctx); err == nil {
		line.Caller = &caller.ID
	}
	if trace, has := unisono.TraceOf(ctx); has {
		line.Call = trace.ID
	}
	if broken := j.write(line); broken != nil {
		slog.ErrorContext(ctx, "a line of the journal is lost", "why", broken)
	}
}

func (j *Journal) write(line line) error {
	j.mu.Lock()
	defer j.mu.Unlock()
	return json.NewEncoder(j.file).Encode(line)
}
