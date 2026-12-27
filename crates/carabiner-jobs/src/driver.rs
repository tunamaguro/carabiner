use std::time::Duration;

use crate::Error;

/// ジョブを保存する先
#[derive(Clone)]
pub struct Driver(Backend);

#[derive(Clone)]
enum Backend {
    Postgres(deadpool_postgres::Pool),
    Sqlite(carabiner_rusqlite::AsyncConnection),
}

/// 登録するジョブ
pub(crate) struct NewJob {
    pub(crate) kind: &'static str,
    pub(crate) payload: String,
    pub(crate) delay_ms: i64,
}

impl NewJob {
    pub(crate) fn new<T: crate::JobArgs>(args: &T, opts: crate::InsertOpts) -> Result<Self, Error> {
        Ok(Self {
            kind: T::KIND,
            payload: serde_json::to_string(args).map_err(Error::serialize)?,
            delay_ms: millis(opts.delay),
        })
    }
}

/// 取り出したジョブ
///
/// 取り出すたびに`attempts`が増えるので、`id`と`attempts`の組は一度の取り出しを表す。
pub(crate) struct ClaimedJob {
    pub(crate) id: i64,
    pub(crate) attempts: i64,
    pub(crate) payload: String,
}

/// 取り出したジョブを実行した結果
pub(crate) enum Outcome {
    Completed,
    Retry { delay: Duration, error: String },
    Failed { error: String },
}

pub(crate) fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

impl Driver {
    pub fn postgres(pool: deadpool_postgres::Pool) -> Self {
        Self(Backend::Postgres(pool))
    }

    pub fn sqlite(conn: carabiner_rusqlite::AsyncConnection) -> Self {
        Self(Backend::Sqlite(conn))
    }

    pub(crate) async fn insert(&self, job: NewJob) -> Result<(), Error> {
        match &self.0 {
            Backend::Postgres(pool) => {
                let client = pool.get().await.map_err(Error::database)?;
                crate::postgres::insert(&client, &job)
                    .await
                    .map_err(Error::database)
            }
            Backend::Sqlite(conn) => conn
                .call(move |conn| crate::sqlite::insert(conn, &job))
                .await
                .map_err(Error::database)?
                .map_err(Error::database),
        }
    }

    /// 取り出せるジョブを`limit`件まで取り出し、`lease`の間はほかから取り出せなくする
    pub(crate) async fn claim(
        &self,
        kind: &'static str,
        limit: usize,
        lease: Duration,
    ) -> Result<Vec<ClaimedJob>, Error> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let lease_ms = millis(lease);
        match &self.0 {
            Backend::Postgres(pool) => {
                let client = pool.get().await.map_err(Error::database)?;
                crate::postgres::claim(&client, kind, limit, lease_ms)
                    .await
                    .map_err(Error::database)
            }
            Backend::Sqlite(conn) => conn
                .call(move |conn| crate::sqlite::claim(conn, kind, limit, lease_ms))
                .await
                .map_err(Error::database)?
                .map_err(Error::database),
        }
    }

    /// 結果を記録する。ジョブがすでに取り出し直されていれば何もせず、`false`を返す
    pub(crate) async fn finish(
        &self,
        id: i64,
        attempts: i64,
        outcome: Outcome,
    ) -> Result<bool, Error> {
        match &self.0 {
            Backend::Postgres(pool) => {
                let client = pool.get().await.map_err(Error::database)?;
                crate::postgres::finish(&client, id, attempts, &outcome)
                    .await
                    .map_err(Error::database)
            }
            Backend::Sqlite(conn) => conn
                .call(move |conn| crate::sqlite::finish(conn, id, attempts, &outcome))
                .await
                .map_err(Error::database)?
                .map_err(Error::database),
        }
    }
}
