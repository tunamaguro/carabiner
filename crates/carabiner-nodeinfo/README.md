# carabiner-nodeinfo

NodeInfo（[仕様](https://nodeinfo.diaspora.software/protocol.html)）で使う型

サーバーのソフトウェア、対応するプロトコル、利用者数などを、ほかのサーバーや統計サイトに知らせるときに使う。スキーマの2.0と2.1に対応する。HTTPの通信とJSONの読み書きは含まない。

NodeInfoの文書のURLは、サーバーが自由に決める。読む側は、`/.well-known/nodeinfo`の応答からURLを調べる。この応答はWebFingerと同じJRDなので、`carabiner-webfinger`の`Jrd`を使う。

## 答える

`/.well-known/nodeinfo`（`WELL_KNOWN_PATH`）では、文書のURLを答える。応答の`Content-Type`は、WebFingerと違い、`application/json`にする。

```rust
use carabiner_nodeinfo::Version;
use carabiner_webfinger::{Jrd, Link};

let jrd = Jrd {
    links: vec![Link {
        href: Some("https://example.com/nodeinfo/2.1".to_owned()),
        ..Link::new(Version::V2_1.rel())
    }],
    ..Jrd::default()
};
```

そのURLでは、文書を答える。

```rust
use carabiner_nodeinfo::{Metadata, NodeInfo, Services, Software, Usage, Users, Version};

let info = NodeInfo {
    version: Version::V2_1,
    software: Software {
        name: "carabiner".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        repository: Some("https://github.com/tunamaguro/carabiner".to_owned()),
        homepage: None,
    },
    protocols: vec!["activitypub".to_owned()],
    services: Services::default(),
    open_registrations: false,
    usage: Usage {
        users: Users {
            total: Some(1),
            ..Users::default()
        },
        ..Usage::default()
    },
    metadata: Metadata::default(),
};
let body = serde_json::to_vec(&info)?;
```

- 応答の`Content-Type`は、`info.version.media_type()`にする。
- 2.0の文書も答えるなら、`version`を`V2_0`にし、`software`の`repository`と`homepage`を`None`にする。
- 数を公開したくなければ、`usage`の値を`None`にする。

## 読む

```rust
use carabiner_nodeinfo::{NodeInfo, Version};

let url = [Version::V2_1, Version::V2_0]
    .iter()
    .find_map(|version| {
        let link = jrd.links.iter().find(|link| link.rel == version.rel())?;
        link.href.as_deref()
    })
    .ok_or("the server has no supported NodeInfo")?;
let info: NodeInfo = serde_json::from_slice(&fetch(url)?)?;
```

- 取得するときの`Accept`は、`application/json`にする。
- スキーマが求めるメンバーのない文書は、エラーになる。ただし、`services`と`metadata`は、なければ空として読む。
- 文書のURLは相手のサーバーが決めるので、内部ネットワークやループバックのアドレスへの要求は、HTTPクライアントの側で拒否する。
- 応答の大きさは制限しないので、HTTPクライアントの側で制限する。
