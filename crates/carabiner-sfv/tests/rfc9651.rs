use carabiner_sfv::{
    BareItem, Decimal, Dictionary, InnerList, Integer, Item, Key, List, Member, Parameters,
    SfString, Token,
};

fn integer(value: i64) -> BareItem {
    Integer::try_from(value).unwrap().into()
}

fn decimal(value: f64) -> BareItem {
    Decimal::try_from(value).unwrap().into()
}

fn string(value: &str) -> BareItem {
    SfString::try_from(value).unwrap().into()
}

fn token(value: &str) -> BareItem {
    Token::try_from(value).unwrap().into()
}

fn params<const N: usize>(params: [(&'static str, BareItem); N]) -> Parameters {
    params
        .into_iter()
        .map(|(key, value)| (Key::from_static(key), value))
        .collect()
}

fn inner_list<const N: usize>(items: [BareItem; N]) -> InnerList {
    InnerList {
        items: items.map(Item::new).into(),
        params: Parameters::new(),
    }
}

fn parse_bare_item(value: &str) -> BareItem {
    let item = Item::parse([value]).unwrap_or_else(|e| panic!("{value:?}: {e}"));
    assert!(item.params.is_empty(), "{value:?}");
    item.bare_item
}

#[test]
fn bare_items_round_trip() {
    for (text, value) in [
        ("0", integer(0)),
        ("42", integer(42)),
        ("-42", integer(-42)),
        ("999999999999999", integer(999_999_999_999_999)),
        ("-999999999999999", integer(-999_999_999_999_999)),
        ("0.0", decimal(0.0)),
        ("4.5", decimal(4.5)),
        ("-0.001", decimal(-0.001)),
        ("1.02", decimal(1.02)),
        ("999999999999.999", decimal(999_999_999_999.999)),
        ("-999999999999.999", decimal(-999_999_999_999.999)),
        (r#""""#, string("")),
        (r#""hello world""#, string("hello world")),
        (r#""b\\a\"r""#, string(r#"b\a"r"#)),
        ("foo123/456", token("foo123/456")),
        ("*", token("*")),
        ("A!#$%&'*+-.^_`|~:/9", token("A!#$%&'*+-.^_`|~:/9")),
        ("::", BareItem::ByteSequence(vec![])),
        (
            ":cHJldGVuZCB0aGlzIGlzIGJpbmFyeSBjb250ZW50Lg==:",
            BareItem::ByteSequence(b"pretend this is binary content.".to_vec()),
        ),
        ("?1", true.into()),
        ("?0", false.into()),
        (
            "@1659578233",
            BareItem::Date(1_659_578_233.try_into().unwrap()),
        ),
        // RFC 9651が対応を求める、西暦1年から9999年までの両端
        (
            "@-62135596800",
            BareItem::Date((-62_135_596_800).try_into().unwrap()),
        ),
        (
            "@253402214400",
            BareItem::Date(253_402_214_400.try_into().unwrap()),
        ),
        (r#"%"""#, BareItem::DisplayString(String::new())),
        (
            r#"%"This is intended for display to %c3%bcsers.""#,
            BareItem::DisplayString("This is intended for display to üsers.".to_owned()),
        ),
        (
            r#"%"%25 %22 \ %00%0a%7f %f0%9f%90%98""#,
            BareItem::DisplayString("% \" \\ \0\n\x7f 🐘".to_owned()),
        ),
    ] {
        assert_eq!(parse_bare_item(text), value, "{text:?}");
        assert_eq!(Item::new(value).serialize(), text);
    }
}

#[test]
fn items_are_serialized_in_the_canonical_form() {
    for (text, canonical) in [
        ("  1  ", "1"),
        ("0002", "2"),
        ("-01", "-1"),
        ("-0", "0"),
        ("-0.0", "0.0"),
        ("0002.5", "2.5"),
        ("5.230", "5.23"),
        ("1.000", "1.0"),
        (":aGVsbG8:", ":aGVsbG8=:"),
        ("1;  a=1;b=?1;c", "1;a=1;b;c"),
        ("1;a=1;b=2;a=3", "1;a=3;b=2"),
    ] {
        let item = Item::parse([text]).unwrap_or_else(|e| panic!("{text:?}: {e}"));
        assert_eq!(item.serialize(), canonical, "{text:?}");
    }
}

#[test]
fn malformed_items_are_rejected() {
    for text in [
        "",
        " ",
        "\t1",
        "1\t",
        "1 2",
        "1, 2",
        "é",
        "(1)",
        "=",
        // 整数と小数
        "-",
        "--1",
        "- 1",
        "+1",
        "1000000000000000",
        "0000000000000001",
        ".5",
        "1.",
        "1.2345",
        "1.2.3",
        "-.5",
        "1000000000000.0",
        "1e3",
        // 文字列
        "\"",
        r#""a"#,
        r#""a\"#,
        r#""a\"#,
        r#""\a""#,
        "\"a\tb\"",
        "\"a\u{7f}b\"",
        "\"é\"",
        "'a'",
        // トークン
        "a(",
        "a,",
        "a\"b\"",
        "!a",
        // バイト列
        ":",
        ":aGVsbG8=",
        ":aGVs bG8=:",
        ":aGVsbG8.:",
        ":_-Ah:",
        ":a=GVsbG8=:",
        // 真偽値
        "?",
        "?2",
        "?true",
        "?10",
        // 日時
        "@",
        "@ 1",
        "@1.5",
        "@\"1\"",
        "@1000000000000000",
        // 表示用の文字列
        "%",
        "%a",
        "%\"",
        "%\"a",
        "%\"%",
        "%\"%c\"",
        "%\"%C3%BC\"",
        "%\"%zz\"",
        "%\"%c3\"",
        "%\"%ed%a0%80\"",
        "%\"a\tb\"",
        "%\"é\"",
        // パラメーター
        "1;",
        "1;;a",
        "1 ;a",
        "1;a ;b",
        "1;\ta",
        "1;A",
        "1;1a",
        "1;a=",
        "1;a= 1",
        "1;a =1",
        "1;a=(1)",
    ] {
        assert!(Item::parse([text]).is_err(), "{text:?}");
    }
}

#[test]
fn lists_round_trip() {
    let list = List {
        members: vec![
            Item::new(token("sugar")).into(),
            Item {
                bare_item: token("tea"),
                params: params([("a", integer(1)), ("b", true.into()), ("c", false.into())]),
            }
            .into(),
            inner_list([]).into(),
            InnerList {
                items: vec![
                    Item {
                        bare_item: string("foo"),
                        params: params([("a", integer(1)), ("b", integer(2))]),
                    },
                    Item::new(token("l")),
                ],
                params: params([("lvl", integer(5))]),
            }
            .into(),
        ],
    };
    let text = r#"sugar, tea;a=1;b;c=?0, (), ("foo";a=1;b=2 l);lvl=5"#;

    assert_eq!(List::parse([text]).as_ref(), Ok(&list));
    assert_eq!(list.serialize().as_deref(), Some(text));
}

#[test]
fn lists_are_serialized_in_the_canonical_form() {
    for (text, canonical) in [
        ("1,2", "1, 2"),
        ("  1 \t,\t 2  ", "1, 2"),
        ("1\t", "1"),
        ("(  1  2  )", "(1 2)"),
        ("(1 2);  a", "(1 2);a"),
    ] {
        let list = List::parse([text]).unwrap_or_else(|e| panic!("{text:?}: {e}"));
        assert_eq!(list.serialize().as_deref(), Some(canonical), "{text:?}");
    }
}

#[test]
fn malformed_lists_are_rejected() {
    for text in [
        "\t1", ",", ",1", "1,", "1, ", "1,,2", "1 2", "(", "(1", "(1 ", "(1 2", ")", "(1,2)",
        "(1\t2)", "(1(2))", "((1))", "(1)2", "(1) ;a", "(1);",
    ] {
        assert!(List::parse([text]).is_err(), "{text:?}");
    }
}

#[test]
fn dictionaries_round_trip() {
    let dictionary = Dictionary::from_iter([
        (Key::from_static("en"), Item::new(string("Applepie")).into()),
        (Key::from_static("a"), Item::new(false).into()),
        (Key::from_static("b"), Item::new(true).into()),
        (
            Key::from_static("*c_-.*9"),
            Member::Item(Item {
                bare_item: true.into(),
                params: params([("foo", token("bar"))]),
            }),
        ),
        (
            Key::from_static("feelings"),
            inner_list([token("joy"), token("sadness")]).into(),
        ),
    ]);
    let text = r#"en="Applepie", a=?0, b, *c_-.*9;foo=bar, feelings=(joy sadness)"#;

    assert_eq!(Dictionary::parse([text]).as_ref(), Ok(&dictionary));
    assert_eq!(dictionary.serialize().as_deref(), Some(text));
}

#[test]
fn malformed_dictionaries_are_rejected() {
    for text in [
        "\ta=1", ",", "a=1,", "a=1,,b=2", "a=1 b=2", "a=", "a= 1", "a =1", "=1", "A=1", "1=1",
        "\"a\"=1", "a=1;", "a;", "a=(1", "é=1",
    ] {
        assert!(Dictionary::parse([text]).is_err(), "{text:?}");
    }
}

#[test]
fn a_repeated_key_keeps_its_first_position_and_last_value() {
    let dictionary = Dictionary::parse(["a=1;x, b=2, a=3"]).unwrap();

    assert_eq!(dictionary.serialize().as_deref(), Some("a=3, b=2"));
}

#[test]
fn map_entries_are_found_by_key_and_by_index() {
    let dictionary = Dictionary::parse(["a=1, b=2"]).unwrap();
    let two = Member::Item(Item::new(integer(2)));

    assert_eq!(dictionary.get("b"), Some(&two));
    assert_eq!(dictionary.get("c"), None);
    assert_eq!(
        dictionary.get_index(1),
        Some((&Key::from_static("b"), &two))
    );
    assert_eq!(dictionary.get_index(2), None);
}

#[test]
fn inserting_an_existing_key_replaces_its_value_in_place() {
    let mut map = params([("a", integer(1)), ("b", integer(2))]);

    assert_eq!(
        map.insert(Key::from_static("a"), integer(3)),
        Some(integer(1))
    );
    assert_eq!(map, params([("a", integer(3)), ("b", integer(2))]));
}

#[test]
fn field_lines_are_combined_in_order() {
    assert_eq!(
        List::parse(["sugar, tea", "rum"]),
        List::parse(["sugar, tea, rum"])
    );
    assert_eq!(
        Dictionary::parse([b"foo=1".as_slice(), b"bar=2"]),
        Dictionary::parse(["foo=1, bar=2"])
    );
    assert!(Item::parse(["1", "2"]).is_err());
    assert!(List::parse(["1", ""]).is_err());
}

#[test]
fn a_missing_field_is_an_empty_list_or_dictionary() {
    const NO_LINES: [&str; 0] = [];

    assert_eq!(List::parse(NO_LINES), Ok(List::default()));
    assert_eq!(Dictionary::parse(NO_LINES), Ok(Dictionary::new()));
    assert!(Item::parse(NO_LINES).is_err());
}

#[test]
fn an_empty_list_or_dictionary_has_no_field_value() {
    assert_eq!(List::default().serialize(), None);
    assert_eq!(Dictionary::new().serialize(), None);
}

/// RFC 9651が、パーサーに対応を求める大きさ
#[test]
fn values_of_the_required_sizes_are_accepted() {
    let long_key = "k".repeat(64);
    let list = vec!["1"; 1024].join(",");
    let inner_list = format!("({})", vec!["1"; 256].join(" "));
    let dictionary: Vec<String> = (0..1024).map(|i| format!("{long_key}{i}={i}")).collect();
    let params: String = (0..256).map(|i| format!(";{long_key}{i}={i}")).collect();
    let bytes = BareItem::ByteSequence(vec![0xa5; 16384]);

    assert_eq!(List::parse([list]).unwrap().members.len(), 1024);
    let Member::InnerList(inner_list) = &List::parse([inner_list]).unwrap().members[0] else {
        panic!("not an inner list");
    };
    assert_eq!(inner_list.items.len(), 256);
    let dictionary = Dictionary::parse([dictionary.join(",")]).unwrap();
    assert_eq!(dictionary.len(), 1024);
    let item = Item::parse([format!("1{params}")]).unwrap();
    assert_eq!(item.params.len(), 256);
    assert_eq!(
        parse_bare_item(&format!("\"{}\"", "a".repeat(1024))),
        string(&"a".repeat(1024))
    );
    assert_eq!(parse_bare_item(&"a".repeat(512)), token(&"a".repeat(512)));
    assert_eq!(
        parse_bare_item(&Item::new(bytes.clone()).serialize()),
        bytes
    );
}

#[test]
fn decimals_are_rounded_to_three_places_with_ties_to_even() {
    for (value, expected) in [
        (0.0014, "0.001"),
        (0.0015, "0.002"),
        (0.0025, "0.002"),
        (0.002_500_1, "0.003"),
        (-0.0015, "-0.002"),
        (-0.0025, "-0.002"),
        // 1000倍すると501.49999999999994になる
        (0.5015, "0.502"),
        (9.9995, "10.0"),
        (-0.0001, "0.0"),
        (1e-300, "0.0"),
        (100.0, "100.0"),
    ] {
        assert_eq!(Item::new(decimal(value)).serialize(), expected, "{value}");
    }
}

#[test]
fn decimals_convert_to_the_nearest_f64() {
    for value in [0.1, -1.005, 123_456_789_012.345] {
        assert_eq!(f64::from(Decimal::try_from(value).unwrap()), value);
    }
}

#[test]
fn values_outside_the_specification_cannot_be_created() {
    for value in [1_000_000_000_000_000, -1_000_000_000_000_000, i64::MIN] {
        assert!(Integer::try_from(value).is_err(), "{value}");
    }
    for value in [
        1e12,
        -1e12,
        999_999_999_999.999_5,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        assert!(Decimal::try_from(value).is_err(), "{value}");
    }
    for value in ["", "A", "1a", "-a", "aB", "a b", "é"] {
        assert!(Key::try_from(value).is_err(), "{value:?}");
    }
    for value in ["a\n", "\0", "\x7f", "é"] {
        assert!(SfString::try_from(value).is_err(), "{value:?}");
    }
    for value in ["", "1a", "a b", "a\"", "a,b", "é"] {
        assert!(Token::try_from(value).is_err(), "{value:?}");
    }
}

#[test]
fn syntax_errors_tell_the_position() {
    let error = Dictionary::parse(["a=1", "b=!"]).unwrap_err();

    assert_eq!(error.to_string(), "expected a value at byte 7");
}

/// RFC 9421の2.5節の例
#[test]
fn signature_params_are_reproduced_from_signature_input() {
    let params = r#"("@method" "@authority" "@path" "content-digest" "content-length" "content-type");created=1618884473;keyid="test-key-rsa-pss""#;
    let signature_input = Dictionary::parse([format!("sig1={params}")]).unwrap();

    let Some(Member::InnerList(input)) = signature_input.get("sig1") else {
        panic!("sig1 is not an inner list");
    };
    assert_eq!(input.serialize(), params);
    assert_eq!(input.params.get("created"), Some(&integer(1_618_884_473)));
}
