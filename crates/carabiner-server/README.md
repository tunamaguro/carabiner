# carabiner-server

carabinerの実行ファイル

## 動かす

```sh
export DATABASE_URL=sqlite:carabiner.db
export CARABINER_ORIGIN=https://carabiner.example

carabiner migrate
carabiner admin create alice
carabiner serve
```

- `DATABASE_URL`には、`sqlite:<ファイル>`か`postgres://...`を指定する。`postgres://...?sslmode=require`とすると、証明書を確かめてTLSで接続する。
- `CARABINER_ORIGIN`には、サーバーを公開するURLを指定する。他のサーバーはこのURLでアカウントと投稿を覚えるので、連合を始めたら変えない。
- `serve`は`127.0.0.1:3000`で待ち受ける。`CARABINER_LISTEN`で変えられる。HTTPSは、手前に置くリバースプロキシで受ける。
- `serve`は、始める前に`migrate`と同じ処理をする。
- `SIGTERM`か`SIGINT`を受けると、処理中の要求とジョブが終わってから止まる。

## アップロードされたファイル

ファイルは、`CARABINER_MEDIA_DIR`で指定したディレクトリに保存する。既定は、実行した場所の`media`である。

次の環境変数をすべて指定すると、S3互換のサービスに保存する。

```sh
export CARABINER_S3_ENDPOINT=https://s3.ap-northeast-1.amazonaws.com
export CARABINER_S3_REGION=ap-northeast-1
export CARABINER_S3_BUCKET=carabiner
export CARABINER_S3_ACCESS_KEY=...
export CARABINER_S3_SECRET_KEY=...
```

バケット名をホスト名に入れられないサービスでは、`CARABINER_S3_PATH_STYLE=true`も指定する。

## メール

承認制と開放の登録では、メールアドレスの確認と承認の結果をメールで送る。招待制だけで使うなら、設定は要らない。登録を申請する画面はまだないので、今は設定してもメールは送られない。

```sh
export CARABINER_SMTP_URL='smtps://<ユーザー>:<パスワード>@smtp.example.com'
export CARABINER_MAIL_FROM='carabiner <noreply@carabiner.example>'
```

STARTTLSを使うサーバーでは、`CARABINER_SMTP_URL`を`smtp://<ユーザー>:<パスワード>@smtp.example.com:587?tls=required`のようにする。`?tls=required`を付けないと、暗号化せずに送る。

## コンテナ系クラウドで動かす

Google CloudのCloud Runで、最小インスタンス数を0にして動かせる。DBにはPostgreSQLを、ファイルの保存先にはS3互換のサービスを使う。

コンテナイメージは`nix build .#container`で作る。`0.0.0.0:8080`で待ち受ける。

インスタンスが動いていない間は、Cloud Tasksに起こしてもらってジョブを実行する。次の環境変数を両方指定する。

```sh
export CARABINER_CLOUD_TASKS_QUEUE=projects/<プロジェクト>/locations/<リージョン>/queues/<キュー>
export CARABINER_JOBS_TOKEN=...  # 推測できない文字列
```

- `serve`は`migrate`をしない。新しい版を配置する前に、`carabiner migrate`を単独で実行する。
- 起こすための要求は、`CARABINER_ORIGIN`の`/internal/run-jobs`に届く。`CARABINER_JOBS_TOKEN`が付いていない要求は断る。
- サービスアカウントには、キューにタスクを追加する権限（`roles/cloudtasks.enqueuer`）を付ける。
- 要求の制限時間は、既定の300秒より短くしない。

DBには、次のように接続する。

- Neon：`postgres://<ユーザー>:<パスワード>@<ホスト>/<DB>?sslmode=require`。`migrate`には、接続プールを通さないホスト（名前に`-pooler`が付かないもの）を指定する。
- Cloud SQL：`postgres://<ユーザー>:<パスワード>@/<DB>?host=/cloudsql/<接続名>`

Cloud Storageは、HMACキーを作ると、S3互換のサービスとして使える。`CARABINER_S3_ENDPOINT`に`https://storage.googleapis.com`を、`CARABINER_S3_REGION`に`auto`を指定する。

## 管理者

```sh
carabiner admin create alice          # 管理者を作る
carabiner admin promote bob           # 既存の利用者を管理者にする
carabiner admin reset-password alice  # パスワードを作り直す
```

`create`と`reset-password`は、作ったパスワードを一度だけ表示する。
