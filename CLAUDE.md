# CLAUDE.md

このリポジトリの作業規約の正本は [`AGENTS.md`](./AGENTS.md) です。作業開始前に必ず参照してください。本ファイルと `AGENTS.md` の内容が食い違う場合は `AGENTS.md` を優先します。

## 最小必須ルール

- **ブランチ**: デフォルトブランチは `prime`。`prime` への直接コミット・直接 push はせず、1 変更・1 ブランチ・1 PR（`gh pr create --base prime`）で進める。
- **コミット**: 接頭辞は `Add:` / `Change:` / `Fix:` / `Remove:` / `Dev:` の 5 種のみ。前 4 種の 1 行目は関数名・ファイル名・技術用語を書かず、使う人から見た変化を平易な日本語で書く（使う人から見た挙動が変わらない変更は `Dev:`）。
- **ライセンス**: `MPL-2.0 OR GPL-3.0-only` のデュアルライセンスを維持する。
- **検証**: PR 前に `AGENTS.md` の検証ゲート（`cargo fmt --check`・`cargo clippy --all-targets -- -D warnings`・`cargo test`・`cargo test --no-default-features`）をエラー・警告ゼロで通過させる。
