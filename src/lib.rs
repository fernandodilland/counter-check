//! A second check of the requests that your HTTP endpoints have already accepted.
//!
//! Your application validates its requests, and this crate does not replace that. It
//! repeats the work **in another way**, so that a mistake or a vulnerability in the
//! first check is not enough to let a request through. In a system that works, it never
//! acts.
//!
//! ```
//! use counter_check::{CounterCheck, Rule};
//!
//! let checks = CounterCheck::from_openapi(r##"{
//!     "openapi": "3.1.0",
//!     "paths": { "/users": { "post": { "requestBody": { "content": { "application/json": {
//!         "schema": {
//!             "type": "object",
//!             "properties": { "role": { "enum": ["reader", "editor"] } }
//!         }
//!     }}}}}}
//! }"##)?;
//!
//! let (request, body) = http::Request::post("/users")
//!     .header("content-type", "application/json")
//!     .body(r#"{ "role": "reader", "role": "admin" }"#)?
//!     .into_parts();
//!
//! let mismatch = checks.check("POST /users", &request, body.as_bytes()).unwrap_err();
//! assert_eq!(mismatch.rule(), Rule::Duplicate);
//! assert_eq!(mismatch.to_string(), "body/role is repeated");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Another way
//!
//! | | Usual first check | This crate |
//! |---|---|---|
//! | JSON | `serde_json`, into a type | Reads the bytes where they are, building nothing |
//! | Rules | Attributes in Rust | The JSON Schema or the `OpenAPI` document |
//! | Numbers | `i64`, `f64` | Digit by digit |
//! | Patterns | `regex` | `regex-lite`, which shares no code with it |
//! | Repeated names | The last one can win | An error |
//! | JWT | A library | Its own decoder, stricter about claims of another type |
//!
//! The technique is known as *design diversity*. It reduces the failures that both
//! checks have in common, but it does not make them independent: if the document is
//! wrong, both can be.
//!
//! # With axum
//!
//! With the `axum-08` feature, [`CounterCheck::confirm`] wraps a handler, and
//! [`CounterCheck::layer`] a whole router.
//!
//! # Limitations
//!
//! - It does not know what the application checks on its own, such as permissions or
//!   whether something exists.
//! - What it does not understand of the document is listed by
//!   [`CounterCheck::unchecked`], never silently ignored.
//! - Signatures are only verified with [`Jwt::verify_with`].
//! - The HTTP server is the same for both checks.
#![cfg_attr(docsrs, feature(doc_cfg))]
// Nothing that a client sends may cause a panic.
#![cfg_attr(
    not(test),
    warn(
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::string_slice,
        clippy::unwrap_used
    )
)]

#[cfg(feature = "axum-08")]
mod axum;
mod checks;
mod decimal;
mod document;
mod endpoint;
mod error;
mod format;
mod json;
mod jwt;
mod mismatch;
mod schema;
mod text;
mod walk;

#[cfg(feature = "axum-08")]
pub use crate::axum::{Confirmed, Watch, WatchLayer};
pub use checks::{CounterCheck, Disagreement};
pub use endpoint::Endpoint;
pub use error::Error;
pub use jwt::{Algorithm, Jwt, Signed};
pub use mismatch::{Mismatch, Rule};

#[cfg(all(doctest, feature = "axum-08"))]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
