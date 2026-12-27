use carabiner_domain::{Emoji, Host};

#[test]
fn a_single_emoji_is_accepted() {
    for text in ["👍", "👍🏽", "👨‍👩‍👧", "🇯🇵", "1️⃣", "🏴󠁧󠁢󠁥󠁮󠁧󠁿", "🏳️‍🌈"]
    {
        let emoji = Emoji::parse(text).expect("must be an emoji");
        assert_eq!(emoji.as_str(), text);
    }
}

#[test]
fn text_and_several_emoji_are_refused() {
    for text in ["", "a", "1", "ひらがな", "、", "👍👍", "👍a", "🇯🇵🇺🇸"] {
        assert_eq!(Emoji::parse(text), None, "{text:?}");
    }
}

#[test]
fn emoji_that_look_the_same_are_equal() {
    assert_eq!(Emoji::parse("\u{2764}"), Emoji::parse("\u{2764}\u{fe0f}"));
}

#[test]
fn a_host_covers_its_subdomains_and_ports() {
    for (host, target, covers) in [
        ("evil.example", "evil.example", true),
        ("evil.example", "a.evil.example", true),
        ("evil.example", "evil.example:8443", true),
        ("evil.example", "notevil.example", false),
        ("evil.example:8443", "evil.example", false),
    ] {
        let host = Host::parse(host).expect("must be a host");
        let target = Host::parse(target).expect("must be a host");
        assert_eq!(host.covers(&target), covers, "{host:?} {target:?}");
    }
}
