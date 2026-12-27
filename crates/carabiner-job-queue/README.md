# carabiner-job-queue

SQLiteとPostgreSQLに保存するジョブキュー

## ジョブを定義する

ジョブの型に`Job`を実装し、種類を表す名前と処理を書く。

```rust
use carabiner_job_queue::{Attempt, Job, JobFailure};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct DeliverPost {
    post_id: i64,
}

impl Job for DeliverPost {
    const QUEUE_NAME: &'static str = "deliver_post";
    type Context = App;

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

## ジョブを保存する形式を選ぶ

ジョブを保存する形式は、ジョブを包む型で選ぶ。登録するときは`Json(DeliverPost { post_id: 1 })`、実行するときは`Json<DeliverPost>`と書く。`Json`は、ジョブをJSONで保存する。

ほかの形式を使うときは、ジョブを包む型を作り、`Payload`を実装する。`Job`の実装は変えなくてよい。

```rust
use carabiner_job_queue::{Error, Job, Payload};
use serde::{Serialize, de::DeserializeOwned};

struct MessagePack<J>(J);

impl<J: Job + Serialize + DeserializeOwned> Payload for MessagePack<J> {
    type Job = J;

    fn serialize(&self, buf: &mut Vec<u8>) -> Result<(), Error> {
        rmp_serde::encode::write(buf, &self.0).map_err(Error::new)
    }

    fn deserialize(payload: &[u8]) -> Result<J, Error> {
        rmp_serde::from_slice(payload).map_err(Error::new)
    }
}
```

- 登録と実行には、同じ形式を指定する。違っていてもコンパイルは通るが、保存した内容を正しく読み戻せない。
- 変換に失敗したジョブは、`call`を呼ばず、失敗として残す。

## ジョブを登録する

```rust
use carabiner_job_queue::{Enqueue, Json, NewJob, PgQueue};

let queue = PgQueue::new(pool);
queue.migrate().await?;

queue.enqueue(NewJob::new(Json(DeliverPost { post_id: 1 }))?).await?;

queue
    .enqueue(NewJob {
        delay: Duration::from_secs(60),
        unique_key: Some("deliver_post:2".to_owned()),
        ..NewJob::new(Json(DeliverPost { post_id: 2 }))?
    })
    .await?;
```

SQLiteでは`RusqliteQueue`を使う。登録と実行の方法は`PgQueue`と同じである。

- `migrate`は、ジョブを保存するテーブルを作る。何度呼んでもよい。
- `delay`を指定したジョブは、その時間が過ぎるまで実行しない。過ぎてから実行を始めるまでには、遅れが出ることがある。
- `max_attempts`は実行する最大回数で、既定は10回である。0を指定すると`enqueue`はエラーを返す。
- `timeout`の既定は60秒である。
- 同じ`unique_key`のジョブが実行を待っていれば、`enqueue`は何も登録せずに`Ok`を返す。再試行を待っているジョブも、実行を待っているジョブに含む。実行中のジョブは含まない。
- 実行中のジョブが再試行に戻るとき、同じキーのジョブがすでに待っていれば、戻るジョブのキーを消す。どちらのジョブも実行する。

定期的なジョブは、`call`の中で、次回の分を同じキーで登録する。登録したあとに失敗して再試行を待っている間も、次回の分は実行する。次回の`call`は、さらに次の回を登録できる。

アプリケーションのデータと同時に登録するときは、`enqueue_tx`にトランザクションを渡す。ジョブは、トランザクションをコミットしたときだけ登録される。

```rust
let tx = client.transaction().await?;
tx.execute("INSERT INTO posts (id) VALUES ($1)", &[&3_i64]).await?;
PgQueue::enqueue_tx(&tx, NewJob::new(Json(DeliverPost { post_id: 3 }))?).await?;
tx.commit().await?;
```

## ジョブを実行する

```rust
use carabiner_job_queue::{Json, Worker};

let max_concurrency = NonZeroUsize::new(4).expect("4 is not zero");
let worker =
    Worker::new(Arc::new(queue.clone()), app).register::<Json<DeliverPost>>(max_concurrency);
worker.run_with_graceful_shutdown(stop_signal).await;
```

- `register`で加えた型のジョブだけを実行する。ほかの型のジョブは、実行せずに残す。
- 同じ型のジョブは、実行予定の時刻が早いものから取り出す。一度に取り出したジョブはほぼ同時に始めるので、その中の順序は決まっていない。終わる順序も保証しない。
- 同時に実行する数の上限は、`register`でジョブの型ごとに決める。ある型が上限に達していても、ほかの型のジョブは始まる。
- PostgreSQLでは、複数のプロセスで`Worker`を動かせる。上限は`Worker`ごとに数えるので、2つのプロセスで動かすと、合計の上限は2倍になる。

`run_with_graceful_shutdown`は、渡したFutureが完了すると、新しいジョブを始めるのをやめる。実行中のジョブがすべて終わり、結果を記録できたら戻る。待つ時間に上限はない。`run`は、止める合図を受け取らずに実行し続ける。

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
- 中断した実行、`timeout`が過ぎた実行、プロセスの停止で終わった実行も1回と数える。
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
- `retry_failed`は、失敗したジョブを消し、同じ内容のジョブを登録し直す。`id`は新しくなり、1回目から数え直す。
- `delete_failed`は、失敗してから指定した時間が過ぎたジョブを削除する。

## タイムアウトとハートビート

実行の開始から`timeout`が過ぎると、`Worker`は、実行していたプロセスが落ちたとみなし、同じジョブを実行し直す。最後の1回であれば、失敗として残す。

`call`の中で`attempt.heartbeat().await?`を呼ぶと、その時点から`timeout`を数え直す。呼べる回数に上限はない。`timeout`には、`heartbeat`を呼ぶ間隔が最も長くなるときよりも長い時間を指定する。

`timeout`が過ぎても、`Worker`は`call`を中断しない。途中でやめる条件は、`call`の中に書く。

- `heartbeat`がエラーを返したら、`call`を終える。同じジョブがすでに実行し直されたか、失敗として残っている。
- 終わらないことがある処理には、`tokio::time::timeout`などで制限時間を付ける。終わらない`call`も、実行中のジョブとして上限に数える。その数が上限に達すると、その型の新しいジョブは始まらない。
- 時間のかかる同期処理は、`tokio::task::spawn_blocking`の中で実行する。そのまま呼ぶと、アプリケーションのほかの処理も止まることがある。

## 配送の保証

配送はAt-Least-Onceである。登録したジョブは、実行中にプロセスが落ちても残る。`timeout`が過ぎると、動いている`Worker`がそのジョブを実行し直す。

- `call`が`Ok`を返してから完了を記録するまでの間にプロセスが落ちると、同じジョブをもう一度実行する。
- `timeout`を過ぎても続いている実行があると、同じジョブの実行が重なることがある。実行し直したあとに終わった古い実行の結果は、記録しない。
- `max_attempts`が1のジョブは、`call`を呼ぶ直前にプロセスが落ちると、一度も`call`を呼ばずに失敗として残すことがある。
