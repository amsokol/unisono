package programs

import (
	"context"
	"fmt"
	"slices"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	journalv1 "github.com/amsokol/unisono/example/journal/go/generated/library/journal/v1"
	signinv1 "github.com/amsokol/unisono/library/go/generated/unisono/signin/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// others says that it carries out the options that are not measured.
type others struct{ unisono.BaseExtension }

func (others) Options() []protoreflect.ExtensionType {
	return []protoreflect.ExtensionType{journalv1.E_Journaled, signinv1.E_Callers}
}

// answers gives these books, whatever is asked.
type answers struct {
	booksv1.UnimplementedBooksServiceHandler

	books []*booksv1.Book
}

func (a answers) FindBooks(context.Context, *booksv1.FindBooksRequest) (*booksv1.FindBooksResponse, error) {
	return booksv1.FindBooksResponse_builder{Books: a.books}.Build(), nil
}

// How long a component waits for another one in its own program: the whole call, with its packing, the check of the
// limits and the unpacking. `mise run measure` shows it beside that in Rust: the middle one of many calls, one after the
// other.
func BenchmarkACallToANeighbour(b *testing.B) {
	for _, many := range []int{0, 1, 50, 500} {
		b.Run(fmt.Sprintf("books=%d", many), func(b *testing.B) {
			shelf := answers{books: slices.Repeat([]*booksv1.Book{booksv1.Book_builder{
				Id: proto.String("a-book-with-a-number"), Title: proto.String("A title of a usual length for a book"),
				Author: proto.String("Somebody who writes"), Copies: proto.Int32(3), Genre: booksv1.Genre_GENRE_NOVEL.Enum(),
			}.Build()}, many)}
			program, err := unisono.NewProgram("measure", "0", []unisono.Contract{booksv1.UnisonoContract()},
				[]unisono.Extension{others{}, unisono.InputCheck()})
			if err != nil {
				b.Fatal(err)
			}
			component, err := program.Component(func(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, shelf) })
			if err != nil {
				b.Fatal(err)
			}
			books := booksv1.NewBooksServiceClient(program.Nearby(component))
			answer, err := shelf.FindBooks(b.Context(), nil)
			if err != nil {
				b.Fatal(err)
			}
			var times []time.Duration
			for b.Loop() {
				asked := booksv1.FindBooksRequest_builder{Title: proto.String("a title")}.Build()
				begun := time.Now()
				if _, err := books.FindBooks(b.Context(), asked); err != nil {
					b.Fatal(err)
				}
				times = append(times, time.Since(begun))
			}
			slices.Sort(times)
			b.ReportMetric(float64(proto.Size(answer)), "bytes")
			b.ReportMetric(float64(times[len(times)/2].Nanoseconds())/1000, "microseconds")
			b.ReportMetric(0, "ns/op")
		})
	}
}
