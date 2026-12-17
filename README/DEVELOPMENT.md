# toolkit-vr 開発・メンテナンスガイド

本ドキュメントは `toolkit-vr` の開発環境・検証手順・同梱フォント更新・リリース運用をまとめた開発者向けガイドです。  
利用方法・導入手順についてはルート [`README.md`](../README.md) を、設計・実装ルールについては [`CODING_STANDARDS.md`](./CODING_STANDARDS.md) を参照してください。

---

## 1. 開発環境・前提条件

- **Rust**: 安定版 `1.90` 以上（`edition = "2024"`、`rust-version = "1.90"`）
- **追加コンポーネント**: `rustfmt`, `clippy`
- **ビルド要件**: CMake や C++ OpenVR SDK は不要（`libloading` による動的ロード方式のため、非 VR 環境・Linux / Windows どちらでもビルド・テスト完結）

---

## 2. ビルド・検証ゲート

コードを変更したら、PR 作成・コミット前に以下すべてが警告・エラーゼロで通過することを確認してください。

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo test --no-default-features
```

CI（[`.github/workflows/ci.yml`](../.github/workflows/ci.yml)）では `ubuntu-latest` および `windows-latest` のマトリクス環境で上記 4 ステップを自動検証します。

---

## 3. モジュール構成

| パス                 | 責務                                                                                                                                                                                                                                                                                                                 |
| :------------------- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `build.rs`           | `bundled-font` feature 有効時に `assets/fonts/NotoSansJP-*.woff2`（または `.ttf`）を検出し埋め込み用 cfg / 環境変数を設定                                                                                                                                                                                            |
| `src/types.rs`       | 公開データ型（`OverlayConfig`, `PanelSpec`, `OverlayRuntimeStatus`, `OverlayDiagnostics`, `ColorRgba` 等）と設定値サニタイズ                                                                                                                                                                                         |
| `src/math.rs`        | OpenVR 右手座標系 `Vec3` / `Mat34`、光線とパネル面の交点判定（`world_ray_to_panel_hit`）、プリセット別マウント行列・視界固定 HUD 配置計算（`NaN` / `±Infinity` 防御）                                                                                                                                                |
| `src/gesture.rs`     | 腕時計チラ見ジェスチャー（ヒステリシス・操作中ロック・非有限防御）および光線ポインタ＋トリガー押下状態機械（`TriggerState` / `TouchTracker`、デバウンス・誤発火防止）                                                                                                                                                |
| `src/renderer/`      | `mod.rs`（512×640 パネル＆視界固定 HUD 描画・PNG エンコード）、`font.rs`（`wuff` WOFF2 展開＋`fontdue`・OS フォント探索・テキスト省略 `…`）、`canvas.rs`（2D RGBA ソフトウェアキャンバス）                                                                                                                           |
| `src/coordinator.rs` | `%LOCALAPPDATA%/toolkit-vr/peers/` を用いた本クレート採用アプリ間の自動検知・アクティブ切替・肘側スタック順調停                                                                                                                                                                                                      |
| `src/backend/`       | `openvr/abi.rs`（OpenVR C ABI 構造体・FnTable スロット定義）、`openvr/discovery.rs`（`openvrpaths.vrpath` / Steam ライブラリ検出・安全 DLL パス検証）、`openvr/mod.rs`（OpenVR 動的ロードバックエンド）、`d3d11.rs`（Windows 向け Direct3D 11 テクスチャ共有）、`mod.rs`（`OverlayBackend` トレイト・`NullBackend`） |
| `src/manager/`       | `mod.rs`（60Hz バックグラウンドワーカー・手首モード・RAII 停止ガード・外部競合自動退避）、`head_locked.rs`（視界固定 HUD モード・両手光線ポインタ操作）、`diagnostics_log.rs`（診断ログ出力・ヘッダ検証・ローテーション保護）、`tests.rs`（統合テスト）                                                              |
| `src/error.rs`       | `thiserror` ベースのエラー型 `OverlayError`                                                                                                                                                                                                                                                                          |

---

## 4. 同梱フォント（Noto Sans JP WOFF2）の生成・更新手順

`assets/fonts/NotoSansJP-Medium.woff2` を配置すると、`bundled-font` feature（デフォルト有効）時に `build.rs` が自動検出してバイナリへ埋め込みます。  
Google Fonts 公式 ZIP から静的 Medium（`static/NotoSansJP-Medium.ttf`）を取り出し、Bun と `wawoff2`（WebAssembly 版）だけで変換できます（Python 不要）。

```powershell
# 1. Google Fonts から Noto Sans JP の ZIP を取得して展開
Invoke-WebRequest `
  -Uri "https://fonts.google.com/download?family=Noto%20Sans%20JP" `
  -OutFile "$env:TEMP\Noto_Sans_JP.zip"
Expand-Archive -Path "$env:TEMP\Noto_Sans_JP.zip" -DestinationPath "$env:TEMP\Noto_Sans_JP" -Force

# 2. Bun + wawoff2 (WASM) で WOFF2 へ変換
bunx -p wawoff2 woff2_compress.js `
  "$env:TEMP\Noto_Sans_JP\static\NotoSansJP-Medium.ttf" `
  "assets\fonts\NotoSansJP-Medium.woff2"
```

---

## 5. 実機デバッグ診断モードの安全仕様

`OverlayConfig::diagnostics_enabled = true` および `diagnostics_log_path` を指定すると、約 5Hz（または状態変化時）に診断スナップショットを `.log`（1 行テキスト）または `.jsonl`（JSON Lines）へ追記できます。

ファイル破壊やパストラバーサルを防ぐため、以下の制約を強制しています：

- `..`（親ディレクトリ参照）、NUL 文字、UNC ネットワークパス（`\\` / `//` / `\\?\UNC\`）は拒否
- 拡張子は `.log` または `.jsonl`（大小文字不問）のみ許可
- 対象ファイルおよび `.old` バックアップ先がシンボリックリンクの場合は拒否
- 10MB 超のローテーション／切り詰め時は既存ファイルの先頭 1 行（最大 512 バイト）を検査し、`toolkit-vr` の診断ログ形式でない無関係ファイルの場合はリネーム・切り詰め・書込を一切行わず安全にスキップ

---

## 6. ブランチ・リリース・バージョン履歴管理

### ブランチ運用と人間主導リリース

- 通常の開発・改修は `develop` ブランチへ統合し、リリース時に `develop` → `prime` の Pull Request を作成します。
- バージョン更新・タグ作成・`prime` へのマージは人間が承認して行います。

### 統合 CI・リリース・crates.io 公開フロー（`.github/workflows/ci.yml`）

[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) で検証（`verify`）・タグ作成・GitHub Release・crates.io Trusted Publishing 公開を一元管理しています：

1. **`prime` ブランチへの push（PR マージ時）**: `ubuntu-latest` / `windows-latest` の 4 検証ゲート通過後、`release` ジョブが `@ankred/toolkit-dev` の `ci-release --crates` を実行します。
   - **既存タグあり**: スキップして正常終了します。
   - **未タグのプレリリース版**: 注釈付きタグ作成・push・GitHub Pre-release 公開のみを行い、**crates.io への公開は強制遮断**されます。
   - **未タグの安定版**: 注釈付きタグ作成・push・正式版 GitHub Release 公開に加え、crates.io 未公開なら `rust-lang/crates-io-auth-action@v1`（OIDC Trusted Publishing）で一時トークンを取得し `cargo publish` まで自動完走します。
2. **`v*` タグの push / `workflow_dispatch`**: リリースノートの再生成や未公開安定版の冪等公開に対応します（プレリリース版に `prerelease=false` を指定しても強制的にプレリリースとして扱います）。

### ローカルでの CHANGELOG / バージョン更新（`@ankred/toolkit-dev` 経由）

本リポジトリは Pure Rust クレートのため `package.json` を持たず、[`toolkit-dev.config.json`](../toolkit-dev.config.json) を配置した上で `bunx @ankred/toolkit-dev@latest` から実行できます：

```bash
bunx @ankred/toolkit-dev@latest changelog --cwd .
bunx @ankred/toolkit-dev@latest release pre --no-push
bunx @ankred/toolkit-dev@latest release patch --no-push
```

---

## 7. 関連ドキュメント

- [利用者・導入ガイド (`README.md`)](../README.md)
- [固有コーディング規約 (`README/CODING_STANDARDS.md`)](./CODING_STANDARDS.md)
- [更新履歴 (`README/CHANGELOG.md`)](./CHANGELOG.md)
