//! Values that arrive as text, in the path, the query and the headers.
use crate::{
    Rule,
    decimal::Decimal,
    schema::{BOOLEAN, INTEGER, Id, Literal, NUMBER, STRING, Schema, Schemas},
    walk::{check_number, one_of},
};
use std::borrow::Cow;

pub(crate) fn check_text(schemas: &Schemas, id: Id, text: &str) -> Result<(), Rule> {
    let Some(schema) = schemas.get(id) else {
        return Ok(());
    };
    for id in &schema.all {
        check_text(schemas, *id, text)?;
    }
    for group in &schema.any {
        if !group
            .iter()
            .any(|id| check_text(schemas, *id, text).is_ok())
        {
            return Err(Rule::Alternatives);
        }
    }
    let allows = |bits| schema.types & bits != 0;
    let mut result = Err(Rule::Type);
    if allows(NUMBER | INTEGER)
        && let Some(number) = Decimal::parse(text)
    {
        result = check_number(schema, number);
    }
    if result.is_err() && allows(BOOLEAN) && matches!(text, "true" | "false") {
        let value = text == "true";
        result = one_of(
            schema,
            |literal| matches!(literal, Literal::Boolean(b) if *b == value),
        );
    }
    if result.is_err() && allows(STRING) {
        result = one_of(
            schema,
            |literal| matches!(literal, Literal::String(s) if s == text),
        )
        .and_then(|()| check_string(schema, || text.chars().count(), || Cow::Borrowed(text)));
    }
    result
}

pub(crate) fn check_string<'a>(
    schema: &Schema,
    length: impl Fn() -> usize,
    text: impl Fn() -> Cow<'a, str>,
) -> Result<(), Rule> {
    let (min, max) = schema.length;
    if (min, max) != (0, usize::MAX) {
        let count = length();
        if count < min || count > max {
            return Err(Rule::Length);
        }
    }
    if schema
        .format
        .is_some_and(|format| !format.allows_text(&text()))
    {
        return Err(Rule::Format);
    }
    if schema
        .pattern
        .as_ref()
        .is_some_and(|pattern| !pattern.matches(&text()))
    {
        return Err(Rule::Pattern);
    }
    Ok(())
}

/// Decodes `%41` and, in a query, `+`. The result is checked to be UTF-8 by the caller:
/// what is not becomes U+FFFD, which `is_text` looks for.
pub(crate) fn percent_decode(text: &str, query: bool) -> Cow<'_, str> {
    if !text.contains(['%', '+']) {
        return Cow::Borrowed(text);
    }
    match percent_decode_bytes(text, query) {
        Ok(text) => Cow::Owned(text),
        Err(bytes) => Cow::Owned(String::from_utf8_lossy(&bytes).into_owned()),
    }
}

fn percent_decode_bytes(text: &str, query: bool) -> Result<String, Vec<u8>> {
    let hex = |byte: Option<u8>| {
        char::from(byte?)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    };
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'+' if query => b' ',
            b'%' => {
                let mut ahead = rest.clone();
                match (hex(ahead.next()), hex(ahead.next())) {
                    (Some(high), Some(low)) => {
                        rest = ahead;
                        high * 16 + low
                    }
                    _ => byte,
                }
            }
            _ => byte,
        });
    }
    String::from_utf8(bytes).map_err(std::string::FromUtf8Error::into_bytes)
}

/// Decodes a value that has to be UTF-8.
pub(crate) fn decode(text: &str, query: bool) -> Result<Cow<'_, str>, Rule> {
    if text.contains(['%', '+']) {
        percent_decode_bytes(text, query)
            .map(Cow::Owned)
            .map_err(|_| Rule::Syntax)
    } else {
        Ok(Cow::Borrowed(text))
    }
}
