# carabiner-activitystreams

[ActivityPub](https://www.w3.org/TR/activitypub/)のサーバーどうしがやり取りする、[Activity Streams 2.0](https://www.w3.org/TR/activitystreams-core/)の文書を読み書きする型

- 同じ内容の書き方がサーバーによって違っても、同じ値として読む。使えない値は、ないものとして扱う。
- 届いた文書を保存するときは、読み取った値ではなく`Document`を保存する。届いたJSONがそのまま残る。
- IRI、日時、HTMLは、形式を確かめずに文字列のまま渡す。
