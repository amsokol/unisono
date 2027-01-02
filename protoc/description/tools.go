package description

import (
	"bytes"
	"encoding/json"
	"fmt"
	"slices"
	"strings"

	"connectrpc.com/protoc-gen-connect-openapi/converter"
	orderedmap "github.com/pb33f/ordered-map/v2"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"

	"github.com/amsokol/unisono/protoc/contract"
	"github.com/amsokol/unisono/protoc/options"
)

// A tool as `tools/list` of MCP gives it.
type tool struct {
	Name         string      `json:"name"`
	Description  string      `json:"description"`
	InputSchema  *schema     `json:"inputSchema"`
	OutputSchema *schema     `json:"outputSchema"`
	Annotations  annotations `json:"annotations"`
	Meta         meta        `json:"_meta"`
}

// An event as `events/list` of MCP gives it, but for the ways in which it is delivered: those the server knows.
type event struct {
	Name          string    `json:"name"`
	Description   string    `json:"description"`
	InputSchema   *schema   `json:"inputSchema"`
	PayloadSchema *schema   `json:"payloadSchema"`
	Meta          eventMeta `json:"_meta"`
}

// What an agent is told of a service that has tools or events, before it looks at any of them.
type service struct {
	Name         string `json:"name"`
	Instructions string `json:"instructions"`
}

// The method that the tool is, and its work, for the server.
type meta struct {
	Method string `json:"io.github.amsokol.unisono/method"`
	// What it does not finish by itself.
	GoesOn *goesOn `json:"io.github.amsokol.unisono/goes_on,omitempty"`
}

// The method that tells the event, and how many it gives at most, for the server.
type eventMeta struct {
	Method string `json:"io.github.amsokol.unisono/method"`
	Limit  int32  `json:"io.github.amsokol.unisono/limit"`
}

type annotations struct {
	ReadOnly   bool `json:"readOnlyHint"`
	Idempotent bool `json:"idempotentHint"`
}

// A schema keeps the order of its fields, which is the order of the contract.
type schema = orderedmap.OrderedMap[string, json.RawMessage]

func newSchema() *schema { return orderedmap.New[string, json.RawMessage]() }

// Tools describes those methods as tools and as events of MCP of which the contract says that they are.
// It is written in JSON.
func Tools(c *contract.Contract) ([]byte, error) {
	methods, err := c.Methods()
	if err != nil {
		return nil, err
	}
	questions, err := schemasOf(c.Files)
	if err != nil {
		return nil, err
	}
	open, err := openAnswers(methods)
	if err != nil {
		return nil, err
	}
	answers, err := schemasOf(withNotes(c.Files, nil, open))
	if err != nil {
		return nil, err
	}
	work, err := works(c, methods)
	if err != nil {
		return nil, err
	}
	told, err := events(methods)
	if err != nil {
		return nil, err
	}
	seen := map[string]protoreflect.FullName{}
	list := struct {
		Services []service `json:"services"`
		Tools    []tool    `json:"tools"`
		Events   []event   `json:"events,omitempty"`
	}{Services: []service{}, Tools: []tool{}}
	for _, method := range methods {
		of := string(method.Parent().FullName())
		is := options.Number(method, options.Tool) != 0 || told[method.FullName()] != nil
		if about := comment(method.Parent()); is && about != "" && !slices.Contains(list.Services, service{of, about}) {
			list.Services = append(list.Services, service{of, about})
		}
		if tells := told[method.FullName()]; tells != nil {
			described, err := tells.described(questions, answers)
			if err != nil {
				return nil, err
			}
			list.Events = append(list.Events, *described)
		}
		if options.Number(method, options.Tool) == 0 {
			continue
		}
		if method.IsStreamingServer() {
			return nil, fmt.Errorf("%s is a tool and answers with a stream: an agent gets one answer", method.FullName())
		}
		name := string(method.Name())
		if other, taken := seen[name]; taken {
			return nil, fmt.Errorf("%s and %s would be one tool of MCP: %s", other, method.FullName(), name)
		}
		seen[name] = method.FullName()
		input, err := questions.of(method.Input())
		if err != nil {
			return nil, err
		}
		output, err := answers.of(method.Output())
		if err != nil {
			return nil, err
		}
		level := levelOf(method)
		list.Tools = append(list.Tools, tool{
			Name:         name,
			Description:  describe(method),
			InputSchema:  input,
			OutputSchema: output,
			Annotations: annotations{
				ReadOnly:   level == descriptorpb.MethodOptions_NO_SIDE_EFFECTS,
				Idempotent: level != descriptorpb.MethodOptions_IDEMPOTENCY_UNKNOWN,
			},
			Meta: meta{Method: contract.Path(method), GoesOn: work[method.FullName()]},
		})
	}
	var out bytes.Buffer
	encoder := json.NewEncoder(&out)
	encoder.SetEscapeHTML(false)
	encoder.SetIndent("", "  ")
	err = encoder.Encode(list)
	return out.Bytes(), err
}

// describe gives what the contract tells of a method: its comment, that its work goes on, and the names
// of its errors.
func describe(method protoreflect.MethodDescriptor) string {
	told := comment(method)
	if tells := options.Text(method, options.GoesOnIn); tells != "" {
		told += "\n\nThe work may go on after the answer. Then " + tells + " tells how it stands."
	}
	if names := contract.Problems(method); len(names) > 0 {
		told += "\n\nErrors: " + strings.Join(names, ", ")
	}
	return told
}

// comment gives the comment above something as it was written, without the marks of a comment.
func comment(above protoreflect.Descriptor) string {
	written := above.ParentFile().SourceLocations().ByDescriptor(above).LeadingComments
	var lines []string
	for line := range strings.Lines(written) {
		lines = append(lines, strings.TrimPrefix(strings.TrimRight(line, " \n"), " "))
	}
	return strings.TrimSpace(strings.Join(lines, "\n"))
}

// The schemas of all messages, by their full names. The same program writes them as writes the
// ones in the description for OpenAPI, so both say the same. Those for questions and those for
// answers are two: a message may be in both.
type schemas map[string]json.RawMessage

const definitions = "$defs"

func schemasOf(contract []*descriptorpb.FileDescriptorProto) (schemas, error) {
	files, err := protodesc.NewFiles(&descriptorpb.FileDescriptorSet{File: contract})
	if err != nil {
		return nil, err
	}
	written, err := converter.GenerateSingle(converter.WithFiles(files), converter.WithFormat("jsonschema"))
	if err != nil {
		return nil, err
	}
	var document struct {
		Definitions schemas `json:"$defs"`
	}
	err = json.Unmarshal(written, &document)
	return document.Definitions, err
}

// of gives the schema of a message. MCP wants the object itself at the top, so what it refers to
// goes into it.
func (s schemas) of(message protoreflect.MessageDescriptor) (*schema, error) {
	name := string(message.FullName())
	top := newSchema()
	if err := json.Unmarshal(s[name], top); err != nil {
		return nil, fmt.Errorf("the schema of %s: %w", name, err)
	}
	used := schemas{}
	if err := s.collect(s[name], used); err != nil {
		return nil, err
	}
	if len(used) > 0 {
		inside, err := json.Marshal(used)
		if err != nil {
			return nil, err
		}
		top.Set(definitions, inside)
	}
	return top, nil
}

// collect finds the schemas that a schema refers to, and those that they refer to.
func (s schemas) collect(of json.RawMessage, used schemas) error {
	var value any
	if err := json.Unmarshal(of, &value); err != nil {
		return err
	}
	return s.walk(value, used)
}

func (s schemas) walk(value any, used schemas) error {
	switch value := value.(type) {
	case []any:
		for _, item := range value {
			if err := s.walk(item, used); err != nil {
				return err
			}
		}
	case map[string]any:
		for key, item := range value {
			reference, isText := item.(string)
			if key != "$ref" || !isText {
				if err := s.walk(item, used); err != nil {
					return err
				}
				continue
			}
			name := strings.TrimPrefix(reference, "#/"+definitions+"/")
			if _, known := used[name]; known {
				continue
			}
			used[name] = s[name]
			if err := s.collect(s[name], used); err != nil {
				return err
			}
		}
	}
	return nil
}
