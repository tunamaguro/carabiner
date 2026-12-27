# carabiner-jobs

SQLiteまたはPostgreSQLを使うジョブキュー

## ジョブを定義する

引数の型に`JobArgs`を、処理する型に`Worker`を実装する。

```rust
use carabiner_jobs::{Job, JobArgs, Worker};

#[derive(serde::Serialize, serde::Deserialize)]
struct Deliver {
    inbox: String,
}

impl JobArgs for Deliver {
    const KIND: &'static str = "deliver";
}

struct DeliverWorker;

impl Worker for DeliverWorker {
    type Args = Deliver;

    async fn work(
        &self,
        job: Job<Deliver>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        println!("{}回目: {}", job.attempt, job.args.inbox);
        Ok(())
    }
}
```

## ジョブを実行する

先に`postgres::migrate`か`sqlite::migrate`でテーブルを作る。

```rust
let client = Client::new(Driver::postgres(pool)); // SQLiteでは Driver::sqlite(conn)

let runner = client.start(Workers::new().add(
    DeliverWorker,
    WorkerOptions {
        concurrency: 4,
        timeout: Duration::from_secs(30),
        max_attempts: 10,
    },
));

client
    .insert(&Deliver { inbox }, InsertOpts { delay: Duration::from_secs(60) })
    .await?;

runner.stop().await;
```

- `concurrency`は、1つの`Runner`が同じ種類のジョブを同時に実行する数の上限である。ほかの種類のジョブには影響しない。複数のプロセスで動かすと、上限はプロセスの数だけ増える。
- `delay`が過ぎたジョブは、およそ1秒以内に実行を始める。`concurrency`に空きがなければ、空くまで待つ。
- `work`がエラーを返すか、panicするか、`timeout`を過ぎると、時間をおいて実行し直す。間隔は1秒、16秒、81秒と、実行した回数の4乗で延びる。
- `max_attempts`回実行しても成功しなかったジョブは、実行をやめて`carabiner_jobs`テーブルに残す。成功したジョブは消す。
- `stop`は、実行中のジョブが終わるのを待つ。
- 実行中にプロセスが落ちたジョブは、`timeout`に10秒を加えた時間が過ぎてから実行し直す。中断した実行も1回に数える。
- 同じジョブを二度以上実行することがある。`work`は、何度実行しても同じ結果になるように書く。

## ほかの変更と同じトランザクションで登録する

`insert_tx`で登録したジョブは、トランザクションをコミットするまで実行されない。ロールバックすると登録されない。

```rust
let tx = conn.transaction().await?;
tx.execute("INSERT INTO posts (body) VALUES ($1)", &[&body]).await?;
carabiner_jobs::postgres::insert_tx(&tx, &Deliver { inbox }, InsertOpts::default()).await?;
tx.commit().await?;
```

SQLiteでは`carabiner_jobs::sqlite::insert_tx`を使う。
