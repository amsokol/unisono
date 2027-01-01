package unisono_test

import (
	"bytes"
	"compress/gzip"
	"context"
	"math"
	"net/http"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/known/structpb"

	"github.com/amsokol/unisono/library/go/unisono"
)

// How large a message may be, on its way and in the memory.

const keepNote = "/library.notes.v1.NotesService/KeepNote"

// notes is the contract of a service that keeps whatever a reader notes. It has no rules, and a note may be of many
// parts.
func notes() unisono.Contract {
	const anything = ".google.protobuf.Struct"
	return unisono.Contract{Tools: "{}", Files: []protoreflect.FileDescriptor{made(&descriptorpb.FileDescriptorProto{
		Name: proto.String("library/notes/v1/notes.proto"), Package: proto.String("library.notes.v1"), Syntax: proto.String("proto3"),
		Dependency: []string{"google/protobuf/struct.proto"},
		Service: []*descriptorpb.ServiceDescriptorProto{{
			Name: proto.String("NotesService"),
			Method: []*descriptorpb.MethodDescriptorProto{{
				Name: proto.String("KeepNote"), InputType: proto.String(anything), OutputType: proto.String(anything),
			}},
		}},
	})}}
}

const (
	// So many are more than 32 MiB in the memory, and less than 4 MiB on their way.
	manyParts = 450_000
	longText  = 9 << 20
)

// keeps answers with an empty note, or with a large one when it is asked for that.
func keeps(server *connect.Server) {
	server.Register(connect.Method{Spec: keepSpec, Handler: func(_ context.Context, _ connect.Spec, stream connect.ServerStream) error {
		asked, note := &structpb.Struct{}, &structpb.Struct{}
		if err := stream.Receive(asked); err != nil {
			return err
		}
		switch asked.GetFields()["give"].GetStringValue() {
		case "many":
			parts, part := make([]*structpb.Value, manyParts), structpb.NewBoolValue(true)
			for at := range parts {
				parts[at] = part
			}
			note = noteOf(structpb.NewListValue(&structpb.ListValue{Values: parts}))
		case "long":
			note = noteOf(structpb.NewStringValue(strings.Repeat("x", longText)))
		}
		return stream.Send(note)
	}})
}

var keepSpec = connect.Spec{Procedure: keepNote, IdempotencyLevel: connect.IdempotencyIdempotent}

func noteOf(value *structpb.Value) *structpb.Struct {
	return &structpb.Struct{Fields: map[string]*structpb.Value{"note": value}}
}

func keep(ctx context.Context, client *connect.Client, note *structpb.Struct) (*structpb.Struct, error) {
	kept := &structpb.Struct{}
	return kept, client.CallUnary(ctx, keepSpec, note, kept)
}

// asLongAs makes a note of so many bytes, as proto.
func asLongAs(t *testing.T, length int) *structpb.Struct {
	t.Helper()
	with := func(length int) *structpb.Struct {
		return noteOf(structpb.NewStringValue(strings.Repeat("x", length)))
	}
	note := with(length - (proto.Size(with(length)) - length))
	if proto.Size(note) != length {
		t.Fatalf("%d bytes instead of %d", proto.Size(note), length)
	}
	return note
}

func noting(t *testing.T, options ...unisono.Option) (*unisono.Program, *unisono.Component) {
	t.Helper()
	program, err := unisono.NewProgram("library", "0.0.0", []unisono.Contract{notes()}, nil, options...)
	if err != nil {
		t.Fatal(err)
	}
	return program, component(t, program, keeps)
}

// Of a short one gzip would make a longer one.
func TestAnAnswerIsCompressedFrom1KiBOnWhenItIsAskedFor(t *testing.T) {
	t.Parallel()
	program, _ := noting(t)
	address := open(t, program, component(t, program, func(server *connect.Server) {
		server.Register(connect.Method{Spec: keepSpec, Handler: func(_ context.Context, _ connect.Spec, stream connect.ServerStream) error {
			note := &structpb.Struct{}
			if err := stream.Receive(note); err != nil {
				return err
			}
			return stream.Send(note)
		}})
	}))
	for _, one := range []struct {
		long            int
		asked, expected string
	}{{1023, "gzip", ""}, {1024, "gzip", "gzip"}, {1024, "identity", ""}} {
		text, err := proto.Marshal(asLongAs(t, one.long))
		if err != nil {
			t.Fatal(err)
		}
		request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+keepNote, bytes.NewReader(text))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Content-Type", "application/proto")
		request.Header.Set("Accept-Encoding", one.asked)
		answer, err := http.DefaultClient.Do(request)
		if err != nil {
			t.Fatal(err)
		}
		_ = answer.Body.Close()
		if said := answer.Header.Get("Content-Encoding"); answer.StatusCode != http.StatusOK || said != one.expected {
			t.Errorf("%d bytes, asked for %s: %d, %q", one.long, one.asked, answer.StatusCode, said)
		}
	}
}

// Between two programs the network is most often faster than gzip.
func TestANeighbourIsAskedToCompressOnlyWhenTheProgramSaysSo(t *testing.T) {
	t.Parallel()
	asked := make(chan string, 1)
	address := serve(t, http.HandlerFunc(func(answer http.ResponseWriter, request *http.Request) {
		asked <- request.Header.Get("Accept-Encoding")
		answer.WriteHeader(http.StatusServiceUnavailable)
	}))
	program, _ := noting(t)
	for _, one := range []struct {
		how  string
		ways []unisono.Way
		asks bool
	}{
		{"over Connect", nil, false},
		{"over MCP", []unisono.Way{unisono.OverMCP("/mcp")}, false},
		{"over Connect, asked for", []unisono.Way{unisono.CompressedAnswers()}, true},
	} {
		client, err := program.At(address, one.ways...)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := keep(t.Context(), client, &structpb.Struct{}); connect.CodeOf(err) != connect.CodeUnavailable {
			t.Errorf("%s: %v", one.how, err)
		}
		if said := <-asked; strings.Contains(said, "gzip") != one.asks {
			t.Errorf("%s: it asks for %s", one.how, said)
		}
	}
}

// Else a program would wait for what never comes.
func TestOverMCPNobodyIsAskedToCompress(t *testing.T) {
	t.Parallel()
	program, _ := noting(t)
	mcp, compressed := unisono.OverMCP("/mcp"), unisono.CompressedAnswers()
	for _, ways := range [][]unisono.Way{{mcp, compressed}, {compressed, mcp}} {
		_, err := program.At("http://books.test", ways...)
		refused(t, err, "over MCP no answer is compressed: take CompressedAnswers or OverMCP away")
	}
}

// The largest is read, and one more byte is not.
func TestAHugeCallIsRefused(t *testing.T) {
	t.Parallel()
	for _, one := range []struct {
		most, overMCP int
		options       []unisono.Option
	}{
		{4 << 20, 1 << 20, nil},
		{6 << 20, 2 << 20, []unisono.Option{unisono.WithLargestMessage(6 << 20), unisono.WithLargestMessageOverMCP(2 << 20)}},
		{1000, 2000, []unisono.Option{unisono.WithLargestMessage(1000), unisono.WithLargestMessageOverMCP(2000)}},
	} {
		program, there := noting(t, one.options...)
		address := open(t, program, there)
		clients := everyProtocol(t, address)
		clients["memory"] = program.Nearby(there)
		for protocol, client := range clients {
			switch protocol {
			case "MCP", "Connect with JSON":
				// They have other bytes, and are looked at below.
				continue
			}
			if _, err := keep(t.Context(), client, asLongAs(t, one.most)); err != nil {
				t.Errorf("%s, %d: %v", protocol, one.most, err)
			}
			if _, err := keep(t.Context(), client, asLongAs(t, one.most+1)); connect.CodeOf(err) != connect.CodeResourceExhausted {
				t.Errorf("%s, one more than %d: %v", protocol, one.most, err)
			}
		}
		for path, input := range map[string]struct {
			text   string
			most   int
			status string
		}{keepNote: {"{}", one.most, "429 "}, "/mcp": {listTools, one.overMCP, "413 "}} {
			spaces := strings.Repeat(" ", input.most-len(input.text))
			if said := post(t, address+path, inJSON, spaces+input.text); !strings.HasPrefix(said, "200 ") {
				t.Errorf("%s, %d: %.200s", path, input.most, said)
			}
			said := post(t, address+path, inJSON, " "+spaces+input.text)
			if !strings.HasPrefix(said, input.status) || !strings.Contains(said, `"resource_exhausted"`) {
				t.Errorf("%s, one more than %d: %.200s", path, input.most, said)
			}
		}
	}
}

// A few bytes can be packed that need the whole memory when they are unpacked.
func TestACallIsAsLargeAsWhatIsPackedInIt(t *testing.T) {
	t.Parallel()
	const most = 1 << 20
	program, there := noting(t, unisono.WithLargestMessage(most))
	address := open(t, program, there)
	for _, form := range []string{"application/proto", inJSON} {
		for more, status := range map[int]int{0: http.StatusOK, 1: http.StatusTooManyRequests} {
			text := []byte(strings.Repeat(" ", most-2+more) + "{}")
			if form != inJSON {
				var err error
				if text, err = proto.Marshal(asLongAs(t, most+more)); err != nil {
					t.Fatal(err)
				}
			}
			var packed bytes.Buffer
			packer := gzip.NewWriter(&packed)
			_, err := packer.Write(text)
			if err != nil || packer.Close() != nil {
				t.Fatal(err)
			}
			request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+keepNote, &packed)
			if err != nil {
				t.Fatal(err)
			}
			request.Header.Set("Content-Type", form)
			request.Header.Set("Content-Encoding", "gzip")
			answer, err := http.DefaultClient.Do(request)
			if err != nil {
				t.Fatal(err)
			}
			_ = answer.Body.Close()
			if answer.StatusCode != status {
				t.Errorf("%s, %d more: %d", form, more, answer.StatusCode)
			}
		}
	}
}

// Or a program could take a large message from everybody but its neighbours.
func TestAnAnswerOfANeighbourMayBeAsLargeAsTheProgramSays(t *testing.T) {
	t.Parallel()
	// To read them takes long on a busy machine.
	inTime := unisono.WithTimeForACall(5*time.Minute, 5*time.Minute)
	other, there := noting(t, inTime)
	address := open(t, other, there)
	var ways sync.WaitGroup
	defer ways.Wait()
	for _, one := range []struct {
		most  int
		takes bool
	}{{4 << 20, false}, {48 << 20, true}} {
		program, here := noting(t, inTime, unisono.WithLargestMessage(one.most))
		connected, err := program.At(address)
		if err != nil {
			t.Fatal(err)
		}
		overMCP, err := program.At(address, unisono.OverMCP("/mcp"))
		if err != nil {
			t.Fatal(err)
		}
		compressed, err := program.At(address, unisono.CompressedAnswers())
		if err != nil {
			t.Fatal(err)
		}
		for way, client := range map[string]*connect.Client{
			"memory": program.Nearby(here), "Connect": connected, "Connect, compressed": compressed, "MCP": overMCP,
		} {
			ways.Go(func() {
				for _, gives := range []string{"little", "long", "many"} {
					if one.takes && gives == "many" && way != "Connect" {
						// To read so many takes long, and one way is enough to see that they come whole.
						continue
					}
					asked := &structpb.Struct{Fields: map[string]*structpb.Value{"give": structpb.NewStringValue(gives)}}
					kept, err := keep(t.Context(), client, asked)
					expected := connect.Code(0)
					if !one.takes && gives != "little" {
						expected = connect.CodeResourceExhausted
					}
					if err != nil && connect.CodeOf(err) != expected || err == nil && expected != 0 {
						t.Errorf("%s, %s, %d: %v", way, gives, one.most, err)
					}
					if parts := len(kept.GetFields()["note"].GetListValue().GetValues()); gives == "many" && err == nil && parts != manyParts {
						t.Errorf("%s, %d: %d parts", way, one.most, parts)
					}
				}
			})
		}
	}
}

// A part of two bytes takes a hundred times as many in the memory. What is refused has not been read, or it would be
// too late.
func TestACallOfManyPartsIsRefusedBeforeItIsRead(t *testing.T) { //nolint:paralleltest // It looks at the memory of all.
	program, there := noting(t)
	address := open(t, program, there)
	list := protowire.AppendTag(nil, 6, protowire.BytesType)
	list = protowire.AppendBytes(list, bytes.Repeat([]byte{0x0a, 0x00}, 1<<20))
	entry := protowire.AppendTag([]byte{0x0a, 0x01, 'a'}, 2, protowire.BytesType)
	entry = protowire.AppendBytes(entry, list)
	note := protowire.AppendTag(nil, 1, protowire.BytesType)
	for form, text := range map[string][]byte{
		"application/proto": protowire.AppendBytes(note, entry),
		inJSON:              []byte(`{"a":[` + strings.Repeat("1,", 1<<20) + `1]}`),
	} {
		var before, after runtime.MemStats
		runtime.ReadMemStats(&before)
		if said := post(t, address+keepNote, form, string(text)); !strings.HasPrefix(said, "429 ") {
			t.Errorf("%s: %.200s", form, said)
		}
		runtime.ReadMemStats(&after)
		if took := after.TotalAlloc - before.TotalAlloc; took > 40<<20 {
			t.Errorf("%s: it takes %d bytes", form, took)
		}
	}
}

// Whoever wants none of them says the largest that there is.
func TestNoSizeIsTooLargeAndNoneTooSmall(t *testing.T) {
	t.Parallel()
	program := library(t, unisono.WithLargestMessage(math.MaxInt), unisono.WithLargestMessageOverMCP(math.MaxInt),
		unisono.WithCallsAtOnce(1), unisono.WithTimeForACall(math.MaxInt64, math.MaxInt64), unisono.WithTimeToWait(math.MaxInt64))
	there := component(t, program, newSlow().component)
	clients := everyProtocol(t, open(t, program, there))
	for way, client := range everyWay(t, program, there) {
		clients[way] = client
	}
	for protocol, client := range clients {
		for _, path := range []string{getBook, takeCopy} {
			if err := asked(t.Context(), client, path, "a-book"); err != nil {
				t.Errorf("%s, %s: %v", protocol, path, err)
			}
		}
	}
	nothing, there := noting(t, unisono.WithLargestMessage(0), unisono.WithLargestMessageOverMCP(0))
	address := open(t, nothing, there)
	clients = everyProtocol(t, address)
	delete(clients, "MCP")
	delete(clients, "Connect with JSON")
	clients["memory"] = nothing.Nearby(there)
	for protocol, client := range clients {
		if _, err := keep(t.Context(), client, &structpb.Struct{}); err != nil {
			t.Errorf("%s: a call without an input: %v", protocol, err)
		}
		if _, err := keep(t.Context(), client, noteOf(nil)); connect.CodeOf(err) != connect.CodeResourceExhausted {
			t.Errorf("%s: %v", protocol, err)
		}
	}
	if said := post(t, address+"/mcp", inJSON, listTools); !strings.HasPrefix(said, "413 ") {
		t.Error(said)
	}
	if said := post(t, address+keepNote, inJSON, "{"); !strings.HasPrefix(said, "429 ") {
		t.Error(said)
	}
}
