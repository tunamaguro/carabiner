use std::borrow::Cow;

use crate::value::{is_key_char, is_token_char};
use crate::{
    BareItem, Decimal, Dictionary, Error, InnerList, Integer, Item, Key, List, Member, Parameters,
    SfString, Token,
};

impl<'a> List<'a> {
    /// 1つのフィールドの値を読む
    ///
    /// `lines`には、同じ名前のフィールドの値を、届いた順にすべて渡す。
    /// フィールドがなければ空の`lines`を渡す。そのときは空の値を返す。
    ///
    /// # Errors
    ///
    /// 値の一部でも仕様に合わないとき。文字列の途中で行が分かれているときを含む。
    pub fn parse<L: AsRef<[u8]> + ?Sized + 'a>(
        lines: impl IntoIterator<Item = &'a L>,
    ) -> Result<Self, Error> {
        let members = parse_members(lines, Parser::member)?;
        Ok(Self { members })
    }
}

impl<'a> Dictionary<'a> {
    /// 1つのフィールドの値を読む
    ///
    /// `lines`には、同じ名前のフィールドの値を、届いた順にすべて渡す。
    /// フィールドがなければ空の`lines`を渡す。そのときは空の値を返す。
    ///
    /// 同じキーが複数あれば、最初の位置に最後の値を残す。
    ///
    /// # Errors
    ///
    /// 値の一部でも仕様に合わないとき。文字列の途中で行が分かれているときを含む。
    pub fn parse<L: AsRef<[u8]> + ?Sized + 'a>(
        lines: impl IntoIterator<Item = &'a L>,
    ) -> Result<Self, Error> {
        parse_members(lines, Parser::dictionary_member)
    }
}

impl<'a> Item<'a> {
    /// 1つのフィールドの値を読む
    ///
    /// `lines`には、同じ名前のフィールドの値を、届いた順にすべて渡す。
    ///
    /// # Errors
    ///
    /// 値の一部でも仕様に合わないとき。フィールドがないときと、複数の行があるときを含む。
    pub fn parse<L: AsRef<[u8]> + ?Sized + 'a>(
        lines: impl IntoIterator<Item = &'a L>,
    ) -> Result<Self, Error> {
        let mut lines = lines.into_iter();
        let line = lines.next().map_or(&[][..], AsRef::as_ref);
        let mut parser = Parser::new(1, line)?;
        parser.skip_spaces();
        let item = parser.item()?;
        parser.skip_spaces();
        if parser.peek().is_some() || lines.next().is_some() {
            return Err(parser.error("expected the end of the value"));
        }
        Ok(item)
    }
}

/// `,`か行の境目で区切った要素を、`read`で1つずつ読む
///
/// RFC 9651の手順では、すべての行を`,`でつないでから読む。
/// この関数は、読んだ値が元の行を参照できるように、行をつながずに読む。
/// 結果が違うのは、文字列の途中で行が分かれているときだけで、そのときはエラーになる。
/// RFC 9651の4.2節は、このエラーを認めている。
fn parse_members<'a, L: AsRef<[u8]> + ?Sized + 'a, T, C: FromIterator<T>>(
    lines: impl IntoIterator<Item = &'a L>,
    read: impl Fn(&mut Parser<'a>) -> Result<T, Error>,
) -> Result<C, Error> {
    let mut lines = (1..).zip(lines).peekable();
    let mut parser = Parser::new(0, &[])?;
    let mut next = || {
        if parser.peek().is_some() {
            parser.expect(b',', "expected `,`")?;
            parser.skip_optional_whitespace();
        } else if let Some((number, line)) = lines.next() {
            parser = Parser::new(number, line.as_ref())?;
            if number > 1 {
                parser.skip_optional_whitespace();
            } else {
                parser.skip_spaces();
                if parser.peek().is_none() && lines.peek().is_none() {
                    return Ok(None);
                }
            }
        } else {
            return Ok(None);
        }
        // 末尾に`,`があるときと、複数の行の中に空の行があるときは、ここでエラーになる
        let member = read(&mut parser)?;
        parser.skip_optional_whitespace();
        Ok(Some(member))
    };
    std::iter::from_fn(|| next().transpose()).collect()
}

struct Parser<'a> {
    /// ASCIIの文字だけを含む、1行分の値
    input: &'a str,
    position: usize,
    /// 1から数えた行の番号
    line: usize,
}

impl<'a> Parser<'a> {
    fn new(line: usize, input: &'a [u8]) -> Result<Self, Error> {
        match str::from_utf8(input) {
            Ok(input) if input.is_ascii() => Ok(Self {
                input,
                position: 0,
                line,
            }),
            _ => {
                let position = input.iter().take_while(|c| c.is_ascii()).count();
                Err(Error::syntax(
                    "found a non-ASCII character",
                    line,
                    position + 1,
                ))
            }
        }
    }

    fn dictionary_member(&mut self) -> Result<(Key<'a>, Member<'a>), Error> {
        let key = self.key()?;
        let member = if self.eat(b'=') {
            self.member()?
        } else {
            Member::Item(Item {
                bare_item: BareItem::Boolean(true),
                params: self.parameters()?,
            })
        };
        Ok((key, member))
    }

    fn member(&mut self) -> Result<Member<'a>, Error> {
        if self.peek() == Some(b'(') {
            self.inner_list().map(Member::InnerList)
        } else {
            self.item().map(Member::Item)
        }
    }

    fn inner_list(&mut self) -> Result<InnerList<'a>, Error> {
        self.skip_first();
        let mut items = Vec::new();
        loop {
            self.skip_spaces();
            if self.eat(b')') {
                items.shrink_to_fit();
                let params = self.parameters()?;
                return Ok(InnerList { items, params });
            }
            items.push(self.item()?);
            if !matches!(self.peek(), Some(b' ' | b')')) {
                return Err(self.error("expected a space or `)`"));
            }
        }
    }

    fn item(&mut self) -> Result<Item<'a>, Error> {
        Ok(Item {
            bare_item: self.bare_item()?,
            params: self.parameters()?,
        })
    }

    fn parameters(&mut self) -> Result<Parameters<'a>, Error> {
        std::iter::from_fn(|| self.eat(b';').then(|| self.parameter())).collect()
    }

    /// `;`に続くキーと値を読む
    fn parameter(&mut self) -> Result<(Key<'a>, BareItem<'a>), Error> {
        self.skip_spaces();
        let key = self.key()?;
        let value = if self.eat(b'=') {
            self.bare_item()?
        } else {
            BareItem::Boolean(true)
        };
        Ok((key, value))
    }

    fn key(&mut self) -> Result<Key<'a>, Error> {
        let start = self.position;
        let text = self.take_while(is_key_char);
        Key::try_from(text).map_err(|_| self.error_at(start, "expected a key"))
    }

    fn bare_item(&mut self) -> Result<BareItem<'a>, Error> {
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
    fn number(&mut self) -> Result<BareItem<'a>, Error> {
        let start = self.position;
        let sign = if self.eat(b'-') { -1 } else { 1 };
        let integer = self.take_while(|c| c.is_ascii_digit());
        if integer.is_empty() {
            return Err(self.error("expected a digit"));
        }
        if self.eat(b'.') {
            let fraction = self.take_while(|c| c.is_ascii_digit());
            if integer.len() > 12 || !(1..=3).contains(&fraction.len()) {
                return Err(self.error_at(
                    start,
                    "expected a decimal with at most 12 integer digits and 1 to 3 fraction digits",
                ));
            }
            let thousandths = parse_digits(&format!("{integer}{fraction:0<3}"));
            Decimal::from_thousandths(sign * thousandths).map(BareItem::Decimal)
        } else {
            if integer.len() > 15 {
                return Err(self.error_at(start, "expected an integer with at most 15 digits"));
            }
            Integer::try_from(sign * parse_digits(integer)).map(BareItem::Integer)
        }
    }

    fn string(&mut self) -> Result<SfString<'a>, Error> {
        let start = self.position;
        let is_literal = |c| !matches!(c, b'"' | b'\\');
        self.skip_first();
        let mut output = Cow::Borrowed(self.take_while(is_literal));
        loop {
            match self.next() {
                Some(b'"') => break,
                Some(b'\\') => match self.next() {
                    Some(c @ (b'"' | b'\\')) => output.to_mut().push(char::from(c)),
                    _ => return Err(self.error_at(start, "the string has an invalid escape")),
                },
                _ => return Err(self.error("expected a closing `\"`")),
            }
            output += self.take_while(is_literal);
        }
        SfString::new(output)
            .map_err(|_| self.error_at(start, "the string has a control character"))
    }

    fn token(&mut self) -> Result<Token<'a>, Error> {
        let start = self.position;
        let text = self.take_while(is_token_char);
        Token::try_from(text).map_err(|_| self.error_at(start, "expected a token"))
    }

    fn byte_sequence(&mut self) -> Result<Vec<u8>, Error> {
        let start = self.position;
        self.skip_first();
        let encoded = self.take_while(|c| c != b':');
        self.expect(b':', "expected a closing `:`")?;
        crate::base64::decode(encoded)
            .ok_or_else(|| self.error_at(start, "the byte sequence is not valid base64"))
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
            _ => Err(self.error_at(start, "expected an integer after `@`")),
        }
    }

    fn display_string(&mut self) -> Result<Cow<'a, str>, Error> {
        let start = self.position;
        self.skip_first();
        self.expect(b'"', "expected `\"` after `%`")?;
        let encoded = self.take_while(|c| c != b'"');
        self.expect(b'"', "expected a closing `\"`")?;
        if encoded.bytes().any(|c| c.is_ascii_control()) {
            return Err(self.error_at(start, "the display string has a control character"));
        }
        if !encoded.contains('%') {
            return Ok(Cow::Borrowed(encoded));
        }
        let decoded = percent_decode(encoded).ok_or_else(|| {
            self.error_at(start, "the display string has an invalid percent-encoding")
        })?;
        String::from_utf8(decoded)
            .map(Cow::Owned)
            .map_err(|_| self.error_at(start, "the display string is not valid UTF-8"))
    }

    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.position).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.position += 1;
        Some(c)
    }

    /// 先頭の1文字を読み飛ばす
    ///
    /// どの文字かは、呼び出し側が値の種類を決めるときに確かめている。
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
        self.error_at(self.position, message)
    }

    fn error_at(&self, position: usize, message: &'static str) -> Error {
        Error::syntax(message, self.line, position + 1)
    }
}

/// `digits`は15桁以内の数字に限る
fn parse_digits(digits: &str) -> i64 {
    digits.parse().expect("at most 15 digits fit in i64")
}

fn percent_decode(encoded: &str) -> Option<Vec<u8>> {
    let mut output = Vec::new();
    let mut bytes = encoded.bytes();
    while let Some(c) = bytes.next() {
        output.push(if c == b'%' {
            hex(bytes.next()?)? << 4 | hex(bytes.next()?)?
        } else {
            c
        });
    }
    Some(output)
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}
