//! `OpenAPI` documents and requests without any framework.
use counter_check::{Algorithm, CounterCheck, Error, Jwt, Rule};
use http::Request;
use serde_json::{Value, json};

fn document(operation: &Value) -> CounterCheck {
    let document = json!({
        "openapi": "3.0.3",
        "paths": { "/items/{id}": { "post": operation } },
        "components": {
            "schemas": {
                "Id": { "type": "integer", "format": "uint32" },
                "Item": {
                    "type": "object",
                    "required": ["id", "name"],
                    "properties": {
                        "id": { "allOf": [{ "$ref": "#/components/schemas/Id" }], "readOnly": true },
                        "name": { "type": "string", "nullable": true, "enum": ["a", "b"] },
                        "price": { "type": "number", "minimum": 0, "exclusiveMinimum": true },
                    },
                },
            },
            "securitySchemes": {
                "jwt": { "type": "http", "scheme": "Bearer", "bearerFormat": "JWT" },
                "opaque": { "type": "http", "scheme": "bearer" },
                "key": { "type": "apiKey", "in": "header", "name": "x-key" },
            },
        },
    });
    CounterCheck::from_openapi(&document.to_string()).unwrap()
}

fn send(
    checks: &CounterCheck,
    uri: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Result<(), (String, Rule)> {
    let mut request = Request::post(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let (parts, ()) = request.body(()).unwrap().into_parts();
    let result = checks.check("POST /items/{id}", &parts, body.as_bytes());
    result.map_err(|m| (m.place().to_owned(), m.rule()))
}

fn wrong(place: &str, rule: Rule) -> Result<(), (String, Rule)> {
    Err((place.to_owned(), rule))
}

#[test]
fn parameters() {
    let checks = document(&json!({ "parameters": [
        { "name": "id", "in": "path", "required": true, "schema": { "$ref": "#/components/schemas/Id" } },
        { "name": "limit", "in": "query", "schema": { "type": "integer", "minimum": 1, "maximum": 100 } },
        { "name": "ratio", "in": "query", "schema": { "type": "number", "maximum": 1 } },
        { "name": "all", "in": "query", "schema": { "type": "boolean" } },
        { "name": "tag", "in": "query", "schema": { "type": "array", "items": { "enum": ["x", "y z"] } } },
        { "name": "X-Trace", "in": "header", "required": true, "schema": { "type": "string", "maxLength": 4 } },
    ]}));
    assert_eq!(checks.unchecked(), &[] as &[String]);
    let trace = [("x-trace", "abc")];
    for good in [
        "/items/1",
        "/v1/items/4294967295?limit=100&all=true&other=1&other=2",
        "/items/%31?limit=&ratio=-1e9&tag=x&tag=y+z&tag=y%20z",
        "/items/1?&limit=5&",
    ] {
        assert_eq!(send(&checks, good, &trace, ""), Ok(()), "{good}");
    }
    for (bad, place, rule) in [
        ("/items/4294967296", "path id", Rule::Range),
        ("/items/-1", "path id", Rule::Range),
        ("/items/1%20or%201=1", "path id", Rule::Type),
        ("/items/%ff", "path id", Rule::Syntax),
        ("/items/1?limit=101", "query limit", Rule::Range),
        ("/items/1?limit=5&limit=6", "query limit", Rule::Duplicate),
        ("/items/1?limit=5&l%69mit=6", "query limit", Rule::Duplicate),
        ("/items/1?ratio=NaN", "query ratio", Rule::Type),
        ("/items/1?ratio=-inf", "query ratio", Rule::Type),
        ("/items/1?all=1", "query all", Rule::Type),
        ("/items/1?tag=x&tag=z", "query tag", Rule::Value),
    ] {
        assert_eq!(send(&checks, bad, &trace, ""), wrong(place, rule), "{bad}");
    }
    assert_eq!(
        send(&checks, "/items/1", &[], ""),
        wrong("header X-Trace", Rule::Missing)
    );
    let long = [("x-trace", "abcde")];
    assert_eq!(
        send(&checks, "/items/1", &long, ""),
        wrong("header X-Trace", Rule::Length)
    );
    let twice = [("x-trace", "a"), ("x-trace", "b")];
    assert_eq!(
        send(&checks, "/items/1", &twice, ""),
        wrong("header X-Trace", Rule::Duplicate)
    );
}

#[test]
fn bodies() {
    let checks = document(&json!({ "requestBody": { "required": true, "content": {
        "application/json": { "schema": { "$ref": "#/components/schemas/Item" } },
        "text/csv": {},
    }}}));
    assert_eq!(
        checks.unchecked(),
        ["POST /items/{id} body text/csv: only the media type is checked"]
    );
    let json = [("content-type", "application/json; charset=utf-8")];
    let post = |headers: &[_], body| send(&checks, "/items/1", headers, body);

    // `id` is only in responses, and `name` can be null although the list does not say it.
    assert_eq!(post(&json, r#"{"name":"a"}"#), Ok(()));
    assert_eq!(post(&json, r#"{"name":null,"price":0.01}"#), Ok(()));
    assert_eq!(post(&[], r#"{"name":"a"}"#), Ok(()));
    assert_eq!(post(&[("content-type", "text/csv")], "a,b"), Ok(()));
    assert_eq!(post(&json, "{}"), wrong("body/name", Rule::Missing));
    assert_eq!(
        post(&json, r#"{"name":"a","price":0}"#),
        wrong("body/price", Rule::Range)
    );
    assert_eq!(post(&json, ""), wrong("body", Rule::Missing));
    let form = [("content-type", "application/x-www-form-urlencoded")];
    assert_eq!(
        post(&form, "name=a"),
        wrong("header content-type", Rule::MediaType)
    );
    let both = [
        ("content-type", "text/csv"),
        ("content-type", "application/json"),
    ];
    assert_eq!(
        post(&both, "{}"),
        wrong("header content-type", Rule::Duplicate)
    );
}

#[test]
fn tokens() {
    let bearer = |token: &str| [("authorization", format!("Bearer {token}"))];
    let post = |checks: &CounterCheck, headers: &[(&str, String)]| {
        let headers: Vec<_> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
        send(checks, "/items/1", &headers, "")
    };
    let opaque = document(&json!({ "security": [{ "opaque": [] }] }));
    assert_eq!(post(&opaque, &bearer("abc")), Ok(()));
    assert_eq!(
        post(&opaque, &[]),
        wrong("header authorization", Rule::Missing)
    );
    assert_eq!(
        post(&opaque, &bearer("")),
        wrong("header authorization", Rule::Syntax)
    );
    let basic = [("authorization", "Basic YTpi".to_owned())];
    assert_eq!(
        post(&opaque, &basic),
        wrong("header authorization", Rule::Type)
    );
    let twice = [bearer("a"), bearer("b")].concat();
    assert_eq!(
        post(&opaque, &twice),
        wrong("header authorization", Rule::Duplicate)
    );

    let jwt = document(&json!({ "security": [{ "jwt": [] }] }));
    assert_eq!(post(&jwt, &bearer("abc")), wrong("token", Rule::Syntax));
    let jwt = jwt.jwt(Jwt::new([Algorithm::ES256])).unwrap();
    assert_eq!(
        post(&jwt, &bearer("e30.e30.")),
        wrong("token", Rule::Algorithm)
    );

    // If there is another way in, a token proves nothing.
    let optional = document(&json!({ "security": [{ "jwt": [] }, { "key": [] }] }));
    assert_eq!(post(&optional, &[]), Ok(()));
    assert_eq!(optional.unchecked().len(), 2);
    assert_eq!(optional.jwt(Jwt::default()).unwrap_err(), Error::NoBearer);
}

#[test]
fn what_is_not_checked_is_listed() {
    let checks = document(&json!({
        "parameters": [
            { "name": "session", "in": "cookie", "schema": { "type": "string" } },
            { "name": "filter", "in": "query", "style": "deepObject", "schema": { "type": "object" } },
            { "name": "ids", "in": "query", "schema": { "allOf": [{ "type": "array" }] } },
        ],
        "requestBody": { "content": { "application/json": { "schema": {
            "not": { "type": "null" },
            "properties": {
                "a": { "type": "array", "uniqueItems": true },
                "c": { "type": "object", "propertyNames": { "type": "string" } },
                "d": { "type": "object", "propertyNames": { "maxLength": 3 } },
                "b": { "type": "string", "format": "uri", "pattern": "(?=x)" },
            },
        }}}},
    }));
    assert_eq!(
        checks.unchecked(),
        [
            "POST /items/{id} body application/json/not: is not checked",
            "POST /items/{id} body application/json/properties/a/uniqueItems: is not checked",
            "POST /items/{id} body application/json/properties/b/format: is not checked",
            "POST /items/{id} body application/json/properties/b/pattern: is not checked",
            "POST /items/{id} body application/json/properties/d/propertyNames: is not checked",
            "POST /items/{id} cookie session: is not checked",
            "POST /items/{id} query filter: objects and mixed values are not checked",
            "POST /items/{id} query ids: objects and mixed values are not checked",
        ]
    );
}

#[test]
fn documents_with_mistakes() {
    let error = |text: &str| CounterCheck::from_openapi(text).unwrap_err();
    assert_eq!(error("openapi: 3.1.0"), Error::Json);
    assert!(matches!(error(r#"{"swagger":"2.0"}"#), Error::Document(_)));
    let reference =
        r##"{"openapi":"3.1.0","paths":{"/":{"get":{"parameters":[{"$ref":"#/nowhere"}]}}}}"##;
    assert_eq!(error(reference), Error::Reference("#/nowhere".to_owned()));
}
