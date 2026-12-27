# carabiner の開発の進め方

## マイルストーンと課題の管理

- マイルストーンは、GitHub のマイルストーンで管理する。各マイルストーンの説明に、目的、含める要件の ID、先に決める設計、完了の条件を書く。
- バグや課題は、GitHub の issue で管理する。マイルストーンに関わる issue は、そのマイルストーンに割り当てる。
- マイルストーンの実装は、PR ごとに issue を作って計画する。issue には、依存する issue、作るもの、見える結果、確かめ方を書く。

マイルストーンの一覧は [GitHub のマイルストーン](https://github.com/tunamaguro/carabiner/milestones)にある。

## マイルストーンの決め方

[機能要件](functional-requirements.md)と[非機能要件](non-functional-requirements.md)のうち、優先度が Must、Should、Could の要件を、実装する順にマイルストーンへ割り当てる。
Won't の要件は含めない。

- 各要件は、その要件を満たし終えるマイルストーンに一度だけ載せる。
- Web UI での表示が必要な要件は、表示以外の部分を先のマイルストーンで作り、Web UI のマイルストーンで Web UI から使えるようにする。
- まずセルフホストで動くことを目指す。コンテナ系クラウドで動かすのは、セルフホストで Must の機能がそろったあと（M5）にする。
- 他の実装との相互接続は、失敗したときの手戻りが大きいので、機能を増やす前（M2）に確かめる。
- Web UI は、セルフホストで連合の機能がそろってから作る（M4）。
- Must の要件は、コンテナ系クラウドのマイルストーン（M5）までにそろえる。Should の要件（M6）は、間に合わなければ初期のリリースのあとに回せる。

## DB のスキーマとクエリの変更

DB を使う crate は、次のファイルを持つ。`<db>` は `postgres` か `rusqlite` である。

| ファイル | 内容 | 変え方 |
| --- | --- | --- |
| `schema/<db>.sql` | スキーマ全体の定義 | 手で書く |
| `migrations/<db>/` | マイグレーション | Atlas で生成する |
| `queries/<db>.sql` | クエリ | 手で書く |
| `src/<db>/queries.rs` | クエリを呼び出すコード | sqlc で生成する |

スキーマを変えるときは、`schema/<db>.sql` を書き換えてから、crate のディレクトリでマイグレーションを生成する。
Atlas は PostgreSQL に接続して差分を調べるので、先に `compose.yaml` の PostgreSQL を起動する。

```console
$ atlas migrate diff <変更の名前> --env postgres
$ atlas migrate diff <変更の名前> --env rusqlite
```

生成したマイグレーションは、コミットする前に `schema/<db>.sql` と見比べる。
Atlas は、読み取れなかった定義を警告なしに落とす。
たとえば、SQLite の `id` の直前にコメントを書くと、マイグレーションから `AUTOINCREMENT` が消える。

スキーマかクエリを変えたら、リポジトリのルートでコードを生成する。

```console
$ sqlc generate
```

マイグレーションは `carabiner-migrator` で適用する。
セルフホストでは、アプリケーションにマイグレーションを内蔵する必要がある（N-2601）ためである。
