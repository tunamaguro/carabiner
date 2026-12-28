# carabiner-webfinger

WebFinger（[RFC 7033](https://www.rfc-editor.org/rfc/rfc7033)）で使う型

`@user@example.com`のようなハンドルから、ActivityPubのアクターのURLを調べるときに使う。HTTPの通信は含まない。JSONの読み書きには、`serde_json`などを別に使う。

| 型 | 表すもの |
| --- | --- |
| `Query` | 問い合わせのクエリ文字列（`resource`と`rel`） |
| `Jrd`、`Link` | 応答のJSON。`serde`で読み書きする |
| `AcctUri` | `acct:user@example.com`の形のURI（[RFC 7565](https://www.rfc-editor.org/rfc/rfc7565)） |

## 問い合わせる

```rust
use carabiner_webfinger::{AcctUri, Jrd, Query, WELL_KNOWN_PATH};

let acct = AcctUri::new("alice", "example.com")?;
let query = Query {
    resource: acct.to_string(),
    rel: vec!["self".to_owned()],
};
let url = format!("https://{}{WELL_KNOWN_PATH}?{query}", acct.host());
assert_eq!(
    url,
    "https://example.com/.well-known/webfinger?resource=acct%3Aalice%40example.com&rel=self"
);

let jrd: Jrd = serde_json::from_slice(&fetch(&url)?)?;
let actor = jrd.links.iter().find(|link| {
    link.rel == "self" && link.media_type.as_deref().is_some_and(is_activity_type)
});
```

- `rel`を無視するサーバーもあるので、応答のリンクは`rel`を確かめて選ぶ。
- アクターのリンクの`type`は、`application/activity+json`のほかに`application/ld+json; profile="https://www.w3.org/ns/activitystreams"`のこともある。この判定は、例の`is_activity_type`のように、ActivityPubを扱う側で書く。
- `rel`のないリンクが1つでもあるなど、仕様に合わないJRDは全体がエラーになる。知らないメンバーは無視する。
- 応答の大きさは制限しない。`Jrd`を読むと、応答の大きさの約30倍までのメモリを使うことがある。大きさはHTTPクライアントの側で制限する。

## 答える

```rust
use carabiner_webfinger::{AcctUri, Jrd, Link, Query};

let query: Query = query_string.parse()?;
let acct: AcctUri = query.resource.parse()?;

let mut jrd = Jrd {
    subject: Some(acct.to_string()),
    links: vec![Link {
        media_type: Some("application/activity+json".to_owned()),
        href: Some(format!("https://{}/users/1", acct.host())),
        ..Link::new("self")
    }],
    ..Jrd::default()
};
jrd.links.retain(|link| query.selects(link));
```

- クエリ文字列は、URLの`?`より後をデコードせずに渡す。
- クエリ文字列を`Query`として読めなければ、ステータス400を返す。
- `resource`には、`https`などの`acct`以外のURIも届く。
- 応答の`Content-Type`は`JRD_MEDIA_TYPE`にする。ブラウザからも使えるように、`Access-Control-Allow-Origin: *`を付ける。
