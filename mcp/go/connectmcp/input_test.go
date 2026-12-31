package connectmcp

import (
	"encoding/json"
	"fmt"
	"strings"
	"testing"
)

// As protoc-gen-unisono writes it.
const written = `{
	"type": "object",
	"properties": {
		"bookId": { "type": "string", "title": "book_id" },
		"place": { "title": "place", "$ref": "#/$defs/library.v1.Place" },
		"places": { "type": "array", "items": { "$ref": "#/$defs/library.v1.Place" } },
		"byName": { "type": "object", "additionalProperties": { "$ref": "#/$defs/library.v1.Place" } },
		"notes": { "title": "notes", "$ref": "#/$defs/google.protobuf.Struct" },
		"anything": { "type": "object", "additionalProperties": true }
	},
	"additionalProperties": false,
	"$defs": {
		"library.v1.Place": {
			"type": "object",
			"properties": {
				"shelf": { "type": "string", "title": "shelf" },
				"beside": { "title": "beside", "$ref": "#/$defs/library.v1.Place" }
			},
			"additionalProperties": false
		},
		"google.protobuf.Struct": { "type": "object", "additionalProperties": { "$ref": "#/$defs/google.protobuf.Value" } },
		"google.protobuf.Value": { "oneOf": [{ "type": "object", "additionalProperties": true }] }
	}
}`

func saidOf(t *testing.T, described, input string) string {
	t.Helper()
	var read schema
	if err := json.Unmarshal([]byte(described), &read); err != nil {
		t.Fatal(err)
	}
	return read.unknownField([]byte(input))
}

func TestAFieldThatTheSchemaHasIsLetThrough(t *testing.T) {
	t.Parallel()
	for _, input := range []string{
		`{}`,
		`{ "bookId": "a", "place": { "beside": { "shelf": "b" } } }`,
		`{ "book_id": "a" }`,
		`{ "places": [{ "shelf": "a" }], "byName": { "whatever": { "shelf": "a" } } }`,
		`{ "places": [], "byName": {} }`,
		`{ "notes": { "whatever": { "is": ["there"] } } }`,
		`{ "anything": { "whatever": { "is": ["there"] } } }`,
		// Of another type than it should be, or no JSON: that is for whoever reads it as a message.
		`{ "place": "a", "places": { "shelf": "a" }, "bookId": { "a": 1 } }`,
		`{ "place": null }`,
		`[{ "row": 1 }]`,
		`{ "places": [`,
		`{ "places": [}`,
		`{ "place": {`,
		`{ 1: 2 }`,
		`{`,
		``,
	} {
		if said := saidOf(t, written, input); said != "" {
			t.Errorf("%s: %s", input, said)
		}
	}
}

func TestAFieldThatIsNotThereIsNamedWithItsPlace(t *testing.T) {
	t.Parallel()
	const ofAPlace, ofAll = `"beside", "shelf"`, `"anything", "bookId", "byName", "notes", "place", "places"`
	for _, one := range []struct{ input, place, known string }{
		{`{ "book": "a" }`, "book", ofAll},
		{`{ "bookId": "a", "place": {}, "places": [{}], "byName": { "a": {} }, "notes": { "a": [] }, "book": "a" }`, "book", ofAll},
		{`{ "place": { "beside": { "row": 1 } } }`, "place.beside.row", ofAPlace},
		{`{ "places": [{ "shelf": "a" }, { "row": 1 }] }`, "places.row", ofAPlace},
		{`{ "byName": { "a": { "row": 1 } } }`, "byName.a.row", ofAPlace},
	} {
		expected := fmt.Sprintf(`There is no field "%s". There are: %s.`, one.place, one.known)
		if said := saidOf(t, written, one.input); said != expected {
			t.Errorf("%s\nexpected: %s\nsaid:     %s", one.input, expected, said)
		}
	}
	said := saidOf(t, `{ "type": "object", "additionalProperties": false }`, `{ "day": 1 }`)
	if said != `There is no field "day", nor any other.` {
		t.Errorf("of a message without fields: %s", said)
	}
}

// JSON Schema has them, and someone may have written the description by hand.
func TestASchemaMayBeOnlyYesOrNo(t *testing.T) {
	t.Parallel()
	const described = `{"properties":{"any":true,"none":false,"list":{"items":true}},"additionalProperties":false,"$defs":{"a":true}}`
	for input, expected := range map[string]string{
		`{"any":{"a":[{"b":1}]},"none":{"c":2},"list":[{"d":3}]}`: "",
		`{"other":1}`: `There is no field "other". There are: "any", "list", "none".`,
	} {
		if said := saidOf(t, described, input); said != expected {
			t.Errorf("%s: %q", input, said)
		}
	}
}

func TestALongNameIsCut(t *testing.T) {
	t.Parallel()
	long := strings.Repeat("ä", 200_000)
	for _, input := range []string{
		fmt.Sprintf(`{ %q: 1 }`, long),
		fmt.Sprintf(`{ "byName": { %q: { %q: 1 } } }`, long, long),
	} {
		said := saidOf(t, written, input)
		if len(said) > 1000 || !strings.Contains(said, `ää…". There are: `) {
			t.Errorf("%d bytes: %.200s", len(said), said)
		}
	}
}
