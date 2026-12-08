# 更新履歴

## [1.0.0-pre.6] - 2026-12-08

### 🐛 修正

- OpenVR プロセスグローバルセッション排他ガード、Windows `LoadLibraryExW` CWD 除外（DLL Hijacking 防止）＆ UNC 拒否、C ABI `TrackedDevicePose` の `u8` 化、`SetOverlayFlag` ベストエフォート化、非手首外部オーバーレイの自動退避除外、およびピア走査スロットリングを統合収録 ([`0b0b147`](https://github.com/Ank-red/toolkit-vr/commit/0b0b147))

## [1.0.0-pre.5] - 2026-12-07

### 🐛 修正

- 非 ASCII 16 進カラー文字列のパニック防止、診断ログパス検証・10MB 超無関係ファイル破壊防止、`NaN`/`±Infinity` 防御、タッチ操作中の自動退避ワープ抑止、ボタン縦オーバーフロー解消・省略記号 `…` 付与、およびワーカースレッド RAII `running` 解除ガードを実装 ([`6fab717`](https://github.com/Ank-red/toolkit-vr/commit/6fab717))

### 🛠️ 変更・改善

- CI を Ubuntu / Windows マトリクス化（`--no-default-features` 検証追加）し、`prime` マージ時の自動プレリリース公開とドキュメント構成（`README/DEVELOPMENT.md`・`README/img/overview.svg`）を整備 ([`6fab717`](https://github.com/Ank-red/toolkit-vr/commit/6fab717))

## [1.0.0-pre.4] - 2026-12-07

### ✨ 追加

- 外部オーバーレイ競合時の自動退避と実機デバッグ診断モードを実装 ([`5ae3d06`](https://github.com/Ank-red/toolkit-vr/commit/5ae3d06))
- OpenVRオーバーレイの描画順・レーザー干渉抑止フラグ定数と適用処理を追加 ([`8880689`](https://github.com/Ank-red/toolkit-vr/commit/8880689))
- GNU GPL v3.0 LICENSEを追加しREADMEと規約参照先を整備 ([`57a78d5`](https://github.com/Ank-red/toolkit-vr/commit/57a78d5))

### 🛠️ 変更・改善

- 暫定デュアルライセンス(MPL-2.0 OR GPL-3.0-only)とMSRV 1.90を設定 ([`172dbf6`](https://github.com/Ank-red/toolkit-vr/commit/172dbf6))

### 🐛 修正

- リリースワークフローのbunx実行形式とworkflow_dispatch判定を修正 ([`00a46b0`](https://github.com/Ank-red/toolkit-vr/commit/00a46b0))
- エラー可視化・タッチ裏抜け緩和・チラ見ロック・描画キャッシュと20Hzスロットル導入 ([`95fcafa`](https://github.com/Ank-red/toolkit-vr/commit/95fcafa))
- OpenVR入力方式・UV範囲設定API追加と外部オーバーレイ検知キー拡充 ([`b11e8aa`](https://github.com/Ank-red/toolkit-vr/commit/b11e8aa))
- マウント行列のパネルローカル合成化・4プリセット姿勢調整・スタック間隔修正 ([`1df7627`](https://github.com/Ank-red/toolkit-vr/commit/1df7627))

## [1.0.0-pre.3] - 2026-12-06

### 🛠️ 変更・改善

- クレート・リポジトリ名を vr-overlay から toolkit-vr へ統一し v1.0.0-pre.3 へ更新 ([`954792d`](https://github.com/Ank-red/toolkit-vr/commit/954792d))

## [1.0.0-pre.2] - 2026-12-06

### 🐛 修正

- OpenVR ランタイム探索と Windows 依存 DLL ロードを修正 ([`8e6e617`](https://github.com/Ank-red/toolkit-vr/commit/8e6e617))

## [1.0.0-pre.1] - 2026-12-05

### 🐛 修正

- コード不具合修正 ([`1853d56`](https://github.com/Ank-red/toolkit-vr/commit/1853d56))
