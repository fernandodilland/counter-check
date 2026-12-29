//! JSON Schema, prepared before the first request.
use crate::{
    Error,
    decimal::{Decimal, Number},
    format::{self, Format},
    json::Node,
};
use regex_lite::Regex;
use std::{cmp::Ordering, collections::HashMap};

pub(crate) const NULL: u8 = 1;
pub(crate) const BOOLEAN: u8 = 1 << 1;
pub(crate) const INTEGER: u8 = 1 << 2;
pub(crate) const NUMBER: u8 = 1 << 3;
pub(crate) const STRING: u8 = 1 << 4;
pub(crate) const ARRAY: u8 = 1 << 5;
pub(crate) const OBJECT: u8 = 1 << 6;

/// The position of a schema in [`Schemas`].
pub(crate) type Id = usize;

/// The schema that accepts everything.
pub(crate) const ANYTHING: Id = 0;

#[derive(Debug, Clone)]
pub(crate) enum Additional {
    Allowed(Id),
    Forbidden,
}

#[derive(Debug, Clone)]
pub(crate) struct Property {
    pub(crate) name: String,
    pub(crate) schema: Id,
    pub(crate) required: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum Literal {
    Null,
    Boolean(bool),
    Number(Number),
    String(String),
}

impl Literal {
    pub(crate) fn is_number(&self, value: Decimal<'_>) -> bool {
        matches!(self, Self::Number(n) if n.view().compare(value) == Ordering::Equal)
    }
}

/// One side of a range of numbers.
#[derive(Debug, Clone)]
pub(crate) struct Limit {
    number: Number,
    side: Ordering,
    exclusive: bool,
}

impl Limit {
    pub(crate) fn allows(&self, value: Decimal<'_>) -> bool {
        match value.compare(self.number.view()) {
            Ordering::Equal => !self.exclusive,
            side => side != self.side,
        }
    }
}

/// A pattern, run by an engine that shares no code with the `regex` crate.
#[derive(Debug, Clone)]
pub(crate) struct Pattern(Regex);

impl Pattern {
    pub(crate) fn matches(&self, text: &str) -> bool {
        if self.0.is_match(text) {
            return true;
        }
        // Here `\w` and `\d` are ASCII, as JSON Schema says, but in `regex` they include
        // every alphabet. A name such as José must not become a false alarm.
        let pattern = self.0.as_str();
        if text.is_ascii()
            || !["\\w", "\\d", "\\s", "\\b"]
                .iter()
                .any(|c| pattern.contains(c))
        {
            return false;
        }
        // Part of `\w` but not of `[a-z]`, so that é does not pass as one of its letters.
        let letter = if pattern.contains('_') { 'a' } else { '_' };
        let equivalent = |c: char| match c {
            c if c.is_ascii() => c,
            c if c.is_alphabetic() => letter,
            c if c.is_numeric() => '0',
            c if c.is_whitespace() => ' ',
            c => c,
        };
        self.0
            .is_match(&text.chars().map(equivalent).collect::<String>())
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Schema {
    /// The types that are allowed, as bits.
    pub(crate) types: u8,
    pub(crate) nullable: bool,
    pub(crate) values: Option<Vec<Literal>>,
    pub(crate) limits: Vec<Limit>,
    pub(crate) multiple_of: Option<u64>,
    pub(crate) length: (usize, usize),
    pub(crate) pattern: Option<Pattern>,
    pub(crate) format: Option<Format>,
    pub(crate) items: Id,
    pub(crate) first_items: Vec<Id>,
    pub(crate) item_count: (usize, usize),
    pub(crate) properties: Vec<Property>,
    pub(crate) additional: Additional,
    pub(crate) all: Vec<Id>,
    pub(crate) any: Vec<Vec<Id>>,
    /// There is nothing else to check after `all` and `any`.
    pub(crate) only_others: bool,
}

impl Default for Schema {
    fn default() -> Self {
        Self {
            types: u8::MAX,
            nullable: false,
            values: None,
            limits: Vec::new(),
            multiple_of: None,
            length: (0, usize::MAX),
            pattern: None,
            format: None,
            items: ANYTHING,
            first_items: Vec::new(),
            item_count: (0, usize::MAX),
            properties: Vec::new(),
            additional: Additional::Allowed(ANYTHING),
            all: Vec::new(),
            any: Vec::new(),
            only_others: false,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Schemas(Vec<Schema>);

impl Schemas {
    pub(crate) fn empty() -> Self {
        Self(vec![Schema::default()])
    }

    pub(crate) fn get(&self, id: Id) -> Option<&Schema> {
        self.0.get(id)
    }
}

/// Turns the schemas of a document into [`Schemas`].
pub(crate) struct Compiler<'a> {
    document: &'a Node,
    /// `OpenAPI` 3.0, whose schemas are slightly different.
    old: bool,
    schemas: Vec<Schema>,
    references: HashMap<String, Id>,
    /// What this crate does not know how to check.
    gaps: Vec<String>,
}

/// Keywords that never make a value invalid, or that are read together with others.
const HARMLESS: &[&str] = &[
    "$anchor",
    "$comment",
    "$defs",
    "$id",
    "$schema",
    "contentEncoding",
    "contentMediaType",
    "contentSchema",
    "default",
    "definitions",
    "deprecated",
    "description",
    "discriminator",
    "example",
    "examples",
    "externalDocs",
    "nullable",
    "readOnly",
    "required",
    "title",
    "writeOnly",
    "xml",
];

impl<'a> Compiler<'a> {
    pub(crate) fn new(document: &'a Node, old: bool) -> Self {
        Self {
            document,
            old,
            schemas: vec![Schema::default()],
            references: HashMap::new(),
            gaps: Vec::new(),
        }
    }

    pub(crate) fn gap(&mut self, place: &str, what: &str) {
        self.gaps.push(format!("{place}: {what}"));
    }

    pub(crate) fn finish(mut self) -> Result<(Schemas, Vec<String>), Error> {
        self.reject_loops()?;
        self.gaps.sort_unstable();
        self.gaps.dedup();
        Ok((Schemas(self.schemas), self.gaps))
    }

    /// Follows references that are not of schemas, such as those of parameters.
    pub(crate) fn resolve(&self, mut node: &'a Node) -> Result<&'a Node, Error> {
        for _ in 0..32 {
            let Some(reference) = node.get("$ref").and_then(Node::text) else {
                return Ok(node);
            };
            node = self.target(reference)?;
        }
        Err(Error::Recursive)
    }

    fn target(&self, reference: &str) -> Result<&'a Node, Error> {
        let pointer = reference.strip_prefix('#');
        pointer
            .map(|pointer| crate::text::percent_decode(pointer, false).into_owned())
            .and_then(|pointer| self.document.pointer(&pointer))
            .ok_or_else(|| Error::Reference(reference.to_owned()))
    }

    pub(crate) fn schema(&mut self, node: &'a Node, place: &str) -> Result<Id, Error> {
        if *node == Node::Boolean(true) {
            return Ok(ANYTHING);
        }
        if let Some(reference) = node.get("$ref").and_then(Node::text) {
            let harmless = |(name, _): &(String, Node)| {
                name == "$ref" || name.starts_with("x-") || HARMLESS.contains(&name.as_str())
            };
            if self.old || node.members().iter().all(harmless) && node.get("required").is_none() {
                return self.reference(reference);
            }
        }
        let schema = self.compile(node, place)?;
        Ok(self.push(schema))
    }

    fn push(&mut self, schema: Schema) -> Id {
        self.schemas.push(schema);
        self.schemas.len() - 1
    }

    fn reference(&mut self, reference: &str) -> Result<Id, Error> {
        if let Some(id) = self.references.get(reference) {
            return Ok(*id);
        }
        let node = self.target(reference)?;
        // The place is taken first, because a schema can contain itself.
        let id = self.push(Schema::default());
        self.references.insert(reference.to_owned(), id);
        let compiled = if node.get("$ref").is_some() || *node == Node::Boolean(true) {
            Schema {
                all: vec![self.schema(node, reference)?],
                only_others: true,
                ..Schema::default()
            }
        } else {
            self.compile(node, reference)?
        };
        if let Some(schema) = self.schemas.get_mut(id) {
            *schema = compiled;
        }
        Ok(id)
    }

    #[allow(clippy::too_many_lines)] // one line or two for each keyword
    fn compile(&mut self, node: &'a Node, place: &str) -> Result<Schema, Error> {
        let mut schema = Schema::default();
        if *node == Node::Boolean(false) {
            schema.types = 0;
            return Ok(schema);
        }
        let Node::Object(members) = node else {
            return Err(Error::Document(format!("{place} is not a schema")));
        };
        schema.nullable = self.old && node.get("nullable").is_some_and(Node::is_true);
        let mut others_only = true;
        for (keyword, value) in members {
            let at = |name: &str| format!("{place}/{name}");
            let known = match keyword.as_str() {
                "$ref" => {
                    let id = self.reference(value.text().unwrap_or_default())?;
                    schema.all.push(id);
                    continue;
                }
                "allOf" => {
                    for (i, part) in value.items().iter().enumerate() {
                        let id = self.schema(part, &at(&format!("allOf/{i}")))?;
                        schema.all.push(id);
                    }
                    continue;
                }
                "anyOf" | "oneOf" => {
                    let mut group = Vec::new();
                    for (i, part) in value.items().iter().enumerate() {
                        group.push(self.schema(part, &at(&format!("{keyword}/{i}")))?);
                    }
                    schema.any.push(group);
                    continue;
                }
                name if name.starts_with("x-") || HARMLESS.contains(&name) => continue,
                "type" => types(value).map(|types| schema.types = types).is_some(),
                "const" => literals(std::slice::from_ref(value))
                    .map(|values| schema.values = Some(values))
                    .is_some(),
                "enum" => literals(value.items())
                    .map(|values| schema.values = Some(values))
                    .is_some(),
                "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" => {
                    self.limit(node, keyword, value, &mut schema)
                }
                "multipleOf" => {
                    schema.multiple_of = value
                        .number()
                        .and_then(|n| n.parse().ok())
                        .filter(|n| *n > 0);
                    schema.multiple_of.is_some()
                }
                "minLength" => count(value).map(|n| schema.length.0 = n).is_some(),
                "maxLength" => count(value).map(|n| schema.length.1 = n).is_some(),
                "minItems" => count(value).map(|n| schema.item_count.0 = n).is_some(),
                "maxItems" => count(value).map(|n| schema.item_count.1 = n).is_some(),
                "pattern" => {
                    schema.pattern = value.text().and_then(|p| Regex::new(p).ok()).map(Pattern);
                    schema.pattern.is_some()
                }
                "format" => {
                    let name = value.text().unwrap_or_default();
                    schema.format = Format::from_name(name);
                    let integers = format::integers(name);
                    if let Some((low, high)) = integers {
                        let limits = [(low, Ordering::Less), (high, Ordering::Greater)];
                        schema
                            .limits
                            .extend(limits.into_iter().filter_map(|(number, side)| {
                                Some(Limit {
                                    number: Number::parse(number)?,
                                    side,
                                    exclusive: false,
                                })
                            }));
                    }
                    // The others only describe the type in more detail.
                    schema.format.is_some()
                        || integers.is_some()
                        || matches!(name, "float" | "double" | "password")
                }
                "items" if matches!(value, Node::Object(_) | Node::Boolean(_)) => {
                    schema.items = self.schema(value, &at("items"))?;
                    true
                }
                // Every name is text. `utoipa` writes this for each map.
                "propertyNames" => {
                    let members = value.members();
                    members.len() == 1 && value.get("type").and_then(Node::text) == Some("string")
                }
                "prefixItems" => {
                    for (i, item) in value.items().iter().enumerate() {
                        let id = self.schema(item, &at(&format!("prefixItems/{i}")))?;
                        schema.first_items.push(id);
                    }
                    true
                }
                "properties" => {
                    for (name, property) in value.members() {
                        let id = self.schema(property, &at(&format!("properties/{name}")))?;
                        let name = name.clone();
                        schema.properties.push(Property {
                            name,
                            schema: id,
                            required: false,
                        });
                    }
                    true
                }
                "additionalProperties" if node.get("patternProperties").is_none() => {
                    schema.additional = if *value == Node::Boolean(false) {
                        Additional::Forbidden
                    } else {
                        Additional::Allowed(self.schema(value, &at("additionalProperties"))?)
                    };
                    true
                }
                _ => false,
            };
            others_only = false;
            if !known {
                self.gap(&at(keyword), "is not checked");
            }
        }
        for name in node.get("required").map(Node::items).unwrap_or_default() {
            others_only = false;
            self.require(node, name.text().unwrap_or_default(), &mut schema)?;
        }
        schema.only_others = others_only && !(schema.all.is_empty() && schema.any.is_empty());
        Ok(schema)
    }

    fn limit(&mut self, node: &Node, keyword: &str, value: &Node, schema: &mut Schema) -> bool {
        let maximum = keyword.ends_with("aximum");
        if let Node::Boolean(_) = value {
            return self.old; // it is read together with the limit
        }
        let Some(number) = value.number().and_then(Number::parse) else {
            return false;
        };
        let flag = if maximum {
            "exclusiveMaximum"
        } else {
            "exclusiveMinimum"
        };
        schema.limits.push(Limit {
            number,
            side: if maximum {
                Ordering::Greater
            } else {
                Ordering::Less
            },
            exclusive: keyword == flag || node.get(flag).is_some_and(Node::is_true),
        });
        true
    }

    fn require(&mut self, node: &'a Node, name: &str, schema: &mut Schema) -> Result<(), Error> {
        let declared = node.get("properties").and_then(|p| p.get(name));
        let Some(declared) = declared else {
            let schema_of_others = match schema.additional {
                Additional::Allowed(id) => id,
                Additional::Forbidden => self.push(Schema {
                    types: 0,
                    ..Schema::default()
                }),
            };
            let name = name.to_owned();
            schema.properties.push(Property {
                name,
                schema: schema_of_others,
                required: true,
            });
            return Ok(());
        };
        // Properties that only appear in responses are not required in requests.
        let read_only = |node: &Node| node.get("readOnly").is_some_and(Node::is_true);
        let required = !read_only(declared) && !read_only(self.resolve(declared)?);
        for property in schema.properties.iter_mut().filter(|p| p.name == name) {
            property.required = required;
        }
        Ok(())
    }

    /// A schema that needs itself for the same value would never end.
    fn reject_loops(&self) -> Result<(), Error> {
        // 0: not visited, 1: being visited, 2: done.
        let mut state = vec![0_u8; self.schemas.len()];
        for start in 0..self.schemas.len() {
            let mut stack = vec![(start, false)];
            while let Some((id, leaving)) = stack.pop() {
                let Some(state) = state.get_mut(id) else {
                    continue;
                };
                if leaving {
                    *state = 2;
                } else if *state == 1 {
                    return Err(Error::Recursive);
                } else if *state == 0 {
                    *state = 1;
                    stack.push((id, true));
                    if let Some(schema) = self.schemas.get(id) {
                        let others = schema.all.iter().chain(schema.any.iter().flatten());
                        stack.extend(others.map(|id| (*id, false)));
                    }
                }
            }
        }
        Ok(())
    }
}

fn types(node: &Node) -> Option<u8> {
    let one = |node: &Node| match node.text()? {
        "null" => Some(NULL),
        "boolean" => Some(BOOLEAN),
        "integer" => Some(INTEGER),
        "number" => Some(NUMBER | INTEGER),
        "string" => Some(STRING),
        "array" => Some(ARRAY),
        "object" => Some(OBJECT),
        _ => None,
    };
    match node {
        Node::Array(types) => types.iter().try_fold(0, |all, node| Some(all | one(node)?)),
        _ => one(node),
    }
}

fn count(node: &Node) -> Option<usize> {
    let number = node.number()?;
    // It can also be written as 5.0.
    let whole = number
        .split_once('.')
        .filter(|(_, f)| f.bytes().all(|b| b == b'0'));
    whole.map_or(number, |(whole, _)| whole).parse().ok()
}

fn literals(nodes: &[Node]) -> Option<Vec<Literal>> {
    let one = |node: &Node| match node {
        Node::Null => Some(Literal::Null),
        Node::Boolean(value) => Some(Literal::Boolean(*value)),
        Node::Number(number) => Number::parse(number).map(Literal::Number),
        Node::String(text) => Some(Literal::String(text.clone())),
        Node::Array(_) | Node::Object(_) => None,
    };
    nodes.iter().map(one).collect()
}
