# AGENTS.md — toolkit-vr

## 1. 共通規約の参照（作業開始前に必読）

本リポジトリでは、共通管理リポジトリ `ankred-handler-one`（並列パス `../ankred-handler-one/`）の以下ルールを適用する。
※個別ルールと競合する場合は、本ファイルおよび本リポジトリ内の仕様書を優先する。

- 行動・運用ルール: `../ankred-handler-one/COMMON_AGENTS.md`（ローカル並列配置時のみ参照）
- 共通コーディング規約: `../ankred-handler-one/standards/common.md`（ローカル並列配置時のみ参照）
- 適用スタック規約:
  - `../ankred-handler-one/standards/stack-rust-tauri.md`（1. Rust 共通規約・ローカル並列配置時のみ参照）

※単体リポジトリのみを開いており `../ankred-handler-one/` が存在しない場合は、本ファイルと [`README/CODING_STANDARDS.md`](./README/CODING_STANDARDS.md) に従って作業すること。

## 2. プロジェクト概要・固有ドキュメント

**toolkit-vr** は、SteamVR / OpenVR 向けの腕時計型・視界固定（HeadLocked HUD）オーバーレイを提供する純粋 Rust ライブラリクレート（光線ポインタ＋トリガー押下・腕時計チラ見ジェスチャー・複数アプリ競合回避対応）。

- 機能概要・組み込み手順: [`README.md`](./README.md)
- 開発・リリース手順: [`README/DEVELOPMENT.md`](./README/DEVELOPMENT.md)
- 固有コーディング規約: [`README/CODING_STANDARDS.md`](./README/CODING_STANDARDS.md)

## 3. リポジトリ固有の境界制約

- **アプリ非依存の維持**: Tauri や特定の利用側アプリの業務ロジック・依存を持ち込まない。
- **ゼロ CMake / 動的ロードの維持**: OpenVR 連携は `libloading` による実行時動的ロードを維持し、ビルド時に CMake や C++ SDK を要求しない。非 VR 環境でもパニック・クラッシュしない安全なフォールバックを保つこと。
- **公開 API の互換性**: 下流アプリから `branch = "prime"` 追従で参照されるため、公開型・トレイト・`OverlayConfig` 等の破壊的変更時は事前に影響を確認する。`OverlayConfig` 等へ新規フィールドを追加する際は必ず `#[serde(default)]` を付与し、`OverlayRuntimeStatus` は既存の `Eq` derive を維持する（`f32` は別構造体 `OverlayDiagnostics` へ分離する）。
- **ライセンス・MSRV 統一**: 本クレートは `rust-version = "1.90"`（`edition = "2024"`）および暫定デュアルライセンス `MPL-2.0 OR GPL-3.0-only`（`LICENSE`・`LICENSE-MPL-2.0`・`LICENSE-GPL-3.0`）を維持する。

## 4. ブランチ・コミット規約

- **ブランチ運用（`develop` 統合 → `prime` リリース）**: `prime` ブランチへの直接コミット／直接 push を禁止する。通常の開発・改修は `develop` ブランチへ統合し（または作業ブランチから `develop` へ統合し）、リリース準備が整った段階で `develop` → `prime` の Pull Request を作成する。
- **人間主導リリース**: バージョン更新（`Cargo.toml`）・タグ作成・`prime` へのマージは人間が承認して行う。
- コミット接頭辞は `Add:` / `Change:` / `Fix:` / `Remove:` / `Dev:` の 5 種のみを使用し、使う人（本クレートを組み込むアプリ開発者）から見た変化で選ぶ。
  - `Add:` / `Change:` / `Fix:` / `Remove:` の 1 行目には関数名・ファイル名・技術用語を書かず、平易な日本語で書く。
  - 使う人から見た挙動が変わらない変更（テスト・リファクタ・ドキュメント・CI・バージョン更新）は `Dev:` とする。
- リリースノート生成は `@ankred/toolkit-dev` の `#prime` を参照する。

## 5. 検証ゲート（完了報告前に必須実行）

コードを変更したら、完了報告前に以下がエラー・警告ゼロで通過することを確認する：

- フォーマット確認: `cargo fmt --check`
- Lint 検証: `cargo clippy --all-targets -- -D warnings`
- テスト: `cargo test`
- デフォルト feature 無効テスト: `cargo test --no-default-features`
