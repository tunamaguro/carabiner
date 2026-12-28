//! 保存先に SQLite を、ほかの外部の仕組みに簡単な代わりを使う [`Instance`]

use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, Mutex};

use carabiner_domain::port::BlobReader;
use carabiner_domain::{
    Account, AccountQuery, CleanMedia, Failure, Instance, MediaFormat, MediaKey,
};

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub async fn store() -> carabiner_store::SqliteStore {
    let conn = rusqlite::Connection::open_in_memory().expect("cannot open SQLite");
    conn.pragma_update(None, "foreign_keys", true)
        .expect("cannot enable foreign keys");
    let conn = carabiner_rusqlite::AsyncConnection::new(conn);
    let store = carabiner_store::SqliteStore::new(conn);
    store.migrate().await.expect("cannot migrate");
    store
}

pub fn instance(host: &str, store: carabiner_store::SqliteStore) -> Instance {
    let outside = Arc::new(Outside::default());
    Instance::new(carabiner_domain::Ports {
        host: carabiner_domain::Host::parse(host).expect("must be a host"),
        store: Arc::new(store),
        directory: outside.clone(),
        media_cleaner: outside.clone(),
        blobs: outside.clone(),
        mailer: None,
        password_hasher: outside.clone(),
        clock: outside.clone(),
        random: outside,
    })
}

#[derive(Default)]
struct Outside {
    blobs: Mutex<std::collections::HashMap<MediaKey, Vec<u8>>>,
}

impl carabiner_domain::port::Directory for Outside {
    fn find<'a>(&'a self, _: &'a AccountQuery) -> BoxFuture<'a, Result<Option<Account>, Failure>> {
        Box::pin(async { Ok(None) })
    }
}

impl carabiner_domain::port::MediaCleaner for Outside {
    fn clean(&self, bytes: Vec<u8>) -> BoxFuture<'_, Result<Option<CleanMedia>, Failure>> {
        let format = match bytes.get(..4) {
            Some(b"\x89PNG") => Some(MediaFormat::Png),
            Some(b"\xff\xd8\xff\xe0") => Some(MediaFormat::Jpeg),
            _ => None,
        };
        Box::pin(async move { Ok(format.map(|format| CleanMedia { format, bytes })) })
    }
}

impl carabiner_domain::port::Blobs for Outside {
    fn put<'a>(&'a self, key: &'a MediaKey, bytes: Vec<u8>) -> BoxFuture<'a, Result<(), Failure>> {
        self.blobs.lock().unwrap().insert(key.clone(), bytes);
        Box::pin(async { Ok(()) })
    }

    fn get<'a>(
        &'a self,
        key: &'a MediaKey,
        range: std::ops::Range<u64>,
    ) -> BoxFuture<'a, Result<Option<Box<dyn BlobReader>>, Failure>> {
        let range = range.start as usize..range.end as usize;
        let blobs = self.blobs.lock().unwrap();
        let bytes = blobs.get(key).map(|bytes| bytes[range].to_vec());
        Box::pin(async {
            Ok(bytes.map(|bytes| Box::new(Whole(Some(bytes))) as Box<dyn BlobReader>))
        })
    }

    fn delete<'a>(&'a self, key: &'a MediaKey) -> BoxFuture<'a, Result<(), Failure>> {
        self.blobs.lock().unwrap().remove(key);
        Box::pin(async { Ok(()) })
    }
}

struct Whole(Option<Vec<u8>>);

impl BlobReader for Whole {
    fn read(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, Failure>> {
        Box::pin(async { Ok(self.0.take()) })
    }
}

impl carabiner_domain::port::PasswordHasher for Outside {
    fn hash(&self, password: String) -> BoxFuture<'_, Result<String, Failure>> {
        Box::pin(async move { Ok(format!("hash of {password}")) })
    }

    fn verify(&self, password: String, hash: String) -> BoxFuture<'_, Result<bool, Failure>> {
        Box::pin(async move { Ok(hash == format!("hash of {password}")) })
    }
}

impl carabiner_domain::port::Clock for Outside {
    fn now(&self) -> std::time::SystemTime {
        std::time::SystemTime::now()
    }
}

impl carabiner_domain::port::Random for Outside {
    fn fill(&self, buf: &mut [u8]) {
        for byte in buf {
            let hasher = std::hash::RandomState::new().build_hasher();
            *byte = hasher.finish().to_le_bytes()[0];
        }
    }
}
