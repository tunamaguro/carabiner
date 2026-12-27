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

- 同じジョブを二度以上実行することがある。何度実行しても同じ結果になるように作る。
- `QUEUE_NAME`は保存したジョブにも書かれている。一度使った名前は変えない。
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
- 同じ`unique_key`のジョブが実行を待っていれば、`enqueue`は何も登録せずに`Ok`を返す。再試行を待っているジョブも含む。実行中のジョブは含まないので、定期的なジョブは、自分の次回の分を同じキーで登録できる。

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
let worker = Worker::new(Arc::new(queue.clone()), app, max_concurrency).add::<DeliverPost>();
let grace = Duration::from_secs(8);

// 止める合図が来るまで実行し続ける
worker.run(stop_signal, grace).await;

// 実行できるジョブがなくなるか、50秒が過ぎたら戻る
worker.run_pending(tokio::time::sleep(Duration::from_secs(50)), grace).await?;
let next_run_at = worker.next_run_at().await?;
```

- `add`で加えた型のジョブだけを実行する。ほかのジョブは、保存先に残したまま触らない。
- 実行予定の時刻が早いジョブから始める。終わる順序は保証しない。
- 同時に実行するジョブは、`max_concurrency`件までである。
- PostgreSQLでは、複数のプロセスで`Worker`を動かせる。
- `next_run_at`は、次に`run_pending`を呼ぶ時刻を返す。残っているジョブがなければ`None`を返す。

第1引数のFutureが完了すると、`Worker`は新しいジョブを始めるのをやめ、実行中のジョブが終わるのを`grace`まで待つ。待っても終わらないジョブは中断し、次に`Worker`を動かしたときに実行し直す。戻るまでには、`grace`のあと最長で1秒かかる。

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

実行を始めてから`timeout`が過ぎると、`call`のFutureをdropし、その実行を失敗とみなして再試行する。

`call`の中で`attempt.heartbeat().await?`を呼ぶと、その時点から`timeout`を数え直す。延長できる回数に上限はない。`timeout`は、合計の実行時間ではなく、ハートビートを呼べない時間のうち最も長いものに合わせて決める。

- `heartbeat`がエラーを返したら、処理をやめる。ほかの`Worker`が、同じジョブをすでに実行し直していることがある。
- `.await`のない処理は、`timeout`が過ぎても途中で止まらない。その処理が終わるまで、`max_concurrency`の1件と数える。

## 配送の保証

配送はAt-Least-Onceである。登録したジョブは、実行中にプロセスが落ちても残る。落ちたジョブは、実行の開始か最後のハートビートから`timeout`が過ぎたあとで、動いている`Worker`が実行し直す。

- 処理を終えてから完了を記録するまでの間にプロセスが落ちると、同じジョブをもう一度実行する。
- 途中で止まらない処理が`timeout`を過ぎても続いているときは、同じジョブの実行が重なることがある。
- `max_attempts`が1のジョブは、処理を始める直前にプロセスが落ちると、一度も処理されずに失敗として残ることがある。
