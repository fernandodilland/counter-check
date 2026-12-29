//! Formats, by their shape and without parsing them into another type.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Uuid,
    Date,
    DateTime,
    Email,
    Ipv4,
    Ipv6,
}

/// The limits of the integers of a format, such as `int32`.
pub(crate) fn integers(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "int8" => ("-128", "127"),
        "int16" => ("-32768", "32767"),
        "int32" => ("-2147483648", "2147483647"),
        "int64" => ("-9223372036854775808", "9223372036854775807"),
        "uint8" => ("0", "255"),
        "uint16" => ("0", "65535"),
        "uint32" => ("0", "4294967295"),
        "uint64" | "uint" => ("0", "18446744073709551615"),
        _ => return None,
    })
}

impl Format {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "uuid" => Self::Uuid,
            "date" => Self::Date,
            "date-time" => Self::DateTime,
            "email" => Self::Email,
            "ipv4" => Self::Ipv4,
            "ipv6" => Self::Ipv6,
            _ => return None,
        })
    }

    pub(crate) fn allows_text(self, text: &str) -> bool {
        match self {
            Self::Uuid => is_uuid(text),
            Self::Date => is_date(text.as_bytes()),
            Self::DateTime => is_date_time(text.as_bytes()),
            Self::Email => is_email(text),
            Self::Ipv4 => {
                let part =
                    |p: &str| p.len() <= 3 && p.parse::<u8>().is_ok_and(|n| n.to_string() == p);
                text.split('.').count() == 4 && text.split('.').all(part)
            }
            Self::Ipv6 => {
                let allowed = |b: u8| b.is_ascii_hexdigit() || b == b':' || b == b'.';
                (2..=45).contains(&text.len())
                    && text.bytes().all(allowed)
                    && (2..=7).contains(&text.bytes().filter(|b| *b == b':').count())
            }
        }
    }
}

/// With hyphens, or in the other ways that the `uuid` crate also reads.
fn is_uuid(text: &str) -> bool {
    let braced = text.strip_prefix('{').and_then(|t| t.strip_suffix('}'));
    let text = braced.or(text.strip_prefix("urn:uuid:")).unwrap_or(text);
    let hyphens = [8, 13, 18, 23];
    match text.len() {
        32 => text.bytes().all(|b| b.is_ascii_hexdigit()),
        36 => text.bytes().enumerate().all(|(i, b)| {
            if hyphens.contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        }),
        _ => false,
    }
}

fn two(text: &[u8]) -> Option<u8> {
    match text {
        [a @ b'0'..=b'9', b @ b'0'..=b'9'] => Some((a - b'0') * 10 + b - b'0'),
        _ => None,
    }
}

fn is_date(text: &[u8]) -> bool {
    let [century @ .., b'-', m1, m2, b'-', d1, d2] = text else {
        return false;
    };
    let (Some((c, y)), Some(month), Some(day)) = (
        century.split_at_checked(2),
        two(&[*m1, *m2]),
        two(&[*d1, *d2]),
    ) else {
        return false;
    };
    let (Some(c), Some(y)) = (two(c), two(y)) else {
        return false;
    };
    let leap = if y == 0 { c % 4 == 0 } else { y % 4 == 0 };
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return false,
    };
    (1..=days).contains(&day)
}

/// RFC 3339, and the offsets without a colon that some parsers accept.
fn is_date_time(text: &[u8]) -> bool {
    let Some((date, rest)) = text.split_at_checked(10) else {
        return false;
    };
    let [
        b'T' | b't' | b' ',
        h1,
        h2,
        b':',
        m1,
        m2,
        b':',
        s1,
        s2,
        rest @ ..,
    ] = rest
    else {
        return false;
    };
    let below = |a: &u8, b: &u8, limit| two(&[*a, *b]).is_some_and(|n| n < limit);
    let offset = match rest {
        [b'.', fraction @ ..] => {
            let digits = fraction.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits == 0 {
                return false;
            }
            fraction.get(digits..).unwrap_or_default()
        }
        rest => rest,
    };
    let offset = match offset {
        [b'Z' | b'z'] => true,
        [b'+' | b'-', a, b, b':', c, d] | [b'+' | b'-', a, b, c, d] => {
            below(a, b, 24) && below(c, d, 60)
        }
        _ => false,
    };
    // A minute can have 61 seconds.
    is_date(date) && below(h1, h2, 24) && below(m1, m2, 60) && below(s1, s2, 61) && offset
}

/// Only what no valid address lacks. Nobody can check the rest without sending a message.
fn is_email(text: &str) -> bool {
    let Some((user, domain)) = text.rsplit_once('@') else {
        return false;
    };
    let odd = |c: char| c.is_control() || c.is_whitespace();
    let quoted = user.starts_with('"') && user.ends_with('"') && user.len() > 2;
    !user.is_empty()
        && (quoted || !user.contains(odd))
        && !user.contains(['\r', '\n', '\0'])
        && !domain.contains(|c| odd(c) || "<>()\",;\\".contains(c))
        && !domain.split('.').any(str::is_empty)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, good: &[&str], bad: &[&str]) {
        let format = Format::from_name(name).unwrap();
        for text in good {
            assert!(format.allows_text(text), "{name} {text:?}");
        }
        for text in bad {
            assert!(!format.allows_text(text), "{name} {text:?}");
        }
    }

    #[test]
    fn dates() {
        check(
            "date",
            &["2024-02-29", "2000-02-29", "2026-12-31"],
            &[
                "2023-02-29",
                "1900-02-29",
                "2026-13-01",
                "2026-04-31",
                "2026-1-1",
                "26-01-01",
                "",
                "²026-01-01",
            ],
        );
        check(
            "date-time",
            &[
                "2026-12-29T18:00:00Z",
                "2026-12-29t18:00:60.123+05:30",
                "2026-12-29 18:00:00-0600",
            ],
            &[
                "2026-12-29",
                "2026-12-29T24:00:00Z",
                "2026-12-29T18:00:00",
                "2026-12-29T18:00:00.Z",
                "2026-02-30T18:00:00Z",
            ],
        );
    }

    #[test]
    fn identifiers_and_addresses() {
        check(
            "uuid",
            &[
                "67e55044-10b1-426f-9247-bb680e5fe0c8",
                "67E5504410B1426F9247BB680E5FE0C8",
            ],
            &[
                "67e55044-10b1-426f-9247-bb680e5fe0c",
                "67e5504410b1-426f-9247-bb68-0e5fe0c8",
                "' or 1=1 --",
            ],
        );
        check(
            "email",
            &[
                "ana@example.com",
                "\"a b\"@example.com",
                "josé@ejemplo.mx",
                "a@localhost",
            ],
            &[
                "ana",
                "@example.com",
                "ana@",
                "a b@example.com",
                "a@b.com\r\nBcc: c@d.com",
                "a@b..c",
                "a@b>c",
            ],
        );
        check(
            "ipv4",
            &["127.0.0.1", "255.255.255.255"],
            &["127.1", "256.0.0.1", "0177.0.0.1", "1.2.3.4.5", "+1.2.3.4"],
        );
        check(
            "ipv6",
            &["::1", "2001:db8::1", "::ffff:1.2.3.4"],
            &["1.2.3.4", "::1%eth0", "x::1"],
        );
    }
}
