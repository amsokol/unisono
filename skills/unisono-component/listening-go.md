# Listening in Go

The component has the listener, and the program starts it: [notices.go](../../example/notices/go/notices/notices.go) and [the program](../../example/library/go/programs/notices.go) of the example do so. The example keeps its marks in files. **With a database take the code below,** and change only the names and the work. It was tried with two copies of a program at once under load, with PostgreSQL and with YugabyteDB, and with pgx.

```sql
CREATE TABLE marks (listener text PRIMARY KEY, mark text NOT NULL);
```

```go
// Each listener has a mark of its own. The name of the mark says which event it hears, and which of them it wants: with
// another choice it is another one.
const allReturned = "book.returned, all"

// Returned writes to those who wait for a book that has come back.
func (n *Notices) Returned() unisono.Listener[*booksv1.ListReturnedBooksRequest, *booksv1.ListReturnedBooksResponse] {
	return unisono.Listener[*booksv1.ListReturnedBooksRequest, *booksv1.ListReturnedBooksResponse]{
		Mark: func(ctx context.Context) (string, error) { return n.mark(ctx, allReturned) },
		Heard: func(ctx context.Context, after string, news *booksv1.ListReturnedBooksResponse) (bool, error) {
			var back []string
			for _, event := range news.GetEvents() {
				back = append(back, event.GetBook().GetId())
			}
			return n.moves(ctx, allReturned, after, news.GetMark(), write(ctx, back))
		},
		// Of what was before this mark nobody tells, so it looks how things stand. That is a question to a neighbour, and
		// comes before the transaction.
		Begin: func(ctx context.Context, after, mark string) (bool, error) {
			there, err := n.thereNow(ctx)
			if err != nil {
				return false, err
			}
			return n.moves(ctx, allReturned, after, mark, write(ctx, there))
		},
	}
}

// write writes to everybody who waits for one of these books. Then they wait no longer.
func write(ctx context.Context, books []string) func(pgx.Tx) error {
	return func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			WITH heard AS (DELETE FROM wishes WHERE book_id = ANY($1) RETURNING reader, book_id)
			INSERT INTO letters (reader, book_id) SELECT reader, book_id FROM heard`, books)
		return err
	}
}

// mark gives the one that is kept for a listener, and "" when there is none yet.
func (n *Notices) mark(ctx context.Context, listener string) (mark string, err error) {
	err = again(func() error {
		err := n.db.QueryRow(ctx, `SELECT mark FROM marks WHERE listener = $1`, listener).Scan(&mark)
		if errors.Is(err, pgx.ErrNoRows) {
			return nil
		}
		return err
	})
	return mark, err
}

// moves moves the mark and does the work in one transaction. It gives false when another copy of the program was faster.
func (n *Notices) moves(ctx context.Context, listener, after, mark string, work func(pgx.Tx) error) (moved bool, err error) {
	err = again(func() error {
		return pgx.BeginFunc(ctx, n.db, func(tx pgx.Tx) error {
			if after == "" {
				if _, err := tx.Exec(ctx, `INSERT INTO marks (listener, mark) VALUES ($1, '') ON CONFLICT DO NOTHING`, listener); err != nil {
					return err
				}
			}
			// The mark first: another copy waits here until this one is done, and then finds no row.
			rows, err := tx.Exec(ctx, `UPDATE marks SET mark = $3 WHERE listener = $1 AND mark = $2`, listener, after, mark)
			if err != nil {
				return err
			}
			if moved = rows.RowsAffected() > 0; !moved {
				return nil
			}
			return work(tx)
		})
	})
	return moved && err == nil, err
}

// again does something once more as long as another transaction is in the way, of another copy or of somebody else. That is
// no failure, and the ctx of the listener ends it.
func again(do func() error) error {
	for {
		err := do()
		var refused *pgconn.PgError
		if !errors.As(err, &refused) || refused.Code != "40001" && refused.Code != "40P01" {
			return err
		}
	}
}
```

`thereNow` is yours: here it asks `GetBook` for each book that somebody waits for. A component that has nothing to look at gives `moves` a work that does nothing.

- **Only some of the events:** `Only: booksv1.ListReturnedBooksRequest_builder{BookId: &id}.Build()`, and the mark has the name `"book.returned, " + id`.
- **The program starts it** before it serves, in its own name: `err := program.Listen(own, booksv1.NewBooksServiceClient(books).ListReturnedBooks, notices.Returned())`. It hears as long as `program.Serve` answers, and nothing with another server: there take `ListenUntil`.
- **Listeners that come and go,** such as one for each organisation with a database of its own: `err := program.ListenUntil(ctx, own, ask, notices.For(organisation).Returned())`, in a goroutine for each. It ends with `ctx`, and what stands in `ctx` is there in all three functions. Take a `ctx` of the program: that of a call ends with the call, and has in it who has called. It gives an error when the neighbour refuses the question itself, because there is no such book.
- **How often and how many:** `Every` is a second when nobody says it, and `Limit` as many as the contract allows. After a full answer it asks at once.
- **A goroutine or a loop of your own around the functions** is not needed. The program goes on, tries again, catches a panic and stops.
