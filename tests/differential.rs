//! The reader and the schemas, compared with other implementations.
use counter_check::{Endpoint, Rule};
use http::{Request, request::Parts};
use proptest::prelude::*;
use serde_json::{Value, json};

fn parts() -> Parts {
    Request::post("/").body(()).unwrap().into_parts().0
}

fn check(endpoint: &Endpoint, body: &[u8]) -> Result<(), Rule> {
    endpoint.check(&parts(), body).map_err(|m| m.rule())
}

fn against(schema: &Value, body: &str) -> Result<(), Rule> {
    check(
        &Endpoint::new().json(&schema.to_string()).unwrap(),
        body.as_bytes(),
    )
}

/// Text that is JSON, or almost.
fn almost_json() -> impl Strategy<Value = Vec<u8>> {
    let piece = prop_oneof![
        Just("{"),
        Just("}"),
        Just("["),
        Just("]"),
        Just(","),
        Just(":"),
        Just("\""),
        Just("\"a\""),
        Just("\"b\""),
        Just("\\"),
        Just("\\u0061"),
        Just("\\ud83d"),
        Just("\\ude00"),
        Just("true"),
        Just("null"),
        Just("0"),
        Just("-"),
        Just("1"),
        Just("."),
        Just("e"),
        Just("+"),
        Just(" "),
        Just("\n"),
        Just("\u{0}"),
        Just("é"),
        Just("\u{feff}"),
    ];
    prop::collection::vec(piece, 1..12).prop_map(|pieces| pieces.concat().into_bytes())
}

fn json_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        (-6_i64..12).prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        prop_oneof![Just(0.5), Just(2.0), Just(-1.5)].prop_map(Value::from),
        "[ab0é\"\\\\]{0,4}".prop_map(Value::from),
        any::<String>().prop_map(Value::from),
    ];
    leaf.prop_recursive(4, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::from),
            prop::collection::hash_map("[abc]", inner, 0..4)
                .prop_map(|members| Value::Object(members.into_iter().collect())),
        ]
    })
}

fn json_schema() -> impl Strategy<Value = Value> {
    let kind = prop::sample::select(vec![
        "boolean", "integer", "number", "string", "array", "object",
    ]);
    let leaf = prop_oneof![
        kind.clone().prop_map(|t| json!({ "type": t })),
        (kind, Just("null")).prop_map(|(a, b)| json!({ "type": [a, b] })),
        prop::collection::vec(
            prop_oneof![
                Just(json!(null)),
                Just(json!(true)),
                Just(json!(2)),
                Just(json!(0.5)),
                Just(json!("a"))
            ],
            1..3
        )
        .prop_map(|values| json!({ "enum": values })),
        (-3_i64..3, 0_i64..5).prop_map(|(a, b)| json!({ "minimum": a, "maximum": a + b })),
        (-3_i64..3, 1_i64..5).prop_map(|(a, b)| json!({ "exclusiveMinimum": a, "multipleOf": b })),
        (0..3, 0..3).prop_map(|(a, b)| json!({ "minLength": a, "maxLength": a + b })),
        prop::sample::select(vec!["^a", "b$", "^[ab]*$", "é", "0+"])
            .prop_map(|p| json!({ "type": "string", "pattern": p })),
        Just(json!(true)),
        Just(json!(false)),
    ];
    leaf.prop_recursive(3, 16, 3, |inner| {
        prop_oneof![
            (
                inner.clone(),
                inner.clone(),
                any::<bool>(),
                any::<[bool; 3]>(),
                inner.clone()
            )
                .prop_map(|(a, b, closed, required, others)| {
                    let names = ["a", "b", "c"].iter().zip(required).filter(|(_, yes)| *yes);
                    json!({
                        "type": "object",
                        "properties": { "a": a, "b": b },
                        "required": names.map(|(name, _)| *name).collect::<Vec<_>>(),
                        "additionalProperties": if closed { json!(false) } else { others },
                    })
                }),
            (inner.clone(), inner.clone(), 0..3, 0..3).prop_map(|(first, rest, min, more)| json!({
                "prefixItems": [first], "items": rest, "minItems": min, "maxItems": min + more
            })),
            prop::collection::vec(inner.clone(), 1..3).prop_map(|all| json!({ "anyOf": all })),
            prop::collection::vec(inner, 1..3).prop_map(
                |all| json!({ "allOf": all, "type": ["object", "array", "integer", "string"] })
            ),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 4000, failure_persistence: None, ..ProptestConfig::default() })]

    /// Both readers accept the same text, except for what is stricter on purpose.
    #[test]
    fn syntax_agrees_with_serde_json(body in almost_json()) {
        let ours = check(&Endpoint::new().json("true").unwrap(), &body);
        let theirs = serde_json::from_slice::<Value>(&body);
        match ours {
            Err(Rule::Duplicate) => prop_assert!(theirs.is_ok()),
            ours => prop_assert_eq!(ours.is_ok(), theirs.is_ok(), "{:?}", String::from_utf8(body)),
        }
    }

    #[test]
    fn bytes_never_cause_a_panic(body: Vec<u8>) {
        let ours = check(&Endpoint::new().json("true").unwrap(), &body);
        prop_assert_eq!(ours.is_ok(), serde_json::from_slice::<Value>(&body).is_ok());
    }

    /// With the schema and the value of each case, both say the same.
    #[test]
    fn schemas_agree_with_jsonschema(schema in json_schema(), value in json_value()) {
        let theirs = jsonschema::draft202012::new(&schema).unwrap().is_valid(&value);
        for body in [value.to_string(), format!("{value:#}")] {
            let ours = against(&schema, &body);
            prop_assert_eq!(ours.is_ok(), theirs, "{} {} {:?}", &schema, &body, ours);
        }
    }
}

#[test]
fn the_generators_reach_both_answers() {
    use proptest::{strategy::ValueTree, test_runner::TestRunner};
    let mut runner = TestRunner::deterministic();
    let mut valid = 0;
    for _ in 0..1000 {
        let (schema, value) = (json_schema(), json_value())
            .new_tree(&mut runner)
            .unwrap()
            .current();
        valid += u32::from(against(&schema, &value.to_string()).is_ok());
    }
    assert!((150..850).contains(&valid), "{valid} of 1000 are valid");
}

#[test]
fn patterns_beyond_ascii() {
    for (pattern, text, good) in [
        (r"^\w+$", "José", true),
        (r"^[a-z]+\d$", "josé1", false),
        (r"^\w+_\d$", "José_1", true),
        (r"^\w+\s\w+$", "José\u{a0}Peña", true),
        ("^a", "é", false),
        ("0+", "𐹠", false),
        ("^[ab]*$", "é", false),
        ("é", "é", true),
    ] {
        let schema = json!({ "type": "string", "pattern": pattern });
        let ours = against(&schema, &json!(text).to_string());
        assert_eq!(ours.is_ok(), good, "{pattern} {text}");
    }
}

#[test]
fn rules() {
    let schema = json!({
        "type": "object",
        "required": ["id"],
        "properties": {
            "id": { "type": "integer", "format": "int64" },
            "name": { "type": "string", "maxLength": 4, "pattern": r"^\w+$" },
            "price": { "type": "number", "maximum": 9_007_199_254_740_992_u64 },
            "step": { "type": "integer", "multipleOf": 5 },
            "on": { "type": "string", "format": "date" },
        },
        "additionalProperties": { "type": "boolean" },
    });
    for good in [
        r#"{"id":1}"#,
        r#" { "id" : -9223372036854775808 , "extra" : true } "#,
        r#"{"\u0069d":1.0,"name":"José"}"#,
        r#"{"id":1,"step":1e30,"price":-1e-400}"#,
    ] {
        assert_eq!(against(&schema, good), Ok(()), "{good}");
    }
    for (bad, rule) in [
        ("{}", Rule::Missing),
        (r#"{"id":1,"id":1}"#, Rule::Duplicate),
        (r#"{"id":1,"\u0069d":1}"#, Rule::Duplicate),
        (
            r#"{"id":1,"x":true,"y":true,"\u0078":true}"#,
            Rule::Duplicate,
        ),
        (r#"{"id":9223372036854775808}"#, Rule::Range),
        (r#"{"id":1.5}"#, Rule::Type),
        (r#"{"id":"1"}"#, Rule::Type),
        (r#"{"id":1,"name":"abcde"}"#, Rule::Length),
        (r#"{"id":1,"name":"a b"}"#, Rule::Pattern),
        (r#"{"id":1,"name":"é<>"}"#, Rule::Pattern),
        // The same `f64` as the maximum.
        (r#"{"id":1,"price":9007199254740993}"#, Rule::Range),
        (r#"{"id":1,"step":12}"#, Rule::Range),
        (r#"{"id":1,"on":"2026-02-30"}"#, Rule::Format),
        (r#"{"id":1,"extra":1}"#, Rule::Type),
        (r#"{"id":1}{}"#, Rule::Syntax),
        (r#"{"id":1,}"#, Rule::Syntax),
    ] {
        assert_eq!(against(&schema, bad), Err(rule), "{bad}");
    }
}

#[test]
fn places_do_not_repeat_what_the_client_sent() {
    let schema = json!({ "properties": { "list": { "items": {
        "properties": { "a": { "type": "null" } },
        "additionalProperties": { "type": "null" },
    }}}});
    let endpoint = Endpoint::new().json(&schema.to_string()).unwrap();
    let place = |body: &str| {
        let mismatch = endpoint.check(&parts(), body.as_bytes()).unwrap_err();
        mismatch.place().to_owned()
    };
    assert_eq!(place(r#"{"list":[{},{"a":1}]}"#), "body/list/1/a");
    assert_eq!(place(r#"{"list":[{"secret\n":1}]}"#), "body/list/0/*");
}

#[test]
fn nesting_has_the_same_limit_as_in_serde_json() {
    for depth in [1, 126, 127, 128, 129, 200_000] {
        let body = "[".repeat(depth) + &"]".repeat(depth);
        let ours = against(&json!(true), &body);
        assert_eq!(
            ours.is_ok(),
            serde_json::from_str::<Value>(&body).is_ok(),
            "{depth}"
        );
    }
}

#[test]
fn schemas_that_contain_themselves() {
    let tree = json!({
        "$ref": "#/$defs/tree",
        "$defs": { "tree": {
            "type": "object",
            "properties": { "left": { "$ref": "#/$defs/tree" }, "value": { "type": "integer" } },
        }},
    });
    assert_eq!(against(&tree, r#"{"left":{"left":{"value":1}}}"#), Ok(()));
    assert_eq!(
        against(&tree, r#"{"left":{"left":{"value":"1"}}}"#),
        Err(Rule::Type)
    );

    for endless in [
        json!({ "$ref": "#" }),
        json!({ "$ref": "#/$defs/a", "$defs": { "a": { "anyOf": [{ "$ref": "#/$defs/a" }] } } }),
    ] {
        let error = Endpoint::new().json(&endless.to_string()).unwrap_err();
        assert_eq!(error, counter_check::Error::Recursive);
    }
}

/// Alternatives that contain themselves multiply the work at each level.
#[test]
fn the_work_is_limited() {
    let schema = json!({
        "$ref": "#/$defs/a",
        "$defs": { "a": { "anyOf": [
            { "items": { "$ref": "#/$defs/a" }, "maxItems": 1, "type": "array" },
            { "items": { "$ref": "#/$defs/a" }, "maxItems": 1, "type": "array" },
        ]}},
    });
    let body = "[".repeat(100) + "1" + &"]".repeat(100);
    let start = std::time::Instant::now();
    assert_eq!(against(&schema, &body), Err(Rule::TooComplex));
    assert!(start.elapsed().as_secs() < 1);
}

/// The attributes of `validator` and `garde` reach the schema through `schemars`.
#[test]
fn rules_can_come_from_the_attributes_of_the_first_check() {
    #[derive(schemars::JsonSchema)]
    #[allow(dead_code)]
    struct NewUser {
        #[validate(length(min = 1, max = 5))]
        name: String,
        #[garde(range(min = 18, max = 120))]
        age: u8,
        #[validate(email)]
        email: Option<String>,
    }
    let schema = serde_json::to_string(&schemars::schema_for!(NewUser)).unwrap();
    let endpoint = Endpoint::new().json(&schema).unwrap();
    let check = |body: &str| check(&endpoint, body.as_bytes());
    assert_eq!(check(r#"{"name":"Ana","age":30,"email":null}"#), Ok(()));
    assert_eq!(check(r#"{"name":"","age":30}"#), Err(Rule::Length));
    assert_eq!(check(r#"{"name":"Ana","age":17}"#), Err(Rule::Range));
    assert!(check(r#"{"name":"Ana","age":30,"email":"ana"}"#).is_err());
}
