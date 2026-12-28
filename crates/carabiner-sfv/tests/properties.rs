use std::collections::HashMap;

use carabiner_sfv::{
    BareItem, Decimal, Dictionary, InnerList, Integer, Item, Key, List, Member, OrderedMap,
    Parameters, SfString, Token,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::Index;

const MAX_INTEGER: i64 = 999_999_999_999_999;

fn key() -> impl Strategy<Value = Key> {
    "[a-z*][a-z0-9_.*-]{0,8}".prop_map(|text| Key::try_from(text).unwrap())
}

fn string() -> impl Strategy<Value = SfString> {
    "[ -~]{0,16}".prop_map(|text| SfString::try_from(text).unwrap())
}

fn token() -> impl Strategy<Value = Token> {
    "[A-Za-z*][A-Za-z0-9!#$%&'*+.^_`|~:/-]{0,16}".prop_map(|text| Token::try_from(text).unwrap())
}

/// 一様に選ぶと小さい値がほとんど出ないので、別に選ぶ
fn up_to_15_digits() -> impl Strategy<Value = i64> {
    prop_oneof![-MAX_INTEGER..=MAX_INTEGER, -2000..=2000_i64]
}

fn integer() -> impl Strategy<Value = Integer> {
    up_to_15_digits().prop_map(|value| Integer::try_from(value).unwrap())
}

fn decimal() -> impl Strategy<Value = Decimal> {
    up_to_15_digits().prop_map(decimal_from_thousandths)
}

fn decimal_from_thousandths(thousandths: i64) -> Decimal {
    Decimal::try_from(thousandths as f64 / 1000.0).unwrap()
}

fn bare_item() -> impl Strategy<Value = BareItem> {
    prop_oneof![
        integer().prop_map(BareItem::Integer),
        decimal().prop_map(BareItem::Decimal),
        string().prop_map(BareItem::String),
        token().prop_map(BareItem::Token),
        vec(any::<u8>(), 0..32).prop_map(BareItem::ByteSequence),
        any::<bool>().prop_map(BareItem::Boolean),
        integer().prop_map(BareItem::Date),
        display_string().prop_map(BareItem::DisplayString),
    ]
}

fn display_string() -> impl Strategy<Value = String> {
    vec(any::<char>(), 0..16).prop_map(String::from_iter)
}

fn params() -> impl Strategy<Value = Parameters> {
    vec((key(), bare_item()), 0..4).prop_map(Parameters::from_iter)
}

fn item() -> impl Strategy<Value = Item> {
    (bare_item(), params()).prop_map(|(bare_item, params)| Item { bare_item, params })
}

fn inner_list() -> impl Strategy<Value = InnerList> {
    (vec(item(), 0..4), params()).prop_map(|(items, params)| InnerList { items, params })
}

fn member() -> impl Strategy<Value = Member> {
    prop_oneof![
        item().prop_map(Member::Item),
        inner_list().prop_map(Member::InnerList),
    ]
}

fn list() -> impl Strategy<Value = List> {
    vec(member(), 0..4).prop_map(|members| List { members })
}

fn dictionary() -> impl Strategy<Value = Dictionary> {
    vec((key(), member()), 0..4).prop_map(Dictionary::from_iter)
}

/// 正しい値の1文字を置き換えた入力
fn almost_valid_input() -> impl Strategy<Value = Vec<u8>> {
    let text = prop_oneof![
        list().prop_map(|list| list.serialize()),
        dictionary().prop_map(|dictionary| dictionary.serialize()),
    ];
    (text, any::<Index>(), b' '..=b'~').prop_map(|(text, index, c)| {
        let mut input = text.unwrap_or_default().into_bytes();
        if !input.is_empty() {
            let position = index.index(input.len());
            input[position] = c;
        }
        input
    })
}

// 書いた値を読むと、元の値に戻る

proptest! {
    #[test]
    fn items_round_trip(item in item(), spaces in " {0,2}") {
        let text = format!("{spaces}{}{spaces}", item.serialize());

        prop_assert_eq!(Item::parse([text]), Ok(item));
    }

    #[test]
    fn lists_round_trip(list in list()) {
        prop_assert_eq!(List::parse(list.serialize()), Ok(list));
    }

    #[test]
    fn dictionaries_round_trip(dictionary in dictionary()) {
        prop_assert_eq!(Dictionary::parse(dictionary.serialize()), Ok(dictionary));
    }
}

// 仕様が許す表記のゆれは、値を変えない

proptest! {
    #[test]
    fn whitespace_around_commas_is_ignored(
        first in member(),
        rest in vec(("[ \t]{0,2},[ \t]{0,2}", member()), 0..4),
        (leading, trailing) in (" {0,2}", "[ \t]{0,2}"),
    ) {
        let mut text = format!("{leading}{}", first.serialize());
        let mut members = vec![first];
        for (separator, member) in rest {
            text += &separator;
            text += &member.serialize();
            members.push(member);
        }
        text += &trailing;

        prop_assert_eq!(List::parse([text]), Ok(List { members }));
    }

    #[test]
    fn repeated_spaces_in_an_inner_list_are_ignored(
        items in vec((" {1,3}", item()), 0..4),
        trailing in " {0,2}",
    ) {
        let mut text = "(".to_owned();
        for (spaces, item) in &items {
            text += spaces;
            text += &item.serialize();
        }
        text += &trailing;
        text += ")";
        let inner_list = InnerList {
            items: items.into_iter().map(|(_, item)| item).collect(),
            params: Parameters::new(),
        };

        prop_assert_eq!(List::parse([text]), Ok(List { members: vec![inner_list.into()] }));
    }

    /// 真の値を省略しない表記と、同じキーの繰り返しも読める
    #[test]
    fn parameters_are_read_in_any_form(
        entries in vec((" {0,2}", "[ab]", bare_item()), 0..6),
    ) {
        let mut text = "1".to_owned();
        for (spaces, key, value) in &entries {
            text += &format!(";{spaces}{key}={}", Item::new(value.clone()).serialize());
        }
        let params = entries
            .into_iter()
            .map(|(_, key, value)| (Key::try_from(key).unwrap(), value))
            .collect();
        let bare_item = Integer::try_from(1).unwrap().into();

        prop_assert_eq!(Item::parse([text]), Ok(Item { bare_item, params }));
    }

    #[test]
    fn base64_padding_can_be_omitted_but_not_exceeded(bytes in vec(any::<u8>(), 0..32)) {
        let text = Item::new(bytes.clone()).serialize();
        let data = text.trim_matches(':').trim_end_matches('=');
        let padding = text.len() - 2 - data.len();

        for n in 0..=padding {
            let text = format!(":{data}{}:", "=".repeat(n));
            prop_assert_eq!(Item::parse([text]), Ok(Item::new(bytes.clone())));
        }
        let text = format!(":{data}{}:", "=".repeat(padding + 1));
        prop_assert_eq!(Item::parse([text]).ok(), None);
    }

    #[test]
    fn field_lines_are_combined(
        lists in vec(list(), 0..4),
        dictionaries in vec(dictionary(), 0..4),
        item in item(),
    ) {
        let lines = lists.iter().filter_map(List::serialize);
        let combined = List::parse(lines);
        let members = lists.into_iter().flat_map(|list| list.members).collect();
        prop_assert_eq!(combined, Ok(List { members }));

        let lines = dictionaries.iter().filter_map(Dictionary::serialize);
        let combined = Dictionary::parse(lines);
        prop_assert_eq!(combined, Ok(dictionaries.into_iter().flatten().collect()));

        prop_assert_eq!(Item::parse([item.serialize(), item.serialize()]).ok(), None);
    }
}

// 仕様で表せる範囲だけを受け付ける

proptest! {
    #[test]
    fn integers_have_at_most_15_digits(
        value in prop_oneof![
            any::<i64>(),
            MAX_INTEGER - 2..=MAX_INTEGER + 2,
            -MAX_INTEGER - 2..=-MAX_INTEGER + 2,
        ],
        (sign, digits) in ("-?", "0{0,9}[0-9]{1,9}"),
    ) {
        let integer = Integer::try_from(value);
        prop_assert_eq!(integer.is_ok(), value.unsigned_abs() <= MAX_INTEGER.unsigned_abs());

        let text = format!("{sign}{digits}");
        let expected = (digits.len() <= 15)
            .then(|| Integer::try_from(text.parse::<i64>().unwrap()).unwrap());
        prop_assert_eq!(
            Item::parse([format!("@{text}")]).ok(),
            expected.map(|value| Item { bare_item: BareItem::Date(value), params: Parameters::new() })
        );
        prop_assert_eq!(Item::parse([text]).ok(), expected.map(Item::new));
    }

    #[test]
    fn decimals_have_at_most_12_integer_and_3_fraction_digits(
        sign in "-?",
        integer in "0{0,7}[0-9]{1,7}",
        fraction in "[0-9]{0,5}",
    ) {
        let text = format!("{sign}{integer}.{fraction}");
        let is_valid = integer.len() <= 12 && (1..=3).contains(&fraction.len());
        let expected =
            is_valid.then(|| Item::new(Decimal::try_from(text.parse::<f64>().unwrap()).unwrap()));

        prop_assert_eq!(Item::parse([format!("@{text}")]).ok(), None);
        prop_assert_eq!(Item::parse([text]).ok(), expected);
    }

    #[test]
    fn decimals_are_rounded_to_three_places_with_ties_to_even(
        thousandths in -MAX_INTEGER / 10..=MAX_INTEGER / 10,
        last_digit in prop_oneof![Just(5), 0..10_i64],
    ) {
        let value = (thousandths * 10 + last_digit) as f64 / 10000.0;
        let rounds_up = last_digit > 5 || (last_digit == 5 && thousandths % 2 != 0);

        prop_assert_eq!(
            Decimal::try_from(value),
            Ok(decimal_from_thousandths(thousandths + i64::from(rounds_up)))
        );
    }

    #[test]
    fn decimals_are_close_to_the_original_f64(
        value in prop_oneof![
            proptest::num::f64::ANY,
            -2e12..2e12,
            999_999_999_999.999..1_000_000_000_000.001,
        ],
    ) {
        let decimal = Decimal::try_from(value);

        prop_assert_eq!(decimal.is_ok(), value.abs() < 999_999_999_999.999_5);
        if let Ok(decimal) = decimal {
            // 0.0005は丸めの誤差、残りは12桁の整数部を持つ`f64`の誤差
            prop_assert!((f64::from(decimal) - value).abs() <= 0.0005 + 0.0002);
        }
    }

    #[test]
    fn keys_with_an_invalid_character_cannot_be_created(
        text in prop_oneof![
            "",
            "[^a-z*][a-z0-9_.*-]{0,4}",
            "[a-z*][a-z0-9_.*-]{0,4}[^a-z0-9_.*-][a-z0-9_.*-]{0,4}",
        ],
    ) {
        prop_assert!(Key::try_from(text).is_err());
    }

    #[test]
    fn tokens_with_an_invalid_character_cannot_be_created(
        text in prop_oneof![
            "",
            "[^A-Za-z*][A-Za-z0-9:/]{0,4}",
            "[A-Za-z*][A-Za-z0-9:/]{0,4}[^A-Za-z0-9!#$%&'*+.^_`|~:/-][A-Za-z0-9:/]{0,4}",
        ],
    ) {
        prop_assert!(Token::try_from(text).is_err());
    }

    #[test]
    fn strings_with_an_unprintable_character_are_rejected(text in "[a-z]{0,4}[^ -~][a-z]{0,4}") {
        prop_assert!(SfString::try_from(text.as_str()).is_err());
        prop_assert_eq!(Item::parse([format!("\"{text}\"")]).ok(), None);
        prop_assert_eq!(Item::parse([format!("%\"{text}\"")]).ok(), None);
    }

    #[test]
    fn unknown_escapes_are_rejected(text in r"[a-z]{0,4}\\[ !#-\[\]-~][a-z]{0,4}") {
        prop_assert_eq!(Item::parse([format!("\"{text}\"")]).ok(), None);
    }

    #[test]
    fn display_strings_are_valid_utf8_in_lowercase_hexadecimal(
        bytes in prop_oneof![vec(any::<u8>(), 0..8), display_string().prop_map(String::into_bytes)],
    ) {
        let lower: String = bytes.iter().map(|byte| format!("%{byte:02x}")).collect();
        let upper = lower.to_uppercase();
        let expected = String::from_utf8(bytes).ok().map(|value| Item {
            bare_item: BareItem::DisplayString(value),
            params: Parameters::new(),
        });

        if upper != lower {
            prop_assert_eq!(Item::parse([format!("%\"{upper}\"")]).ok(), None);
        }
        prop_assert_eq!(Item::parse([format!("%\"{lower}\"")]).ok(), expected);
    }

    #[test]
    fn byte_sequences_with_an_invalid_character_are_rejected(
        text in "[A-Za-z0-9+/]{0,8}[^A-Za-z0-9+/=:][A-Za-z0-9+/]{0,8}",
    ) {
        prop_assert_eq!(Item::parse([format!(":{text}:")]).ok(), None);
    }
}

// 途中で切れた入力や、でたらめな入力を読んでも壊れない

proptest! {
    #[test]
    fn truncated_values_are_rejected(
        value in prop_oneof![
            string().prop_map(BareItem::String),
            display_string().prop_map(BareItem::DisplayString),
            vec(any::<u8>(), 0..32).prop_map(BareItem::ByteSequence),
        ].prop_map(|value| Item::new(value).serialize()),
        items in vec(item(), 0..4),
        index in any::<Index>(),
    ) {
        let inner_list = InnerList { items, params: Parameters::new() }.serialize();
        for text in [value, inner_list] {
            let end = 1 + index.index(text.len() - 1);
            prop_assert!(List::parse([&text[..end]]).is_err(), "{:?}", &text[..end]);
        }
    }

    #[test]
    fn arbitrary_input_is_rejected_or_has_one_canonical_form(
        input in prop_oneof![
            vec(any::<u8>(), 0..32),
            "[ \t,;=()\"\\\\%:?@.0-3a-dA-D*+/-]{0,24}".prop_map(String::into_bytes),
            almost_valid_input(),
        ],
    ) {
        if let Ok(item) = Item::parse([&input]) {
            prop_assert_eq!(Item::parse([item.serialize()]), Ok(item));
        }
        if let Ok(list) = List::parse([&input]) {
            prop_assert_eq!(List::parse(list.serialize()), Ok(list));
        }
        if let Ok(dictionary) = Dictionary::parse([&input]) {
            prop_assert_eq!(Dictionary::parse(dictionary.serialize()), Ok(dictionary));
        }
    }
}

proptest! {
    #[test]
    fn maps_keep_the_first_position_and_the_last_value(
        entries in vec(("[a-d]", any::<u8>()), 0..12),
    ) {
        let mut map = OrderedMap::new();
        let mut order: Vec<&str> = Vec::new();
        let mut values = HashMap::new();
        for (key, value) in &entries {
            if !order.contains(&key.as_str()) {
                order.push(key);
            }
            let previous = map.insert(Key::try_from(key.as_str()).unwrap(), *value);
            prop_assert_eq!(previous, values.insert(key.as_str(), *value));
        }

        let collected = entries
            .iter()
            .map(|(key, value)| (Key::try_from(key.as_str()).unwrap(), *value))
            .collect();
        prop_assert_eq!(&map, &collected);
        prop_assert_eq!(map.len(), order.len());
        for (i, key) in order.into_iter().enumerate() {
            let value = &values[key];
            prop_assert_eq!(map.get(key), Some(value));
            prop_assert_eq!(map.get_index(i), Some((&Key::try_from(key).unwrap(), value)));
        }
        prop_assert_eq!(map.get("e"), None);
        prop_assert_eq!(map.get_index(map.len()), None);
    }
}
