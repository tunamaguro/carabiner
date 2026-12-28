use crate::value::{is_key_char, is_token_char};
use crate::{
    BareItem, Decimal, Dictionary, Error, InnerList, Integer, Item, Key, List, Member, Parameters,
    SfString, Token,
};

impl List {
    /// 1つのフィールドの値を読む
    ///
    /// `lines`には、同じ名前のフィールドの値を、届いた順にすべて渡す。
    /// フィールドがなければ空の`lines`を渡す。そのときは空の値を返す。
    ///
    /// # Errors
    ///
    /// 値の一部でも仕様に合わないとき。
    pub fn parse<L: AsRef<[u8]>>(lines: impl IntoIterator<Item = L>) -> Result<Self, Error> {
        parse(lines, |parser| parser.list())
    }
}

impl Dictionary {
    /// 1つのフィールドの値を読む
    ///
    /// `lines`には、同じ名前のフィールドの値を、届いた順にすべて渡す。
    /// フィールドがなければ空の`lines`を渡す。そのときは空の値を返す。
    ///
    /// 同じキーが複数あれば、最初の位置に最後の値を残す。
    ///
    /// # Errors
    ///
    /// 値の一部でも仕様に合わないとき。
    pub fn parse<L: AsRef<[u8]>>(lines: impl IntoIterator<Item = L>) -> Result<Self, Error> {
        parse(lines, |parser| parser.dictionary())
    }
}

impl Item {
    /// 1つのフィールドの値を読む
    ///
    /// `lines`には、同じ名前のフィールドの値を、届いた順にすべて渡す。
    ///
    /// # Errors
    ///
    /// 値の一部でも仕様に合わないとき。フィールドがないときと、値が複数あるときを含む。
    pub fn parse<L: AsRef<[u8]>>(lines: impl IntoIterator<Item = L>) -> Result<Self, Error> {
        parse(lines, |parser| parser.item())
    }
}

fn parse<L: AsRef<[u8]>, T>(
    lines: impl IntoIterator<Item = L>,
    read: impl FnOnce(&mut Parser<'_>) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut input = Vec::new();
    for (i, line) in lines.into_iter().enumerate() {
        if i > 0 {
            input.extend_from_slice(b", ");
        }
        input.extend_from_slice(line.as_ref());
    }
    if let Some(position) = input.iter().position(|c| !c.is_ascii()) {
        return Err(Error::syntax("found a non-ASCII character", position));
    }
    let mut parser = Parser {
        input: str::from_utf8(&input).expect("ASCII is valid UTF-8"),
        position: 0,
    };

    parser.skip_spaces();
    let value = read(&mut parser)?;
    parser.skip_spaces();
    if parser.peek().is_some() {
        return Err(parser.error("expected the end of the value"));
    }
    Ok(value)
}

struct Parser<'a> {
    /// ASCIIの文字だけを含む
    input: &'a str,
    position: usize,
}

impl<'a> Parser<'a> {
    fn list(&mut self) -> Result<List, Error> {
        let members = self.comma_separated(Self::member)?;
        Ok(List { members })
    }

    fn dictionary(&mut self) -> Result<Dictionary, Error> {
        self.comma_separated(|parser| {
            let key = parser.key()?;
            let member = if parser.eat(b'=') {
                parser.member()?
            } else {
                Member::Item(Item {
                    bare_item: BareItem::Boolean(true),
                    params: parser.parameters()?,
                })
            };
            Ok((key, member))
        })
    }

    /// `,`で区切った要素を、`read`で1つずつ読む
    ///
    /// 末尾に`,`があると、続く要素を`read`が読めずにエラーになる。
    fn comma_separated<T, C: FromIterator<T>>(
        &mut self,
        read: impl Fn(&mut Self) -> Result<T, Error>,
    ) -> Result<C, Error> {
        let mut is_first = true;
        std::iter::from_fn(|| {
            self.peek()?;
            if !std::mem::take(&mut is_first) {
                if let Err(error) = self.expect(b',', "expected `,`") {
                    return Some(Err(error));
                }
                self.skip_optional_whitespace();
            }
            let member = read(self);
            self.skip_optional_whitespace();
            Some(member)
        })
        .collect()
    }

    fn member(&mut self) -> Result<Member, Error> {
        if self.peek() == Some(b'(') {
            self.inner_list().map(Member::InnerList)
        } else {
            self.item().map(Member::Item)
        }
    }

    fn inner_list(&mut self) -> Result<InnerList, Error> {
        self.skip_first();
        let mut items = Vec::new();
        loop {
            self.skip_spaces();
            if self.eat(b')') {
                let params = self.parameters()?;
                return Ok(InnerList { items, params });
            }
            items.push(self.item()?);
            if !matches!(self.peek(), Some(b' ' | b')')) {
                return Err(self.error("expected a space or `)`"));
            }
        }
    }

    fn item(&mut self) -> Result<Item, Error> {
        Ok(Item {
            bare_item: self.bare_item()?,
            params: self.parameters()?,
        })
    }

    fn parameters(&mut self) -> Result<Parameters, Error> {
        std::iter::from_fn(|| self.eat(b';').then(|| self.parameter())).collect()
    }

    /// `;`に続くキーと値を読む
    fn parameter(&mut self) -> Result<(Key, BareItem), Error> {
        self.skip_spaces();
        let key = self.key()?;
        let value = if self.eat(b'=') {
            self.bare_item()?
        } else {
            BareItem::Boolean(true)
        };
        Ok((key, value))
    }

    fn key(&mut self) -> Result<Key, Error> {
        let start = self.position;
        let text = self.take_while(is_key_char);
        Key::try_from(text).map_err(|_| Error::syntax("expected a key", start))
    }

    fn bare_item(&mut self) -> Result<BareItem, Error> {
        match self.peek() {
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b'"') => self.string().map(BareItem::String),
            Some(b'A'..=b'Z' | b'a'..=b'z' | b'*') => self.token().map(BareItem::Token),
            Some(b':') => self.byte_sequence().map(BareItem::ByteSequence),
            Some(b'?') => self.boolean().map(BareItem::Boolean),
            Some(b'@') => self.date().map(BareItem::Date),
            Some(b'%') => self.display_string().map(BareItem::DisplayString),
            _ => Err(self.error("expected a value")),
        }
    }

    /// [`Integer`]か[`Decimal`]を読む
    fn number(&mut self) -> Result<BareItem, Error> {
        let start = self.position;
        let sign = if self.eat(b'-') { -1 } else { 1 };
        let integer = self.take_while(|c| c.is_ascii_digit());
        if integer.is_empty() {
            return Err(self.error("expected a digit"));
        }
        if self.eat(b'.') {
            let fraction = self.take_while(|c| c.is_ascii_digit());
            if integer.len() > 12 || !(1..=3).contains(&fraction.len()) {
                return Err(Error::syntax(
                    "expected a decimal with at most 12 integer digits and 1 to 3 fraction digits",
                    start,
                ));
            }
            let thousandths = parse_digits(&format!("{integer}{fraction:0<3}"));
            Decimal::from_thousandths(sign * thousandths).map(BareItem::Decimal)
        } else {
            if integer.len() > 15 {
                return Err(Error::syntax(
                    "expected an integer with at most 15 digits",
                    start,
                ));
            }
            Integer::try_from(sign * parse_digits(integer)).map(BareItem::Integer)
        }
    }

    fn string(&mut self) -> Result<SfString, Error> {
        let start = self.position;
        self.skip_first();
        let mut output = String::new();
        loop {
            match self.next() {
                Some(b'"') => break,
                Some(b'\\') => match self.next() {
                    Some(c @ (b'"' | b'\\')) => output.push(char::from(c)),
                    _ => return Err(Error::syntax("the string has an invalid escape", start)),
                },
                Some(c) => output.push(char::from(c)),
                None => return Err(self.error("expected a closing `\"`")),
            }
        }
        SfString::try_from(output)
            .map_err(|_| Error::syntax("the string has a control character", start))
    }

    fn token(&mut self) -> Result<Token, Error> {
        let start = self.position;
        let text = self.take_while(is_token_char);
        Token::try_from(text).map_err(|_| Error::syntax("expected a token", start))
    }

    fn byte_sequence(&mut self) -> Result<Vec<u8>, Error> {
        let start = self.position;
        self.skip_first();
        let encoded = self.take_while(|c| c != b':');
        self.expect(b':', "expected a closing `:`")?;
        crate::base64::decode(encoded)
            .ok_or_else(|| Error::syntax("the byte sequence is not valid base64", start))
    }

    fn boolean(&mut self) -> Result<bool, Error> {
        self.skip_first();
        if self.eat(b'1') {
            Ok(true)
        } else if self.eat(b'0') {
            Ok(false)
        } else {
            Err(self.error("expected `0` or `1` after `?`"))
        }
    }

    fn date(&mut self) -> Result<Integer, Error> {
        self.skip_first();
        let start = self.position;
        match self.number()? {
            BareItem::Integer(seconds) => Ok(seconds),
            _ => Err(Error::syntax("expected an integer after `@`", start)),
        }
    }

    fn display_string(&mut self) -> Result<String, Error> {
        let start = self.position;
        self.skip_first();
        self.expect(b'"', "expected `\"` after `%`")?;
        let mut output = Vec::new();
        loop {
            match self.next() {
                Some(b'"') => break,
                Some(b'%') => match (self.next().and_then(hex), self.next().and_then(hex)) {
                    (Some(high), Some(low)) => output.push(high << 4 | low),
                    _ => {
                        return Err(Error::syntax(
                            "the display string has an invalid percent-encoding",
                            start,
                        ));
                    }
                },
                Some(c @ b' '..=b'~') => output.push(c),
                Some(_) => {
                    return Err(Error::syntax(
                        "the display string has a control character",
                        start,
                    ));
                }
                None => return Err(self.error("expected a closing `\"`")),
            }
        }
        String::from_utf8(output)
            .map_err(|_| Error::syntax("the display string is not valid UTF-8", start))
    }

    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.position).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.position += 1;
        Some(c)
    }

    /// 値の種類を決めるために、呼び出し側が確かめた先頭の文字を読み飛ばす
    fn skip_first(&mut self) {
        self.position += 1;
    }

    fn eat(&mut self, expected: u8) -> bool {
        let found = self.peek() == Some(expected);
        if found {
            self.position += 1;
        }
        found
    }

    fn expect(&mut self, expected: u8, message: &'static str) -> Result<(), Error> {
        if self.eat(expected) {
            Ok(())
        } else {
            Err(self.error(message))
        }
    }

    fn take_while(&mut self, predicate: impl Fn(u8) -> bool) -> &'a str {
        let rest = &self.input[self.position..];
        let end = rest.bytes().position(|c| !predicate(c));
        let taken = &rest[..end.unwrap_or(rest.len())];
        self.position += taken.len();
        taken
    }

    fn skip_spaces(&mut self) {
        self.take_while(|c| c == b' ');
    }

    fn skip_optional_whitespace(&mut self) {
        self.take_while(|c| matches!(c, b' ' | b'\t'));
    }

    fn error(&self, message: &'static str) -> Error {
        Error::syntax(message, self.position)
    }
}

/// `digits`は15桁以内の数字に限る
fn parse_digits(digits: &str) -> i64 {
    digits.parse().expect("at most 15 digits fit in i64")
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}
