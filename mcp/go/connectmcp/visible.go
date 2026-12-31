package connectmcp

import (
	"context"
	"log/slog"
	"runtime/debug"
	"slices"
	"strings"

	"connectrpc.com/connect/v2"
	"github.com/modelcontextprotocol/go-sdk/mcp"
)

// visibleKey is where a message keeps what tells which methods its sender gets to see.
type visibleKey struct{}

// WithVisible lets whoever stands before the handler decide what whoever asks gets to see. The function is called
// when an agent wants the list of the tools or of the events, or what the server is about. It gets the methods that
// are tools or events, such as `/library.books.v1.BooksService/GetBook`, and gives back those that are shown. The words of a service of which
// nothing is shown are left out too.
//
//	http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
//		ctx := connectmcp.WithVisible(request.Context(), rights.of(request))
//		agents.ServeHTTP(writer, request.WithContext(ctx))
//	})
//
// It protects nothing: whoever knows the name of a tool can call it, and has to be refused by an interceptor of the
// server. An error is the answer to the message, as Connect writes it over HTTP, and no list goes out. So is a panic,
// `internal`.
func WithVisible(ctx context.Context, visible func(ctx context.Context, methods []string) ([]string, error)) context.Context {
	return context.WithValue(ctx, visibleKey{}, visible)
}

// showing leaves out of what an agent is told whatever its sender does not get to see.
func (o *offer) showing(next mcp.MethodHandler) mcp.MethodHandler {
	return func(ctx context.Context, method string, request mcp.Request) (mcp.Result, error) {
		answer, err := next(ctx, method, request)
		if err != nil {
			return nil, err
		}
		switch said := answer.(type) {
		case *mcp.ListToolsResult:
			said.Tools, err = shown(ctx, said.Tools, func(tool *mcp.Tool) []string {
				method, _ := tool.Meta[methodKey].(string)
				return []string{method}
			})
		case *mcp.InitializeResult:
			said.Instructions, err = o.instructions(ctx)
		case *mcp.DiscoverResult:
			// Tasks and events are there since the version that asks this. Whoever speaks an older one is told of none.
			if len(o.goesOn) > 0 {
				said.Capabilities.AddExtension(ofTasks, nil)
			}
			if len(o.events) > 0 {
				said.Capabilities.AddExtension(ofEvents, nil)
			}
			said.Instructions, err = o.instructions(ctx)
		}
		return answer, err
	}
}

func (o *offer) instructions(ctx context.Context) (string, error) {
	seen, err := shown(ctx, o.about, func(one service) []string { return one.methods })
	told := make([]string, 0, len(seen))
	for _, one := range seen {
		told = append(told, one.instructions)
	}
	return strings.Join(told, "\n\n"), err
}

// asks makes an error of a panic, which would end the whole program here: the log says where it was, and not with
// which value.
func asks(ctx context.Context, visible func(context.Context, []string) ([]string, error), methods []string) (seen []string, said *connect.Error) {
	defer func() {
		if why := recover(); why != nil {
			slog.ErrorContext(ctx, "what says what is shown panicked", "stack", string(debug.Stack()))
			seen, said = nil, connect.NewError(connect.CodeInternal, "")
		}
	}()
	seen, err := visible(ctx, methods)
	if err != nil {
		return nil, told(err)
	}
	return seen, nil
}

// shown gives of these those that have a method which whoever asks gets to see. When nobody can say it, the error
// goes out in the way in which a call is refused.
func shown[One any](ctx context.Context, all []One, methods func(One) []string) ([]One, error) {
	visible, decides := ctx.Value(visibleKey{}).(func(context.Context, []string) ([]string, error))
	if !decides || len(all) == 0 {
		return all, nil
	}
	var asked []string
	for _, one := range all {
		asked = append(asked, methods(one)...)
	}
	seen, said := asks(ctx, visible, asked)
	if said != nil {
		if refused, held := ctx.Value(refusalKey{}).(*refusal); held {
			refused.is(said, &connect.Header{})
		}
		return nil, said
	}
	// Everybody who asks begins with the same ones.
	return slices.DeleteFunc(slices.Clone(all), func(one One) bool {
		return !slices.ContainsFunc(methods(one), func(method string) bool { return slices.Contains(seen, method) })
	}), nil
}
