// Package books is the logic of the books. They stand in memory: how a component keeps its data is its
// own affair.
package books

import (
	"context"
	"strings"
	"sync"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// Shelf is the shelf with the books.
type Shelf struct {
	mu    sync.Mutex
	books []*booksv1.Book
	// told are the books that came back, for an agent that asks for them. Nobody changes one of them.
	told news[*booksv1.ReturnedBook]

	returned unisono.Publisher[*booksv1.ReturnedBook]
}

// NewShelf gives a shelf with a few of them. It publishes each book that comes back.
func NewShelf(returned unisono.Publisher[*booksv1.ReturnedBook]) *Shelf {
	book := func(id, title, author string, genre booksv1.Genre, copies int32) *booksv1.Book {
		return booksv1.Book_builder{Id: &id, Title: &title, Author: &author, Genre: &genre, Copies: &copies}.Build()
	}
	return &Shelf{returned: returned, told: newNews[*booksv1.ReturnedBook](), books: []*booksv1.Book{
		book("dracula", "Dracula", "Bram Stoker", booksv1.Genre_GENRE_NOVEL, 2),
		book("pride-and-prejudice", "Pride and Prejudice", "Jane Austen", booksv1.Genre_GENRE_NOVEL, 1000),
		book("songs-of-innocence", "Songs of Innocence", "William Blake", booksv1.Genre_GENRE_POETRY, 1),
	}}
}

// Books is the service for readers.
func (s *Shelf) Books(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, s) }

// Copies is the service for those who lend the books.
func (s *Shelf) Copies(server *connect.Server) { booksv1.RegisterCopiesServiceHandler(server, s) }

// FindBooks gives the books with this part in their title and of this genre.
func (s *Shelf) FindBooks(_ context.Context, request *booksv1.FindBooksRequest) (*booksv1.FindBooksResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	part := strings.ToLower(request.GetTitle())
	var found []*booksv1.Book
	for _, book := range s.books {
		ofGenre := !request.HasGenre() || book.GetGenre() == request.GetGenre()
		if ofGenre && strings.Contains(strings.ToLower(book.GetTitle()), part) {
			found = append(found, proto.CloneOf(book))
		}
	}
	return booksv1.FindBooksResponse_builder{Books: found}.Build(), nil
}

// GetBook gives one book.
func (s *Shelf) GetBook(_ context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	book := s.find(request.GetId())
	if book == nil {
		return nil, booksv1.BooksServiceGetBookProblem_BOOK_NOT_FOUND.With(notFound())
	}
	return booksv1.GetBookResponse_builder{Book: proto.CloneOf(book)}.Build(), nil
}

// WatchReturns gives each book that comes back from now on.
func (s *Shelf) WatchReturns(ctx context.Context, request *booksv1.WatchReturnsRequest, to booksv1.BooksServiceWatchReturnsServerStream) error {
	for returned := range s.returned.All(ctx) {
		if request.HasBookId() && returned.GetBook().GetId() != request.GetBookId() {
			continue
		}
		if err := to.Send(booksv1.WatchReturnsResponse_builder{Returned: returned}.Build()); err != nil {
			return err
		}
	}
	return nil
}

// ListReturnedBooks gives the books that have come back since the mark that whoever calls has.
func (s *Shelf) ListReturnedBooks(_ context.Context, request *booksv1.ListReturnedBooksRequest) (*booksv1.ListReturnedBooksResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	// Whoever waits for a book that is not there would wait for ever.
	if request.HasBookId() && s.find(request.GetBookId()) == nil {
		return nil, booksv1.BooksServiceListReturnedBooksProblem_BOOK_NOT_FOUND.With(notFound())
	}
	events, mark, err := s.told.since(request, func(one *booksv1.ReturnedBook) bool {
		return !request.HasBookId() || one.GetBook().GetId() == request.GetBookId()
	})
	if err != nil {
		return nil, err
	}
	return booksv1.ListReturnedBooksResponse_builder{Events: events, Mark: &mark}.Build(), nil
}

// TakeCopy takes a copy of a book off the shelf.
func (s *Shelf) TakeCopy(_ context.Context, request *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	book := s.find(request.GetId())
	if book == nil {
		return nil, booksv1.CopiesServiceTakeCopyProblem_BOOK_NOT_FOUND.With(notFound())
	}
	if book.GetCopies() == 0 {
		return nil, booksv1.CopiesServiceTakeCopyProblem_NO_COPY_LEFT.With(
			connect.NewError(connect.CodeFailedPrecondition, "All copies are lent."))
	}
	book.SetCopies(book.GetCopies() - 1)
	return booksv1.TakeCopyResponse_builder{Book: proto.CloneOf(book)}.Build(), nil
}

// ReturnCopy puts a copy of a book back on the shelf.
func (s *Shelf) ReturnCopy(_ context.Context, request *booksv1.ReturnCopyRequest) (*booksv1.ReturnCopyResponse, error) {
	returned, err := s.putBack(request.GetId())
	if err != nil {
		return nil, err
	}
	// Only now: whoever gets it may call the shelf, and finds the copy there.
	s.returned.Publish(returned)
	return booksv1.ReturnCopyResponse_builder{Book: proto.CloneOf(returned.GetBook())}.Build(), nil
}

func (s *Shelf) putBack(id string) (*booksv1.ReturnedBook, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	book := s.find(id)
	if book == nil {
		return nil, booksv1.CopiesServiceReturnCopyProblem_BOOK_NOT_FOUND.With(notFound())
	}
	book.SetCopies(book.GetCopies() + 1)
	return s.told.add(func(number string) *booksv1.ReturnedBook {
		return booksv1.ReturnedBook_builder{
			EventId: proto.String("return-" + number), HappenedAt: timestamppb.Now(), Book: proto.CloneOf(book),
		}.Build()
	}), nil
}

// find gives the book itself, or nil: whoever answers with it takes a copy.
func (s *Shelf) find(id string) *booksv1.Book {
	for _, book := range s.books {
		if book.GetId() == id {
			return book
		}
	}
	return nil
}

// notFound is what each method that asks for a book gives a name from its own contract.
func notFound() error {
	return connect.NewError(connect.CodeNotFound,
		"The library has no book with this number. FindBooks gives those it has.")
}
