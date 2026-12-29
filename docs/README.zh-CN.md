# counter-check

[English](../README.md) · [Español](README.es.md) · [Português](README.pt-BR.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · [日本語](README.ja.md) · **简体中文**

[![Software License](https://img.shields.io/badge/license-MIT-brightgreen.svg?style=social)](../LICENSE)
[![crates.io version](https://img.shields.io/crates/v/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![crates.io downloads](https://img.shields.io/crates/d/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![docs.rs](https://img.shields.io/docsrs/counter-check?style=social&logo=docsdotrs)](https://docs.rs/counter-check)
[![CI](https://img.shields.io/github/actions/workflow/status/fernandodilland/counter-check/ci.yml?style=social&logo=githubactions&label=CI)](https://github.com/fernandodilland/counter-check/actions/workflows/ci.yml)

对 HTTP 端点已经接受的请求做第二次检查，并采用与第一次不同的实现方式。

你的应用会校验自己的请求，这个 crate 并不取代这一步。它是一根救命绳：如果某个漏洞或错误让请求通过了第一次检查，第二次检查仍有机会拦住它。在运转正常的系统里，它永远不会出手。

```text
request ─→ your checks ─→ counter-check ─→ your handler
              │                 │
              └─ 4xx            └─ a disagreement: reported, or stopped
```

**它让你的代码更啰嗦，换来的是双重确认**。如果一次检查对你的应用已经足够，你就不需要它。

## 用法

```sh
cargo add counter-check --features axum-08
```

规则来自你已有的东西：一份 OpenAPI 3 文档，或一个 JSON Schema。包装每个处理函数即可，函数签名保持不变：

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

它一开始只做报告。确认没有误报后，添加 `.enforce(true)`，即可用空的 `400` 或 `401` 拦截这些请求。

完整的服务器示例见 [`examples/axum.rs`](../examples/axum.rs)。如果不使用 axum，请在应用接受请求之后调用 `CounterCheck::check`。

## 规则从哪里来

| 你已有 | 使用方式 |
|---|---|
| [utoipa](https://crates.io/crates/utoipa) 或 [aide](https://crates.io/crates/aide) | `CounterCheck::from_openapi(&json)` |
| [validator](https://crates.io/crates/validator) 或 [garde](https://crates.io/crates/garde) | [schemars](https://crates.io/crates/schemars)（它会读取这些库的属性），加上 `Endpoint::json(&schema)` |
| 只有一个路由器 | `.layer(checks.layer())`，一次覆盖文档中的所有端点 |

这个层最适合用于报告。启用强制模式后，它会先于你的应用执行，因此普通的输入错误也会由它以空响应答复。

只写在函数内部的规则，程序是看不到的，这个 crate 也不假装能看到。`checks.unchecked()` 会列出文档有要求但未被检查的内容。

## 与第一次检查有何不同

| | 常见的第一次检查 | `counter-check` |
|---|---|---|
| JSON | `serde_json`，解析为某个类型 | 自带的读取器，直接读字节，不构建任何对象 |
| 数字 | `i64` 和 `f64` | 逐位比较 |
| 正则模式 | `regex` | `regex-lite`，与前者不共享任何代码 |
| 重复的名称 | 可能以最后一个为准 | 视为分歧 |
| 令牌 | 某个 JWT 库 | 自带的解码器，对类型和重复声明要求严格 |
| 日期、标识符 | 解析为某个类型 | 按格式检查 |

例如，`jsonwebtoken` 10.2.0 会接受 `nbf` 为文本形式的未来时间的令牌（[CVE-2026-25537](https://osv.dev/vulnerability/GHSA-h395-gr6q-cpjc)，已在 10.3.0 中修复）。`counter-check` 会拒绝它。

这种技术称为**设计多样性**。研究证据支持它，但有局限：同一程序的不同版本[同时失效的频率高于预期](https://doi.org/10.1109/TSE.1986.6312924)，所以两次检查并不意味着安全性翻倍。不过，在较复杂的系统旁放一个简单的监视器[确实有帮助](https://openaccess.city.ac.uk/id/eprint/255/)，而且两者的共同点越少，帮助越大。

## 开销

| | 第一次检查 | 第二次检查 |
|---|---|---|
| 292 字节的 JSON 请求体 | 2.5 µs | 1.6 µs |
| 7 KB 的 JSON 请求体 | 29 µs | 36 µs |
| 使用 HS256 的 JWT | 4.8 µs | 2.1 µs |
| 使用 ES256 的 JWT | 271 µs | 2.2 µs |

第一次检查是 `serde_json` 配合 `validator`，或 `jsonwebtoken`。这里的第二次检查不验证签名。使用 [evenbench](https://github.com/fernandodilland/evenbench) 在一台带有一些其他负载的计算机上测量。

## 使用之前

- **保留第一次检查**。这一次检查不了解权限，也不知道某个对象是否存在。
- **它知道的不会多于文档**。如果文档有错或不完整，第二次检查也一样。例如，`utoipa` 不会写出 `u8` 的最大值。
- **默认不验证签名**。只检查它们的大小。请给 `Jwt::verify_with` 传入一个与第一次检查不同的密码学库。
- **请在提取器或中间件中做校验**，而不是在函数内部。`confirm` 在函数运行之前执行，因此在强制模式下，这些错误会由它代替你来答复。
- **请求体会读入内存**，默认最多 2 MiB。请用 `max_body` 调整，使其与你自己的限制一致。
- **为带 `pattern` 的文本设置 `maxLength`**。对 2 MiB 的文本匹配一个模式可能需要 0.2 秒。
- **`oneOf` 按 `anyOf` 处理**：同时匹配多个备选项也会被接受。
- **两次检查使用同一个 HTTP 服务器**。服务器本身的错误不在覆盖范围内。

## 它是如何测试的

一个第一次检查被故意写坏的应用会收到 21 种攻击，全部都被报告或拦截。读取器和模式校验在数千个生成的用例上与 `serde_json` 和 `jsonschema` 给出相同的结果。以 JSON 发送的 Rust 类型随机值不会引起误报。

## Features

| Feature | 添加的内容 |
|---|---|
| `axum-08` | 面向 axum 0.8 的 `confirm` 和 `layer` |

feature 名称中包含 axum 版本，这样就能在不破坏本 crate 1.x API 的情况下支持 axum 的新版本。

## 最低支持的 Rust 版本

Rust 1.88。

## 参与贡献

欢迎提交 bug 报告、想法和 pull request。请先阅读 [CONTRIBUTING.md](../CONTRIBUTING.md)，有问题请到 [Discussions](https://github.com/fernandodilland/counter-check/discussions) 提问。

## 许可证

[counter-check](https://github.com/fernandodilland/counter-check) 基于 [MIT 许可证](../LICENSE)发布。Copyright (c) 2026 [Fernando Dilland](https://github.com/fernandodilland)。
