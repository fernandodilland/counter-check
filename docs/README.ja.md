# counter-check

[English](../README.md) · [Español](README.es.md) · [Português](README.pt-BR.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · **日本語** · [简体中文](README.zh-CN.md)

[![Software License](https://img.shields.io/badge/license-MIT-brightgreen.svg?style=social)](../LICENSE)
[![crates.io version](https://img.shields.io/crates/v/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![crates.io downloads](https://img.shields.io/crates/d/counter-check?style=social&logo=rust)](https://crates.io/crates/counter-check)
[![docs.rs](https://img.shields.io/docsrs/counter-check?style=social&logo=docsdotrs)](https://docs.rs/counter-check)
[![CI](https://img.shields.io/github/actions/workflow/status/fernandodilland/counter-check/ci.yml?style=social&logo=githubactions&label=CI)](https://github.com/fernandodilland/counter-check/actions/workflows/ci.yml)

HTTP エンドポイントがすでに受け付けたリクエストを、最初とは異なる方法でもう一度検査します。

アプリケーションはリクエストを検証していますが、このクレートはそれを置き換えるものではありません。これは命綱です。脆弱性やミスによってリクエストが最初の検査をすり抜けても、2 回目の検査で止められる可能性があります。正しく動いているシステムでは、何もすることはありません。

```text
request ─→ your checks ─→ counter-check ─→ your handler
              │                 │
              └─ 4xx            └─ a disagreement: reported, or stopped
```

**二重の確認と引き換えに、コードは冗長になります**。アプリケーションにとって検査が 1 回で十分なら、このクレートは必要ありません。

## 使い方

```sh
cargo add counter-check --features axum-08
```

ルールは、すでに手元にあるもの、つまり OpenAPI 3 ドキュメントか JSON Schema から取得します。各ハンドラーをラップするだけで、ハンドラーのシグネチャは変わりません。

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

最初は報告だけを行います。誤検知がないことを確認できたら、`.enforce(true)` を追加すると、そうしたリクエストを空の `400` または `401` で止められます。

完全なサーバーの例は [`examples/axum.rs`](../examples/axum.rs) を参照してください。axum を使わない場合は、アプリケーションがリクエストを受け付けた後に `CounterCheck::check` を呼び出してください。

## ルールの取得元

| 使っているもの | 利用方法 |
|---|---|
| [utoipa](https://crates.io/crates/utoipa) または [aide](https://crates.io/crates/aide) | `CounterCheck::from_openapi(&json)` |
| [validator](https://crates.io/crates/validator) または [garde](https://crates.io/crates/garde) | それらの属性を読み取る [schemars](https://crates.io/crates/schemars) と、`Endpoint::json(&schema)` |
| ルーターのみ | ドキュメントの全エンドポイントを一度にカバーする `.layer(checks.layer())` |

このレイヤーは報告用に最も適しています。強制モードにすると、アプリケーションより先に動作するため、ありふれた入力ミスにも空のレスポンスで応答します。

関数の中にしか書かれていないルールは、プログラムからは見えません。このクレートも、見えるふりはしません。ドキュメントが要求しているのに検査されない項目は、`checks.unchecked()` で一覧できます。

## 最初の検査との違い

| | 一般的な最初の検査 | `counter-check` |
|---|---|---|
| JSON | `serde_json` で型に読み込む | 独自のリーダーがバイト列を直接読み、何も構築しない |
| 数値 | `i64` と `f64` | 1 桁ずつ比較 |
| パターン | `regex` | `regex-lite`(上記とはコードを一切共有しない) |
| 重複する名前 | 後のものが優先されることがある | 不一致とみなす |
| トークン | JWT ライブラリ | 型と重複クレームに厳格な独自のデコーダー |
| 日付、識別子 | 型にパース | 形式で検査 |

たとえば `jsonwebtoken` 10.2.0 は、`nbf` が文字列で書かれた未来の時刻であるトークンを受け付けます([CVE-2026-25537](https://osv.dev/vulnerability/GHSA-h395-gr6q-cpjc)、10.3.0 で修正済み)。`counter-check` はこれを拒否します。

この手法は **設計の多様性** と呼ばれます。研究による裏付けがありますが、限界もあります。同じプログラムの異なるバージョンは[予想よりも高い頻度で同時に失敗する](https://doi.org/10.1109/TSE.1986.6312924)ため、検査を 2 つにしても安全性が 2 倍になるわけではありません。それでも、複雑なシステムの横に単純な監視を置くことは[実際に役立ち](https://openaccess.city.ac.uk/id/eprint/255/)、両者の共通点が少ないほど効果は大きくなります。

## コスト

| | 最初の検査 | 2 回目の検査 |
|---|---|---|
| 292 バイトの JSON ボディ | 2.5 µs | 1.6 µs |
| 7 KB の JSON ボディ | 29 µs | 36 µs |
| HS256 の JWT | 4.8 µs | 2.1 µs |
| ES256 の JWT | 271 µs | 2.2 µs |

最初の検査は、`validator` を併用した `serde_json`、または `jsonwebtoken` です。ここでの 2 回目の検査は署名を検証していません。ある程度ほかの負荷がかかっているコンピューター上で、[evenbench](https://github.com/fernandodilland/evenbench) を使って計測しました。

## 使う前に

- **最初の検査は残してください。** この検査は、権限や、何かが存在するかどうかを把握していません。
- **ドキュメント以上のことは分かりません。** ドキュメントが間違っていたり不完全だったりすれば、2 回目の検査も同じです。たとえば `utoipa` は `u8` の最大値を書き出しません。
- **署名はデフォルトでは検証しません。** 検査するのはサイズだけです。`Jwt::verify_with` には、最初の検査とは別の暗号ライブラリを渡してください。
- **検証はエクストラクターかミドルウェアで行ってください。** 関数の中で行ってはいけません。`confirm` は関数の実行前に動作するため、強制モードでは、そうした入力ミスにあなたのコードの代わりに応答してしまいます。
- **ボディはメモリに読み込みます。** デフォルトの上限は 2 MiB です。自分の上限に合わせて `max_body` で変更してください。
- **`pattern` を持つ文字列には `maxLength` を指定してください。** 2 MiB のテキストに対するパターンは、0.2 秒かかることがあります。
- **`oneOf` は `anyOf` として扱います。** 複数の選択肢に一致しても受け付けます。
- **HTTP サーバーは両方の検査で共通です。** サーバー内の不具合はカバーできません。

## テスト方法

最初の検査を意図的に壊したアプリケーションに 21 件の攻撃を送り、そのすべてが報告されるか阻止されることを確認しています。リーダーとスキーマは、数千件の生成ケースで `serde_json` および `jsonschema` と同じ結果を返します。Rust の型のランダムな値を JSON として送っても、誤検知は発生しません。

## フィーチャー

| フィーチャー | 追加されるもの |
|---|---|
| `axum-08` | axum 0.8 向けの `confirm` と `layer` |

axum のバージョンをフィーチャー名に含めているのは、このクレートの 1.x API を壊さずに、axum の新しいリリースに対応できるようにするためです。

## サポートする最小の Rust バージョン

Rust 1.88 です。

## コントリビューション

バグ報告、アイデア、プルリクエストを歓迎します。まず [CONTRIBUTING.md](../CONTRIBUTING.md) をお読みください。質問には [Discussions](https://github.com/fernandodilland/counter-check/discussions) をご利用ください。

## ライセンス

[counter-check](https://github.com/fernandodilland/counter-check) は [MIT ライセンス](../LICENSE)の下で公開されています。Copyright (c) 2026 [Fernando Dilland](https://github.com/fernandodilland).
