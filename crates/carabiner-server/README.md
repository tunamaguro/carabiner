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

- `DATABASE_URL`には、`sqlite:<ファイル>`か`postgres://...`を指定する。
- `CARABINER_ORIGIN`には、サーバーを公開するURLを指定する。他のサーバーはこのURLでアカウントと投稿を覚えるので、連合を始めたら変えない。
- `serve`は`127.0.0.1:3000`で待ち受ける。`CARABINER_LISTEN`で変えられる。HTTPSは、手前に置くリバースプロキシで受ける。
- `serve`は、始める前に`migrate`と同じ処理をする。
- `SIGTERM`か`SIGINT`を受けると、処理中の要求とジョブが終わってから止まる。

## 管理者

```sh
carabiner admin create alice          # 管理者を作る
carabiner admin promote bob           # 既存の利用者を管理者にする
carabiner admin reset-password alice  # パスワードを作り直す
```

`create`と`reset-password`は、作ったパスワードを一度だけ表示する。
