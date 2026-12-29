# counter-check

**English** · [Español](docs/README.es.md) · [Português](docs/README.pt-BR.md) · [Français](docs/README.fr.md) · [Deutsch](docs/README.de.md) · [日本語](docs/README.ja.md) · [简体中文](docs/README.zh-CN.md)

[![Software License](https://img.shields.io/badge/license-MIT-brightgreen.svg?style=social)](LICENSE)
[![crates.io version](https://img.shields.io/crates/v/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![crates.io downloads](https://img.shields.io/crates/d/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![docs.rs](https://img.shields.io/docsrs/counter-check?style=social&logo=docsdotrs)](https://docs.rs/counter-check)
[![CI](https://img.shields.io/github/actions/workflow/status/fernandodilland/counter-check/ci.yml?style=social&logo=githubactions&label=CI)](https://github.com/fernandodilland/counter-check/actions/workflows/ci.yml)

A second check of the requests that your HTTP endpoints have already accepted, done in
a different way from the first.

Your application validates its requests, and this crate does not replace that. It is a
lifeline: if a vulnerability or a mistake lets a request through the first check, the
second one can still stop it. In a system that works, it never acts.

```text
request ─→ your checks ─→ counter-check ─→ your handler
              │                 │
              └─ 4xx            └─ a disagreement: reported, or stopped
```

**It makes your code more verbose, in exchange for a double confirmation.** If one check
is enough for your application, you do not need it.

## Usage

```sh
cargo add counter-check --features axum-08
```

The rules come from what you already have: an OpenAPI 3 document, or a JSON Schema.
Wrap each handler, whose signature does not change:

```rust
use axum::{Json, Router, routing::post};
use counter_check::{Algorithm, CounterCheck, Error, Jwt};

async fn create_user(Json(user): Json<serde_json::Value>) { /* … */ }

fn app(document: &str) -> Result<Router, Error> {
    let checks = CounterCheck::from_openapi(document)?
        .jwt(Jwt::new([Algorithm::RS256]).issuer("https://auth.example.com").audience("api"))?
        .on_disagreement(|disagreement| eprintln!("ALERT: {disagreement}"));

    Ok(Router::new().route("/users", post(checks.confirm("POST /users", create_user)?)))
}
```

```text
ALERT: POST /users accepted, but body/role is repeated
```

It starts by only reporting. When there are no false alarms, add `.enforce(true)` to stop
those requests with an empty `400` or `401`.

See [`examples/axum.rs`](examples/axum.rs) for a complete server. Without axum, call
`CounterCheck::check` once your application has accepted the request.

## Where the rules come from

| You have | Use |
|---|---|
| [utoipa](https://crates.io/crates/utoipa) or [aide](https://crates.io/crates/aide) | `CounterCheck::from_openapi(&json)` |
| [validator](https://crates.io/crates/validator) or [garde](https://crates.io/crates/garde) | [schemars](https://crates.io/crates/schemars), which reads their attributes, and `Endpoint::json(&schema)` |
| Only a router | `.layer(checks.layer())`, which covers every endpoint of the document at once |

The layer is best for reporting. When it is enforced it acts before your application, so
it also answers ordinary mistakes, with an empty response.

A program cannot see a rule that is only written inside a function, and this crate does
not pretend to. `checks.unchecked()` lists what the document asks for and is not checked.

## How it differs from the first check

| | Usual first check | `counter-check` |
|---|---|---|
| JSON | `serde_json`, into a type | Its own reader, over the bytes, building nothing |
| Numbers | `i64` and `f64` | Compared digit by digit |
| Patterns | `regex` | `regex-lite`, which shares no code with it |
| Repeated names | The last one can win | A disagreement |
| Tokens | A JWT library | Its own decoder, strict about types and repeated claims |
| Dates, identifiers | Parsed into a type | Checked by their shape |

For example, `jsonwebtoken` 10.2.0 accepts a token whose `nbf` is a future time written as
text ([CVE-2026-25537](https://osv.dev/vulnerability/GHSA-h395-gr6q-cpjc), fixed in
10.3.0). `counter-check` refuses it.

The technique is called **design diversity**. The evidence supports it, with a limit:
different versions of a program
[fail together more often than expected](https://doi.org/10.1109/TSE.1986.6312924), so two
checks are not twice as safe. But a simple monitor next to a more complex system
[does help](https://openaccess.city.ac.uk/id/eprint/255/), the more so the less they have
in common.

## Cost

| | First check | Second check |
|---|---|---|
| JSON body of 292 bytes | 2.5 µs | 1.6 µs |
| JSON body of 7 KB | 29 µs | 36 µs |
| JWT with HS256 | 4.8 µs | 2.1 µs |
| JWT with ES256 | 271 µs | 2.2 µs |

The first check is `serde_json` with `validator`, or `jsonwebtoken`. The second one does not
verify the signature here. Measured with
[evenbench](https://github.com/fernandodilland/evenbench) on a computer with some other
load.

## Before you use it

- **Keep the first check.** This one does not know about permissions, or whether
  something exists.
- **It knows no more than the document.** If that is wrong or incomplete, so is the second
  check. For example, `utoipa` does not write the maximum of a `u8`.
- **Signatures are not verified by default.** Only their size is checked. Give
  `Jwt::verify_with` a cryptographic library other than your first one.
- **Validate in extractors or middleware**, not inside the function. `confirm` acts before
  the function runs, so when enforced it would answer those mistakes instead of you.
- **The body is read into memory**, up to 2 MiB by default. Change it with `max_body` to
  match your own limit.
- **Give a `maxLength` to text with a `pattern`.** A pattern over 2 MiB of text can take
  0.2 seconds.
- **`oneOf` is read as `anyOf`**: matching several alternatives is accepted.
- **The HTTP server is the same for both checks.** Mistakes in it are not covered.

## How it is tested

An application whose first check is broken on purpose receives 21 attacks, and all of them
are reported or stopped. The reader and the schemas give the same answers as `serde_json`
and `jsonschema` with thousands of generated cases. Random values of Rust types, sent as
JSON, cause no false alarms.

## Features

| Feature | Adds |
|---|---|
| `axum-08` | `confirm` and `layer`, for axum 0.8 |

The axum version is part of the feature name so that a new axum release can be
supported without breaking this crate's 1.x API.

## Minimum supported Rust version

Rust 1.88.

## Contributing

Bug reports, ideas and pull requests are welcome. Read
[CONTRIBUTING.md](CONTRIBUTING.md) first, and use
[Discussions](https://github.com/fernandodilland/counter-check/discussions) for questions.

## License

[counter-check](https://github.com/fernandodilland/counter-check) is released under the [MIT license](LICENSE).
Copyright (c) 2026 [Fernando Dilland](https://github.com/fernandodilland).
