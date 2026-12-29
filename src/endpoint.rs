use crate::{
    Error, Jwt, Mismatch, Rule,
    json::Node,
    schema::{Compiler, Id, Schemas},
    text::{check_text, decode, percent_decode},
    walk::Walk,
};
use http::{HeaderMap, header, request::Parts};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Path,
    Query,
    Header,
}

#[derive(Debug, Clone)]
pub(crate) struct Parameter {
    pub(crate) place: Place,
    pub(crate) name: String,
    pub(crate) required: bool,
    pub(crate) schema: Id,
    pub(crate) list: List,
}

/// How several values are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum List {
    /// There is a single value.
    No,
    Repeated,
    Commas,
}

#[derive(Debug, Clone)]
pub(crate) struct Body {
    pub(crate) required: bool,
    pub(crate) json: Option<Id>,
    /// Media types that are not JSON, such as `text/plain` or `image/*`.
    pub(crate) others: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum Bearer {
    Opaque,
    Jwt(Box<Jwt>),
}

/// The mould of an endpoint: what its requests have to look like.
///
/// [`CounterCheck::from_openapi`](crate::CounterCheck::from_openapi) creates one for
/// each operation. Without an `OpenAPI` document, create them from JSON Schema:
///
/// ```
/// use counter_check::{Algorithm, CounterCheck, Endpoint, Jwt};
///
/// let endpoint = Endpoint::new()
///     .bearer(Jwt::new([Algorithm::EdDSA]))
///     .json(r#"{ "type": "object", "properties": { "amount": { "minimum": 1 } } }"#)?;
/// let checks = CounterCheck::new().endpoint("POST /payments", endpoint);
/// # Ok::<(), counter_check::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct Endpoint {
    pub(crate) schemas: Arc<Schemas>,
    pub(crate) parameters: Vec<Parameter>,
    pub(crate) body: Option<Body>,
    pub(crate) bearer: Option<Bearer>,
    pub(crate) path: String,
    pub(crate) gaps: Vec<String>,
}

impl Default for Endpoint {
    fn default() -> Self {
        Self::new()
    }
}

impl Endpoint {
    /// An endpoint that accepts everything.
    #[must_use]
    pub fn new() -> Self {
        Self {
            schemas: Arc::new(Schemas::empty()),
            parameters: Vec::new(),
            body: None,
            bearer: None,
            path: String::new(),
            gaps: Vec::new(),
        }
    }

    /// Requires a JSON body that matches a JSON Schema, given as text.
    ///
    /// # Errors
    ///
    /// If the schema is not JSON, or has references that cannot be followed.
    pub fn json(mut self, schema: &str) -> Result<Self, Error> {
        let node = Node::parse(schema).map_err(|_| Error::Json)?;
        let mut compiler = Compiler::new(&node, false);
        let id = compiler.schema(&node, "#")?;
        let (schemas, gaps) = compiler.finish()?;
        self.schemas = Arc::new(schemas);
        self.gaps = gaps;
        self.body = Some(Body {
            required: true,
            json: Some(id),
            others: Vec::new(),
        });
        Ok(self)
    }

    /// Requires an `Authorization` header with a bearer token.
    #[must_use]
    pub fn bearer(mut self, jwt: Jwt) -> Self {
        self.bearer = Some(Bearer::Jwt(Box::new(jwt)));
        self
    }

    /// Checks a request, whose body has been read completely.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with the request.
    pub fn check(&self, request: &Parts, body: &[u8]) -> Result<(), Mismatch> {
        self.check_head(request)?;
        if self.reads_body(&request.headers, body.is_empty())? {
            self.check_body(body)?;
        }
        Ok(())
    }

    pub(crate) fn check_head(&self, request: &Parts) -> Result<(), Mismatch> {
        if let Some(bearer) = &self.bearer {
            check_bearer(bearer, &request.headers)?;
        }
        for parameter in &self.parameters {
            match parameter.place {
                Place::Path => {
                    if let Some(value) = path_value(&self.path, request.uri.path(), &parameter.name)
                    {
                        let value = decode(value, false);
                        self.check_parameter(parameter, [value])?;
                    }
                }
                Place::Query => {
                    let query = request.uri.query().unwrap_or_default();
                    let values = query.split('&').filter_map(|pair| {
                        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                        (percent_decode(name, true) == parameter.name.as_str())
                            .then(|| decode(value, true))
                    });
                    self.check_parameter(parameter, values)?;
                }
                Place::Header => {
                    let values = request
                        .headers
                        .get_all(&parameter.name)
                        .iter()
                        .map(|value| {
                            let text = std::str::from_utf8(value.as_bytes());
                            text.map(|text| text.trim().into())
                                .map_err(|_| Rule::Syntax)
                        });
                    self.check_parameter(parameter, values)?;
                }
            }
        }
        Ok(())
    }

    fn check_parameter<'a>(
        &self,
        parameter: &Parameter,
        values: impl IntoIterator<Item = Result<std::borrow::Cow<'a, str>, Rule>>,
    ) -> Result<(), Mismatch> {
        let wrong = |rule| {
            let place = match parameter.place {
                Place::Path => "path",
                Place::Query => "query",
                Place::Header => "header",
            };
            Mismatch::new(format!("{place} {}", parameter.name), rule)
        };
        let items = self
            .schemas
            .get(parameter.schema)
            .map_or(parameter.schema, |s| s.items);
        let mut count = 0;
        for value in values {
            let value = value.map_err(wrong)?;
            count += 1;
            match parameter.list {
                List::No if count > 1 => return Err(wrong(Rule::Duplicate)),
                // Many servers read `?limit=` as if it were not there.
                List::No if value.is_empty() && !parameter.required => Ok(()),
                List::No => check_text(&self.schemas, parameter.schema, &value),
                List::Repeated => check_text(&self.schemas, items, &value),
                List::Commas => value
                    .split(',')
                    .filter(|part| !part.trim().is_empty())
                    .try_for_each(|part| check_text(&self.schemas, items, part.trim())),
            }
            .map_err(wrong)?;
        }
        if count == 0 && parameter.required {
            return Err(wrong(Rule::Missing));
        }
        Ok(())
    }

    /// Whether there is a JSON body to check, from its media type.
    pub(crate) fn reads_body(&self, headers: &HeaderMap, empty: bool) -> Result<bool, Mismatch> {
        let Some(body) = &self.body else {
            return Ok(false);
        };
        if empty {
            let missing = Mismatch::new("body", Rule::Missing);
            return if body.required {
                Err(missing)
            } else {
                Ok(false)
            };
        }
        let media = single(headers, &header::CONTENT_TYPE)?.map(|value| {
            let media = value.split(';').next().unwrap_or_default();
            media.trim().to_ascii_lowercase()
        });
        let is_json = |media: &String| media == "application/json" || media.ends_with("+json");
        match media {
            Some(media) if !is_json(&media) || body.json.is_none() => {
                let declared = body.others.iter().any(|range| in_range(range, &media));
                let wrong = Mismatch::new("header content-type", Rule::MediaType);
                if declared { Ok(false) } else { Err(wrong) }
            }
            _ => Ok(body.json.is_some()),
        }
    }

    pub(crate) fn check_body(&self, bytes: &[u8]) -> Result<(), Mismatch> {
        let Some(schema) = self.body.as_ref().and_then(|body| body.json) else {
            return Ok(());
        };
        Walk::check(&self.schemas, schema, bytes)
            .map_err(|fail| Mismatch::new(fail.place("body"), fail.rule))
    }
}

/// The value of a header that cannot be repeated.
fn single<'a>(
    headers: &'a HeaderMap,
    name: &header::HeaderName,
) -> Result<Option<&'a str>, Mismatch> {
    let wrong = |rule| Mismatch::new(format!("header {name}"), rule);
    let mut values = headers.get_all(name).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(wrong(Rule::Duplicate));
    }
    value.to_str().map(Some).map_err(|_| wrong(Rule::Syntax))
}

fn check_bearer(bearer: &Bearer, headers: &HeaderMap) -> Result<(), Mismatch> {
    let wrong = |rule| Mismatch::new("header authorization", rule);
    let value = single(headers, &header::AUTHORIZATION)?.ok_or(wrong(Rule::Missing))?;
    let (scheme, token) = value.trim().split_once(' ').ok_or(wrong(Rule::Syntax))?;
    let token = token.trim();
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return Err(wrong(Rule::Type));
    }
    match bearer {
        Bearer::Opaque => Ok(()),
        Bearer::Jwt(jwt) => jwt.check(token),
    }
}

fn in_range(range: &str, media: &str) -> bool {
    match range.strip_suffix('*') {
        Some("*/") => true,
        Some(start) => media.starts_with(start),
        None => range == media,
    }
}

/// Finds the text of a parameter such as `{id}` in a path.
///
/// Routers that are nested can remove the start of the path, so both are aligned at the
/// end. If something else differs, it is not known what the application has done with
/// the path, and there is nothing to compare.
fn path_value<'a>(template: &str, path: &'a str, name: &str) -> Option<&'a str> {
    let mut value = None;
    let mut segments = path.rsplit('/');
    for part in template.rsplit('/') {
        let Some(segment) = segments.next() else {
            break;
        };
        match part
            .strip_prefix('{')
            .and_then(|part| part.strip_suffix('}'))
        {
            Some(parameter) if parameter == name => value = Some(segment),
            Some(_) => {}
            None if part == segment || part.is_empty() || segment.is_empty() => {}
            None => return None,
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_of_the_path() {
        let find = |path| path_value("/api/users/{id}/posts/{post}", path, "id");
        assert_eq!(find("/api/users/7/posts/9"), Some("7"));
        assert_eq!(find("/users/7/posts/9"), Some("7"));
        assert_eq!(find("/other/7/likes/9"), None);
        assert_eq!(find("/"), None);
    }

    #[test]
    fn media_types() {
        assert!(in_range("*/*", "text/plain"));
        assert!(in_range("text/*", "text/plain"));
        assert!(!in_range("text/*", "image/png"));
        assert!(in_range("image/png", "image/png"));
    }
}
