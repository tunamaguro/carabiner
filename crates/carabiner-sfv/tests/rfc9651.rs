use std::time::{Duration, Instant};

use carabiner_sfv::{
    BareItem, Decimal, Dictionary, InnerList, Integer, Item, Key, List, Member, Parameters,
    SfString, Token,
};

fn integer(value: i64) -> BareItem<'static> {
    Integer::try_from(value).unwrap().into()
}

fn decimal(thousandths: i64) -> BareItem<'static> {
    Decimal::from_thousandths(thousandths).unwrap().into()
}

fn string(value: &str) -> BareItem<'_> {
    SfString::try_from(value).unwrap().into()
}

fn token(value: &str) -> BareItem<'_> {
    Token::try_from(value).unwrap().into()
}

fn params<'a, const N: usize>(params: [(&'static str, BareItem<'a>); N]) -> Parameters<'a> {
    params
        .into_iter()
        .map(|(key, value)| (Key::from_static(key), value))
        .collect()
}

fn inner_list<const N: usize>(items: [BareItem<'_>; N]) -> InnerList<'_> {
    InnerList {
        items: items.map(Item::new).into(),
        params: Parameters::new(),
    }
}

fn parse_bare_item(value: &str) -> BareItem<'_> {
    let item = Item::parse([value]).unwrap_or_else(|e| panic!("{value:?}: {e}"));
    assert!(item.params.is_empty(), "{value:?}");
    item.bare_item
}

#[test]
fn bare_items_are_read_and_written() {
    for (text, value) in [
        ("42", integer(42)),
        ("-4.5", decimal(-4500)),
        (r#""b\\a\"r""#, string(r#"b\a"r"#)),
        ("foo123/456", token("foo123/456")),
        (
            ":cHJldGVuZCB0aGlzIGlzIGJpbmFyeSBjb250ZW50Lg==:",
            BareItem::ByteSequence(b"pretend this is binary content.".to_vec()),
        ),
        (":++//:", BareItem::ByteSequence(vec![0xfb, 0xef, 0xff])),
        ("?1", true.into()),
        ("?0", false.into()),
        (
            "@1659578233",
            BareItem::Date(1_659_578_233.try_into().unwrap()),
        ),
        (
            r#"%"%22%25\ for %c3%bcsers.%0a""#,
            BareItem::DisplayString("\"%\\ for üsers.\n".into()),
        ),
    ] {
        assert_eq!(parse_bare_item(text), value, "{text:?}");
        assert_eq!(Item::new(value).serialize(), text);
    }
}

#[test]
fn numbers_are_written_without_redundant_digits() {
    for (text, canonical) in [
        ("0002", "2"),
        ("-0", "0"),
        ("-0.0", "0.0"),
        ("0002.5", "2.5"),
        ("5.230", "5.23"),
        ("0.020", "0.02"),
        ("1.000", "1.0"),
    ] {
        assert_eq!(Item::new(parse_bare_item(text)).serialize(), canonical);
    }
}

#[test]
fn byte_sequences_with_nonzero_pad_bits_are_accepted() {
    assert_eq!(
        parse_bare_item(":Zh==:"),
        BareItem::ByteSequence(b"f".to_vec())
    );
}

#[test]
fn malformed_values_are_rejected() {
    for text in [
        "\t1", "1\t", "1 2", "1, 2", "=", "(1)", "'a'", "!a", "-", "--1", "- 1", "+1", ".5", "-.5",
        "1.2.3", "1e3", "?", "?2", "?10", "@", "@ 1", "@\"1\"", "%", "%a", "%\"%c\"", "1;", "1;;a",
        "1 ;a", "1;a ;b", "1;\ta", "1;A", "1;1a", "1;a=", "1;a= 1", "1;a =1", "1;a=(1)",
    ] {
        assert!(Item::parse([text]).is_err(), "{text:?}");
    }
    for text in [
        "\t1",
        ",",
        ",1",
        "1,",
        "1, ",
        "1,,2",
        "1 2",
        ")",
        "(1,2)",
        "(1\t2)",
        "(\t1)",
        "(1\t)",
        "(1(2))",
        r#"("a""b")"#,
        "((1))",
        "(1)2",
        "(1) ;a",
        "(1);",
    ] {
        assert!(List::parse([text]).is_err(), "{text:?}");
    }
    for text in [
        "\ta=1", ",", "a=1,", "a=1,,b=2", "a=1 b=2", "a=", "a= 1", "a =1", "=1", "A=1", "1=1",
        "\"a\"=1", "a=1;", "a;", "a=(1", "é=1",
    ] {
        assert!(Dictionary::parse([text]).is_err(), "{text:?}");
    }
    for lines in [["", "1"], ["1", ""], ["\"a", "b\""]] {
        assert!(List::parse(lines).is_err(), "{lines:?}");
    }
}

#[test]
#[should_panic(expected = "the key does not start with")]
fn invalid_static_text_panics() {
    Key::from_static("A");
}

#[test]
fn dictionaries_in_a_different_order_are_not_equal() {
    assert_ne!(Dictionary::parse(["a, b"]), Dictionary::parse(["b, a"]));
}

#[test]
fn lists_are_read_and_written() {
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
fn dictionaries_are_read_and_written() {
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
fn an_empty_list_or_dictionary_is_a_missing_field() {
    const NO_LINES: [&str; 0] = [];

    assert_eq!(List::default().serialize(), None);
    assert_eq!(List::parse(NO_LINES), Ok(List::default()));
    assert_eq!(Dictionary::new().serialize(), None);
    assert_eq!(Dictionary::parse(NO_LINES), Ok(Dictionary::new()));
    assert!(Item::parse(NO_LINES).is_err());
}

#[test]
fn values_of_the_required_sizes_are_accepted() {
    let long_key = "k".repeat(64);
    let list = vec!["1"; 1024].join(",");
    let inner_list = format!("({})", vec!["1"; 256].join(" "));
    let dictionary: Vec<String> = (0..1024).map(|i| format!("{long_key}{i}={i}")).collect();
    let params: String = (0..256).map(|i| format!(";{long_key}{i}={i}")).collect();
    let bytes = BareItem::ByteSequence(vec![0xa5; 16384]);

    assert_eq!(List::parse([&list]).unwrap().members.len(), 1024);
    let Member::InnerList(inner_list) = &List::parse([&inner_list]).unwrap().members[0] else {
        panic!("not an inner list");
    };
    assert_eq!(inner_list.items.len(), 256);
    let dictionary = dictionary.join(",");
    let dictionary = Dictionary::parse([&dictionary]).unwrap();
    assert_eq!(dictionary.len(), 1024);
    let item = format!("1{params}");
    let item = Item::parse([&item]).unwrap();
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
fn long_input_does_not_overflow_the_stack() {
    const COUNT: usize = 100_000;

    for unit in ["(", "((1),", "(1 (", "a=(", "a=", "a=(a=", "1;a=(", "\"\\"] {
        let input = unit.repeat(COUNT);
        assert!(Item::parse([&input]).is_err(), "{unit:?}");
        assert!(List::parse([&input]).is_err(), "{unit:?}");
        assert!(Dictionary::parse([&input]).is_err(), "{unit:?}");
    }
    for input in [
        format!("({})", "1 ".repeat(COUNT)),
        format!("{}1", "1,".repeat(COUNT)),
        format!("1{}", ";a".repeat(COUNT)),
    ] {
        let list = List::parse([&input]).unwrap();
        assert_eq!(list.clone(), list);
        assert!(list.serialize().is_some());
    }
}

#[test]
fn syntax_errors_tell_the_position() {
    for (lines, message) in [
        (["a=1", "b=!"], "expected a value at line 2, column 3"),
        (
            ["a=1", "b=\"\\n\""],
            "the string has an invalid escape at line 2, column 3",
        ),
    ] {
        assert_eq!(Dictionary::parse(lines).unwrap_err().to_string(), message);
    }
}

#[test]
fn reading_many_distinct_keys_does_not_take_quadratic_time() {
    const FAR_BELOW_QUADRATIC_TIME: Duration = Duration::from_secs(10);

    let params: String = (0..100_000).map(|i| format!(";k{i}")).collect();
    let item = format!("1{params}");
    let start = Instant::now();

    assert_eq!(Item::parse([&item]).unwrap().params.len(), 100_000);
    assert!(start.elapsed() < FAR_BELOW_QUADRATIC_TIME);
}

#[test]
fn signature_params_are_reproduced_from_signature_input() {
    let params = r#"("@method" "@authority" "@path" "content-digest" "content-length" "content-type");created=1618884473;keyid="test-key-rsa-pss""#;
    let signature_input = format!("sig1={params}");
    let signature_input = Dictionary::parse([&signature_input]).unwrap();

    let Some(Member::InnerList(input)) = signature_input.get("sig1") else {
        panic!("sig1 is not an inner list");
    };
    assert_eq!(input.serialize(), params);
    assert_eq!(input.params.get("created"), Some(&integer(1_618_884_473)));
}
