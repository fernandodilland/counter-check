# counter-check

[English](../README.md) · [Español](README.es.md) · [Português](README.pt-BR.md) · [Français](README.fr.md) · **Deutsch** · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

[![Software License](https://img.shields.io/badge/license-MIT-brightgreen.svg?style=social)](../LICENSE)
[![crates.io version](https://img.shields.io/crates/v/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![crates.io downloads](https://img.shields.io/crates/d/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![docs.rs](https://img.shields.io/docsrs/counter-check?style=social&logo=docsdotrs)](https://docs.rs/counter-check)
[![CI](https://img.shields.io/github/actions/workflow/status/fernandodilland/counter-check/ci.yml?style=social&logo=githubactions&label=CI)](https://github.com/fernandodilland/counter-check/actions/workflows/ci.yml)

Eine zweite Prüfung der Requests, die deine HTTP-Endpunkte bereits angenommen haben,
durchgeführt auf andere Weise als die erste.

Deine Anwendung validiert ihre Requests, und diese Crate ersetzt das nicht. Sie ist
eine Rettungsleine: Lässt eine Sicherheitslücke oder ein Fehler einen Request durch die
erste Prüfung, kann die zweite ihn noch aufhalten. In einem System, das funktioniert,
greift sie nie ein.

```text
request ─→ your checks ─→ counter-check ─→ your handler
              │                 │
              └─ 4xx            └─ a disagreement: reported, or stopped
```

**Sie macht deinen Code ausführlicher, im Tausch gegen eine doppelte Bestätigung.** Wenn
für deine Anwendung eine Prüfung genügt, brauchst du sie nicht.

## Verwendung

```sh
cargo add counter-check --features axum-08
```

Die Regeln stammen aus dem, was du schon hast: einem OpenAPI-3-Dokument oder einem
JSON Schema. Umschließe jeden Handler, dessen Signatur sich nicht ändert:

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

Anfangs meldet sie nur. Wenn es keine Fehlalarme gibt, füge `.enforce(true)` hinzu, um
solche Requests mit einem leeren `400` oder `401` abzuweisen.

Einen vollständigen Server zeigt [`examples/axum.rs`](../examples/axum.rs). Ohne axum rufst
du `CounterCheck::check` auf, sobald deine Anwendung den Request angenommen hat.

## Woher die Regeln kommen

| Du hast | Verwende |
|---|---|
| [utoipa](https://crates.io/crates/utoipa) oder [aide](https://crates.io/crates/aide) | `CounterCheck::from_openapi(&json)` |
| [validator](https://crates.io/crates/validator) oder [garde](https://crates.io/crates/garde) | [schemars](https://crates.io/crates/schemars), das deren Attribute liest, und `Endpoint::json(&schema)` |
| Nur einen Router | `.layer(checks.layer())`, das alle Endpunkte des Dokuments auf einmal abdeckt |

Der Layer eignet sich am besten zum Melden. Wird er erzwungen, greift er vor deiner
Anwendung ein und beantwortet daher auch gewöhnliche Fehler, mit einer leeren Antwort.

Ein Programm kann eine Regel nicht sehen, die nur innerhalb einer Funktion steht, und
diese Crate gibt nichts anderes vor. `checks.unchecked()` listet auf, was das Dokument
verlangt und nicht geprüft wird.

## Worin sie sich von der ersten Prüfung unterscheidet

| | Übliche erste Prüfung | `counter-check` |
|---|---|---|
| JSON | `serde_json`, in einen Typ | Ein eigener Reader, direkt über die Bytes, ohne etwas aufzubauen |
| Zahlen | `i64` und `f64` | Ziffer für Ziffer verglichen |
| Patterns | `regex` | `regex-lite`, das keinen Code damit teilt |
| Wiederholte Namen | Der letzte kann gewinnen | Eine Abweichung |
| Tokens | Eine JWT-Bibliothek | Ein eigener Decoder, streng bei Typen und wiederholten Claims |
| Datumsangaben, Bezeichner | In einen Typ geparst | Anhand ihrer Form geprüft |

So akzeptiert etwa `jsonwebtoken` 10.2.0 ein Token, dessen `nbf` ein als Text
geschriebener Zeitpunkt in der Zukunft ist
([CVE-2026-25537](https://osv.dev/vulnerability/GHSA-h395-gr6q-cpjc), behoben in
10.3.0). `counter-check` weist es ab.

Die Technik heißt **Design-Diversität**. Die Forschung stützt sie, mit einer
Einschränkung: Verschiedene Versionen eines Programms
[fallen häufiger gemeinsam aus als erwartet](https://doi.org/10.1109/TSE.1986.6312924),
zwei Prüfungen sind also nicht doppelt so sicher. Ein einfacher Monitor neben einem
komplexeren System
[hilft aber tatsächlich](https://openaccess.city.ac.uk/id/eprint/255/), und zwar umso
mehr, je weniger die beiden gemeinsam haben.

## Kosten

| | Erste Prüfung | Zweite Prüfung |
|---|---|---|
| JSON-Body mit 292 Bytes | 2,5 µs | 1,6 µs |
| JSON-Body mit 7 KB | 29 µs | 36 µs |
| JWT mit HS256 | 4,8 µs | 2,1 µs |
| JWT mit ES256 | 271 µs | 2,2 µs |

Die erste Prüfung ist `serde_json` mit `validator` beziehungsweise `jsonwebtoken`. Die
zweite verifiziert hier die Signatur nicht. Gemessen mit
[evenbench](https://github.com/fernandodilland/evenbench) auf einem Rechner mit etwas
anderer Last.

## Bevor du sie verwendest

- **Behalte die erste Prüfung.** Diese hier weiß nichts über Berechtigungen oder
  darüber, ob etwas existiert.
- **Sie weiß nicht mehr als das Dokument.** Ist es falsch oder unvollständig, ist es die
  zweite Prüfung auch. Zum Beispiel schreibt `utoipa` das Maximum eines `u8` nicht
  hinein.
- **Signaturen werden standardmäßig nicht verifiziert.** Geprüft wird nur ihre Größe.
  Gib `Jwt::verify_with` eine andere kryptografische Bibliothek als deine erste.
- **Validiere in Extractors oder Middleware**, nicht innerhalb der Funktion. `confirm`
  greift ein, bevor die Funktion läuft, und würde daher im erzwingenden Modus diese
  Fehler an deiner Stelle beantworten.
- **Der Body wird in den Speicher gelesen**, standardmäßig bis zu 2 MiB. Ändere das mit
  `max_body` passend zu deinem eigenen Limit.
- **Gib Text mit einem `pattern` eine `maxLength`.** Ein Pattern über 2 MiB Text kann
  0,2 Sekunden dauern.
- **`oneOf` wird wie `anyOf` gelesen**: Passen mehrere Alternativen, wird das akzeptiert.
- **Der HTTP-Server ist für beide Prüfungen derselbe.** Fehler darin sind nicht
  abgedeckt.

## Wie sie getestet wird

Eine Anwendung, deren erste Prüfung absichtlich defekt ist, erhält 21 Angriffe, und alle
werden gemeldet oder aufgehalten. Der Reader und die Schemas liefern bei Tausenden
generierter Fälle dieselben Ergebnisse wie `serde_json` und `jsonschema`. Als JSON
gesendete Zufallswerte von Rust-Typen lösen keine Fehlalarme aus.

## Features

| Feature | Ergänzt |
|---|---|
| `axum-08` | `confirm` und `layer`, für axum 0.8 |

Die axum-Version ist Teil des Feature-Namens, damit eine neue axum-Version unterstützt
werden kann, ohne die 1.x-API dieser Crate zu brechen.

## Minimal unterstützte Rust-Version

Rust 1.88.

## Mitwirken

Fehlerberichte, Ideen und Pull Requests sind willkommen. Lies zuerst
[CONTRIBUTING.md](../CONTRIBUTING.md) und nutze die
[Discussions](https://github.com/fernandodilland/counter-check/discussions) für
Fragen.

## Lizenz

[counter-check](https://github.com/fernandodilland/counter-check) wird unter der
[MIT-Lizenz](../LICENSE) veröffentlicht.
Copyright (c) 2026 [Fernando Dilland](https://github.com/fernandodilland).
