//! OS の機能と計算だけで済むポートの実装

use carabiner_domain::{Failure, port};

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub struct SystemClock;

impl port::Clock for SystemClock {
    fn now(&self) -> std::time::SystemTime {
        std::time::SystemTime::now()
    }
}

pub struct SystemRandom;

impl port::Random for SystemRandom {
    fn fill(&self, buf: &mut [u8]) {
        getrandom::fill(buf).expect("the operating system provides no random numbers");
    }
}

/// Argon2id でハッシュにする
///
/// 1 回の計算に約 19 MiB のメモリを使うので、同時に計算する数を限る。
pub struct Argon2Hasher(tokio::sync::Semaphore);

impl Argon2Hasher {
    pub fn new() -> Self {
        Self(tokio::sync::Semaphore::new(2))
    }
}

impl port::PasswordHasher for Argon2Hasher {
    fn hash(&self, password: String) -> BoxFuture<'_, Result<String, Failure>> {
        Box::pin(async move {
            let _permit = self.0.acquire().await.map_err(Failure::new)?;
            tokio::task::spawn_blocking(move || {
                use argon2::PasswordHasher;
                argon2::Argon2::default()
                    .hash_password(password.as_bytes())
                    .map(|hash| hash.to_string())
            })
            .await
            .map_err(Failure::new)?
            .map_err(|error| Failure::new(error.to_string()))
        })
    }

    fn verify(&self, password: String, hash: String) -> BoxFuture<'_, Result<bool, Failure>> {
        Box::pin(async move {
            let _permit = self.0.acquire().await.map_err(Failure::new)?;
            tokio::task::spawn_blocking(move || {
                use argon2::PasswordVerifier;
                let hash = argon2::PasswordHash::new(&hash)?;
                match argon2::Argon2::default().verify_password(password.as_bytes(), &hash) {
                    Ok(()) => Ok(true),
                    Err(argon2::password_hash::Error::PasswordInvalid) => Ok(false),
                    Err(error) => Err(error),
                }
            })
            .await
            .map_err(Failure::new)?
            .map_err(|error| Failure::new(error.to_string()))
        })
    }
}
