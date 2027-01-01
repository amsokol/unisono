//! Where the component keeps what it knows.

use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use notices_api::Letter;
use serde::{Deserialize, Serialize};
use tokio::{
    fs::{self, OpenOptions},
    io::AsyncWriteExt as _,
    sync::{Mutex, MutexGuard},
};
use uuid::Uuid;

/// All that the component keeps. What a listener has done stands beside its mark, so both are kept
/// together or neither of them is.
#[derive(Clone, Default, Deserialize, Serialize)]
pub(crate) struct State {
    /// How far each listener has come, by its name. Each has a mark of its own: with the same one for two
    /// of them the one would pass over what the other has not heard yet.
    pub(crate) marks: BTreeMap<String, String>,
    pub(crate) wishes: Vec<Wish>,
    pub(crate) letters: Vec<Written>,
}

/// The wish of somebody who waits for a book.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Wish {
    pub(crate) reader: String,
    pub(crate) book_id: String,
}

/// A letter to a reader.
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Written {
    pub(crate) reader: String,
    pub(crate) letter: Letter,
}

/// Keeps the state in a folder, and several copies of the program may have the same one. Each new state is
/// a file with the next number, and a file with the same name can be made only once. So when two of them
/// change something at the same time, one comes too late: it reads what the other has made of it, and
/// decides again.
///
/// The files stay, and each of them holds everything: that is enough to show it. A component that runs for
/// long takes a database, where a transaction does the same.
pub(crate) struct Keeper {
    folder: PathBuf,
    last: Mutex<Last>,
}

/// The last state that this copy knows, and its number.
#[derive(Default)]
struct Last {
    number: u64,
    state: State,
}

impl Keeper {
    pub(crate) async fn open(folder: &Path) -> io::Result<Self> {
        fs::create_dir_all(folder).await?;
        Ok(Self {
            folder: folder.to_owned(),
            last: Mutex::default(),
        })
    }

    fn file(&self, number: u64) -> PathBuf {
        self.folder.join(format!("{number}.json"))
    }

    /// How things stand.
    pub(crate) async fn now(&self) -> io::Result<State> {
        Ok(self.read().await?.state.clone())
    }

    async fn read(&self) -> io::Result<MutexGuard<'_, Last>> {
        let mut last = self.last.lock().await;
        self.read_on(&mut last).await?;
        Ok(last)
    }

    async fn read_on(&self, last: &mut Last) -> io::Result<()> {
        loop {
            match fs::read(self.file(last.number + 1)).await {
                Ok(next) => {
                    last.state = serde_json::from_slice(&next)?;
                    last.number += 1;
                }
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error),
            }
        }
    }

    /// Lets somebody change the state, and keeps it when they say that they have. They are asked again
    /// when another copy of the program was faster.
    pub(crate) async fn change(
        &self,
        by: impl Fn(&mut State) -> bool + Send + Sync,
    ) -> io::Result<bool> {
        let mut last = self.read().await?;
        loop {
            let mut state = last.state.clone();
            if !by(&mut state) {
                return Ok(false);
            }
            match self.write(last.number + 1, &state).await {
                Ok(()) => return Ok(true),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    self.read_on(&mut last).await?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Makes the file with this number, whole or not at all.
    async fn write(&self, number: u64, state: &State) -> io::Result<()> {
        let text = serde_json::to_vec(state)?;
        let new = self.folder.join(format!("new-{}", Uuid::now_v7()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&new)
            .await?;
        file.write_all(&text).await?;
        file.sync_all().await?;
        // It fails when there is a file with this name, and replaces none.
        let made = fs::hard_link(&new, self.file(number)).await;
        fs::remove_file(&new).await?;
        made
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, env, fs, process, sync::Arc};

    use super::{Keeper, Wish};

    /// Else one of them would write over what the other has done.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_two_copies_change_at_the_same_time_is_all_there() {
        const COPIES: usize = 4;
        const CHANGES: usize = 50;
        let folder = env::temp_dir().join(format!("unisono-keeper-{}", process::id()));
        let _ = fs::remove_dir_all(&folder);
        let mut all = Vec::new();
        for copy in 0..COPIES {
            let kept = Arc::new(Keeper::open(&folder).await.unwrap());
            all.push(tokio::spawn(async move {
                for change in 0..CHANGES {
                    let wish = Wish {
                        reader: copy.to_string(),
                        book_id: change.to_string(),
                    };
                    let has = kept.change(|now| {
                        now.wishes.push(wish.clone());
                        true
                    });
                    assert!(has.await.unwrap());
                }
            }));
        }
        for one in all {
            one.await.unwrap();
        }
        let now = Keeper::open(&folder).await.unwrap().now().await.unwrap();
        let different: BTreeSet<_> = now
            .wishes
            .iter()
            .map(|wish| (&wish.reader, &wish.book_id))
            .collect();
        assert_eq!(now.wishes.len(), COPIES * CHANGES);
        assert_eq!(different.len(), COPIES * CHANGES);
        fs::remove_dir_all(&folder).unwrap();
    }
}
