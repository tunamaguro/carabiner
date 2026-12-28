# carabiner-sfv

HTTPの構造化フィールド（[RFC 9651](https://www.rfc-editor.org/rfc/rfc9651)）のパーサーとシリアライザー

`Signature-Input`、`Signature`、`Content-Digest`などのフィールドの読み書きに使う。標準ライブラリのほかには依存しない。

## 読む

フィールドの型に合わせて、`List`、`Dictionary`、`Item`のどれかの`parse`を呼ぶ。

```rust
use carabiner_sfv::{BareItem, Dictionary, Member};

let input = Dictionary::parse([r#"sig1=("@method" "@target-uri");created=1618884473"#])?;

let Some(Member::InnerList(sig1)) = input.get("sig1") else {
    return Err("there is no sig1".into());
};
let Some(BareItem::Integer(created)) = sig1.params.get("created") else {
    return Err("sig1 has no created".into());
};
assert_eq!(i64::from(*created), 1618884473);
assert_eq!(sig1.serialize(), r#"("@method" "@target-uri");created=1618884473"#);
```

- 同じ名前のフィールドが複数の行に分かれていることがあるので、`parse`にはすべての行を渡す。`http`クレートの`HeaderMap`なら、`Dictionary::parse(headers.get_all("signature-input"))`と書ける。
- 読んだ値は、渡した行の文字列を参照する。コピーするのは、エスケープなどを元に戻すときと、バイト列をデコードするときだけである。
- フィールドがなければ、`List`と`Dictionary`は空の値になり、`Item`はエラーになる。
- 値の一部でも仕様に合わなければ、全体をエラーにする。文字列の途中で行が分かれているときも、エラーにする。
- 再帰を使わずに読むので、どんな入力でもスタックはあふれない。
- 入力の長さは制限しない。短い値が大量に並ぶ最悪の入力では、入力の長さの約60倍のメモリを使う。外部から受け取る値は、HTTPサーバーの側で長さを制限する。

## 書く

```rust
use carabiner_sfv::{Dictionary, InnerList, Integer, Item, Key, Parameters, SfString};

let sig1 = InnerList {
    items: vec![
        Item::new(SfString::from_static("@method")),
        Item::new(SfString::from_static("@target-uri")),
    ],
    params: Parameters::from_iter([
        (Key::from_static("created"), Integer::try_from(1618884473)?.into()),
        (Key::from_static("keyid"), SfString::try_from(key_id)?.into()),
    ]),
};
let input = Dictionary::from_iter([(Key::from_static("sig1"), sig1.into())]);

assert_eq!(
    input.serialize().as_deref(),
    Some(r#"sig1=("@method" "@target-uri");created=1618884473;keyid="test-key""#)
);
```

- 仕様で表せない値は、`Integer`や`SfString`などを作るときにエラーになる。そのため`serialize`は失敗しない。
- 空の`List`と`Dictionary`の`serialize`は`None`を返す。そのときは、フィールドそのものを送らない。
- `Decimal`は、1000倍した整数から作る。`f64`に変えることはできるが、`f64`から作ることはできない。
