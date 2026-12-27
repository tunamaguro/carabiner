# carabiner-job-queue

SQLiteとPostgreSQLに保存するジョブキュー

## ジョブを定義する

ジョブの型に`Job`を実装し、種類を表す名前、バイト列との変換、処理を書く。

```rust
use carabiner_job_queue::{Attempt, Error, Job, JobFailure};

struct DeliverPost {
    post_id: i64,
}

impl Job for DeliverPost {
    const QUEUE_NAME: &'static str = "deliver_post";
    type Context = App;

    fn serialize(&self, buf: &mut Vec<u8>) -> Result<(), Error> {
        buf.extend_from_slice(&self.post_id.to_be_bytes());
        Ok(())
    }

    fn deserialize(payload: &[u8]) -> Result<Self, Error> {
        let post_id = i64::from_be_bytes(payload.try_into().map_err(Error::new)?);
        Ok(Self { post_id })
    }

    async fn call(self, app: App, _: &dyn Attempt) -> Result<(), JobFailure> {
        let response = app.deliver(self.post_id).await?;
        match response.status {
            410 => Err(JobFailure::Abort {
                cause: "the inbox is gone".into(),
            }),
            429 => Err(JobFailure::Retry {
                after: Some(response.retry_after),
                cause: "too many requests".into(),
            }),
            _ => Ok(()),
        }
    }
}
```

- 同じジョブを二度以上実行することがある。`call`は、何度実行しても同じ結果になるように作る。
- `QUEUE_NAME`は、登録したジョブと一緒に保存される。一度使った名前は変えない。
- `Context`には、アプリケーション全体で共有する値の型を指定する。

## ジョブを登録する

```rust
use carabiner_job_queue::{Enqueue, NewJob, PgQueue};

let queue = PgQueue::new(pool);
queue.migrate().await?;

queue.enqueue(NewJob::new(&DeliverPost { post_id: 1 })?).await?;

queue
    .enqueue(NewJob {
        delay: Duration::from_secs(60),
        unique_key: Some("deliver_post:2".to_owned()),
        ..NewJob::new(&DeliverPost { post_id: 2 })?
    })
    .await?;
```

SQLiteでは`RusqliteQueue`を使う。登録と実行の方法は`PgQueue`と同じである。

- `migrate`は、ジョブを保存するテーブルを作る。何度呼んでもよい。
- `delay`を指定したジョブは、その時間が過ぎるまで実行しない。過ぎてから実行を始めるまでには、遅れが出ることがある。
- `max_attempts`は実行する最大回数で、既定は10回である。0を指定すると`enqueue`はエラーを返す。
- `timeout`の既定は60秒である。
- 同じ`unique_key`のジョブが実行を待っていれば、`enqueue`は何も登録せずに`Ok`を返す。再試行を待っているジョブも、実行を待っているジョブに含む。実行中のジョブは含まない。そのため、定期的なジョブは、自分の次回の分を同じキーで登録できる。

アプリケーションのデータと同時に登録するときは、`enqueue_tx`にトランザクションを渡す。ジョブは、トランザクションをコミットしたときだけ登録される。

```rust
let tx = client.transaction().await?;
tx.execute("INSERT INTO posts (id) VALUES ($1)", &[&3_i64]).await?;
PgQueue::enqueue_tx(&tx, NewJob::new(&DeliverPost { post_id: 3 })?).await?;
tx.commit().await?;
```

## ジョブを実行する

```rust
use carabiner_job_queue::Worker;

let max_concurrency = NonZeroUsize::new(4).expect("4 is not zero");
let worker = Worker::new(Arc::new(queue.clone()), app).register::<DeliverPost>(max_concurrency);
worker.run_with_graceful_shutdown(stop_signal).await;
```

- `register`で加えた型のジョブだけを実行する。ほかの型のジョブは、実行せずに残す。
- 同じ型のジョブは、実行予定の時刻が早いものから始める。終わる順序は保証しない。
- 同時に実行する数の上限は、`register`でジョブの型ごとに決める。ある型が上限に達していても、ほかの型のジョブは始まる。
- PostgreSQLでは、複数のプロセスで`Worker`を動かせる。上限は`Worker`ごとに数えるので、2つのプロセスで動かすと、合計の上限は2倍になる。

`run_with_graceful_shutdown`は、渡したFutureが完了すると、新しいジョブを始めるのをやめ、実行中のジョブが終わるのを待って戻る。待つ時間に上限はない。`run`は、止める合図を受け取らずに実行し続ける。

どちらのFutureも、途中でdropすると実行中のジョブを中断する。中断したジョブは、プロセスが落ちたときと同じように実行し直す。

## ジョブが失敗したとき

`call`の結果によって、次のように扱う。

| 結果 | 扱い |
| --- | --- |
| `Ok` | 完了。ジョブを保存先から消す |
| `Retry`で`after`が`Some` | 指定した時間が過ぎてから再試行する |
| `Retry`で`after`が`None` | 5秒後に再試行する。間隔は失敗するたびに3倍になり、最長で1日になる |
| `Abort` | 再試行せず、失敗として残す |

- `?`で返したエラーとpanicは、`after`が`None`の`Retry`と同じ扱いになる。
- `deserialize`がエラーを返したジョブは、`call`を呼ばず、失敗として残す。
- タイムアウト、中断、プロセスの停止で終わった実行も1回と数える。
- `max_attempts`回実行しても完了しなかったジョブは、失敗として残す。

失敗として残ったジョブは、自動では消えない。原因を確かめて、もう一度実行するか、削除する。

```rust
use carabiner_job_queue::JobStore;

for job in queue.failed_jobs(100).await? {
    println!("{} {}: {}", job.id, job.queue_name, job.cause);
}
queue.retry_failed(id).await?;
queue.delete_failed(Duration::from_secs(30 * 24 * 60 * 60)).await?;
```

- `failed_jobs`は、新しく失敗したジョブから順に返す。
- `retry_failed`で戻したジョブは、1回目から数え直す。
- `delete_failed`は、失敗してから指定した時間が過ぎたジョブを削除する。

## タイムアウトとハートビート

実行を始めてから`timeout`が過ぎると、`call`のFutureをdropし、その実行を失敗として再試行する。

`call`の中で`attempt.heartbeat().await?`を呼ぶと、その時点から`timeout`を数え直す。呼べる回数に上限はない。`timeout`には、`heartbeat`を呼ぶ間隔が最も長くなるときよりも長い時間を指定する。

- `heartbeat`がエラーを返したら、`call`を終える。ほかの`Worker`が、同じジョブをすでに実行し直していることがある。
- 時間のかかる同期処理は、`tokio::task::spawn_blocking`の中で実行する。そのまま呼ぶと、終わるまで`timeout`が働かず、アプリケーションのほかの処理も止まることがある。

## 配送の保証

配送はAt-Least-Onceである。登録したジョブは、実行中にプロセスが落ちても残る。実行の開始か最後の`heartbeat`から`timeout`に5秒を足した時間が過ぎると、動いている`Worker`がそのジョブを実行し直す。

- `call`が`Ok`を返してから完了を記録するまでの間にプロセスが落ちると、同じジョブをもう一度実行する。
- `spawn_blocking`で始めた同期処理は、`timeout`が過ぎても最後まで続く。そのため、同じジョブの実行が重なることがある。
- `max_attempts`が1のジョブは、`call`を呼ぶ直前にプロセスが落ちると、一度も`call`を呼ばずに失敗として残すことがある。
