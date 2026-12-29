//! Attacks on applications whose first check is broken, and valid traffic.
use axum::{
    Json, Router,
    body::Body,
    extract::{FromRequestParts, Path, Query, State},
    routing::{get, post},
};
use base64::prelude::*;
use counter_check::{Algorithm, CounterCheck, Jwt, Rule};
use hmac::{Hmac, Mac};
use http::{Request, StatusCode, request::Parts};
use proptest::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tower::ServiceExt;

const KEY: &[u8] = b"a key that is only used in these tests";

type Calls = Arc<AtomicUsize>;
type Reports = Arc<Mutex<Vec<(String, Rule, bool)>>>;

fn document() -> String {
    json!({
        "openapi": "3.1.0",
        "paths": {
            "/users": { "post": { "requestBody": { "required": true, "content": {
                "application/json": { "schema": { "$ref": "#/components/schemas/NewUser" } },
            }}}},
            "/orders/{id}": { "get": { "parameters": [
                { "name": "id", "in": "path", "required": true, "schema": { "type": "integer", "format": "uint32" } },
                { "name": "discount", "in": "query", "schema": { "type": "number", "minimum": 0, "maximum": 50 } },
            ]}},
            "/me": { "get": { "security": [{ "jwt": [] }] } },
            "/files": { "post": { "requestBody": { "content": { "application/octet-stream": {} } } } },
        },
        "components": {
            "securitySchemes": { "jwt": { "type": "http", "scheme": "bearer", "bearerFormat": "JWT" } },
            "schemas": { "NewUser": {
                "type": "object",
                "required": ["name", "role"],
                "properties": {
                    "name": { "type": "string", "minLength": 1, "maxLength": 20 },
                    "role": { "enum": ["reader", "editor"] },
                    "credits": { "type": "integer", "minimum": 0, "maximum": 1000 },
                },
                "additionalProperties": false,
            }},
        },
    })
    .to_string()
}

/// Verifies the signature and forgets everything else.
struct Token;

impl<S: Sync> FromRequestParts<S> for Token {
    type Rejection = StatusCode;

    #[allow(clippy::unused_async_trait_impl)]
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, StatusCode> {
        let header = parts
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok());
        let Some(token) = header.and_then(|header| header.strip_prefix("Bearer ")) else {
            return Err(StatusCode::UNAUTHORIZED);
        };
        // The vulnerability: tokens without a signature are accepted.
        if !token.ends_with('.') && !verify(token) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        Ok(Self)
    }
}

fn sign(message: &str) -> Vec<u8> {
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(KEY).unwrap();
    mac.update(message.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

fn verify(token: &str) -> bool {
    let (message, signature) = token.rsplit_once('.').unwrap();
    BASE64_URL_SAFE_NO_PAD
        .decode(signature)
        .is_ok_and(|s| s == sign(message))
}

fn token(header: &str, claims: &str) -> String {
    let message = [header, claims]
        .map(|part| BASE64_URL_SAFE_NO_PAD.encode(part))
        .join(".");
    let signature = BASE64_URL_SAFE_NO_PAD.encode(sign(&message));
    format!("{message}.{signature}")
}

/// Every handler accepts too much, as if its validation had been forgotten.
async fn create_user(State(calls): State<Calls>, Json(_): Json<Value>) -> StatusCode {
    calls.fetch_add(1, Ordering::SeqCst);
    StatusCode::CREATED
}

async fn order(
    State(calls): State<Calls>,
    Path(_): Path<String>,
    Query(_): Query<HashMap<String, String>>,
) {
    calls.fetch_add(1, Ordering::SeqCst);
}

async fn me(State(calls): State<Calls>, _: Token) {
    calls.fetch_add(1, Ordering::SeqCst);
}

async fn files(State(calls): State<Calls>, body: axum::body::Bytes) -> String {
    calls.fetch_add(1, Ordering::SeqCst);
    body.len().to_string()
}

struct App {
    router: Router,
    calls: Calls,
    reports: Reports,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum With {
    Confirm,
    Layer,
}

fn app(with: With, enforce: bool) -> App {
    let (calls, reports) = (Calls::default(), Reports::default());
    let log = Arc::clone(&reports);
    let jwt = Jwt::new([Algorithm::HS256]).verify_with(|signed| {
        sign(std::str::from_utf8(signed.message).unwrap()) == signed.signature
    });
    let checks = CounterCheck::from_openapi(&document())
        .unwrap()
        .jwt(jwt)
        .unwrap()
        .enforce(enforce)
        .max_body(1000)
        .on_disagreement(move |d| {
            assert_eq!(d.blocked(), enforce);
            let mismatch = d.mismatch();
            log.lock()
                .unwrap()
                .push((mismatch.place().to_owned(), mismatch.rule(), d.blocked()));
        });
    let router = match with {
        With::Confirm => Router::new()
            .route(
                "/users",
                post(checks.confirm("POST /users", create_user).unwrap()),
            )
            .route(
                "/orders/{id}",
                get(checks.confirm("GET /orders/{id}", order).unwrap()),
            )
            .route("/me", get(checks.confirm("GET /me", me).unwrap()))
            .route(
                "/files",
                post(checks.confirm("POST /files", files).unwrap()),
            ),
        With::Layer => Router::new()
            .route("/users", post(create_user))
            .route("/orders/{id}", get(order))
            .route("/me", get(me))
            .route("/files", post(files))
            .layer(checks.layer()),
    };
    App {
        router: router.with_state(Arc::clone(&calls)),
        calls,
        reports,
    }
}

impl App {
    async fn send(&self, request: Request<Body>) -> StatusCode {
        self.router.clone().oneshot(request).await.unwrap().status()
    }

    fn calls(&self) -> usize {
        self.calls.swap(0, Ordering::SeqCst)
    }

    fn reports(&self) -> Vec<(String, Rule, bool)> {
        std::mem::take(&mut self.reports.lock().unwrap())
    }
}

fn users(body: impl Into<Body>) -> Request<Body> {
    Request::post("/users")
        .header("content-type", "application/json")
        .body(body.into())
        .unwrap()
}

fn at(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).unwrap()
}

fn with_token(token: &str) -> Request<Body> {
    let authorization = format!("Bearer {token}");
    Request::get("/me")
        .header("authorization", authorization)
        .body(Body::empty())
        .unwrap()
}

/// What gets past the first check, and what the second one says about it.
fn attacks() -> Vec<(Request<Body>, &'static str, Rule)> {
    let hs256 = r#"{"alg":"HS256"}"#;
    let without_signature = |header| {
        let token = token(header, r#"{"exp":9999999999,"sub":"admin"}"#);
        format!("{}.", token.rsplit_once('.').unwrap().0)
    };
    vec![
        (
            users(r#"{"name":"a","role":"admin"}"#),
            "body/role",
            Rule::Value,
        ),
        // As in CVE-2017-12635: each reader could take a different role.
        (
            users(r#"{"name":"a","role":"reader","role":"editor"}"#),
            "body/role",
            Rule::Duplicate,
        ),
        (
            users(r#"{"name":"a","role":"reader","\u0072ole":"editor"}"#),
            "body/role",
            Rule::Duplicate,
        ),
        (
            users(r#"{"name":"a","role":"reader","is_admin":true}"#),
            "body/*",
            Rule::Unexpected,
        ),
        (
            users(r#"{"name":"a","role":"reader","credits":-5}"#),
            "body/credits",
            Rule::Range,
        ),
        (
            users(r#"{"name":"a","role":"reader","credits":4294967297}"#),
            "body/credits",
            Rule::Range,
        ),
        (
            users(r#"{"name":{"$ne":null},"role":"reader"}"#),
            "body/name",
            Rule::Type,
        ),
        (users(r#"{"role":"reader"}"#), "body/name", Rule::Missing),
        (users("[]"), "body", Rule::Type),
        (at("/orders/..%2f..%2fetc%2fpasswd"), "path id", Rule::Type),
        (at("/orders/1?discount=NaN"), "query discount", Rule::Type),
        (at("/orders/1?discount=100"), "query discount", Rule::Range),
        (
            at("/orders/1?discount=1&discount=99"),
            "query discount",
            Rule::Duplicate,
        ),
        (
            with_token(&without_signature(r#"{"alg":"none"}"#)),
            "token",
            Rule::Algorithm,
        ),
        (
            with_token(&without_signature(hs256)),
            "token",
            Rule::Signature,
        ),
        (
            with_token(&token(hs256, r#"{"exp":1}"#)),
            "token exp",
            Rule::Expired,
        ),
        (with_token(&token(hs256, "{}")), "token exp", Rule::Missing),
        // CVE-2026-25537: a time of another type was treated as if it were not there.
        (
            with_token(&token(hs256, r#"{"exp":"1"}"#)),
            "token exp",
            Rule::Type,
        ),
        (
            with_token(&token(hs256, r#"{"exp":9999999999,"nbf":"9999999999"}"#)),
            "token nbf",
            Rule::Type,
        ),
        (
            with_token(&token(hs256, r#"{"exp":1,"exp":9999999999}"#)),
            "token claims",
            Rule::Duplicate,
        ),
        (
            with_token(&token(r#"{"alg":"HS512"}"#, r#"{"exp":9999999999}"#)),
            "token",
            Rule::Algorithm,
        ),
    ]
}

#[tokio::test]
async fn attacks_that_pass_the_first_check_are_reported() {
    for with in [With::Confirm, With::Layer] {
        let app = app(with, false);
        for (request, place, rule) in attacks() {
            // Nothing changes for the application.
            assert!(
                app.send(request).await.is_success(),
                "{with:?} {place} {rule:?}"
            );
            assert_eq!(app.calls(), 1, "{with:?} {place} {rule:?}");
            assert_eq!(app.reports(), [(place.to_owned(), rule, false)], "{with:?}");
        }
    }
}

#[tokio::test]
async fn attacks_that_pass_the_first_check_are_stopped() {
    for with in [With::Confirm, With::Layer] {
        let app = app(with, true);
        for (request, place, rule) in attacks() {
            let status = app.send(request).await;
            let expected = if place.starts_with("token") { 401 } else { 400 };
            assert_eq!(status, expected, "{with:?} {place} {rule:?}");
            assert_eq!(app.calls(), 0, "the handler ran: {with:?} {place} {rule:?}");
            assert_eq!(app.reports(), [(place.to_owned(), rule, true)], "{with:?}");
        }
    }
}

#[tokio::test]
async fn what_the_first_check_rejects_is_not_a_disagreement() {
    let bad = || {
        [
            (users("{"), StatusCode::BAD_REQUEST),
            (at("/me"), StatusCode::UNAUTHORIZED),
            (
                Request::post("/users").body(Body::from("{}")).unwrap(),
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ),
            (at("/nowhere"), StatusCode::NOT_FOUND),
        ]
    };
    for (with, enforce) in [
        (With::Confirm, true),
        (With::Confirm, false),
        (With::Layer, false),
    ] {
        let app = app(with, enforce);
        for (request, status) in bad() {
            assert_eq!(app.send(request).await, status);
        }
        assert_eq!(
            (app.calls(), app.reports()),
            (0, vec![]),
            "{with:?} {enforce}"
        );
    }
}

#[tokio::test]
async fn valid_requests_go_through() {
    for (with, enforce) in [
        (With::Confirm, true),
        (With::Layer, true),
        (With::Layer, false),
    ] {
        let app = app(with, enforce);
        let good = [
            users(r#"{"name":"José 🌮","role":"editor","credits":1000}"#),
            at("/orders/7?discount=12.5&utm_source=x"),
            with_token(&token(
                r#"{"alg":"HS256","typ":"JWT"}"#,
                r#"{"exp":9999999999,"nbf":1}"#,
            )),
        ];
        let count = good.len();
        for request in good {
            assert!(app.send(request).await.is_success(), "{with:?}");
        }
        assert_eq!((app.calls(), app.reports()), (count, vec![]), "{with:?}");
    }
}

/// A body that arrives in pieces, as from a network.
fn pieces(text: &str, size: usize) -> Body {
    let chunks: Vec<_> = text.as_bytes().chunks(size).map(<[u8]>::to_vec).collect();
    Body::new(Pieces(chunks.into()))
}

struct Pieces(std::collections::VecDeque<Vec<u8>>);

impl http_body::Body for Pieces {
    type Data = bytes::Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<bytes::Bytes>, Self::Error>>> {
        std::task::Poll::Ready(self.0.pop_front().map(|piece| {
            if piece == b"broken" {
                return Err(std::io::Error::other("connection lost"));
            }
            Ok(http_body::Frame::data(piece.into()))
        }))
    }
}

#[tokio::test]
async fn bodies_in_pieces_arrive_complete() {
    let good = r#"{"name":"José","role":"editor"}"#;
    for with in [With::Confirm, With::Layer] {
        let app = app(with, true);
        for size in [1, 7, 1000] {
            assert_eq!(
                app.send(users(pieces(good, size))).await,
                StatusCode::CREATED
            );
        }
        assert_eq!((app.calls(), app.reports()), (3, vec![]));

        assert_ne!(app.send(users(pieces("", 1))).await, StatusCode::CREATED);
        let broken = Body::new(Pieces([b"{".to_vec(), b"broken".to_vec()].into()));
        assert!(app.send(users(broken)).await.is_client_error());
        assert_eq!(app.calls(), 0);
    }
}

#[tokio::test]
async fn a_body_is_not_read_if_the_first_check_already_rejects_the_request() {
    struct Untouchable;
    impl http_body::Body for Untouchable {
        type Data = bytes::Bytes;
        type Error = std::io::Error;

        fn poll_frame(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<http_body::Frame<bytes::Bytes>, Self::Error>>> {
            panic!("the body was read")
        }
    }
    async fn private(_: Token, _: Json<Value>) {}
    let checks = CounterCheck::from_openapi(&document())
        .unwrap()
        .enforce(true);
    let app = Router::new().route(
        "/users",
        post(checks.confirm("POST /users", private).unwrap()),
    );
    let response = app.oneshot(users(Body::new(Untouchable))).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn bodies_that_are_not_checked_are_not_held() {
    let text = "x".repeat(5000);
    for with in [With::Confirm, With::Layer] {
        let app = app(with, true);
        let request = Request::post("/files").header("content-type", "application/octet-stream");
        let response = app
            .router
            .clone()
            .oneshot(request.body(pieces(&text, 100)).unwrap())
            .await;
        let body = axum::body::to_bytes(response.unwrap().into_body(), 100)
            .await
            .unwrap();
        assert_eq!(body, "5000");
        assert_eq!(app.reports(), []);
    }
}

#[tokio::test]
async fn bodies_over_the_limit_arrive_complete_but_are_reported() {
    let body = format!(r#"{{"name":"a","role":"reader"{}}}"#, " ".repeat(5000));
    for with in [With::Confirm, With::Layer] {
        for request in [users(body.clone()), users(pieces(&body, 300))] {
            let app = app(with, false);
            assert_eq!(app.send(request).await, StatusCode::CREATED);
            assert_eq!(app.reports(), [("body".to_owned(), Rule::TooLarge, false)]);
        }
    }
}

#[tokio::test]
async fn literal_paths_go_first_and_head_is_like_get() {
    let parameter = json!([{ "name": "id", "in": "path", "schema": { "type": "integer" } }]);
    let document = json!({ "openapi": "3.1.0", "paths": {
        "/a/{id}": { "get": { "parameters": parameter } },
        "/a/me": { "get": {} },
    }});
    let checks = CounterCheck::from_openapi(&document.to_string())
        .unwrap()
        .enforce(true);
    let app = Router::new()
        .route("/a/{id}", get(async || ()))
        .layer(checks.layer());
    for (method, uri, status) in [
        ("GET", "/a/me", 200),
        ("GET", "/a/1", 200),
        ("GET", "/a/x", 400),
        ("HEAD", "/a/x", 400),
    ] {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(request).await.unwrap().status(),
            status,
            "{method} {uri}"
        );
    }
}

#[test]
fn an_endpoint_that_does_not_exist_is_an_error() {
    let checks = CounterCheck::from_openapi(&document()).unwrap();
    let error = checks.confirm("POST /user", create_user).unwrap_err();
    assert_eq!(error.to_string(), "there is no endpoint POST /user");
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Invoice {
    client_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    amount: f64,
    count: i64,
    small: i8,
    big: u64,
    method: Method,
    lines: Vec<Line>,
    labels: HashMap<String, Option<bool>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind")]
enum Method {
    Cash,
    Card { last_digits: [u8; 4] },
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
enum Line {
    Text(String),
    Product { id: u32, price: f32 },
    Group(Vec<Line>),
}

fn invoice() -> impl Strategy<Value = Invoice> {
    let line = prop_oneof![
        any::<String>().prop_map(Line::Text),
        (any::<u32>(), -1e6_f32..1e6).prop_map(|(id, price)| Line::Product { id, price }),
    ];
    let line = line.prop_recursive(3, 8, 3, |inner| {
        prop::collection::vec(inner, 0..3).prop_map(Line::Group)
    });
    let method = prop_oneof![
        Just(Method::Cash),
        any::<[u8; 4]>().prop_map(|last_digits| Method::Card { last_digits }),
    ];
    let numbers = (-1e300..1e300, any::<i64>(), any::<i8>(), any::<u64>());
    let labels = prop::collection::hash_map(any::<String>(), any::<Option<bool>>(), 0..4);
    (
        any::<String>(),
        any::<Option<String>>(),
        numbers,
        method,
        prop::collection::vec(line, 0..4),
        labels,
    )
        .prop_map(
            |(client_name, note, (amount, count, small, big), method, lines, labels)| Invoice {
                client_name,
                note,
                amount,
                count,
                small,
                big,
                method,
                lines,
                labels,
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, failure_persistence: None, ..ProptestConfig::default() })]

    /// Whatever a type can hold passes the schema of the type: no false alarms.
    #[test]
    fn values_of_a_type_match_its_schema(invoice in invoice()) {
        let schema = serde_json::to_string(&schemars::schema_for!(Invoice)).unwrap();
        let endpoint = counter_check::Endpoint::new().json(&schema).unwrap();
        let checks = CounterCheck::new().endpoint("POST /", endpoint);
        prop_assert_eq!(checks.unchecked().len(), 0, "{:?}", checks.unchecked());
        let (parts, body) = users(Body::empty()).into_parts();
        drop(body);
        for body in [serde_json::to_vec(&invoice).unwrap(), serde_json::to_vec_pretty(&invoice).unwrap()] {
            prop_assert_eq!(checks.check("POST /", &parts, &body), Ok(()));
        }
    }

    #[test]
    fn requests_never_cause_a_panic(uri in "/orders/[!-~]{0,12}(\\?[!-~]{0,20})?", body: Vec<u8>) {
        let checks = CounterCheck::from_openapi(&document()).unwrap();
        if let Ok(request) = Request::get(uri).body(()) {
            let parts = request.into_parts().0;
            for endpoint in ["POST /users", "GET /orders/{id}", "GET /me", "none"] {
                let _ = checks.check(endpoint, &parts, &body);
            }
        }
    }
}
