use std::fmt;

/// A problem while preparing the checks, before any request.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The document or the schema is not JSON, or repeats a name.
    Json,
    /// The document or the schema has something unexpected.
    Document(String),
    /// A reference leads nowhere, or to another document.
    Reference(String),
    /// A schema needs itself to check the same value, so it would never end.
    Recursive,
    /// There is no such endpoint. Names look like `GET /users/{id}`.
    Endpoint(String),
    /// No endpoint requires a bearer token, so there is nothing to check with a
    /// [`Jwt`](crate::Jwt). The document has to declare its `security`.
    NoBearer,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json => f.write_str("not a valid JSON document"),
            Self::Document(problem) => f.write_str(problem),
            Self::Reference(reference) => write!(f, "cannot follow the reference {reference}"),
            Self::Recursive => f.write_str("a schema or reference depends on itself"),
            Self::Endpoint(name) => write!(f, "there is no endpoint {name}"),
            Self::NoBearer => f.write_str("no endpoint requires a bearer token"),
        }
    }
}

impl std::error::Error for Error {}
