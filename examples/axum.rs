//! A server whose requests are checked twice.
//!
//! ```sh
//! cargo run --example axum --features axum-08
//! curl localhost:3000/users --json '{"name":"Ana","role":"reader"}'
//! curl localhost:3000/users --json '{"name":"Ana","role":"admin"}'
//! ```
use axum::{Json, Router, http::StatusCode, routing::post};
use counter_check::CounterCheck;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct NewUser {
    name: String,
    /// A mistake: any role is accepted. The document knows which ones exist.
    role: String,
}

async fn create_user(Json(user): Json<NewUser>) -> StatusCode {
    println!("creating {} as {}", user.name, user.role);
    StatusCode::CREATED
}

const DOCUMENT: &str = r#"{
    "openapi": "3.1.0",
    "paths": { "/users": { "post": { "requestBody": { "required": true, "content": {
        "application/json": { "schema": {
            "type": "object",
            "required": ["name", "role"],
            "properties": {
                "name": { "type": "string", "minLength": 1, "maxLength": 80 },
                "role": { "enum": ["reader", "editor"] }
            }
        }}
    }}}}}
}"#;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let checks = CounterCheck::from_openapi(DOCUMENT)?
        .on_disagreement(|disagreement| eprintln!("ALERT: {disagreement}"))
        .enforce(true);

    for rule in checks.unchecked() {
        println!("not checked twice: {rule}");
    }

    let create_user = checks.confirm("POST /users", create_user)?;
    let app = Router::new().route("/users", post(create_user));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    println!("listening on http://127.0.0.1:3000/users");
    axum::serve(listener, app).await?;
    Ok(())
}
