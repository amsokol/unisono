# Listening in Rust

The component is the listener, and the program starts it: [the notices](../../example/notices/rust/src/lib.rs) and [the program](../../example/library/rust/src/lib.rs) of the example do so. The example keeps its marks in files. **With a database take the code below,** and change only the names and the work. It was tried with two copies of a program at once under load, with PostgreSQL and with YugabyteDB, and with sqlx.

```sql
CREATE TABLE marks (listener text PRIMARY KEY, mark text NOT NULL);
```

```rust
/// Each listener has a mark of its own. The name of the mark says which event it hears, and which of them
/// it wants: with another choice it is another one.
const ALL_RETURNED: &str = "book.returned, all";

/// Writes to those who wait for a book that has come back.
impl Listener<ListReturnedBooks> for Notices {
    type Error = Error;

    async fn mark(&self) -> Result<Option<String>, Error> {
        let mark = "SELECT mark FROM marks WHERE listener = $1";
        let mark = || sqlx::query_scalar(mark).bind(ALL_RETURNED);
        Ok(again(|| mark().fetch_optional(&self.db).boxed()).await?)
    }

    async fn heard(&self, after: &str, news: ListReturnedBooksResponse) -> Result<bool, Error> {
        let events = news.events.iter();
        let back: Vec<_> = events.filter_map(|event| event.book.id.clone()).collect();
        let mark = news.mark.as_deref().unwrap_or_default();
        Ok(again(|| self.writes(after, mark, &back).boxed()).await?)
    }

    /// Of what was before this mark nobody tells, so it looks how things stand. That is a question to a
    /// neighbour, and comes before the transaction.
    async fn begin(&self, after: Option<&str>, mark: &str) -> Result<bool, Error> {
        let (after, there) = (after.unwrap_or_default(), self.there_now().await?);
        Ok(again(|| self.writes(after, mark, &there).boxed()).await?)
    }
}

impl Notices {
    /// Moves the mark and writes to everybody who waits for one of these books, in one transaction. Then
    /// they wait no longer. It gives false when another copy of the program was faster.
    async fn writes(&self, after: &str, mark: &str, books: &[String]) -> sqlx::Result<bool> {
        let mut change = self.db.begin().await?;
        if !moves(&mut change, ALL_RETURNED, after, mark).await? {
            return Ok(false);
        }
        let write = "
            WITH heard AS (DELETE FROM wishes WHERE book_id = ANY($1) RETURNING reader, book_id)
            INSERT INTO letters (reader, book_id) SELECT reader, book_id FROM heard";
        sqlx::query(write).bind(books).execute(&mut *change).await?;
        change.commit().await?;
        Ok(true)
    }
}

/// Moves the mark, before anything else in the transaction: another copy waits here until this one is done,
/// and then finds no row.
async fn moves(
    change: &mut PgConnection,
    listener: &str,
    after: &str,
    mark: &str,
) -> sqlx::Result<bool> {
    if after.is_empty() {
        let first = "INSERT INTO marks (listener, mark) VALUES ($1, '') ON CONFLICT DO NOTHING";
        sqlx::query(first).bind(listener).execute(&mut *change).await?;
    }
    let moves = "UPDATE marks SET mark = $3 WHERE listener = $1 AND mark = $2";
    let moves = sqlx::query(moves).bind(listener).bind(after).bind(mark);
    Ok(moves.execute(change).await?.rows_affected() > 0)
}

/// Does something once more as long as another transaction is in the way, of another copy or of somebody
/// else. That is no failure, and the time of the listener ends it.
async fn again<'work, Done>(
    work: impl Fn() -> BoxFuture<'work, sqlx::Result<Done>>,
) -> sqlx::Result<Done> {
    loop {
        match work().await {
            Err(sqlx::Error::Database(refused))
                if matches!(refused.code().as_deref(), Some("40001" | "40P01")) => {}
            done => return done,
        }
    }
}
```

`there_now` is yours: here it asks `GetBook` for each book that somebody waits for. A component that has nothing to look at writes to nobody there. `boxed` and `BoxFuture` are of `futures-util`.

- **Only some of the events:** `fn only(&self) -> ListReturnedBooksRequest` gives the question, `ListReturnedBooksRequest::default().with_book_id(&*self.book)`, and the mark has the name `format!("book.returned, {}", self.book)`.
- **The program starts it** before it serves, in its own name: `program.listen::<ListReturnedBooks>(&own, &books, Arc::clone(&notices))?`. It hears as long as `program.serve` answers, and nothing with another server: there take `listen_until`.
- **Listeners that come and go,** such as one for each organisation with a database of its own: `program.listen_until::<ListReturnedBooks>(stop, &own, &books, notices)`, in a task for each. A `task_local` around it, as in `ORGANISATION.scope(id, …)`, is there in all three functions. It ends with `stop`, and whoever drops it breaks the work off. It gives an error when the neighbour refuses the question itself, because there is no such book.
- **How often and how many:** `fn every` is a second when nobody says it, and `fn limit` as many as the contract allows. After a full answer it asks at once.
- **A task or a loop of your own around the functions** is not needed. The program goes on, tries again, catches a panic and stops.
