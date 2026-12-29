package main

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

// What an agent is told of a service that has tools, before it looks at any of them.
type service struct {
	Name         string `json:"name"`
	Instructions string `json:"instructions"`
}

// The method that the tool is, for the server.
type meta struct {
	Method string `json:"io.github.amsokol.unisono/method"`
}

type annotations struct {
	ReadOnly   bool `json:"readOnlyHint"`
	Idempotent bool `json:"idempotentHint"`
}

// A schema keeps the order of its fields, which is the order of the contract.
type schema = orderedmap.OrderedMap[string, json.RawMessage]

// tools describes those methods as tools of MCP of which the contract says that they are.
func tools(c *contract.Contract) ([]byte, error) {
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
	seen := map[string]protoreflect.FullName{}
	list := struct {
		Services []service `json:"services"`
		Tools    []tool    `json:"tools"`
	}{Services: []service{}, Tools: []tool{}}
	for _, method := range methods {
		if options.Number(method, options.Tool) == 0 {
			continue
		}
		name := string(method.Name())
		if other, taken := seen[name]; taken {
			return nil, fmt.Errorf("%s and %s would be one tool of MCP: %s", other, method.FullName(), name)
		}
		seen[name] = method.FullName()
		of := string(method.Parent().FullName())
		if told := comment(method.Parent()); told != "" && !slices.Contains(list.Services, service{of, told}) {
			list.Services = append(list.Services, service{of, told})
		}
		input, err := questions.of(method.Input())
		if err != nil {
			return nil, err
		}
		output, err := answers.of(method.Output())
		if err != nil {
			return nil, err
		}
		level := method.Options().(*descriptorpb.MethodOptions).GetIdempotencyLevel()
		list.Tools = append(list.Tools, tool{
			Name:         name,
			Description:  describe(method),
			InputSchema:  input,
			OutputSchema: output,
			Annotations: annotations{
				ReadOnly:   level == descriptorpb.MethodOptions_NO_SIDE_EFFECTS,
				Idempotent: level != descriptorpb.MethodOptions_IDEMPOTENCY_UNKNOWN,
			},
			Meta: meta{Method: contract.Path(method)},
		})
	}
	var out bytes.Buffer
	encoder := json.NewEncoder(&out)
	encoder.SetEscapeHTML(false)
	encoder.SetIndent("", "  ")
	err = encoder.Encode(list)
	return out.Bytes(), err
}

// describe gives what the contract tells of a method: its comment, and the names of its errors.
func describe(method protoreflect.MethodDescriptor) string {
	names := contract.Problems(method)
	if len(names) == 0 {
		return comment(method)
	}
	return comment(method) + "\n\nErrors: " + strings.Join(names, ", ")
}

// comment gives the comment above a method or a service as it was written, without the marks of a
// comment.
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
	top := orderedmap.New[string, json.RawMessage]()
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
