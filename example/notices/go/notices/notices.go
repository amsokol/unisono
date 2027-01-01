// Package notices is the logic of the letters to the readers. It hears what happens to the books and to the loans, and does
// not know where they are.
package notices

import (
	"context"
	"fmt"
	"slices"
	"strconv"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/encoding/protojson"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	noticesv1 "github.com/amsokol/unisono/example/notices/api/generated/go/library/notices/v1"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/library/go/unisono"
)

// usually is how many letters are told at once when whoever calls does not say it. The contract tells of it.
const usually = 100

// The names of the marks. A listener that wants only some of the events has that in its name too, for with another choice it
// begins anew.
const (
	markOfReturned = "book.returned"
	markOfNewLoans = "loan.begun"
)

// What the two listeners take.
type (
	// Returned hears of the books that have come back.
	Returned = unisono.Listener[*booksv1.ListReturnedBooksRequest, *booksv1.ListReturnedBooksResponse]
	// NewLoans hears who has got which book.
	NewLoans = unisono.Listener[*loansv1.ListNewLoansRequest, *loansv1.ListNewLoansResponse]
)

// Notices are the wishes and the letters.
type Notices struct {
	books booksv1.BooksServiceClient
	kept  *keeper
}

// New takes up what stands in this folder, with the way to the books.
func New(folder string, books *connect.Client) (*Notices, error) {
	kept, err := openKeeper(folder)
	if err != nil {
		return nil, err
	}
	return &Notices{booksv1.NewBooksServiceClient(books), kept}, nil
}

// Notices is the service for readers.
func (n *Notices) Notices(server *connect.Server) { noticesv1.RegisterNoticesServiceHandler(server, n) }

// WaitForBook notes that whoever calls waits for a book.
func (n *Notices) WaitForBook(ctx context.Context, request *noticesv1.WaitForBookRequest) (*noticesv1.WaitForBookResponse, error) {
	reader, err := auth.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	wanted := wish{reader.ID, request.GetBookId()}
	isNew, err := n.kept.change(func(now *state) (bool, error) {
		if slices.Contains(now.Wishes, wanted) {
			return false, nil
		}
		now.Wishes = append(now.Wishes, wanted)
		return true, nil
	})
	if err != nil {
		return nil, err
	}
	// Only now: a copy that came back between a look at the shelf and the wish would be missed.
	found, err := n.books.GetBook(ctx, booksv1.GetBookRequest_builder{Id: &wanted.BookID}.Build())
	if err == nil {
		_, err = n.kept.change(func(now *state) (bool, error) {
			all := len(now.Letters)
			err := now.tell(found.GetBook())
			return len(now.Letters) > all, err
		})
	}
	if err == nil {
		return &noticesv1.WaitForBookResponse{}, nil
	}
	if isNew {
		// Whoever calls hears that it was in vain.
		if _, err := n.kept.change(func(now *state) (bool, error) {
			all := len(now.Wishes)
			now.Wishes = slices.DeleteFunc(now.Wishes, func(one wish) bool { return one == wanted })
			return len(now.Wishes) < all, nil
		}); err != nil {
			return nil, err
		}
	}
	if booksv1.BooksServiceGetBookProblemOf(err) == booksv1.BooksServiceGetBookProblem_BOOK_NOT_FOUND {
		return nil, noticesv1.NoticesServiceWaitForBookProblem_BOOK_NOT_FOUND.With(
			connect.NewError(connect.CodeNotFound, "The library has no book with this number. FindBooks gives those it has."))
	}
	return nil, err
}

// ListLetters gives the letters to whoever calls since the mark that they have.
func (n *Notices) ListLetters(ctx context.Context, request *noticesv1.ListLettersRequest) (*noticesv1.ListLettersResponse, error) {
	reader, err := auth.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	now, err := n.kept.now()
	if err != nil {
		return nil, err
	}
	mark := len(now.Letters)
	var events []*noticesv1.Letter
	if request.HasAfter() {
		after, err := strconv.Atoi(request.GetAfter())
		if err != nil || after < 0 || after > mark {
			return nil, connect.NewError(connect.CodeOutOfRange, "Nobody knows what came after this mark.")
		}
		limit := usually
		if request.HasLimit() {
			limit = int(request.GetLimit())
		}
		for place, one := range now.Letters[after:] {
			if one.Reader != reader.ID {
				continue
			}
			letter := &noticesv1.Letter{}
			if err := protojson.Unmarshal(one.Letter, letter); err != nil {
				return nil, err
			}
			events = append(events, letter)
			if len(events) == limit {
				mark = after + place + 1
				break
			}
		}
	}
	return noticesv1.ListLettersResponse_builder{Events: events, Mark: new(strconv.Itoa(mark))}.Build(), nil
}

// Returned writes to those who wait for a book that has come back.
func (n *Notices) Returned() Returned {
	return Returned{
		Mark: n.mark(markOfReturned),
		Heard: func(_ context.Context, after string, news *booksv1.ListReturnedBooksResponse) (bool, error) {
			return n.moves(markOfReturned, after, news.GetMark(), func(now *state) error {
				for _, event := range news.GetEvents() {
					if err := now.tell(event.GetBook()); err != nil {
						return err
					}
				}
				return nil
			})
		},
		// What came back before the mark of now nobody tells any more, so it looks at the shelf.
		Begin: func(ctx context.Context, after, mark string) (bool, error) {
			now, err := n.kept.now()
			if err != nil {
				return false, err
			}
			there, err := n.lookFor(ctx, now.Wishes)
			if err != nil {
				return false, err
			}
			return n.moves(markOfReturned, after, mark, func(now *state) error {
				for _, book := range there {
					if err := now.tell(book); err != nil {
						return err
					}
				}
				return nil
			})
		},
	}
}

// NewLoans writes to each reader until when they have the book that they have just got.
func (n *Notices) NewLoans() NewLoans {
	return NewLoans{
		Mark: n.mark(markOfNewLoans),
		Heard: func(_ context.Context, after string, news *loansv1.ListNewLoansResponse) (bool, error) {
			return n.moves(markOfNewLoans, after, news.GetMark(), func(now *state) error {
				for _, event := range news.GetEvents() {
					loan := event.GetLoan()
					if err := now.write(event.GetReader(), noticesv1.Letter_builder{
						Subject: noticesv1.Subject_SUBJECT_BOOK_IS_LENT.Enum(),
						BookId:  new(loan.GetBookId()), Title: new(loan.GetTitle()), Due: loan.GetDue(),
					}.Build()); err != nil {
						return err
					}
				}
				return nil
			})
		},
		// Who has got a book before hears nothing: the loans tell nobody what all readers have.
		Begin: func(_ context.Context, after, mark string) (bool, error) {
			return n.moves(markOfNewLoans, after, mark, func(*state) error { return nil })
		},
	}
}

func (n *Notices) mark(of string) func(context.Context) (string, error) {
	return func(context.Context) (string, error) {
		now, err := n.kept.now()
		if err != nil {
			return "", err
		}
		return now.Marks[of], nil
	}
}

// moves keeps this work together with the mark behind it, when the mark stands where the listener has asked from. If it does
// not, another copy of the program has done the work.
func (n *Notices) moves(of, after, mark string, work func(now *state) error) (bool, error) {
	return n.kept.change(func(now *state) (bool, error) {
		if now.Marks[of] != after {
			return false, nil
		}
		now.Marks[of] = mark
		err := work(now)
		return err == nil, err
	})
}

// lookFor gives the books that somebody waits for and that are there. It asks in the name of the program.
func (n *Notices) lookFor(ctx context.Context, wishes []wish) ([]*booksv1.Book, error) {
	var there []*booksv1.Book
	seen := map[string]bool{}
	for _, one := range wishes {
		if seen[one.BookID] {
			continue
		}
		seen[one.BookID] = true
		found, err := n.books.GetBook(ctx, booksv1.GetBookRequest_builder{Id: &one.BookID}.Build())
		if booksv1.BooksServiceGetBookProblemOf(err) == booksv1.BooksServiceGetBookProblem_BOOK_NOT_FOUND {
			// The library does not have it any more. It may come again.
			continue
		}
		if err != nil {
			return nil, err
		}
		there = append(there, found.GetBook())
	}
	return there, nil
}

// tell writes to everybody who waits for this book, when a copy of it is there. Their wishes end with it.
func (s *state) tell(book *booksv1.Book) error {
	if book.GetCopies() == 0 {
		return nil
	}
	var others []wish
	for _, one := range s.Wishes {
		if one.BookID != book.GetId() {
			others = append(others, one)
			continue
		}
		if err := s.write(one.Reader, noticesv1.Letter_builder{
			Subject: noticesv1.Subject_SUBJECT_BOOK_IS_BACK.Enum(), BookId: proto.String(book.GetId()), Title: proto.String(book.GetTitle()),
		}.Build()); err != nil {
			return err
		}
	}
	s.Wishes = others
	return nil
}

// write writes a letter to a reader, with the next number.
func (s *state) write(reader string, letter *noticesv1.Letter) error {
	letter.SetEventId(fmt.Sprintf("letter-%d", len(s.Letters)+1))
	letter.SetHappenedAt(&timestamppb.Timestamp{Seconds: time.Now().Unix()})
	text, err := protojson.Marshal(letter)
	if err != nil {
		return err
	}
	s.Letters = append(s.Letters, written{reader, text})
	return nil
}
