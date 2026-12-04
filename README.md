# machirun-vr-overlay

**Machirun シリーズ**（Machirun Beluga / Machirun Driver 等）共通の、SteamVR / OpenVR 腕時計型オーバーレイクレートです。
Tauri や個別アプリの業務ロジックに依存しない純粋 Rust ライブラリとして設計されており、`Cargo.toml` の git 依存からそのまま組み込めます。

## 主な機能

- **腕時計チラ見ジェスチャー表示**: HMD の視線と手首パネルの法線角度・距離をヒステリシス付きで判定し、腕を顔に向けたときだけ自動で表示・タッチ有効化します（常時表示切替も対応）。
- **反対の手による物理タッチ操作**: 反対側コントローラ先端のパネルローカル座標 `(u, v, depth)` からホバー・押し込み・デバウンス・離脱ラッチを判定し、触覚ハプティクスを返します。VRChat 側へのトリガー誤爆が起きません。
- **2 階層の競合回避システム**:
  1. **Machirun シリーズ間（Beluga × Driver 等）**: `%LOCALAPPDATA%/machirun-vr-overlay/peers/` を介して複数アプリを自動検知し、同じ手に競合した場合はパネル上部にアプリ切替タブ（排他タブ表示 / 肘側スタック並列表示）を自動生成します。
  2. **外部オーバーレイ（VRCX-0 / XSOverlay / OVR Toolkit 等）**: パネル下部のワンタッチ切替バーから装着プリセット（左手首内側 / 左前腕・肘寄り / 左手甲 / 右手首内側）と XYZ 微調整を即座に切り替えられます。
- **ゼロ CMake / 動的 OpenVR ロード**: `libloading` により実行時に `openvr_api.dll` または SteamVR 本体の `vrclient_x64.dll`（`openvrpaths.vrpath` から自動検出）を動的ロードするため、非 VR 環境でも起動クラッシュせず、ビルド時に CMake や C++ SDK も不要です。

## 組み込み例（`Cargo.toml`）

```toml
[dependencies]
machirun-vr-overlay = { git = "https://github.com/<owner>/machirun-vr-overlay.git" }
```

## SteamVR ランタイムの検出順

1. `OverlayConfig::openvr_dll_path` の明示パス
2. 環境変数 `OPENVR_API_PATH`
3. 実行ファイルと同ディレクトリの `openvr_api.dll`（Linux は `libopenvr_api.so`）
4. システム `PATH` 上の `openvr_api.dll`
5. SteamVR ランタイムの `%LOCALAPPDATA%\openvr\openvrpaths.vrpath` に記載された `vrclient_x64.dll`（`openvr_api.dll` の同梱なしで動作）

## ライセンス

`GPL-3.0-only`
