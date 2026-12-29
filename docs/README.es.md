# counter-check

[English](../README.md) · **Español** · [Português](README.pt-BR.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

[![Software License](https://img.shields.io/badge/license-MIT-brightgreen.svg?style=social)](../LICENSE)
[![crates.io version](https://img.shields.io/crates/v/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![crates.io downloads](https://img.shields.io/crates/d/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![docs.rs](https://img.shields.io/docsrs/counter-check?style=social&logo=docsdotrs)](https://docs.rs/counter-check)
[![CI](https://img.shields.io/github/actions/workflow/status/fernandodilland/counter-check/ci.yml?style=social&logo=githubactions&label=CI)](https://github.com/fernandodilland/counter-check/actions/workflows/ci.yml)

Una segunda revisión de las peticiones que tus endpoints HTTP ya aceptaron, hecha de una
forma distinta a la primera.

Tu aplicación valida sus peticiones, y este crate no reemplaza eso. Es un salvavidas: si
una vulnerabilidad o un error deja que una petición pase la primera revisión, la segunda
todavía puede detenerla. En un sistema que funciona, nunca actúa.

```text
request ─→ your checks ─→ counter-check ─→ your handler
              │                 │
              └─ 4xx            └─ a disagreement: reported, or stopped
```

**Hace tu código más extenso, a cambio de una doble confirmación.** Si a tu aplicación le
basta con una revisión, no lo necesitas.

## Uso

```sh
cargo add counter-check --features axum-08
```

Las reglas salen de lo que ya tienes: un documento OpenAPI 3 o un JSON Schema. Envuelve
cada handler, cuya firma no cambia:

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

Al principio solo reporta. Cuando ya no haya falsas alarmas, agrega `.enforce(true)` para
detener esas peticiones con un `400` o un `401` vacío.

Consulta [`examples/axum.rs`](../examples/axum.rs) para ver un servidor completo. Sin axum,
llama a `CounterCheck::check` una vez que tu aplicación haya aceptado la petición.

## De dónde salen las reglas

| Tienes | Usa |
|---|---|
| [utoipa](https://crates.io/crates/utoipa) o [aide](https://crates.io/crates/aide) | `CounterCheck::from_openapi(&json)` |
| [validator](https://crates.io/crates/validator) o [garde](https://crates.io/crates/garde) | [schemars](https://crates.io/crates/schemars), que lee sus atributos, y `Endpoint::json(&schema)` |
| Solo un router | `.layer(checks.layer())`, que cubre a la vez todos los endpoints del documento |

El layer es lo mejor para reportar. Cuando está configurado para detener, actúa antes que
tu aplicación, así que también contesta los errores comunes, con una respuesta vacía.

Un programa no puede ver una regla que solo está escrita dentro de una función, y este
crate no finge que sí. `checks.unchecked()` enlista lo que el documento pide y no se
revisa.

## En qué se distingue de la primera revisión

| | Primera revisión habitual | `counter-check` |
|---|---|---|
| JSON | `serde_json`, hacia un tipo | Su propio lector, sobre los bytes, sin construir nada |
| Números | `i64` y `f64` | Comparados dígito por dígito |
| Patrones | `regex` | `regex-lite`, que no comparte código con él |
| Nombres repetidos | Puede ganar el último | Una discrepancia |
| Tokens | Una biblioteca de JWT | Su propio decodificador, estricto con los tipos y los claims repetidos |
| Fechas, identificadores | Se convierten a un tipo | Se revisan por su forma |

Por ejemplo, `jsonwebtoken` 10.2.0 acepta un token cuyo `nbf` es una fecha futura escrita
como texto ([CVE-2026-25537](https://osv.dev/vulnerability/GHSA-h395-gr6q-cpjc),
corregido en 10.3.0). `counter-check` lo rechaza.

La técnica se llama **diversidad de diseño**. La evidencia la respalda, con un límite: las
distintas versiones de un programa
[fallan juntas más seguido de lo esperado](https://doi.org/10.1109/TSE.1986.6312924), así
que dos revisiones no son el doble de seguras. Pero un monitor sencillo junto a un sistema
más complejo [sí ayuda](https://openaccess.city.ac.uk/id/eprint/255/), más entre menos
tengan en común.

## Costo

| | Primera revisión | Segunda revisión |
|---|---|---|
| Cuerpo JSON de 292 bytes | 2.5 µs | 1.6 µs |
| Cuerpo JSON de 7 KB | 29 µs | 36 µs |
| JWT con HS256 | 4.8 µs | 2.1 µs |
| JWT con ES256 | 271 µs | 2.2 µs |

La primera revisión es `serde_json` con `validator`, o `jsonwebtoken`. La segunda no
verifica aquí la firma. Medido con
[evenbench](https://github.com/fernandodilland/evenbench) en una computadora con algo de
otra carga.

## Antes de usarlo

- **Conserva la primera revisión.** Esta no sabe de permisos ni si algo existe.
- **No sabe más que el documento.** Si está mal o incompleto, la segunda revisión también.
  Por ejemplo, `utoipa` no escribe el máximo de un `u8`.
- **Las firmas no se verifican de forma predeterminada.** Solo se revisa su tamaño. Dale a
  `Jwt::verify_with` una biblioteca criptográfica distinta de la primera.
- **Valida en extractores o middleware**, no dentro de la función. `confirm` actúa antes
  de que la función se ejecute, así que, cuando está configurado para detener, contestaría
  esos errores en tu lugar.
- **El cuerpo se lee en memoria**, hasta 2 MiB de forma predeterminada. Cámbialo con
  `max_body` para que coincida con tu propio límite.
- **Ponle un `maxLength` al texto que tenga un `pattern`.** Un patrón sobre 2 MiB de texto
  puede tardar 0.2 segundos.
- **`oneOf` se lee como `anyOf`**: se acepta que coincidan varias alternativas.
- **El servidor HTTP es el mismo para las dos revisiones.** Sus errores no quedan
  cubiertos.

## Cómo se prueba

Una aplicación cuya primera revisión está rota a propósito recibe 21 ataques, y todos se
reportan o se detienen. El lector y los esquemas dan las mismas respuestas que
`serde_json` y `jsonschema` con miles de casos generados. Los valores aleatorios de tipos
de Rust, enviados como JSON, no causan falsas alarmas.

## Opciones

| Opción | Agrega |
|---|---|
| `axum-08` | `confirm` y `layer`, para axum 0.8 |

La versión de axum es parte del nombre de la opción para que se pueda soportar una nueva
versión de axum sin romper la API 1.x de este crate.

## Versión mínima de Rust

Rust 1.88.

## Cómo contribuir

Los reportes de errores, las ideas y los pull requests son bienvenidos. Primero
lee [CONTRIBUTING.md](../CONTRIBUTING.md), y usa
[Discussions](https://github.com/fernandodilland/counter-check/discussions) para las preguntas.

## Licencia

[counter-check](https://github.com/fernandodilland/counter-check) se publica bajo la [licencia MIT](../LICENSE).
Copyright (c) 2026 [Fernando Dilland](https://github.com/fernandodilland).
