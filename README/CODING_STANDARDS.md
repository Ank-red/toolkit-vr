# toolkit-vr 固有コーディング規約

本プロジェクト（SteamVR / OpenVR 腕時計型・視界固定 HUD オーバーレイ Pure Rust クレート）に固有の設計・FFI・リソース管理ルールを定めます。

## 適用する共通規約

共通の運用ルールおよび Rust の基本原則は、以下を参照してください：

- 全プロジェクト共通規約: `../ankred-handler-one/standards/common.md`（ローカル並列配置時のみ参照）
- Rust 共通規約: `../ankred-handler-one/standards/stack-rust-tauri.md`（セクション 1・ローカル並列配置時のみ参照）

---

## 1. ディレクトリ構成と責務（toolkit-vr 固有）

- `build.rs`: `bundled-font` feature 有効時に `assets/fonts/NotoSansJP-*.woff2`（または `.ttf`）を自動検出し、`toolkit_vr_has_bundled_font` cfg フラグとパス環境変数を設定する。
- `assets/fonts/`: 同梱フォントおよびライセンスファイル（`OFL.txt`）。
- `src/`:
  - `backend/`: `openvr/`（`abi.rs` OpenVR C ABI 構造体・FnTable スロット、`discovery.rs` SteamVR ランタイム検出・安全 DLL パス検証、`mod.rs` `libloading` 動的ロードセッション）、`d3d11.rs`（Windows 向け Direct3D 11 テクスチャ共有）、`mod.rs`（`OverlayBackend` / `NullBackend`）。
  - `math` / `gesture`: 座標変換・光線交点判定・視界固定 HUD 配置・腕時計チラ見ジェスチャー（ヒステリシス判定）・コントローラ光線ポインタ＋トリガー押下判定（デバウンス・誤発火防止）。
  - `coordinator`: `%LOCALAPPDATA%/toolkit-vr/peers/` を介した複数アプリ間の競合検知とタブ／スタック切替調整。
  - `renderer/`: `mod.rs`（パネル＆視界固定 HUD レイアウト描画・PNG エンコード）、`font.rs`（`wuff` WOFF2 デコード＋`fontdue`・OS フォントフォールバック）、`canvas.rs`（2D RGBA キャンバス）。
  - `manager/`: `mod.rs`（オーバーレイライフサイクル・手首モード）、`head_locked.rs`（視界固定 HUD 制御）、`diagnostics_log.rs`（診断ログ出力保護）、`tests.rs`（統合テスト）。

---

## 2. プロジェクト固有ルール

- **FFI と `unsafe` の最小化・検証**:
  - `unsafe` ブロックは `backend/` の OpenVR C ABI 呼び出し・動的シンボル解決のみに閉じ込め、安全性の根拠コメントを明記する。
  - OpenVR C ABI と対応する構造体には `#[repr(C)]` とサイズ検証ユニットテスト（`openvr_abi_struct_sizes_match_c_spec`）を必ず維持する。
- **非 VR 環境での安全な動作**: SteamVR 未起動・ランタイム未検出時もパニックさせず、エラー型または未接続状態として安全に返す。
- **feature 互換性の維持**: `default-features = false`（同梱フォント無効）でもコンパイルおよび OS フォントフォールバックが正常に動作することを保つ。
- **MSRV と暫定デュアルライセンスの維持**: `Cargo.toml` の `edition = "2024"`・`rust-version = "1.90"`・`license = "MPL-2.0 OR GPL-3.0-only"`、およびルート直下の `LICENSE` / `LICENSE-MPL-2.0` / `LICENSE-GPL-3.0` を整合維持する。
- **公開 API 後方互換と `OverlayRuntimeStatus` の `Eq` 維持**: `OverlayConfig` 等へ設定項目を追加する場合は必ず `#[serde(default)]` を付与し、旧 JSON 設定からのデシリアライズ互換を保つ。`OverlayRuntimeStatus` は `Eq` derive を維持するため `f32` を直接持たせず、浮動小数点を含む詳細診断値は専用構造体へ分離する。
- **ロックファイル運用**: ライブラリクレートのため `Cargo.lock` は `.gitignore` 対象とする。
