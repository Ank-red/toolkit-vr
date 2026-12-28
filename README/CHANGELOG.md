# 更新履歴

## [2.2.2-pre.1] - 2026-12-28

### 🗑️ 削除

- 共通ライブラリへの移管に伴い旧座標中継機能を廃止 ([`af4d5ea`](https://github.com/Ank-red/toolkit-vr/commit/af4d5ea))

## [2.2.0] - 2026-12-23

### 🛠️ 変更・改善

- ライセンスを MPL-2.0 のみに統一 ([`54f13c0`](https://github.com/Ank-red/toolkit-vr/commit/54f13c0))

### 🐛 修正

- 高頻度で画面を更新したときに表示が固まらないよう改善 ([`8fcda1a`](https://github.com/Ank-red/toolkit-vr/commit/8fcda1a))

## [2.1.1] - 2026-12-23

### 🐛 修正

- 視界固定の情報欄やカーソルが数分で停止する問題と再描画負荷を修正 ([`23f9e8e`](https://github.com/Ank-red/toolkit-vr/commit/23f9e8e))

## [2.1.0] - 2026-12-22

### ✨ 追加

- パネル内の画像表示・2列ボタン配置・情報欄のみの見守り表示を追加 ([`58958bc`](https://github.com/Ank-red/toolkit-vr/commit/58958bc))

## [2.0.0] - 2026-12-20

### 🛠️ 変更・改善

- オーバーレイ操作と左右入力処理を共通化しテストモジュールを分離 ([`617eb4e`](https://github.com/Ank-red/toolkit-vr/commit/617eb4e))

## [1.0.0] - 2026-12-17

### ✨ 追加

- パネルを視界の端に固定して表示し、左右どちらの手でも押せるようにする ([`5df1d6d`](https://github.com/Ank-red/toolkit-vr/commit/5df1d6d))

### 🐛 修正

- 視界固定時の両手操作やテクスチャ切替・設定読み込み時の不具合を修正 ([`4a13e31`](https://github.com/Ank-red/toolkit-vr/commit/4a13e31))

## [1.0.0-pre.9] - 2026-12-13

### 🐛 修正

- 手首パネルのちらつき・更新停止と、カーソルの基準が指先からずれる問題を修正 ([`afd3794`](https://github.com/Ank-red/toolkit-vr/commit/afd3794))

## [1.0.0-pre.8] - 2026-12-12

### 🐛 修正

- 手首パネルのちらつき・描画停止と、カーソルを重ねただけでボタンが押される問題を修正 ([`1f95a73`](https://github.com/Ank-red/toolkit-vr/commit/1f95a73))

## [1.0.0-pre.7] - 2026-12-12

### 🐛 修正

- 手首や手の甲に付けたパネルの文字が横倒しになる・手の甲からずれる問題を修正 ([`31fedc3`](https://github.com/Ank-red/toolkit-vr/commit/31fedc3))

## [1.0.0-pre.6] - 2026-12-08

### 🐛 修正

- OpenVRセッション排他・DLLハイジャック防止・C ABI・ピア走査負荷を修正 ([`0b0b147`](https://github.com/Ank-red/toolkit-vr/commit/0b0b147))

## [1.0.0-pre.5] - 2026-12-08

### 🐛 修正

- 非ASCIIパニック・診断ログ破壊・NaN防御・UI縦溢れ修正とCI/自動プレリリース整備 ([`6fab717`](https://github.com/Ank-red/toolkit-vr/commit/6fab717))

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
