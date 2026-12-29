//! Creates the moulds of the endpoints of an `OpenAPI` document.
use crate::{
    Endpoint, Error,
    endpoint::{Bearer, Body, List, Parameter, Place},
    json::Node,
    schema::{ANYTHING, Compiler},
};
use std::{collections::BTreeMap, sync::Arc};

const METHODS: [&str; 8] = [
    "get", "post", "put", "patch", "delete", "head", "options", "trace",
];

type Endpoints = BTreeMap<String, Endpoint>;

pub(crate) fn read(text: &str) -> Result<(Endpoints, Vec<String>), Error> {
    let document = Node::parse(text).map_err(|_| Error::Json)?;
    let version = document
        .get("openapi")
        .and_then(Node::text)
        .unwrap_or_default();
    if !version.starts_with("3.") {
        return Err(Error::Document("only OpenAPI 3 is supported".to_owned()));
    }
    let mut compiler = Compiler::new(&document, version.starts_with("3.0"));
    let mut endpoints = Endpoints::new();
    for (path, item) in document.get("paths").map(Node::members).unwrap_or_default() {
        let item = compiler.resolve(item)?;
        for method in METHODS {
            if let Some(operation) = item.get(method) {
                let name = format!("{} {path}", method.to_uppercase());
                let endpoint = endpoint(&mut compiler, &document, item, operation, &name, path)?;
                endpoints.insert(name, endpoint);
            }
        }
    }
    let (schemas, gaps) = compiler.finish()?;
    let schemas = Arc::new(schemas);
    for endpoint in endpoints.values_mut() {
        endpoint.schemas = Arc::clone(&schemas);
    }
    Ok((endpoints, gaps))
}

fn endpoint<'a>(
    compiler: &mut Compiler<'a>,
    document: &'a Node,
    item: &'a Node,
    operation: &'a Node,
    name: &str,
    path: &str,
) -> Result<Endpoint, Error> {
    let mut endpoint = Endpoint::new();
    path.clone_into(&mut endpoint.path);
    // Those of the operation replace those of the path.
    for owner in [operation, item] {
        for node in owner.get("parameters").map(Node::items).unwrap_or_default() {
            let node = compiler.resolve(node)?;
            if let Some(new) = parameter(compiler, node, name)? {
                let same = |p: &Parameter| p.place == new.place && p.name == new.name;
                if !endpoint.parameters.iter().any(same) {
                    endpoint.parameters.push(new);
                }
            }
        }
    }
    let whole = |part: &str| part.starts_with('{') && part.ends_with('}');
    if path
        .split('/')
        .any(|part| part.contains('{') && !whole(part))
    {
        compiler.gap(name, "a path with parts of a segment is not checked");
    }
    if let Some(node) = operation.get("requestBody") {
        let node = compiler.resolve(node)?;
        endpoint.body = Some(body(compiler, node, name)?);
    }
    let security = operation
        .get("security")
        .or_else(|| document.get("security"));
    if let Some(security) = security {
        secure(compiler, document, security, name, &mut endpoint)?;
    }
    Ok(endpoint)
}

fn parameter<'a>(
    compiler: &mut Compiler<'a>,
    node: &'a Node,
    owner: &str,
) -> Result<Option<Parameter>, Error> {
    let text = |name| node.get(name).and_then(Node::text);
    let name = text("name").unwrap_or_default();
    let at = format!("{owner} {} {name}", text("in").unwrap_or_default());
    let place = match text("in") {
        Some("path") => Place::Path,
        Some("query") => Place::Query,
        // The document cannot describe these three as parameters.
        Some("header")
            if ["accept", "content-type", "authorization"]
                .iter()
                .any(|other| name.eq_ignore_ascii_case(other)) =>
        {
            return Ok(None);
        }
        Some("header") => Place::Header,
        _ => {
            compiler.gap(&at, "is not checked");
            return Ok(None);
        }
    };
    let mut schema = ANYTHING;
    if let Some(node) = node.get("schema") {
        schema = compiler.schema(node, &at)?;
    } else {
        compiler.gap(&at, "only its presence is checked");
    }
    let resolved = node
        .get("schema")
        .map(|s| compiler.resolve(s))
        .transpose()?;
    let mut kinds = Vec::new();
    if let Some(schema) = resolved {
        kinds_of(compiler, schema, 0, &mut kinds)?;
    }
    kinds.retain(|kind| *kind != "null");
    let declared = resolved.is_some_and(|schema| schema.get("type").is_some());
    let list_only = declared && kinds.iter().all(|kind| *kind == "array");
    if kinds.contains(&"object") || kinds.contains(&"array") && !list_only {
        compiler.gap(&at, "objects and mixed values are not checked");
        return Ok(None);
    }
    let mut list = List::No;
    if kinds.contains(&"array") {
        let explode = node.get("explode").is_none_or(Node::is_true);
        list = match (place, text("style")) {
            (Place::Query, None | Some("form")) if explode => List::Repeated,
            (Place::Query, None | Some("form")) | (_, None | Some("simple")) => List::Commas,
            _ => {
                compiler.gap(&at, "the style of the list is not checked");
                return Ok(None);
            }
        };
        if resolved.is_some_and(|s| s.get("minItems").is_some() || s.get("maxItems").is_some()) {
            compiler.gap(&at, "the number of values is not checked");
        }
    }
    let required = node.get("required").is_some_and(Node::is_true);
    let name = name.to_owned();
    Ok(Some(Parameter {
        place,
        name,
        required,
        schema,
        list,
    }))
}

/// The types that a schema mentions, also in its alternatives.
fn kinds_of<'a>(
    compiler: &Compiler<'a>,
    schema: &'a Node,
    depth: usize,
    kinds: &mut Vec<&'a str>,
) -> Result<(), Error> {
    let schema = compiler.resolve(schema)?;
    let kind = schema.get("type");
    let several = kind.map(Node::items).unwrap_or_default();
    kinds.extend(kind.into_iter().chain(several).filter_map(Node::text));
    for keyword in ["allOf", "anyOf", "oneOf"] {
        for part in schema.get(keyword).map(Node::items).unwrap_or_default() {
            if depth < 8 {
                kinds_of(compiler, part, depth + 1, kinds)?;
            }
        }
    }
    Ok(())
}

fn body<'a>(compiler: &mut Compiler<'a>, node: &'a Node, owner: &str) -> Result<Body, Error> {
    let required = node.get("required").is_some_and(Node::is_true);
    let mut body = Body {
        required,
        json: None,
        others: Vec::new(),
    };
    for (range, content) in node.get("content").map(Node::members).unwrap_or_default() {
        let range = range
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let at = format!("{owner} body {range}");
        if range == "application/json" || range.ends_with("+json") {
            let schema = content.get("schema");
            let id = schema.map_or(Ok(ANYTHING), |schema| compiler.schema(schema, &at))?;
            if body.json.is_some() {
                compiler.gap(&at, "only one JSON schema is checked");
            } else {
                body.json = Some(id);
            }
        } else {
            compiler.gap(&at, "only the media type is checked");
            body.others.push(range);
        }
    }
    Ok(body)
}

/// Requires a bearer token if there is no way around it.
fn secure<'a>(
    compiler: &mut Compiler<'a>,
    document: &'a Node,
    security: &'a Node,
    owner: &str,
    endpoint: &mut Endpoint,
) -> Result<(), Error> {
    let mut bearers = Vec::new();
    let alternatives = security.items();
    for alternative in alternatives {
        for (name, _) in alternative.members() {
            let scheme = document.pointer("/components/securitySchemes");
            let scheme = scheme.and_then(|schemes| schemes.get(name));
            let scheme = scheme.ok_or_else(|| Error::Reference(name.clone()))?;
            let scheme = compiler.resolve(scheme)?;
            let is = |key: &str, value: &str| {
                scheme
                    .get(key)
                    .and_then(Node::text)
                    .is_some_and(|t| t.eq_ignore_ascii_case(value))
            };
            if is("type", "http") && is("scheme", "bearer") {
                bearers.push(if is("bearerFormat", "jwt") {
                    Bearer::Jwt(Box::default())
                } else {
                    Bearer::Opaque
                });
            } else {
                compiler.gap(&format!("{owner} security {name}"), "is not checked");
            }
        }
    }
    if bearers.is_empty() {
        return Ok(());
    }
    let mandatory = alternatives.iter().all(|alternative| {
        alternative.members().iter().any(|(name, _)| {
            let scheme = document
                .pointer("/components/securitySchemes")
                .and_then(|s| s.get(name));
            let scheme = scheme.and_then(|scheme| compiler.resolve(scheme).ok());
            let text = |key| scheme.and_then(|s| s.get(key)).and_then(Node::text);
            text("scheme").is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer"))
        })
    });
    let all_jwt = bearers
        .iter()
        .all(|bearer| matches!(bearer, Bearer::Jwt(_)));
    if !mandatory {
        compiler.gap(
            &format!("{owner} security"),
            "an optional token is not checked",
        );
    } else if all_jwt {
        endpoint.bearer = Some(Bearer::Jwt(Box::default()));
    } else {
        endpoint.bearer = Some(Bearer::Opaque);
    }
    Ok(())
}
