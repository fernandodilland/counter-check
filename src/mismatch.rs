use std::fmt;

/// The rule that a request breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Rule {
    /// The text is not well formed.
    Syntax,
    /// Values are nested in too many levels.
    Depth,
    /// Something that can appear only once is repeated.
    Duplicate,
    /// Something required is not there.
    Missing,
    /// There is something that the schema does not allow.
    Unexpected,
    /// The value is of another type.
    Type,
    /// The value is not one of the possible ones.
    Value,
    /// The number is too small, too large or not a multiple.
    Range,
    /// There are too few or too many characters or elements.
    Length,
    /// The text does not match the pattern.
    Pattern,
    /// The text does not have the format, such as `date-time`.
    Format,
    /// None of the alternatives of the schema matches.
    Alternatives,
    /// The body is of another media type.
    MediaType,
    /// The body is larger than what this layer reads.
    TooLarge,
    /// Checking the value takes too much work.
    TooComplex,
    /// The algorithm of the token is not allowed.
    Algorithm,
    /// The signature of the token cannot be of its algorithm, or is not correct.
    Signature,
    /// The token has expired.
    Expired,
    /// The token is not valid yet.
    NotYetValid,
}

impl Rule {
    fn describe(self) -> &'static str {
        match self {
            Self::Syntax => "is not well formed",
            Self::Depth => "is nested too deeply",
            Self::Duplicate => "is repeated",
            Self::Missing => "is missing",
            Self::Unexpected => "is not expected",
            Self::Type => "has another type",
            Self::Value => "is not an allowed value",
            Self::Range => "is out of range",
            Self::Length => "has a wrong length",
            Self::Pattern => "does not match the pattern",
            Self::Format => "does not have the format",
            Self::Alternatives => "matches none of the alternatives",
            Self::MediaType => "has another media type",
            Self::TooLarge => "is too large",
            Self::TooComplex => "is too complex",
            Self::Algorithm => "has an algorithm that is not allowed",
            Self::Signature => "has an impossible or incorrect signature",
            Self::Expired => "has expired",
            Self::NotYetValid => "is not valid yet",
        }
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.describe())
    }
}

/// What is wrong with a request, and where.
///
/// It never contains anything that the client has sent, so it can be logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    place: String,
    rule: Rule,
}

impl Mismatch {
    pub(crate) fn new(place: impl Into<String>, rule: Rule) -> Self {
        let place = place.into();
        Self { place, rule }
    }

    /// For example `body/items/0/price`, `query limit` or `token exp`.
    ///
    /// Names that the schema does not know are written as `*`.
    #[must_use]
    pub fn place(&self) -> &str {
        &self.place
    }

    /// The rule that is broken.
    #[must_use]
    pub fn rule(&self) -> Rule {
        self.rule
    }
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.place, self.rule)
    }
}

impl std::error::Error for Mismatch {}
