//! A reader of JSON text, written for this crate. It shares no code or method with
//! `serde_json`: nothing is built, and values are looked at where they are.
use crate::Rule;
use std::{borrow::Cow, cmp::Ordering};

/// How many levels values can be nested. `serde_json` has the same limit.
pub(crate) const MAX_DEPTH: usize = 128;

/// The content of a JSON string that has been read, still escaped.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Str<'a> {
    raw: &'a str,
    escaped: bool,
}

impl<'a> Str<'a> {
    pub(crate) fn chars(self) -> impl Iterator<Item = char> + 'a {
        let mut chars = self.raw.chars();
        std::iter::from_fn(move || match chars.next()? {
            '\\' => Some(match chars.next()? {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'b' => '\u{8}',
                'f' => '\u{c}',
                'u' => {
                    let high = hex4(&mut chars)?;
                    if (0xD800..0xDC00).contains(&high) {
                        chars.nth(1)?; // the `\u` of the other half
                        let low = hex4(&mut chars)?;
                        let code = 0x10000 + ((high - 0xD800) << 10) + low.checked_sub(0xDC00)?;
                        char::from_u32(code)?
                    } else {
                        char::from_u32(high)?
                    }
                }
                other => other,
            }),
            c => Some(c),
        })
    }

    pub(crate) fn text(self) -> Cow<'a, str> {
        if self.escaped {
            Cow::Owned(self.chars().collect())
        } else {
            Cow::Borrowed(self.raw)
        }
    }

    pub(crate) fn is(self, other: &str) -> bool {
        if self.escaped {
            self.chars().eq(other.chars())
        } else {
            self.raw == other
        }
    }

    /// How many characters it has.
    pub(crate) fn length(self) -> usize {
        if self.escaped {
            self.chars().count()
        } else {
            self.raw.chars().count()
        }
    }

    pub(crate) fn compare(self, other: Self) -> Ordering {
        if self.escaped || other.escaped {
            self.chars().cmp(other.chars())
        } else {
            self.raw.cmp(other.raw) // the order of UTF-8 is that of the characters
        }
    }
}

fn hex4(chars: &mut std::str::Chars<'_>) -> Option<u32> {
    (0..4).try_fold(0, |code, _| Some(code * 16 + chars.next()?.to_digit(16)?))
}

/// What a value is, from its first character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Null,
    Boolean,
    Number,
    String,
    Array,
    Object,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self { text, at: 0 }
    }

    pub(crate) fn at(&self) -> usize {
        self.at
    }

    fn byte(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn since(&self, start: usize) -> &'a str {
        self.text.get(start..self.at).unwrap_or_default()
    }

    pub(crate) fn skip_space(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.byte() {
            self.at += 1;
        }
    }

    /// Takes `byte` if it comes next, after optional white space.
    pub(crate) fn take(&mut self, byte: u8) -> bool {
        self.skip_space();
        let found = self.byte() == Some(byte);
        self.at += usize::from(found);
        found
    }

    pub(crate) fn expect(&mut self, byte: u8) -> Result<(), Rule> {
        self.take(byte).then_some(()).ok_or(Rule::Syntax)
    }

    /// Nothing but white space is left.
    pub(crate) fn finish(&mut self) -> Result<(), Rule> {
        self.skip_space();
        self.byte().is_none().then_some(()).ok_or(Rule::Syntax)
    }

    pub(crate) fn kind(&mut self) -> Result<Kind, Rule> {
        self.skip_space();
        match self.byte() {
            Some(b'n') => Ok(Kind::Null),
            Some(b't' | b'f') => Ok(Kind::Boolean),
            Some(b'-' | b'0'..=b'9') => Ok(Kind::Number),
            Some(b'"') => Ok(Kind::String),
            Some(b'[') => Ok(Kind::Array),
            Some(b'{') => Ok(Kind::Object),
            _ => Err(Rule::Syntax),
        }
    }

    /// Reads `null`, `true` or `false`.
    pub(crate) fn word(&mut self) -> Result<&'a str, Rule> {
        let rest = self.text.get(self.at..).unwrap_or_default();
        let word = ["null", "true", "false"]
            .into_iter()
            .find(|word| rest.starts_with(word))
            .ok_or(Rule::Syntax)?;
        let start = self.at;
        self.at += word.len();
        Ok(self.since(start))
    }

    fn digits(&mut self) -> Result<(), Rule> {
        let start = self.at;
        while self.byte().is_some_and(|b| b.is_ascii_digit()) {
            self.at += 1;
        }
        (self.at > start).then_some(()).ok_or(Rule::Syntax)
    }

    pub(crate) fn number(&mut self) -> Result<&'a str, Rule> {
        let start = self.at;
        if self.byte() == Some(b'-') {
            self.at += 1;
        }
        if self.byte() == Some(b'0') {
            self.at += 1;
        } else {
            self.digits()?;
        }
        if self.byte() == Some(b'.') {
            self.at += 1;
            self.digits()?;
        }
        if let Some(b'e' | b'E') = self.byte() {
            self.at += 1;
            if let Some(b'+' | b'-') = self.byte() {
                self.at += 1;
            }
            self.digits()?;
        }
        Ok(self.since(start))
    }

    pub(crate) fn string(&mut self) -> Result<Str<'a>, Rule> {
        self.expect(b'"')?;
        let start = self.at;
        let mut escaped = false;
        loop {
            let byte = self.byte().ok_or(Rule::Syntax)?;
            match byte {
                b'"' => break,
                b'\\' => {
                    escaped = true;
                    self.escape()?;
                }
                0..=0x1F => return Err(Rule::Syntax),
                _ => self.at += 1,
            }
        }
        let content = self.since(start);
        self.at += 1;
        Ok(Str {
            raw: content,
            escaped,
        })
    }

    fn escape(&mut self) -> Result<(), Rule> {
        self.at += 1;
        let byte = self.byte().ok_or(Rule::Syntax)?;
        self.at += 1;
        match byte {
            b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => Ok(()),
            b'u' => match self.code_unit()? {
                0xDC00..=0xDFFF => Err(Rule::Syntax),
                0xD800..=0xDBFF => {
                    let pair = self.text.as_bytes().get(self.at..self.at + 2) == Some(b"\\u");
                    self.at += 2;
                    let low = pair && (0xDC00..=0xDFFF).contains(&self.code_unit()?);
                    low.then_some(()).ok_or(Rule::Syntax)
                }
                _ => Ok(()),
            },
            _ => Err(Rule::Syntax),
        }
    }

    fn code_unit(&mut self) -> Result<u32, Rule> {
        let digits = self.text.get(self.at..self.at + 4).ok_or(Rule::Syntax)?;
        let code = hex4(&mut digits.chars()).ok_or(Rule::Syntax)?;
        self.at += 4;
        Ok(code)
    }
}

/// Checks that no name is repeated. Sorts the names.
pub(crate) fn unique(names: &mut [Str<'_>]) -> Result<(), Rule> {
    names.sort_unstable_by(|a, b| a.compare(*b));
    let repeated = names
        .iter()
        .zip(names.iter().skip(1))
        .any(|(a, b)| a.compare(*b) == Ordering::Equal);
    (!repeated).then_some(()).ok_or(Rule::Duplicate)
}

/// A value of a document that belongs to the application, not to a request.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Node {
    Null,
    Boolean(bool),
    Number(String),
    String(String),
    Array(Vec<Node>),
    Object(Vec<(String, Node)>),
}

impl Node {
    pub(crate) fn parse(text: &str) -> Result<Self, Rule> {
        let mut reader = Reader::new(text);
        let node = Self::read(&mut reader, 0)?;
        reader.finish()?;
        Ok(node)
    }

    fn read(reader: &mut Reader<'_>, depth: usize) -> Result<Self, Rule> {
        if depth == MAX_DEPTH {
            return Err(Rule::Depth);
        }
        Ok(match reader.kind()? {
            Kind::Null | Kind::Boolean => match reader.word()? {
                "null" => Self::Null,
                word => Self::Boolean(word == "true"),
            },
            Kind::Number => Self::Number(reader.number()?.to_owned()),
            Kind::String => Self::String(reader.string()?.text().into_owned()),
            Kind::Array => {
                reader.expect(b'[')?;
                let mut items = Vec::new();
                if !reader.take(b']') {
                    loop {
                        items.push(Self::read(reader, depth + 1)?);
                        if !reader.take(b',') {
                            break;
                        }
                    }
                    reader.expect(b']')?;
                }
                Self::Array(items)
            }
            Kind::Object => {
                reader.expect(b'{')?;
                let mut names = Vec::new();
                let mut members = Vec::new();
                if !reader.take(b'}') {
                    loop {
                        let name = reader.string()?;
                        reader.expect(b':')?;
                        names.push(name);
                        members.push((name.text().into_owned(), Self::read(reader, depth + 1)?));
                        if !reader.take(b',') {
                            break;
                        }
                    }
                    reader.expect(b'}')?;
                }
                unique(&mut names)?;
                Self::Object(members)
            }
        })
    }

    pub(crate) fn members(&self) -> &[(String, Self)] {
        match self {
            Self::Object(members) => members,
            _ => &[],
        }
    }

    pub(crate) fn items(&self) -> &[Self] {
        match self {
            Self::Array(items) => items,
            _ => &[],
        }
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Self> {
        let member = self.members().iter().find(|(key, _)| key == name)?;
        Some(&member.1)
    }

    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn number(&self) -> Option<&str> {
        match self {
            Self::Number(number) => Some(number),
            _ => None,
        }
    }

    pub(crate) fn is_true(&self) -> bool {
        *self == Self::Boolean(true)
    }

    /// Follows a JSON pointer.
    pub(crate) fn pointer(&self, pointer: &str) -> Option<&Self> {
        pointer.split('/').skip(1).try_fold(self, |node, step| {
            let step = step.replace("~1", "/").replace("~0", "~");
            match node {
                Self::Array(items) => items.get(step.parse::<usize>().ok()?),
                _ => node.get(&step),
            }
        })
    }
}
