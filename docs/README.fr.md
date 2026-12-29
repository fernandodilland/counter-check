# counter-check

[English](../README.md) · [Español](README.es.md) · [Português](README.pt-BR.md) · **Français** · [Deutsch](README.de.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

[![Software License](https://img.shields.io/badge/license-MIT-brightgreen.svg?style=social)](../LICENSE)
[![crates.io version](https://img.shields.io/crates/v/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![crates.io downloads](https://img.shields.io/crates/d/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![docs.rs](https://img.shields.io/docsrs/counter-check?style=social&logo=docsdotrs)](https://docs.rs/counter-check)
[![CI](https://img.shields.io/github/actions/workflow/status/fernandodilland/counter-check/ci.yml?style=social&logo=githubactions&label=CI)](https://github.com/fernandodilland/counter-check/actions/workflows/ci.yml)

Une seconde vérification des requêtes que vos endpoints HTTP ont déjà acceptées, effectuée
d'une manière différente de la première.

Votre application valide ses requêtes, et ce crate ne remplace pas cela. C'est une bouée de
sauvetage : si une vulnérabilité ou une erreur laisse passer une requête à la première
vérification, la seconde peut encore l'arrêter. Dans un système qui fonctionne, elle
n'intervient jamais.

```text
request ─→ your checks ─→ counter-check ─→ your handler
              │                 │
              └─ 4xx            └─ a disagreement: reported, or stopped
```

**Il rend votre code plus verbeux, en échange d'une double confirmation.** Si une seule
vérification suffit à votre application, vous n'en avez pas besoin.

## Utilisation

```sh
cargo add counter-check --features axum-08
```

Les règles viennent de ce que vous avez déjà : un document OpenAPI 3 ou un JSON Schema.
Enveloppez chaque handler, dont la signature ne change pas :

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

Au début, il se contente de signaler. Lorsqu'il n'y a plus de fausses alertes, ajoutez
`.enforce(true)` pour arrêter ces requêtes avec un `400` ou un `401` vide.

Consultez [`examples/axum.rs`](../examples/axum.rs) pour voir un serveur complet. Sans axum,
appelez `CounterCheck::check` une fois que votre application a accepté la requête.

## D'où viennent les règles

| Vous avez | Utilisez |
|---|---|
| [utoipa](https://crates.io/crates/utoipa) ou [aide](https://crates.io/crates/aide) | `CounterCheck::from_openapi(&json)` |
| [validator](https://crates.io/crates/validator) ou [garde](https://crates.io/crates/garde) | [schemars](https://crates.io/crates/schemars), qui lit leurs attributs, et `Endpoint::json(&schema)` |
| Seulement un router | `.layer(checks.layer())`, qui couvre d'un coup tous les endpoints du document |

Le layer convient surtout pour signaler. Lorsqu'il est réglé pour bloquer, il agit avant
votre application et répond donc aussi aux erreurs ordinaires, avec une réponse vide.

Un programme ne peut pas voir une règle qui n'est écrite qu'à l'intérieur d'une fonction,
et ce crate ne prétend pas le contraire. `checks.unchecked()` énumère ce que le document
demande et qui n'est pas vérifié.

## En quoi il diffère de la première vérification

| | Première vérification habituelle | `counter-check` |
|---|---|---|
| JSON | `serde_json`, vers un type | Son propre lecteur, sur les octets, sans rien construire |
| Nombres | `i64` et `f64` | Comparés chiffre par chiffre |
| Motifs | `regex` | `regex-lite`, qui ne partage aucun code avec lui |
| Noms répétés | Le dernier peut l'emporter | Un désaccord |
| Tokens | Une bibliothèque JWT | Son propre décodeur, strict sur les types et les claims répétés |
| Dates, identifiants | Convertis en un type | Vérifiés d'après leur forme |

Par exemple, `jsonwebtoken` 10.2.0 accepte un token dont le `nbf` est une date future
écrite sous forme de texte
([CVE-2026-25537](https://osv.dev/vulnerability/GHSA-h395-gr6q-cpjc), corrigé dans la
version 10.3.0). `counter-check` le refuse.

La technique s'appelle la **diversité de conception**. Les travaux publiés la soutiennent,
avec une limite : différentes versions d'un programme
[échouent ensemble plus souvent que prévu](https://doi.org/10.1109/TSE.1986.6312924), donc
deux vérifications ne sont pas deux fois plus sûres. Mais un moniteur simple placé à côté
d'un système plus complexe
[apporte bel et bien une aide](https://openaccess.city.ac.uk/id/eprint/255/), d'autant
plus qu'ils ont peu en commun.

## Coût

| | Première vérification | Seconde vérification |
|---|---|---|
| Corps JSON de 292 octets | 2,5 µs | 1,6 µs |
| Corps JSON de 7 KB | 29 µs | 36 µs |
| JWT avec HS256 | 4,8 µs | 2,1 µs |
| JWT avec ES256 | 271 µs | 2,2 µs |

La première vérification est `serde_json` avec `validator`, ou `jsonwebtoken`. La seconde
ne vérifie pas la signature ici. Mesuré avec
[evenbench](https://github.com/fernandodilland/evenbench) sur un ordinateur soumis à une
certaine charge par ailleurs.

## Avant de l'utiliser

- **Conservez la première vérification.** Celle-ci ignore tout des permissions, et de
  l'existence des choses.
- **Il n'en sait pas plus que le document.** Si celui-ci est faux ou incomplet, la seconde
  vérification l'est aussi. Par exemple, `utoipa` n'écrit pas le maximum d'un `u8`.
- **Les signatures ne sont pas vérifiées par défaut.** Seule leur taille est contrôlée.
  Donnez à `Jwt::verify_with` une autre bibliothèque cryptographique que la première.
- **Validez dans des extracteurs ou un middleware**, pas à l'intérieur de la fonction.
  `confirm` agit avant l'exécution de la fonction : réglé pour bloquer, il répondrait donc
  à ces erreurs à votre place.
- **Le corps est lu en mémoire**, jusqu'à 2 MiB par défaut. Changez cela avec `max_body`
  pour l'aligner sur votre propre limite.
- **Donnez un `maxLength` au texte qui a un `pattern`.** Un motif appliqué à 2 MiB de
  texte peut prendre 0,2 seconde.
- **`oneOf` est lu comme `anyOf`** : une valeur correspondant à plusieurs alternatives est
  acceptée.
- **Le serveur HTTP est le même pour les deux vérifications.** Ses erreurs ne sont pas
  couvertes.

## Comment il est testé

Une application dont la première vérification est cassée volontairement reçoit
21 attaques, et toutes sont signalées ou arrêtées. Le lecteur et les schémas donnent les
mêmes réponses que `serde_json` et `jsonschema` sur des milliers de cas générés. Des
valeurs aléatoires de types Rust, envoyées en JSON, ne provoquent aucune fausse alerte.

## Fonctionnalités

| Fonctionnalité | Ajoute |
|---|---|
| `axum-08` | `confirm` et `layer`, pour axum 0.8 |

La version d'axum fait partie du nom de la fonctionnalité afin qu'une nouvelle version
d'axum puisse être prise en charge sans casser l'API 1.x de ce crate.

## Version minimale de Rust prise en charge

Rust 1.88.

## Contribuer

Les signalements de bugs, les idées et les pull requests sont les bienvenus.
Lisez d'abord [CONTRIBUTING.md](../CONTRIBUTING.md), et utilisez les
[Discussions](https://github.com/fernandodilland/counter-check/discussions) pour
vos questions.

## Licence

[counter-check](https://github.com/fernandodilland/counter-check) est distribué
sous la [licence MIT](../LICENSE).
Copyright (c) 2026 [Fernando Dilland](https://github.com/fernandodilland).
