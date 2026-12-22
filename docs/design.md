# carabiner 設計方針

[機能要件](functional-requirements.md)と[非機能要件](non-functional-requirements.md)を満たすための設計をまとめる。

## 環境ごとのコンポーネント

最小構成での各コンポーネントの実装は次のとおりとする。

| コンポーネント | セルフホスト | コンテナ系クラウド（Cloud Run） |
| --- | --- | --- |
| RDB | SQLite または PostgreSQL | PostgreSQL（Cloud SQL または Neon） |
| Blob | ファイルまたは S3 互換 | Cloud Storage（S3 互換 API で接続） |
| ジョブキュー | DB | DB |
| ジョブ実行の起点 | プロセス内のタイマー | Cloud Tasks |
| Cron | ジョブとして実行する | ジョブとして実行する |
| リアルタイム配信 | クライアントのポーリング | クライアントのポーリング |
| メール送信 | SMTP（招待制だけなら無効でもよい） | SMTP（招待制だけなら無効でもよい） |
| 画像処理 | プロセス内 | プロセス内 |

## DB へのアクセス

SQLite と PostgreSQL のどちらも、sqlc で生成したコードから使う。
生成するコードは、PostgreSQL では deadpool-postgres 向け、SQLite では rusqlite 向けとする。

### 時刻の持ち方

時刻は、UNIX 時刻のミリ秒を整数で持つ。
SQLite には時刻の型がなく、時刻を文字列で保存すると、小数秒の有無やオフセットの違いで比較の順序が崩れるためである。

## Cron

Cron はジョブとして実行し、ジョブ実行の起点を一つにする。
M5 で起点を Cloud Tasks に差し替えるときに、ジョブと Cron を区別せずに起こせるようにするためである。
