package connectmcp

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"connectrpc.com/connect/v2"
	"github.com/modelcontextprotocol/go-sdk/jsonrpc"
	"github.com/modelcontextprotocol/go-sdk/mcp"
)

// Work that goes on after the answer of a tool is a task of MCP:
// https://modelcontextprotocol.io/extensions/tasks/overview. The component keeps the work, and here nothing is kept: the
// id of a task says all that is needed to ask the component how it stands. So every program that offers the tool
// answers for the task, also one that was started after it.

const (
	// goesOnKey is where the description of a tool says how its work goes on: in `_meta`.
	goesOnKey = "io.github.amsokol.unisono/goes_on"
	// ofTasks is the name of the extension of MCP.
	ofTasks = "io.modelcontextprotocol/tasks"
)

// goesOn tells how the work of a tool goes on, as its description has it.
type goesOn struct {
	// In is the path of the method that tells how the work stands.
	In string `json:"in"`
	// Asks is the name of the number of the work in the input of this method.
	Asks string `json:"asks"`
	// Number and State say where the answers of both methods have them, by the names of JSON.
	Number []string `json:"number"`
	State  []string `json:"state"`
	// While has the states in which it goes on, each with what those who wait are told.
	While map[string]string `json:"while"`
}

// readGoesOn gives nothing for a tool whose work ends with its answer.
func readGoesOn(tool string, meta mcp.Meta) (*goesOn, error) {
	said, does := meta[goesOnKey]
	if !does {
		return nil, nil //nolint:nilnil // Most tools say nothing of it.
	}
	text, err := json.Marshal(said)
	if err != nil {
		return nil, err
	}
	read := &goesOn{}
	if err = json.Unmarshal(text, read); err == nil &&
		(read.In == "" || read.Asks == "" || len(read.Number) == 0 || len(read.State) == 0 || len(read.While) == 0) {
		err = errors.New("something is missing")
	}
	if err != nil {
		return nil, fmt.Errorf("the description of the tools cannot be read: what %s says of its work: %w", tool, err)
	}
	return read, nil
}

// begun gives the task for the work that this answer of the tool has begun. There is none when the work has ended
// already, or when nobody could ask for it because its number is not told.
func (g *goesOn) begun(tool string, said json.RawMessage) (*answer, bool) {
	told, goes := g.While[at(said, g.State...)]
	number := at(said, g.Number...)
	if !goes || number == "" {
		return nil, false
	}
	now := time.Now()
	fields := (&taskID{tool, now.Unix(), number}).task(now)
	fields["resultType"] = "task"
	fields["statusMessage"] = told
	return &answer{fields: fields}, true
}

// stands tells how the task stands by this answer of the method that was asked, or why nobody can say it. Only a state
// that is there ends the work, or an agent would take for the outcome what is none.
func (g *goesOn) stands(id *taskID, said json.RawMessage) (*answer, error) {
	state := at(said, g.State...)
	if state == "" {
		return nil, broken(g.In + " has answered without " + strings.Join(g.State, ".") + ".")
	}
	fields := id.task(time.Now())
	if told, goes := g.While[state]; goes {
		fields["statusMessage"] = told
	} else {
		fields["status"] = "completed"
		fields["result"] = map[string]any{
			"resultType":        "complete",
			"content":           []mcp.Content{&mcp.TextContent{Text: string(said)}},
			"structuredContent": said,
		}
	}
	return complete(fields), nil
}

// A taskID is written `OrderBook.1798646400.b3JkZXItMQ`. Whoever knows it can only ask, and the method that is asked looks
// at who does.
type taskID struct {
	// The tool that has begun the work.
	tool string
	// When, in seconds since 1970.
	begun int64
	// The number of the work.
	number string
}

var ofNumbers = base64.RawURLEncoding.Strict()

func (i *taskID) String() string {
	return i.tool + "." + strconv.FormatInt(i.begun, 10) + "." + ofNumbers.EncodeToString([]byte(i.number))
}

// No calendar has a later second.
const lastSecond = 253402300799

func readTaskID(text string) (*taskID, bool) {
	// From behind, since the name of a tool may have a dot.
	rest, coded, hasNumber := cutLast(text)
	tool, seconds, hasTime := cutLast(rest)
	number, err := ofNumbers.DecodeString(coded)
	if !hasNumber || !hasTime || err != nil || !utf8.Valid(number) {
		return nil, false
	}
	begun, err := strconv.ParseUint(seconds, 10, 63)
	if err != nil || begun > lastSecond {
		return nil, false
	}
	return &taskID{tool, int64(begun), string(number)}, true
}

func cutLast(text string) (before, after string, found bool) {
	at := strings.LastIndexByte(text, '.')
	if at < 0 {
		return "", "", false
	}
	return text[:at], text[at+1:], true
}

// task is what MCP tells of it at this moment.
func (i *taskID) task(now time.Time) map[string]any {
	begun := time.Unix(i.begun, 0)
	return map[string]any{
		"taskId":         i.String(),
		"status":         "working",
		"createdAt":      begun.UTC().Format(time.RFC3339),
		"lastUpdatedAt":  now.UTC().Format(time.RFC3339),
		"ttlMs":          nil,
		"pollIntervalMs": askAgain(now.Sub(begun)).Milliseconds(),
	}
}

// askAgain says after which time a client asks again about work of this age. Whoever stands beside it wants to see at
// once that it has ended, and what takes hours is not asked for every moment.
func askAgain(age time.Duration) time.Duration {
	switch {
	case age < time.Minute:
		// By the clock of another program it may begin only in a moment.
		return 2 * time.Second
	case age < 10*time.Minute:
		return 10 * time.Second
	default:
		return 30 * time.Second
	}
}

// addTasks answers what a client asks for a task.
func (o *offer) addTasks(to *mcp.Server) error {
	ends := func(ctx context.Context, _ *mcp.ServerSession, asked *params) (*answer, error) {
		if _, err := o.task(ctx, asked); err != nil {
			return nil, err
		}
		return complete(map[string]any{}), nil
	}
	return errors.Join(
		mcp.AddReceivingCustomMethod(to, "tasks/get", func(ctx context.Context, _ *mcp.ServerSession, asked *params) (*answer, error) {
			return o.task(ctx, asked)
		}),
		// Nothing asks whoever waits for anything, so there is nothing that an answer could change.
		mcp.AddReceivingCustomMethod(to, "tasks/update", ends),
		// MCP leaves it to the server whether the work ends then. No contract says how it could, so it goes on, and
		// whoever asks on hears so.
		mcp.AddReceivingCustomMethod(to, "tasks/cancel", ends),
	)
}

// task asks the method that tells how the work stands.
func (o *offer) task(ctx context.Context, asked *params) (*answer, error) {
	if !senderOf(ctx).can(ofTasks) {
		return nil, &jsonrpc.Error{
			Code: mcp.CodeMissingRequiredClientCapabilities, Message: "Missing required client capability",
			Data: json.RawMessage(`{"requiredCapabilities":{"extensions":{"` + ofTasks + `":{}}}}`),
		}
	}
	name, err := asked.about(ctx, "taskId", "the id of the task")
	if err != nil {
		return nil, err
	}
	id, isOne := readTaskID(name)
	if !isOne || o.goesOn[id.tool] == nil {
		return nil, invalid("There is no such task.")
	}
	how := o.goesOn[id.tool]
	question, err := json.Marshal(map[string]string{how.Asks: id.number})
	if err != nil {
		return nil, broken(err.Error())
	}
	stream := &serverStream{codec: fromPrograms, input: question}
	// How the work ends, a state says. An error means that the method could not tell.
	if said := o.ask(ctx, o.methods[how.In], stream); said != nil {
		switch said.Code() { //nolint:exhaustive // Of all others the client asks again, and perhaps it is told then.
		case connect.CodeNotFound, connect.CodePermissionDenied, connect.CodeInvalidArgument:
			// For whoever asks there is no such work.
			return nil, invalid(text(said))
		default:
			return nil, broken(text(said))
		}
	}
	return how.stands(id, stream.output.Bytes())
}
