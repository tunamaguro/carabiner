use crate::{BareItem, Decimal, Dictionary, InnerList, Item, List, Member, Parameters};

impl List<'_> {
    /// フィールドの値を作る
    ///
    /// 要素がなければ`None`を返す。そのときは、フィールドそのものを送らない。
    pub fn serialize(&self) -> Option<String> {
        let members: Vec<String> = self.members.iter().map(Member::serialize).collect();
        (!members.is_empty()).then(|| members.join(", "))
    }
}

impl Dictionary<'_> {
    /// フィールドの値を作る
    ///
    /// 要素がなければ`None`を返す。そのときは、フィールドそのものを送らない。
    pub fn serialize(&self) -> Option<String> {
        let members: Vec<String> = self
            .iter()
            .map(|(key, member)| {
                let key = key.as_str();
                match member {
                    Member::Item(Item {
                        bare_item: BareItem::Boolean(true),
                        params,
                    }) => format!("{key}{}", serialize_parameters(params)),
                    _ => format!("{key}={}", member.serialize()),
                }
            })
            .collect();
        (!members.is_empty()).then(|| members.join(", "))
    }
}

impl Member<'_> {
    /// キーを含まない、要素だけの表記を作る
    ///
    /// 要素の値が`true`なら`?1`と書く。[`Dictionary`]の`serialize`は、この`?1`を省く。
    ///
    /// HTTP Message Signaturesで、`key`パラメーターの付いたコンポーネントの値は、この表記である。
    pub fn serialize(&self) -> String {
        match self {
            Self::Item(item) => item.serialize(),
            Self::InnerList(inner_list) => inner_list.serialize(),
        }
    }
}

impl Item<'_> {
    pub fn serialize(&self) -> String {
        let mut output = serialize_bare_item(&self.bare_item);
        output.push_str(&serialize_parameters(&self.params));
        output
    }
}

impl InnerList<'_> {
    /// [`List`]か[`Dictionary`]の要素としての表記を作る
    ///
    /// HTTP Message Signaturesの`@signature-params`の値は、この表記である。
    pub fn serialize(&self) -> String {
        let items: Vec<String> = self.items.iter().map(Item::serialize).collect();
        format!(
            "({}){}",
            items.join(" "),
            serialize_parameters(&self.params)
        )
    }
}

fn serialize_parameters(params: &Parameters) -> String {
    let mut output = String::new();
    for (key, value) in params.iter() {
        output.push(';');
        output.push_str(key.as_str());
        if *value != BareItem::Boolean(true) {
            output.push('=');
            output.push_str(&serialize_bare_item(value));
        }
    }
    output
}

fn serialize_bare_item(bare_item: &BareItem) -> String {
    match bare_item {
        BareItem::Integer(value) => i64::from(*value).to_string(),
        BareItem::Decimal(value) => serialize_decimal(*value),
        BareItem::String(value) => {
            let escaped = value.as_str().replace('\\', r"\\").replace('"', "\\\"");
            format!("\"{escaped}\"")
        }
        BareItem::Token(value) => value.as_str().to_owned(),
        BareItem::ByteSequence(value) => {
            format!(":{}:", base64::Engine::encode(&crate::BASE64, value))
        }
        BareItem::Boolean(value) => if *value { "?1" } else { "?0" }.to_owned(),
        BareItem::Date(value) => format!("@{}", i64::from(*value)),
        BareItem::DisplayString(value) => serialize_display_string(value),
    }
}

fn serialize_decimal(value: Decimal) -> String {
    let sign = if value.thousandths() < 0 { "-" } else { "" };
    let thousandths = value.thousandths().abs();
    let fraction = format!("{:03}", thousandths % 1000);
    let fraction = match fraction.trim_end_matches('0') {
        "" => "0",
        fraction => fraction,
    };
    format!("{sign}{}.{fraction}", thousandths / 1000)
}

fn serialize_display_string(value: &str) -> String {
    let mut output = "%\"".to_owned();
    for byte in value.bytes() {
        match byte {
            b'%' | b'"' | ..=0x1f | 0x7f.. => output.push_str(&format!("%{byte:02x}")),
            _ => output.push(char::from(byte)),
        }
    }
    output.push('"');
    output
}
