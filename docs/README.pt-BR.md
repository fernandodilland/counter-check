# counter-check

[English](../README.md) · [Español](README.es.md) · **Português** · [Français](README.fr.md) · [Deutsch](README.de.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

[![Software License](https://img.shields.io/badge/license-MIT-brightgreen.svg?style=social)](../LICENSE)
[![crates.io version](https://img.shields.io/crates/v/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![crates.io downloads](https://img.shields.io/crates/d/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![docs.rs](https://img.shields.io/docsrs/counter-check?style=social&logo=docsdotrs)](https://docs.rs/counter-check)
[![CI](https://img.shields.io/github/actions/workflow/status/fernandodilland/counter-check/ci.yml?style=social&logo=githubactions&label=CI)](https://github.com/fernandodilland/counter-check/actions/workflows/ci.yml)

Uma segunda verificação das requisições que seus endpoints HTTP já aceitaram, feita de um
jeito diferente da primeira.

Sua aplicação valida as requisições dela, e este crate não substitui isso. Ele é um bote
salva-vidas: se uma vulnerabilidade ou um erro deixar uma requisição passar pela primeira
verificação, a segunda ainda pode barrá-la. Em um sistema que funciona, ele nunca age.

```text
request ─→ your checks ─→ counter-check ─→ your handler
              │                 │
              └─ 4xx            └─ a disagreement: reported, or stopped
```

**Ele deixa seu código mais verboso, em troca de uma dupla confirmação.** Se uma
verificação basta para sua aplicação, você não precisa dele.

## Uso

```sh
cargo add counter-check --features axum-08
```

As regras vêm do que você já tem: um documento OpenAPI 3 ou um JSON Schema. Envolva cada
handler, cuja assinatura não muda:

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

No começo ele apenas reporta. Quando não houver mais alarmes falsos, adicione
`.enforce(true)` para barrar essas requisições com um `400` ou `401` vazio.

Veja [`examples/axum.rs`](../examples/axum.rs) para um servidor completo. Sem o axum, chame
`CounterCheck::check` depois que sua aplicação tiver aceitado a requisição.

## De onde vêm as regras

| Você tem | Use |
|---|---|
| [utoipa](https://crates.io/crates/utoipa) ou [aide](https://crates.io/crates/aide) | `CounterCheck::from_openapi(&json)` |
| [validator](https://crates.io/crates/validator) ou [garde](https://crates.io/crates/garde) | [schemars](https://crates.io/crates/schemars), que lê os atributos deles, e `Endpoint::json(&schema)` |
| Apenas um router | `.layer(checks.layer())`, que cobre de uma vez todos os endpoints do documento |

O layer é a melhor opção para reportar. Quando está configurado para barrar, ele age antes
da sua aplicação, então também responde aos erros comuns, com uma resposta vazia.

Um programa não consegue ver uma regra que só está escrita dentro de uma função, e este
crate não finge que consegue. `checks.unchecked()` lista o que o documento pede e não é
verificado.

## Como difere da primeira verificação

| | Primeira verificação usual | `counter-check` |
|---|---|---|
| JSON | `serde_json`, para um tipo | Um leitor próprio, sobre os bytes, sem construir nada |
| Números | `i64` e `f64` | Comparados dígito a dígito |
| Padrões | `regex` | `regex-lite`, que não compartilha código com ele |
| Nomes repetidos | O último pode vencer | Uma divergência |
| Tokens | Uma biblioteca de JWT | Um decodificador próprio, rigoroso com tipos e claims repetidas |
| Datas, identificadores | Convertidos para um tipo | Verificados pelo formato |

Por exemplo, o `jsonwebtoken` 10.2.0 aceita um token cujo `nbf` é um horário futuro
escrito como texto ([CVE-2026-25537](https://osv.dev/vulnerability/GHSA-h395-gr6q-cpjc),
corrigido na 10.3.0). O `counter-check` o recusa.

A técnica se chama **diversidade de projeto**. As evidências a sustentam, com uma
ressalva: versões diferentes de um programa
[falham juntas com mais frequência do que o esperado](https://doi.org/10.1109/TSE.1986.6312924),
então duas verificações não são duas vezes mais seguras. Mas um monitor simples ao lado de
um sistema mais complexo [de fato ajuda](https://openaccess.city.ac.uk/id/eprint/255/),
tanto mais quanto menos os dois tiverem em comum.

## Custo

| | Primeira verificação | Segunda verificação |
|---|---|---|
| Corpo JSON de 292 bytes | 2,5 µs | 1,6 µs |
| Corpo JSON de 7 KB | 29 µs | 36 µs |
| JWT com HS256 | 4,8 µs | 2,1 µs |
| JWT com ES256 | 271 µs | 2,2 µs |

A primeira verificação é o `serde_json` com `validator`, ou o `jsonwebtoken`. A segunda
não verifica a assinatura aqui. Medido com o
[evenbench](https://github.com/fernandodilland/evenbench) em um computador com um pouco de
outra carga.

## Antes de usar

- **Mantenha a primeira verificação.** Esta não sabe nada de permissões, nem se algo
  existe.
- **Ele não sabe mais do que o documento.** Se o documento está errado ou incompleto, a
  segunda verificação também estará. Por exemplo, o `utoipa` não escreve o máximo de um
  `u8`.
- **As assinaturas não são verificadas por padrão.** Apenas o tamanho delas é conferido.
  Dê a `Jwt::verify_with` uma biblioteca criptográfica diferente da sua primeira.
- **Valide em extractors ou middleware**, não dentro da função. `confirm` age antes de a
  função rodar, então, quando configurado para barrar, ele responderia a esses erros no
  seu lugar.
- **O corpo é lido para a memória**, até 2 MiB por padrão. Altere com `max_body` para
  igualar ao seu próprio limite.
- **Defina um `maxLength` para texto com um `pattern`.** Um padrão sobre 2 MiB de texto
  pode levar 0,2 segundo.
- **`oneOf` é lido como `anyOf`**: corresponder a várias alternativas é aceito.
- **O servidor HTTP é o mesmo para as duas verificações.** Os erros nele não são cobertos.

## Como é testado

Uma aplicação cuja primeira verificação foi quebrada de propósito recebe 21 ataques, e
todos são reportados ou barrados. O leitor e os schemas dão as mesmas respostas que o
`serde_json` e o `jsonschema` em milhares de casos gerados. Valores aleatórios de tipos
Rust, enviados como JSON, não causam alarmes falsos.

## Features

| Feature | O que adiciona |
|---|---|
| `axum-08` | `confirm` e `layer`, para o axum 0.8 |

A versão do axum faz parte do nome da feature para que uma nova versão do axum possa ser
suportada sem quebrar a API 1.x deste crate.

## Versão mínima de Rust suportada

Rust 1.88.

## Como contribuir

Relatos de bugs, ideias e pull requests são bem-vindos. Leia primeiro o
[CONTRIBUTING.md](../CONTRIBUTING.md) e use as
[Discussions](https://github.com/fernandodilland/counter-check/discussions) para
perguntas.

## Licença

O [counter-check](https://github.com/fernandodilland/counter-check) é distribuído
sob a [licença MIT](../LICENSE).
Copyright (c) 2026 [Fernando Dilland](https://github.com/fernandodilland).
