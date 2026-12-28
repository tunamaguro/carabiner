# carabiner-activitystreams

[Activity Streams 2.0](https://www.w3.org/TR/activitystreams-core/)の文書を読み書きする型

W3Cの[Activity Vocabulary](https://www.w3.org/TR/activitystreams-vocabulary/)を構造体にした。[ActivityPub](https://www.w3.org/TR/activitypub/)が追加したプロパティも含む。

| 構造体 | 表す型 |
| --- | --- |
| `Object` | `Object`、`Note`、`Article`、`Document`、`Audio`、`Image`、`Video`、`Page`、`Event`、知らない型 |
| `Link` | `Link`、`Mention` |
| `Activity` | `Create`や`Follow`などのすべてのアクティビティ（`Question`を除く） |
| `Question` | `Question` |
| `Actor` | `Person`、`Service`、`Application`、`Group`、`Organization` |
| `Collection` | `Collection`、`OrderedCollection` |
| `CollectionPage` | `CollectionPage`、`OrderedCollectionPage` |
| `Relationship`、`Place`、`Profile`、`Tombstone` | 同じ名前の型 |

## 読む

```rust
use carabiner_activitystreams::{Activity, ObjectOrLink, Type};

let activity: Activity = serde_json::from_slice(&body)?;
let actor = activity.actor.first().and_then(ObjectOrLink::iri);

if activity.r#type.contains(&Type::Create) {
    for object in &activity.object {
        match object {
            ObjectOrLink::Object(note) => println!("{:?}", note.content),
            other => println!("{:?}", other.iri()),
        }
    }
}
```

- 構造体は`type`を確かめないので、読んだあとで`r#type`を見る。どの型か分からない文書は、`ObjectOrLink`として読むと、`type`に合う構造体になる。
- 継承元のプロパティは、`activity.id`のように直接読める。
- 1つの値と、要素が1つの配列は、同じ`Vec`になる。
- 誰でも見られるかは、`to`や`cc`のIRIを`is_public`に渡して確かめる。`Public`のような略した書き方も受け付ける。
- 型に合わない値は、ないものとして扱う。エラーになるのは、JSONとして正しくないとき、文書がJSONオブジェクトでないとき、文書に含まれるJSONオブジェクトが1万個を超えるときだけである。`Vec<ObjectOrLink>`のように複数の文書をまとめて読むと、1万個は文書ごとに数える。
- 構造体にないプロパティは`extra`に入る。`Hashtag`の`href`や`Image`の`width`のように、仕様がその型に定めていないものも`extra`から読む。
- IRI、日時、言語タグなどは、形式を確かめずに文字列のまま持つ。
- 文書の長さは制限しない。読む間に、文書の長さの約50倍に約10 MBを足した量までのメモリを使う。外部から受け取る文書は、HTTPサーバーの側で長さを制限する。

## 書く

```rust
use carabiner_activitystreams::{Activity, CONTEXT, Object, Type};

let follow = Activity {
    actor: vec!["https://example.com/users/alice".into()],
    object: vec!["https://example.net/users/bob".into()],
    base: Object {
        ld_context: Some(CONTEXT.into()),
        id: Some("https://example.com/follows/1".into()),
        r#type: vec![Type::Follow],
        ..Object::default()
    },
    ..Activity::default()
};
let body = serde_json::to_vec(&follow)?;
```

- 値のないプロパティは書かない。
- 送るときの`Content-Type`と、取得するときの`Accept`には、`LD_MEDIA_TYPE`を使う。受け取るときは、`MEDIA_TYPE`も同じものとして扱う。
- 値が1つのプロパティは、配列にせずに書く。ただし`to`、`cc`、`tag`、`attachment`、`items`などは、W3Cの例に合わせて、1つでも配列で書く。
