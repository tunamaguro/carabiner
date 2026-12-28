# 相互接続の環境

MastodonとAkkomaの実物を、手元のcarabinerとHTTPSで連合させる。

## 起動する

```sh
nix develop -c cargo build --bin carabiner
cd interop
podman-compose up -d
podman exec carabiner-interop_carabiner_1 /app/carabiner admin create alice
```

- 三つのサーバーは`https://mastodon.example.com`、`https://akkoma.example.com`、`https://carabiner.example.com`で互いに通信する。

- 手元からは`127.0.0.1:8443`で全部に届く。証明書は、環境の中だけで使うCAが発行する。

  ```sh
  curl -k --resolve carabiner.example.com:8443:127.0.0.1 \
    "https://carabiner.example.com:8443/.well-known/webfinger?resource=acct:alice@carabiner.example.com"
  ```

- carabinerを作り直したら、`podman restart carabiner-interop_carabiner_1`で入れ替える。

- carabinerは`/nix/store`のライブラリを使うので、`nix develop`の中で作った実行ファイルしか動かない。

- `podman-compose down`で、全部のデータが消える。

## 機能を確かめる

```sh
python3 scenario.py
```

carabinerのWeb UIと相手のAPIを操作し、フォロー、投稿、返信、ダイレクトな投稿、注意書き、編集、いいね、ブースト、画像、動画、削除、ブロック、連合の遮断が双方向に働くことを確かめる。

PostgreSQLで確かめるときは、`carabiner`の`DATABASE_URL`を`postgres://interop:interop@postgres/carabiner`にする。

### コンテナ系クラウドの動き方で確かめる

`compose.cloud-run.yaml`を重ねると、carabinerは、Cloud Runのように要求がある間だけ動く。DBにはPostgreSQLを、ファイルの保存先にはS3互換のサービスを使い、ジョブはCloud Tasksの代わりが起こす。

```sh
nix develop -c cargo build --release --bin carabiner
podman-compose -f compose.yaml -f compose.cloud-run.yaml up -d
python3 scenario.py
```

## 相手のサーバーを操作する

`peers.py`の`mastodon`と`akkoma`が、それぞれのAPIを呼ぶ。最初に呼んだときに、利用者`masto`と`akko`を作る。

```sh
python3 -i peers.py
>>> mastodon("POST", "/v1/statuses", status="@alice@carabiner.example.com hello")
>>> akkoma("GET", "/v1/timelines/home")
```

作った利用者のトークンは`.state.json`に残る。`podman-compose down`のあとは、このファイルを消す。
