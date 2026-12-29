# carabiner-sfv

[RFC 9651](https://www.rfc-editor.org/rfc/rfc9651)が定めるHTTPの構造化フィールドを読み書きする

`List`、`Dictionary`、`Item`のどれを使うかは、フィールドごとに仕様で決まっている。たとえば`Signature-Input`、`Signature`、`Content-Digest`は`Dictionary`である。

## フィールドの値を読む

同じ名前のフィールドは、複数の行に分けて送られることがある。`parse`には、すべての行の値を届いた順に渡す。`http`クレートの`HeaderMap`を使うときは、`get_all`の結果をそのまま渡せる。

```rust
use carabiner_sfv::{BareItem, Dictionary, Member};

let input = Dictionary::parse(headers.get_all("signature-input"))?;

let Some(Member::InnerList(sig1)) = input.get("sig1") else {
    return Err("there is no sig1".into());
};
let Some(BareItem::Integer(created)) = sig1.params.get("created") else {
    return Err("sig1 has no created".into());
};
let created = i64::from(*created);
```

- フィールドがなければ、`List`と`Dictionary`は空の値になり、`Item`はエラーになる。
- `Item`は、複数の行があるときもエラーになる。
- 1か所でも読めなければ、値全体がエラーになる。読めた部分だけを取り出すことはできない。
- 文字列の途中で行が分かれているときも、エラーになる。
- `parse`は入力の長さを制限しない。入力の長さの数十倍のメモリを使うことがあるので、外部から受け取る値は、渡す前に長さを制限する。

## フィールドの値を作る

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

- 空の`List`と`Dictionary`の`serialize`は`None`を返す。そのときは、フィールドそのものを送らない。
- フィールドに書けない値からは、`Integer`や`SfString`などを作れないので、`serialize`は失敗しない。作ろうとすると、`try_from`はエラーを返し、`from_static`はpanicする。
- 読んだ値を`serialize`しても、元と同じ文字列になるとは限らない。たとえば`a=?1`は`a`に、`a=5.230`は`a=5.23`になる。
