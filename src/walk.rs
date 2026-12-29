//! Compares the bytes of a body with its schema while reading them once.
use crate::{
    Rule,
    decimal::Decimal,
    json::{Kind, MAX_DEPTH, Reader, Str, unique},
    schema::{
        ARRAY, Additional, BOOLEAN, INTEGER, Id, Literal, NULL, NUMBER, OBJECT, STRING, Schema,
        Schemas,
    },
    text::check_string,
};

/// The rule that is broken, and the way to it from the end to the start.
#[derive(Debug)]
pub(crate) struct Fail<'s> {
    pub(crate) rule: Rule,
    path: Vec<Step<'s>>,
}

#[derive(Debug)]
enum Step<'s> {
    Name(&'s str),
    Index(usize),
}

impl From<Rule> for Fail<'_> {
    fn from(rule: Rule) -> Self {
        let path = Vec::new();
        Self { rule, path }
    }
}

impl<'s> Fail<'s> {
    fn within(mut self, step: Step<'s>) -> Self {
        self.path.push(step);
        self
    }

    /// Another alternative cannot change these.
    fn is_final(&self) -> bool {
        matches!(
            self.rule,
            Rule::Syntax | Rule::Depth | Rule::Duplicate | Rule::TooComplex
        )
    }

    pub(crate) fn place(&self, root: &str) -> String {
        self.path
            .iter()
            .rev()
            .fold(root.to_owned(), |place, step| match step {
                Step::Name(name) => format!("{place}/{name}"),
                Step::Index(index) => format!("{place}/{index}"),
            })
    }
}

/// Which properties have been seen. It does not allocate for the first 64.
#[derive(Default)]
struct Seen(u64, Vec<usize>);

impl Seen {
    fn contains(&self, i: usize) -> bool {
        if i < 64 {
            self.0 >> i & 1 == 1
        } else {
            self.1.contains(&i)
        }
    }

    /// Whether it had not been seen.
    fn insert(&mut self, i: usize) -> bool {
        let new = !self.contains(i);
        if i < 64 {
            self.0 |= 1 << i;
        } else if new {
            self.1.push(i);
        }
        new
    }
}

pub(crate) struct Walk<'s, 'a> {
    schemas: &'s Schemas,
    reader: Reader<'a>,
    /// Alternatives read a value several times. This limits how many.
    steps: usize,
}

impl<'s, 'a> Walk<'s, 'a> {
    pub(crate) fn check(schemas: &'s Schemas, id: Id, body: &'a [u8]) -> Result<(), Fail<'s>> {
        let text = std::str::from_utf8(body).map_err(|_| Rule::Syntax)?;
        let steps = body.len().saturating_mul(16).saturating_add(4096);
        let mut walk = Self {
            schemas,
            reader: Reader::new(text),
            steps,
        };
        walk.value(id, 0)?;
        Ok(walk.reader.finish()?)
    }

    fn value(&mut self, id: Id, depth: usize) -> Result<(), Fail<'s>> {
        let schemas = self.schemas;
        let Some(schema) = schemas.get(id) else {
            return Err(Rule::TooComplex.into()); // every identifier exists
        };
        self.steps = self.steps.checked_sub(1).ok_or(Rule::TooComplex)?;
        self.reader.skip_space();
        let start = self.reader;
        if schema.nullable && self.reader.kind()? == Kind::Null {
            self.reader.word()?;
            return Ok(());
        }
        for id in &schema.all {
            self.reader = start;
            self.value(*id, depth)?;
        }
        for group in &schema.any {
            self.alternatives(group, start, depth)?;
        }
        if schema.only_others {
            return Ok(());
        }
        self.reader = start;
        self.own(schema, depth)
    }

    fn alternatives(
        &mut self,
        group: &'s [Id],
        start: Reader<'a>,
        depth: usize,
    ) -> Result<(), Fail<'s>> {
        for id in group {
            self.reader = start;
            match self.value(*id, depth) {
                Err(fail) if !fail.is_final() => {
                    let read = self.reader.at().saturating_sub(start.at());
                    self.steps = self.steps.checked_sub(read / 8).ok_or(Rule::TooComplex)?;
                }
                result => return result,
            }
        }
        Err(Rule::Alternatives.into())
    }

    fn own(&mut self, schema: &'s Schema, depth: usize) -> Result<(), Fail<'s>> {
        let kind = self.reader.kind()?;
        let bit = match kind {
            Kind::Null => NULL,
            Kind::Boolean => BOOLEAN,
            Kind::Number => NUMBER | INTEGER,
            Kind::String => STRING,
            Kind::Array => ARRAY,
            Kind::Object => OBJECT,
        };
        if schema.types & bit == 0 {
            return Err(Rule::Type.into());
        }
        match kind {
            Kind::Null | Kind::Boolean => {
                let word = self.reader.word()?;
                one_of(schema, |literal| match literal {
                    Literal::Null => word == "null",
                    Literal::Boolean(value) => word == if *value { "true" } else { "false" },
                    _ => false,
                })?;
            }
            Kind::Number => {
                let number = Decimal::parse(self.reader.number()?).ok_or(Rule::Syntax)?;
                check_number(schema, number)?;
            }
            Kind::String => {
                let string = self.reader.string()?;
                one_of(
                    schema,
                    |literal| matches!(literal, Literal::String(s) if string.is(s)),
                )?;
                check_string(schema, || string.length(), || string.text())?;
            }
            Kind::Array => {
                one_of(schema, |_| false)?;
                self.array(schema, inside(depth)?)?;
            }
            Kind::Object => {
                one_of(schema, |_| false)?;
                self.object(schema, inside(depth)?)?;
            }
        }
        Ok(())
    }

    fn array(&mut self, schema: &'s Schema, depth: usize) -> Result<(), Fail<'s>> {
        self.reader.expect(b'[')?;
        let mut count = 0;
        if !self.reader.take(b']') {
            loop {
                if count == schema.item_count.1 {
                    return Err(Rule::Length.into());
                }
                let id = schema
                    .first_items
                    .get(count)
                    .copied()
                    .unwrap_or(schema.items);
                self.value(id, depth)
                    .map_err(|fail| fail.within(Step::Index(count)))?;
                count += 1;
                if !self.reader.take(b',') {
                    break;
                }
            }
            self.reader.expect(b']')?;
        }
        (count >= schema.item_count.0)
            .then_some(())
            .ok_or(Rule::Length.into())
    }

    fn object(&mut self, schema: &'s Schema, depth: usize) -> Result<(), Fail<'s>> {
        self.reader.expect(b'{')?;
        let mut seen = Seen::default();
        let mut others: Vec<Str<'a>> = Vec::new();
        if !self.reader.take(b'}') {
            loop {
                let name = self.reader.string()?;
                self.reader.expect(b':')?;
                self.member(schema, name, depth, &mut seen, &mut others)?;
                if !self.reader.take(b',') {
                    break;
                }
            }
            self.reader.expect(b'}')?;
        }
        unique(&mut others).map_err(|rule| Fail::from(rule).within(Step::Name("*")))?;
        for (i, property) in schema.properties.iter().enumerate() {
            if property.required && !seen.contains(i) {
                return Err(Fail::from(Rule::Missing).within(Step::Name(&property.name)));
            }
        }
        Ok(())
    }

    fn member(
        &mut self,
        schema: &'s Schema,
        name: Str<'a>,
        depth: usize,
        seen: &mut Seen,
        others: &mut Vec<Str<'a>>,
    ) -> Result<(), Fail<'s>> {
        let known = schema
            .properties
            .iter()
            .enumerate()
            .find(|(_, p)| name.is(&p.name));
        let (step, id) = if let Some((i, property)) = known {
            let step = Step::Name(property.name.as_str());
            if !seen.insert(i) {
                return Err(Fail::from(Rule::Duplicate).within(step));
            }
            (step, property.schema)
        } else {
            let Additional::Allowed(id) = schema.additional else {
                return Err(Fail::from(Rule::Unexpected).within(Step::Name("*")));
            };
            others.push(name);
            (Step::Name("*"), id)
        };
        self.value(id, depth).map_err(|fail| fail.within(step))
    }
}

fn inside(depth: usize) -> Result<usize, Rule> {
    // An object in the last level is the one numbered `MAX_DEPTH - 1`.
    if depth + 1 >= MAX_DEPTH {
        Err(Rule::Depth)
    } else {
        Ok(depth + 1)
    }
}

pub(crate) fn one_of(schema: &Schema, is: impl Fn(&Literal) -> bool) -> Result<(), Rule> {
    match &schema.values {
        Some(values) if !values.iter().any(is) => Err(Rule::Value),
        _ => Ok(()),
    }
}

pub(crate) fn check_number(schema: &Schema, number: Decimal<'_>) -> Result<(), Rule> {
    if schema.types & NUMBER == 0 && !number.is_integer() {
        return Err(Rule::Type);
    }
    one_of(schema, |literal| literal.is_number(number))?;
    let in_range = schema.limits.iter().all(|limit| limit.allows(number))
        && schema
            .multiple_of
            .is_none_or(|n| number.is_integer() && number.is_multiple_of(n));
    in_range.then_some(()).ok_or(Rule::Range)
}
