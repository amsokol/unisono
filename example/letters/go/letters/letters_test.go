// The letters alone. Stand-ins publish the books and the loans, and answer for the books.
package letters_test

import (
	"context"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	journalv1 "github.com/amsokol/unisono/example/journal/go/generated/library/journal/v1"
	lettersv1 "github.com/amsokol/unisono/example/letters/api/generated/go/library/letters/v1"
	"github.com/amsokol/unisono/example/letters/go/letters"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/extensions/auth/go/authtest"
	"github.com/amsokol/unisono/library/go/unisono"
)

// shelf has a book of each number, but for `none`, and one copy of each, but for `lent`.
type shelf struct {
	booksv1.UnimplementedBooksServiceHandler
}

func book(id string, copies int32) *booksv1.Book {
	return booksv1.Book_builder{
		Id: &id, Title: proto.String("The title of " + id), Author: proto.String("Somebody"), Copies: &copies, Genre: booksv1.Genre_GENRE_NOVEL.Enum(),
	}.Build()
}

func (shelf) GetBook(_ context.Context, wanted *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	switch id := wanted.GetId(); id {
	case "none":
		return nil, booksv1.BooksServiceGetBookProblem_BOOK_NOT_FOUND.With(connect.NewError(connect.CodeNotFound, "There is none."))
	case "lent":
		return booksv1.GetBookResponse_builder{Book: book(id, 0)}.Build(), nil
	default:
		return booksv1.GetBookResponse_builder{Book: book(id, 1)}.Build(), nil
	}
}

// journaled takes the option of the example, and writes nothing.
type journaled struct{ unisono.BaseExtension }

func (journaled) Options() []protoreflect.ExtensionType {
	return []protoreflect.ExtensionType{journalv1.E_Journaled}
}

// program has the letters, and what publishes for them.
type program struct {
	*unisono.Program

	t        *testing.T
	returned unisono.Publisher[*booksv1.ReturnedBook]
	lent     unisono.Publisher[*loansv1.NewLoan]
	letters  lettersv1.LettersServiceClient
	by       func(reader string) context.Context
}

func begins(t *testing.T) program {
	t.Helper()
	issuer, key := authtest.Start(t, "test", "a-program"), authtest.NewKey("one")
	issuer.Publish(key.Published())
	signIn, err := auth.New(auth.Settings{Issuer: issuer.URL, Audience: "test", MCPAddress: "http://library.test/mcp"})
	if err != nil {
		t.Fatal(err)
	}
	made, err := unisono.NewProgram("letters", "0.0.0", []unisono.Contract{booksv1.UnisonoContract(), lettersv1.UnisonoContract()},
		[]unisono.Extension{signIn, journaled{}, unisono.InputCheck()})
	if err != nil {
		t.Fatal(err)
	}
	returned, err := made.Publisher[*booksv1.ReturnedBook]()
	if err != nil {
		t.Fatal(err)
	}
	lent, err := made.Publisher[*loansv1.NewLoan]()
	if err != nil {
		t.Fatal(err)
	}
	books, err := made.Component(func(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, shelf{}) })
	if err != nil {
		t.Fatal(err)
	}
	writes := letters.New(made.Nearby(books), 0)
	if err := made.Subscribe(made.Nearby(books), writes.Returned); err != nil {
		t.Fatal(err)
	}
	// Nobody asks the loans anything here: only the way to them is needed.
	loans, err := made.Component(func(*connect.Server) {})
	if err != nil {
		t.Fatal(err)
	}
	if err := made.Subscribe(made.Nearby(loans), writes.Lent); err != nil {
		t.Fatal(err)
	}
	post, err := made.Component(writes.Letters)
	if err != nil {
		t.Fatal(err)
	}
	return program{made, t, returned, lent, lettersv1.NewLettersServiceClient(made.Nearby(post)), func(reader string) context.Context {
		claims := issuer.Claims()
		claims["sub"] = reader
		ctx, call := connect.NewClientContext(t.Context())
		call.RequestHeader().Set("Authorization", "Bearer "+key.Sign(claims))
		return ctx
	}}
}

// waits lets a reader wish for a book.
func (p program) waits(reader, id string) error {
	_, err := p.letters.WaitForBook(p.by(reader), lettersv1.WaitForBookRequest_builder{BookId: &id}.Build())
	return err
}

// comesBack publishes a book as the shelf does, and lets the letters do their work.
func (p program) comesBack(id string) {
	p.t.Helper()
	p.returned.Publish(p.t.Context(), booksv1.ReturnedBook_builder{
		EventId: proto.String("a-return"), HappenedAt: timestamppb.Now(), Book: book(id, 1),
	}.Build())
	if err := p.Delivered(p.t.Context()); err != nil {
		p.t.Fatal(err)
	}
}

// since gives the letters to a reader since this mark, and the one behind them.
func (p program) since(reader, mark string) (come []*lettersv1.Letter, behind string) {
	p.t.Helper()
	now, err := p.letters.ListLetters(p.by(reader), lettersv1.ListLettersRequest_builder{After: &mark}.Build())
	if err != nil {
		p.t.Fatal(err)
	}
	return now.GetEvents(), now.GetMark()
}

func (p program) mark(reader string) string {
	p.t.Helper()
	now, err := p.letters.ListLetters(p.by(reader), &lettersv1.ListLettersRequest{})
	if err != nil || len(now.GetEvents()) != 0 {
		p.t.Fatalf("%v, %v", now, err)
	}
	return now.GetMark()
}

func TestABookThatComesBackIsALetterToWhoeverWaitsForIt(t *testing.T) {
	t.Parallel()
	made := begins(t)
	mark := made.mark("anna")
	if err := made.waits("anna", "lent"); err != nil {
		t.Fatal(err)
	}
	made.comesBack("another")
	made.comesBack("lent")
	// The wish has ended with the letter.
	made.comesBack("lent")
	come, _ := made.since("anna", mark)
	if len(come) != 1 || come[0].GetSubject() != lettersv1.Subject_SUBJECT_BOOK_IS_BACK || come[0].GetBookId() != "lent" || come[0].GetTitle() != "The title of lent" {
		t.Errorf("anna has %v", come)
	}
	if theirs, _ := made.since("ben", mark); len(theirs) != 0 {
		t.Errorf("ben has %v", theirs)
	}
}

func TestABookThatIsThereIsALetterAtOnce(t *testing.T) {
	t.Parallel()
	made := begins(t)
	mark := made.mark("anna")
	if err := made.waits("anna", "there"); err != nil {
		t.Fatal(err)
	}
	if come, _ := made.since("anna", mark); len(come) != 1 || come[0].GetBookId() != "there" {
		t.Errorf("anna has %v", come)
	}
}

func TestABookThatTheLibraryDoesNotHaveIsNotAwaited(t *testing.T) {
	t.Parallel()
	made := begins(t)
	mark := made.mark("anna")
	if problem := lettersv1.LettersServiceWaitForBookProblemOf(made.waits("anna", "none")); problem != lettersv1.LettersServiceWaitForBookProblem_BOOK_NOT_FOUND {
		t.Errorf("%q", problem)
	}
	made.comesBack("none")
	if come, _ := made.since("anna", mark); len(come) != 0 {
		t.Errorf("anna has %v", come)
	}
}

func TestANewLoanIsALetterToWhoeverHasTheBook(t *testing.T) {
	t.Parallel()
	made := begins(t)
	mark, due := made.mark("ben"), timestamppb.New(time.Unix(1_800_000_000, 0))
	for _, id := range []string{"dracula", "emma"} {
		made.lent.Publish(t.Context(), loansv1.NewLoan_builder{
			Reader: proto.String("ben"), Loan: loansv1.Loan_builder{BookId: proto.String(id), Title: proto.String("A title"), Due: due}.Build(),
		}.Build())
	}
	if err := made.Delivered(t.Context()); err != nil {
		t.Fatal(err)
	}
	come, behind := made.since("ben", mark)
	if len(come) != 2 || come[0].GetSubject() != lettersv1.Subject_SUBJECT_BOOK_IS_LENT || come[0].GetBookId() != "dracula" ||
		come[1].GetBookId() != "emma" || !proto.Equal(come[0].GetDue(), due) {
		t.Errorf("ben has %v", come)
	}
	if come, _ := made.since("ben", behind); len(come) != 0 {
		t.Errorf("they come again: %v", come)
	}
	if _, err := made.letters.ListLetters(made.by("ben"), lettersv1.ListLettersRequest_builder{After: proto.String("1-0")}.Build()); connect.CodeOf(err) != connect.CodeOutOfRange {
		t.Errorf("a mark of another time: %v", err)
	}
}
