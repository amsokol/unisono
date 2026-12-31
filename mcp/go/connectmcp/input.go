package connectmcp

import (
	"encoding/json"
	"encoding/json/jsontext"
	"fmt"
	"maps"
	"slices"
	"strings"
)

// A schema is what protoc-gen-unisono writes of an input, as far as it says which fields there are. All other limits
// are checked for every protocol alike, and not here.
type schema struct {
	Ref   string `json:"$ref"`
	Title string `json:"title"`
	// Properties has the fields by their names in JSON.
	Properties map[string]*schema `json:"properties"`
	// Others is false when there are no other fields, or tells what each of them is.
	Others others             `json:"additionalProperties"`
	Items  *schema            `json:"items"`
	Defs   map[string]*schema `json:"$defs"`
}

// UnmarshalJSON takes also a schema that is only `true` or `false`, and that one says nothing of any field.
func (s *schema) UnmarshalJSON(text []byte) error {
	if kind := jsontext.Value(text).Kind(); kind == jsontext.KindTrue || kind == jsontext.KindFalse {
		return nil
	}
	type plain schema
	return json.Unmarshal(text, (*plain)(s))
}

type others struct {
	are     *schema
	refused bool
}

func (o *others) UnmarshalJSON(text []byte) error {
	switch string(text) {
	case "true":
		return nil
	case "false":
		o.refused = true
		return nil
	default:
		return json.Unmarshal(text, &o.are)
	}
}

// unknownField says what is wrong with the first field of an input that the schema does not have, and nothing when
// there is none. JSON of proto passes such a field over, because whoever sent it may be a newer program. An agent
// has just read the schema, so for it the field is a mistake, and the answer would be one to another question.
//
// It goes through the text and keeps nothing of it, for it comes from anybody.
func (s *schema) unknownField(input []byte) string {
	unknown := (&inputReader{Decoder: newReader(input), defs: s.Defs}).inValue(s)
	if unknown == nil {
		return ""
	}
	slices.Reverse(unknown.place)
	place := strings.Join(unknown.place, ".")
	if len(unknown.known) == 0 {
		return fmt.Sprintf(`There is no field "%s", nor any other.`, place)
	}
	return fmt.Sprintf(`There is no field "%s". There are: "%s".`, place, strings.Join(unknown.known, `", "`))
}

// An unknown is a field that is not there.
type unknown struct {
	// Its name, and after it those of the fields that it lies in.
	place []string
	// The names that could stand in its place.
	known []string
}

type inputReader struct {
	*jsontext.Decoder

	defs map[string]*schema
	// Whether something cannot be read. That is for whoever reads the input as a message, and here the search ends.
	isOver bool
}

func (r *inputReader) inValue(is *schema) *unknown {
	if is != nil && is.Ref != "" {
		is = r.defs[strings.TrimPrefix(is.Ref, "#/$defs/")]
	}
	switch kind := r.PeekKind(); {
	case is != nil && kind == jsontext.KindBeginObject:
		return r.inObject(is)
	case is != nil && is.Items != nil && kind == jsontext.KindBeginArray:
		for r.token(); r.goesOn(jsontext.KindEndArray); {
			if found := r.inValue(is.Items); found != nil {
				return found
			}
		}
		r.token()
	default:
		r.isOver = r.SkipValue() != nil
	}
	return nil
}

func (r *inputReader) inObject(is *schema) *unknown {
	for r.token(); r.goesOn(jsontext.KindEndObject); {
		name := r.token()
		field, isThere := is.field(name)
		switch {
		case r.isOver:
			return nil
		case !isThere && is.Others.refused:
			return &unknown{[]string{cut(name)}, slices.Sorted(maps.Keys(is.Properties))}
		case !isThere:
			// Of a map each value is described by the same.
			field = is.Others.are
		}
		if found := r.inValue(field); found != nil {
			found.place = append(found.place, cut(name))
			return found
		}
	}
	r.token()
	return nil
}

// goesOn tells whether there is more before this end.
func (r *inputReader) goesOn(end jsontext.Kind) bool { return !r.isOver && r.PeekKind() != end }

func (r *inputReader) token() string {
	token, err := r.ReadToken()
	if err != nil {
		r.isOver = true
		return ""
	}
	return token.String()
}

// field finds it by its name in JSON, or by the one in the contract, which is the title: `book_id` for `bookId`. JSON of
// proto takes both.
func (s *schema) field(name string) (*schema, bool) {
	if field, isThere := s.Properties[name]; isThere {
		return field, true
	}
	for _, field := range s.Properties {
		if field.Title == name {
			return field, true
		}
	}
	return nil, false
}

// So many characters of a name are told again: it comes from whoever calls, and can be as long as they like.
const longestName = 100

func cut(name string) string {
	characters := 0
	for at := range name {
		if characters == longestName {
			return name[:at] + "…"
		}
		characters++
	}
	return name
}
