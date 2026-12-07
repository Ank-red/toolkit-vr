# toolkit-vr

SteamVR / OpenVR 向けの腕時計型オーバーレイクレートです。
Tauri や特定アプリの業務ロジックに依存しない純粋 Rust ライブラリとして設計されており、複数の VR コンパニオンアプリ（Machirun シリーズやその他ツール等）から共通利用できます。

## 主な機能

- **腕時計チラ見ジェスチャー表示**: HMD の視線と手首パネルの法線角度・距離をヒステリシス付きで判定し、腕を顔に向けたときだけ自動で表示・タッチ有効化します（常時表示切替も対応）。
- **反対の手による物理タッチ操作**: 反対側コントローラ先端のパネルローカル座標 `(u, v, depth)` からホバー・押し込み・デバウンス・離脱ラッチを判定し、触覚ハプティクスを返します。VR アプリ側へのトリガー誤爆が起きません。
- **2 階層の競合回避システム**:
  1. **本クレート採用アプリ間**: `%LOCALAPPDATA%/toolkit-vr/peers/` を介して複数アプリを自動検知し、同じ手に競合した場合はパネル上部にアプリ切替タブ（排他タブ表示 / 肘側スタック並列表示）を自動生成します。
  2. **外部オーバーレイ（VRCX-0 / XSOverlay / OVR Toolkit 等）**: 手首競合検知時に `LeftInnerWrist` → `LeftForearm` へ自動退避＋描画順ブースト（`auto_evade_external` / `evade_sort_order_boost`）し、`SetOverlayFlag` による描画順・レーザー干渉抑止も適用。パネル下部のワンタッチ切替バーから手動で装着プリセットと XYZ 微調整を即座に切り替えられます。
- **実機デバッグ診断モード**: `diagnostics_enabled` / `diagnostics_log_path` により、HMD・コントローラ姿勢・パネルローカル `(u, v, depth_m)`・チラ見角度／距離・競合状態を `VrOverlayHandle::diagnostics()` やログファイル（`.log` / `.jsonl`）へ出力できます。
- **Noto Sans JP（WOFF2）同梱描画**: 純粋 Rust の WOFF2 デコーダ（`wuff`）＋ `fontdue` により、`assets/fonts/NotoSansJP-Medium.woff2` をバイナリへ省容量埋め込み＆初回起動時に 1 回だけ展開キャッシュします。フォント未配置・`default-features = false` の場合は OS フォント（Noto Sans JP 優先）へ自動フォールバックします。
- **ゼロ CMake / 動的 OpenVR ロード**: `libloading` により実行時に `openvr_api.dll` または SteamVR 本体の `vrclient_x64.dll`（`openvrpaths.vrpath` から自動検出）を動的ロードするため、非 VR 環境でも起動クラッシュせず、ビルド時に CMake や C++ SDK も不要です。

## 組み込み例（`Cargo.toml` / MSRV: Rust 1.90+）

```toml
[dependencies]
toolkit-vr = { git = "https://github.com/Ank-red/toolkit-vr.git", tag = "v1.0.0-pre.3" }
```

同梱フォントを無効化して OS フォントのみ使う場合：

```toml
[dependencies]
toolkit-vr = { git = "https://github.com/Ank-red/toolkit-vr.git", tag = "v1.0.0-pre.3", default-features = false }
```

## 同梱フォント（Noto Sans JP WOFF2）の生成手順

`assets/fonts/NotoSansJP-Medium.woff2` を配置すると `build.rs` が自動検出して埋め込みます。
Google Fonts 公式の ZIP から静的 Medium（`static/NotoSansJP-Medium.ttf`）を取り出し、Bun（`wawoff2`・WebAssembly 版）だけで WOFF2 変換できます（Python 不要）。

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

## SteamVR ランタイムの検出順

1. `OverlayConfig::openvr_dll_path` の明示パス
2. 環境変数 `OPENVR_API_PATH`
3. 実行ファイルと同ディレクトリの `openvr_api.dll`（Linux は `libopenvr_api.so`）
4. システム `PATH` 上の `openvr_api.dll`
5. SteamVR ランタイムの `%LOCALAPPDATA%\openvr\openvrpaths.vrpath` に記載された `vrclient_x64.dll`（`openvr_api.dll` の同梱なしで動作）

## リリース・更新履歴管理（`@ankred/toolkit-dev` 隣接実行）

Pure Rust クレートのため `package.json` は持たず、[`toolkit-dev.config.json`](./toolkit-dev.config.json) を配置した上で並列リポジトリ `../toolkit-dev` から直接実行します：

```bash
bun run ../toolkit-dev/tools/changelog.ts --cwd .
bun run ../toolkit-dev/tools/release.ts pre --dry-run
bun run ../toolkit-dev/tools/context.ts --cwd .
```

- [更新履歴 (`README/CHANGELOG.md`)](./README/CHANGELOG.md)

## ライセンス

- クレート本体: デュアルライセンス **`MPL-2.0 OR GPL-3.0-only`**（利用者の選択によりいずれかを適用。詳細は [LICENSE](./LICENSE)・[LICENSE-MPL-2.0](./LICENSE-MPL-2.0)・[LICENSE-GPL-3.0](./LICENSE-GPL-3.0) を参照）
- 同梱フォント（Noto Sans JP）: `SIL Open Font License 1.1`（[assets/fonts/OFL.txt](assets/fonts/OFL.txt)）
