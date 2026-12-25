# AGENTS.md — toolkit-vr

## 1. 共通規約の参照

作業開始前に以下の共通規約を確認すること（ローカル並列配置時のみ参照。単体配置時は本ファイルに従う）。

- `../ankred-handler-one/README/agents.md`（ローカル並列配置時のみ参照）
- `../ankred-handler-one/README/common.md`（ローカル並列配置時のみ参照）
- `../ankred-handler-one/README/rust-tauri.md`（ローカル並列配置時のみ参照）

## 2. プロジェクト概要・構成

**toolkit-vr** は、SteamVR / OpenVR 向けの腕時計型・視界固定（HeadLocked HUD）オーバーレイを提供する純粋 Rust ライブラリクレート（Public / `MPL-2.0` / `edition = "2024"` / `rust-version = "1.90"`）。利用者・導入ガイドは [`README.md`](./README.md) を参照。

- `build.rs`: `bundled-font` feature 有効時に `assets/fonts/NotoSansJP-*.woff2`（または `.ttf`）を検出し埋め込み設定を行う
- `assets/fonts/`: 同梱フォント（Noto Sans JP WOFF2）と `OFL.txt`
- `src/backend/`: `openvr/`（C ABI 構造体・ランタイム検出・`libloading` 動的ロード）、`d3d11.rs`（Windows D3D11 テクスチャ共有）、`mod.rs`（`OverlayBackend` / `NullBackend`）
- `src/math.rs` / `src/gesture.rs`: 座標変換・光線交点判定・視界固定 HUD 配置・腕時計チラ見ジェスチャー・トリガー押下状態機械
- `src/coordinator.rs`: `%LOCALAPPDATA%/toolkit-vr/peers/` を介した複数アプリ間の競合検知とタブ／スタック切替調停
- `src/renderer/`: 512×640 パネル＆視界固定 HUD 描画・`wuff` + `fontdue` フォント描画・2D RGBA キャンバス
- `src/manager/`: バックグラウンドワーカー・メールボックス・視界固定 HUD 制御・診断ログ出力保護
- `src/osc_relay/`: ループバック限定 OSC リレー（`osc-relay` feature 有効時）
- `src/types*.rs` / `src/error.rs`: 公開データ型と `thiserror` ベースエラー型

## 3. リポジトリ固有の境界制約

- **アプリ非依存・ゼロ CMake**: Tauri や特定アプリの業務ロジック・依存を持ち込まない。`libloading` による実行時動的ロードを維持し、非 VR 環境でもパニック・クラッシュしない安全なフォールバックを保つ。
- **FFI と `unsafe` 境界の限定**: クレート全体で `unsafe_code = "deny"` とし、`unsafe` は `src/backend/`（OpenVR C ABI / D3D11 COM）と `src/osc_relay/protocol.rs` の `disable_udp_connreset`（Windows `WSAIoctl`）のみに限定して `// SAFETY:` コメントと C ABI サイズ検証テスト（`openvr_abi_struct_sizes_match_c_spec`）を維持する。
- **公開 API 後方互換と診断ログ保護**: `OverlayConfig` 等へフィールドを追加する際は必ず `#[serde(default)]` を付与し、`OverlayRuntimeStatus` は `Eq` derive を維持する（`f32` は `OverlayDiagnostics` へ分離）。診断ログ（`.log` / `.jsonl`）は `..`・NUL・UNC・シンボリックリンクを拒否し、10MB ローテーション時は先頭ヘッダ検査で無関係ファイルの破壊を防ぐ。
- **同梱フォント・feature 互換・リリース補助**: 同梱 WOFF2 は `bunx -p wawoff2 woff2_compress.js` で生成する。`default`・`--no-default-features`・`--all-features`・`osc-relay` 単体の全構成で動作を維持する。ライブラリクレートのため `Cargo.lock` は `.gitignore` 対象とし、履歴・リリース更新は `toolkit-dev.config.json` ＋ `bunx @ankred/toolkit-dev@latest` で行う。

## 4. 検証コマンド

コード変更後は、完了報告前に以下がエラー・警告ゼロで通過することを確認する：

- フォーマット確認: `cargo fmt --check`
- Lint 検証: `cargo clippy --all-targets -- -D warnings` / `cargo clippy --all-targets --all-features -- -D warnings`
- テスト: `cargo test` / `cargo test --all-features` / `cargo test --no-default-features` / `cargo test --no-default-features --features osc-relay`
