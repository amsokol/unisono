// Package letters is the logic of the letters to the readers. It has subscribed to the books that come back and to the
// loans that begin, and does not know who publishes them. All stands in memory.
package letters

import (
	"context"
	"fmt"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	lettersv1 "github.com/amsokol/unisono/example/letters/api/generated/go/library/letters/v1"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
)

// usually is how many letters are told at once when whoever calls does not say it. The contract tells of it.
const usually = 100

// Letters are the letters, and the wishes of those who wait for a book.
type Letters struct {
	books booksv1.BooksServiceClient
	// postTakes is how long the post takes before the library can go on with the next letter.
	postTakes time.Duration
	// begun is when the program has started: the numbers begin anew then, and this tells the letters of now from those that
	// somebody has from before.
	begun int64

	mu     sync.Mutex
	wishes []wish
	// Nobody changes a letter. The mark after one is its place here, and 0 stands before all.
	letters []written
}

type (
	wish    struct{ reader, bookID string }
	written struct {
		reader string
		letter *lettersv1.Letter
	}
)

// New gives none yet, with the way to the books, and with a post that takes so long.
func New(books *connect.Client, postTakes time.Duration) *Letters {
	return &Letters{books: booksv1.NewBooksServiceClient(books), postTakes: postTakes, begun: time.Now().UnixMilli()}
}

// Letters is the service for readers.
func (l *Letters) Letters(server *connect.Server) { lettersv1.RegisterLettersServiceHandler(server, l) }

// Returned writes to everybody who waits for the book that has come back.
func (l *Letters) Returned(_ context.Context, one *booksv1.WatchReturnsResponse) error {
	time.Sleep(l.postTakes)
	l.tell(one.GetReturned().GetBook())
	return nil
}

// Lent writes to a reader until when they have the book that they have just got.
func (l *Letters) Lent(_ context.Context, one *loansv1.WatchLoansResponse) error {
	time.Sleep(l.postTakes)
	l.mu.Lock()
	defer l.mu.Unlock()
	loan := one.GetLent().GetLoan()
	l.write(one.GetLent().GetReader(), lettersv1.Letter_builder{
		Subject: lettersv1.Subject_SUBJECT_BOOK_IS_LENT.Enum(), BookId: new(loan.GetBookId()), Title: new(loan.GetTitle()), Due: loan.GetDue(),
	}.Build())
	return nil
}

// WaitForBook notes that whoever calls waits for a book.
func (l *Letters) WaitForBook(ctx context.Context, request *lettersv1.WaitForBookRequest) (*lettersv1.WaitForBookResponse, error) {
	reader, err := auth.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	wanted := wish{reader.ID, request.GetBookId()}
	isNew := l.note(wanted)
	// Only now: a copy that came back between a look at the shelf and the wish would be missed.
	found, err := l.books.GetBook(ctx, booksv1.GetBookRequest_builder{Id: &wanted.bookID}.Build())
	if err == nil {
		l.tell(found.GetBook())
		return &lettersv1.WaitForBookResponse{}, nil
	}
	if isNew {
		// Whoever calls hears that it was in vain.
		l.forget(wanted)
	}
	if booksv1.BooksServiceGetBookProblemOf(err) == booksv1.BooksServiceGetBookProblem_BOOK_NOT_FOUND {
		return nil, lettersv1.LettersServiceWaitForBookProblem_BOOK_NOT_FOUND.With(
			connect.NewError(connect.CodeNotFound, "The library has no book with this number. FindBooks gives those it has."))
	}
	return nil, err
}

// note tells whether the wish is a new one.
func (l *Letters) note(wanted wish) bool {
	l.mu.Lock()
	defer l.mu.Unlock()
	if slices.Contains(l.wishes, wanted) {
		return false
	}
	l.wishes = append(l.wishes, wanted)
	return true
}

func (l *Letters) forget(wanted wish) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.wishes = slices.DeleteFunc(l.wishes, func(one wish) bool { return one == wanted })
}

// tell writes to everybody who waits for this book, when a copy of it is there. Their wishes end with it.
func (l *Letters) tell(book *booksv1.Book) {
	if book.GetCopies() == 0 {
		return
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	l.wishes = slices.DeleteFunc(l.wishes, func(one wish) bool {
		if one.bookID != book.GetId() {
			return false
		}
		l.write(one.reader, lettersv1.Letter_builder{
			Subject: lettersv1.Subject_SUBJECT_BOOK_IS_BACK.Enum(), BookId: new(book.GetId()), Title: new(book.GetTitle()),
		}.Build())
		return true
	})
}

// write gives the letter the next number.
func (l *Letters) write(reader string, letter *lettersv1.Letter) {
	letter.SetEventId("letter-" + l.mark(len(l.letters)+1))
	letter.SetHappenedAt(timestamppb.Now())
	l.letters = append(l.letters, written{reader, letter})
}

// ListLetters gives an agent the letters to whoever calls since the mark that it has.
func (l *Letters) ListLetters(ctx context.Context, request *lettersv1.ListLettersRequest) (*lettersv1.ListLettersResponse, error) {
	reader, err := auth.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	mark := len(l.letters)
	var events []*lettersv1.Letter
	if request.HasAfter() {
		after, is := l.place(request.GetAfter())
		if !is {
			return nil, connect.NewError(connect.CodeOutOfRange, "Nobody knows any more what came after this mark.")
		}
		limit := usually
		if request.HasLimit() {
			limit = int(request.GetLimit())
		}
		for place, one := range l.letters[after:] {
			if one.reader != reader.ID {
				continue
			}
			events = append(events, one.letter)
			if len(events) == limit {
				mark = after + place + 1
				break
			}
		}
	}
	return lettersv1.ListLettersResponse_builder{Events: events, Mark: proto.String(l.mark(mark))}.Build(), nil
}

func (l *Letters) mark(place int) string { return fmt.Sprintf("%d-%d", l.begun, place) }

// place is the one that a mark names, when it is one of now.
func (l *Letters) place(mark string) (int, bool) {
	begun, place, _ := strings.Cut(mark, "-")
	number, err := strconv.Atoi(place)
	return number, err == nil && begun == strconv.FormatInt(l.begun, 10) && 0 <= number && number <= len(l.letters)
}
