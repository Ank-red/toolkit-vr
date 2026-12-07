# toolkit-vr 固有コーディング規約

本プロジェクト（SteamVR / OpenVR 腕時計型オーバーレイ Pure Rust クレート）に固有の設計・FFI・リソース管理ルールを定めます。

## 適用する共通規約

共通の運用ルールおよび Rust の基本原則は、以下を参照してください：

- 全プロジェクト共通規約: [`../ankred-handler-one/standards/common.md`](../ankred-handler-one/standards/common.md)
- Rust 共通規約: [`../ankred-handler-one/standards/stack-rust-tauri.md`](../ankred-handler-one/standards/stack-rust-tauri.md)（セクション 1）

---

## 1. ディレクトリ構成と責務（toolkit-vr 固有）

- `build.rs`: `bundled-font` feature 有効時に `assets/fonts/NotoSansJP-*.woff2`（または `.ttf`）を自動検出し、`toolkit_vr_has_bundled_font` cfg フラグとパス環境変数を設定する。
- `assets/fonts/`: 同梱フォントおよびライセンスファイル（`OFL.txt`）。
- `src/`:
  - `backend/`: OpenVR ABI 構造体・`libloading` 動的ロード・SteamVR ランタイム検出（`openvrpaths.vrpath` 含む）。
  - `math` / `gesture`: 座標変換・腕時計チラ見ジェスチャー（ヒステリシス判定）・反対手コントローラ物理タッチ判定（デバウンス・ラッチ）。
  - `coordinator`: `%LOCALAPPDATA%/toolkit-vr/peers/` を介した複数アプリ間の競合検知とタブ／スタック切替調整。
  - `renderer`: `wuff`（WOFF2 デコード）＋ `fontdue` による純粋 Rust テクスチャ描画と OS フォントフォールバック。
  - `manager`: オーバーレイライフサイクル・入力イベント配信の統合管理。

---

## 2. プロジェクト固有ルール

- **FFI と `unsafe` の最小化・検証**:
  - `unsafe` ブロックは `backend/` の OpenVR C ABI 呼び出し・動的シンボル解決のみに閉じ込め、安全性の根拠コメントを明記する。
  - OpenVR C ABI と対応する構造体には `#[repr(C)]` とサイズ検証ユニットテスト（`openvr_abi_struct_sizes_match_c_spec`）を必ず維持する。
- **非 VR 環境での安全な動作**: SteamVR 未起動・ランタイム未検出時もパニックさせず、エラー型または未接続状態として安全に返す。
- **feature 互換性の維持**: `default-features = false`（同梱フォント無効）でもコンパイルおよび OS フォントフォールバックが正常に動作することを保つ。
- **ロックファイル運用**: ライブラリクレートのため `Cargo.lock` は `.gitignore` 対象とする。
