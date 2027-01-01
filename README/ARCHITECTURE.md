# ARCHITECTURE — toolkit-vr

> 本ドキュメントは `ank-architecture` により自動生成されます。手動追記は `<!-- manual:start -->` 〜 `<!-- manual:end -->` 内に記載してください。

## 1. 戦区サマリー & レイヤー別モジュール一覧

- 解析対象モジュール数: **40**
- 総行数: **17,072** 行
- 800 行超ファイル数: **0**
- doc 未記載の公開要素数: **0**

| レイヤー       | ファイル                                         | 行数 | 要約                                                                                                 |
| :------------- | :----------------------------------------------- | ---: | :--------------------------------------------------------------------------------------------------- |
| `root`         | `build.rs`                                       |   42 | 同梱フォント（Noto Sans JP WOFF2 等）の存在を検出し、                                                |
| `src/backend`  | `src/backend/d3d11_tests.rs`                     |  182 | `d3d11` モジュールの単体テスト。                                                                     |
| `src/backend`  | `src/backend/d3d11.rs`                           |  670 | パネル画像を OpenVR へ GPU テクスチャとして渡すための最小限の Direct3D 11 ラッパー（Windows 専用）。 |
| `src/backend`  | `src/backend/mod.rs`                             |  433 | VR ランタイムバックエンド抽象およびテスト用 `NullBackend`。                                          |
| `src/backend`  | `src/backend/openvr/abi.rs`                      |  570 | OpenVR C-API 構造体・関数ポインタ型・FnTable スロット定義。                                          |
| `src/backend`  | `src/backend/openvr/connect.rs`                  |  454 | OpenVR ランタイム（`openvr_api.dll` / `vrclient_x64.dll`）への動的接続および `FnTable` 解決。        |
| `src/backend`  | `src/backend/openvr/discovery.rs`                |  689 | SteamVR / OpenVR ランタイム探索と安全な動的ライブラリロード検証。                                    |
| `src/backend`  | `src/backend/openvr/mod.rs`                      |  659 | `libloading` による SteamVR / OpenVR C-API 動的ロードバックエンド。                                  |
| `src/backend`  | `src/backend/openvr/ops.rs`                      |  547 | OpenVR 補助オーバーレイ・先端部品キャッシュ・GPU テクスチャ転送・低レベルヘルパー。                  |
| `src/backend`  | `src/backend/openvr/tests.rs`                    |  605 | OpenVR バックエンド（ABI・探索・フラグ・セッション排他）の単体テスト。                               |
| `src`          | `src/coordinator_tests.rs`                       |  321 | `coordinator` モジュールの単体テスト。                                                               |
| `src`          | `src/coordinator.rs`                             |  495 | 複数アプリ間の競合調停（ファイルベース共有レジストリ）。                                             |
| `src`          | `src/error.rs`                                   |   46 | クレート共通エラー型。                                                                               |
| `src`          | `src/gesture_tests.rs`                           |  236 | `gesture` モジュールの単体テスト。                                                                   |
| `src`          | `src/gesture.rs`                                 |  303 | 腕時計チラ見ジェスチャー判定および指してトリガーで押す操作の状態機械。                               |
| `src`          | `src/lib.rs`                                     |   40 | SteamVR / OpenVR 向け腕時計型オーバーレイクレート（`toolkit-vr`）。                                  |
| `src/manager`  | `src/manager/diagnostics_log.rs`                 |  195 | 実機デバッグ診断ログ出力と安全検証・ローテーション保護。                                             |
| `src/manager`  | `src/manager/handle.rs`                          |  326 | オーバーレイマネージャの公開ハンドル・起動エントリポイント・スレッド停止ガード。                     |
| `src/manager`  | `src/manager/head_locked.rs`                     |  488 | 視界固定（HeadLocked HUD）モードのフレーム制御・情報欄同期・プレビュー生成。                         |
| `src/manager`  | `src/manager/mailbox.rs`                         |  375 | ワーカースレッド向けの非ブロッキング 1-slot 最新値メールボックス。                                   |
| `src/manager`  | `src/manager/mod.rs`                             |  787 | バックグラウンドワーカースレッドで動作する VR オーバーレイマネージャ。                               |
| `src/manager`  | `src/manager/present.rs`                         |  658 | パネル描画反映・カーソル補助オーバーレイ同期・診断スナップショット更新・光線計算ヘルパー。           |
| `src/manager`  | `src/manager/tests/diagnostics_and_lifecycle.rs` |  637 | 診断ログ出力・セキュリティ保護・パニックガード・再接続バックオフ・高頻度スロットルテスト。           |
| `src/manager`  | `src/manager/tests/head_locked.rs`               |  365 | 視界固定（HeadLocked）モードの配置・操作・プレビュー・受動表示テスト。                               |
| `src/manager`  | `src/manager/tests/mod.rs`                       |  644 | オーバーレイマネージャ（起動・基本制御・座標判定・診断ログ・安全停止）の単体テスト。                 |
| `src/manager`  | `src/manager/tests/pointer_and_evade.rs`         |  369 | ポインター光線判定・カーソル専用オーバーレイ・ピア差分・外部競合自動退避テスト。                     |
| `src`          | `src/math_tests.rs`                              |  433 | `math` モジュールの単体テスト。                                                                      |
| `src`          | `src/math.rs`                                    |  550 | OpenVR 座標系向けの軽量 3D ベクトル・変換行列演算。                                                  |
| `src`          | `src/passive_and_ui_config_tests.rs`             |  267 | 第 25 次改修（`OverlayUiConfig`・Raw フレーム・`VREvent_Quit`・受動接続・推奨寸法）の単体テスト。    |
| `src/renderer` | `src/renderer/canvas.rs`                         |  390 | 軽量 2D RGBA ソフトウェアキャンバス。                                                                |
| `src/renderer` | `src/renderer/font.rs`                           |  255 | フォント読み込み・WOFF2/WOFF1 展開・テキスト省略および文字描画ヘルパー。                             |
| `src/renderer` | `src/renderer/hud.rs`                            |  452 | 視界固定（HeadLocked HUD）モード向けのボタン群・情報欄・プレビュー描画。                             |
| `src/renderer` | `src/renderer/image_layout.rs`                   |  381 | パネル内画像スロットおよび手首モード画像付きコンパクトレイアウト描画。                               |
| `src/renderer` | `src/renderer/mod.rs`                            |  749 | ソフトウェア RGBA パネル描画エンジンと PNG プレビューエンコーダ。                                    |
| `src/renderer` | `src/renderer/tests.rs`                          |  636 | `renderer` モジュールの単体テスト。                                                                  |
| `src/types`    | `src/types/config.rs`                            |  294 | オーバーレイ動作設定（ホスト専用パス隔離）および IPC 向け UI 設定型。                                |
| `src/types`    | `src/types/image.rs`                             |  216 | パネル内ラスタ画像スロット（[`PanelImage`]）定義と PNG デコード検証。                                |
| `src/types`    | `src/types/mod.rs`                               |  626 | オーバーレイの公開データ型定義。                                                                     |
| `src/types`    | `src/types/runtime.rs`                           |  301 | オーバーレイのピア情報・診断スナップショット・ランタイム状態・イベント型定義。                       |
| `src/types`    | `src/types/tests.rs`                             |  386 | `types` モジュールの単体テスト。                                                                     |

## 2. モジュール依存関係図

モジュール数が 30 件を超えているため、レイヤー単位に集約して表示しています。

```mermaid
flowchart LR
  n_root["root (1)"]
  n_src["src (9)"]
  n_src_backend["src/backend (9)"]
  n_src_manager["src/manager (10)"]
  n_src_renderer["src/renderer (6)"]
  n_src_types["src/types (5)"]
  n_src --> n_src_backend
  n_src --> n_src_manager
  n_src --> n_src_renderer
  n_src --> n_src_types
```

## 3. 公開型・Discriminated Union・Rust 型カタログ

| 種別         | 型名                     | ファイル                    | 説明                                                                             |
| :----------- | :----------------------- | :-------------------------- | :------------------------------------------------------------------------------- |
| `pub struct` | `TrackingSnapshot`       | `src/backend/mod.rs`        | 1 フレーム分の HMD・左右コントローラトラッキングスナップショット。               |
| `pub enum`   | `OverlaySlot`            | `src/backend/mod.rs`        | パネル本体とは別に重ねて表示する補助オーバーレイのスロット。                     |
| `pub struct` | `NullBackend`            | `src/backend/mod.rs`        | 非 VR 環境や単体テスト向けのノーオペレーションバックエンド。                     |
| `pub struct` | `OpenVrBackend`          | `src/backend/openvr/mod.rs` | SteamVR / OpenVR 動的ロードバックエンド本体。                                    |
| `pub struct` | `CoordinationSnapshot`   | `src/coordinator.rs`        | 同一手上のピア調停結果スナップショット。                                         |
| `pub struct` | `PeerCoordinator`        | `src/coordinator.rs`        | プロセス間で VR オーバーレイの競合を調停するコーディネータ。                     |
| `pub enum`   | `OverlayError`           | `src/error.rs`              | VR オーバーレイ処理で発生し得るエラー。                                          |
| `pub struct` | `WatchGestureMetrics`    | `src/gesture.rs`            | 腕時計チラ見判定で算出された距離と角度の計測値。                                 |
| `pub struct` | `WatchVisibilityTracker` | `src/gesture.rs`            | 腕時計を見るジェスチャーによる表示・非表示をヒステリシス付きで管理する。         |
| `pub struct` | `TouchTarget`            | `src/gesture.rs`            | パネル上のタッチ可能矩形領域（正規化 UV 座標）。                                 |
| `pub struct` | `TouchUpdate`            | `src/gesture.rs`            | 1 フレームのタッチ判定結果。                                                     |
| `pub struct` | `TriggerState`           | `src/gesture.rs`            | トリガーの押し込み量 (0.0..=1.0) からヒステリシス付きで押下状態を判定する。      |
| `pub struct` | `TouchTracker`           | `src/gesture.rs`            | 反対側コントローラで指してトリガーで押す操作の状態機械。                         |
| `pub struct` | `VrOverlayHandle`        | `src/manager/handle.rs`     | 稼働中オーバーレイへのスレッドセーフな操作ハンドル。                             |
| `pub struct` | `VrOverlayManager`       | `src/manager/handle.rs`     | VR オーバーレイマネージャの起動エントリポイント。                                |
| `pub struct` | `Vec3`                   | `src/math.rs`               | 3 次元ベクトル。                                                                 |
| `pub struct` | `Mat34`                  | `src/math.rs`               | 3x4 剛体アフィン変換行列（OpenVR `HmdMatrix34_t` 互換）。                        |
| `pub struct` | `PanelLocalPoint`        | `src/math.rs`               | パネルローカル空間における任意の 3D 点の投影座標。                               |
| `pub struct` | `PanelRayHit`            | `src/math.rs`               | 光線がパネル面に当たった位置。                                                   |
| `pub struct` | `HeadLockedLayout`       | `src/math.rs`               | 視界固定時の各パネルの HMD 基準の相対姿勢。                                      |
| `pub struct` | `RenderContext`          | `src/renderer/mod.rs`       | 描画フレームの入力コンテキスト。                                                 |
| `pub struct` | `RenderedPanel`          | `src/renderer/mod.rs`       | 1 フレーム分の描画結果（RGBA バッファとタッチ領域テーブル）。                    |
| `pub struct` | `PanelRenderer`          | `src/renderer/mod.rs`       | パネル描画器。                                                                   |
| `pub struct` | `OverlayUiConfig`        | `src/types/config.rs`       | WebView IPC 等から安全に受け取れる、ローカルファイルパスを含まない UI 設定。     |
| `pub struct` | `OverlayConfig`          | `src/types/config.rs`       | オーバーレイ動作設定。                                                           |
| `pub struct` | `PanelImage`             | `src/types/image.rs`        | パネル内に埋め込む RGBA8888 ラスタ画像。                                         |
| `pub struct` | `ColorRgba`              | `src/types/mod.rs`          | RGBA 8bit カラー。                                                               |
| `pub struct` | `AppIdentity`            | `src/types/mod.rs`          | オーバーレイを利用するアプリケーションの識別情報。                               |
| `pub enum`   | `BadgeTone`              | `src/types/mod.rs`          | ステータスバッジの色調。                                                         |
| `pub struct` | `StatusBadge`            | `src/types/mod.rs`          | パネル上部に並べるステータス表示項目。                                           |
| `pub enum`   | `ButtonStyle`            | `src/types/mod.rs`          | パネル上のボタンの配色スタイル。                                                 |
| `pub struct` | `OverlayButton`          | `src/types/mod.rs`          | パネル上に配置するボタン定義。                                                   |
| `pub struct` | `PanelSpec`              | `src/types/mod.rs`          | ホストアプリから渡すパネル描画仕様。                                             |
| `pub enum`   | `HandSide`               | `src/types/mod.rs`          | 装着対象の手。                                                                   |
| `pub enum`   | `MountPreset`            | `src/types/mod.rs`          | 外部オーバーレイ（VRCX-0 等）との干渉回避用マウントプリセット。                  |
| `pub enum`   | `CoexistenceMode`        | `src/types/mod.rs`          | 同一の手に複数の対応アプリが起動した際の競合調停モード。                         |
| `pub struct` | `CustomOffset`           | `src/types/mod.rs`          | マウント位置・角度のユーザー微調整オフセット（パネルローカル基準）。             |
| `pub struct` | `WatchGestureConfig`     | `src/types/mod.rs`          | 腕時計チラ見ジェスチャー判定パラメータ。                                         |
| `pub struct` | `TouchConfig`            | `src/types/mod.rs`          | 反対の手のコントローラで手首パネルを指してトリガーで押す操作の判定パラメータ。   |
| `pub enum`   | `PanelPlacement`         | `src/types/mod.rs`          | パネルを置く場所の種類。                                                         |
| `pub enum`   | `ScreenSide`             | `src/types/mod.rs`          | 視界固定時にボタン群を置く側。                                                   |
| `pub enum`   | `HudInfoPosition`        | `src/types/mod.rs`          | 視界固定時に情報欄（タイトル・ステータスバッジ）を置く位置。                     |
| `pub enum`   | `PointerHand`            | `src/types/mod.rs`          | 視界固定時にボタンを指して押す手。                                               |
| `pub struct` | `HeadLockedConfig`       | `src/types/mod.rs`          | 視界固定（[`PanelPlacement::HeadLocked`]）時の置き方と見た目の設定。             |
| `pub struct` | `PeerInfo`               | `src/types/runtime.rs`      | 共有レジストリ上で検出された対応アプリのピア情報。                               |
| `pub struct` | `PoseDiagnostics`        | `src/types/runtime.rs`      | デバイスまたはパネルの 3D ワールド姿勢診断情報。                                 |
| `pub struct` | `OverlayDiagnostics`     | `src/types/runtime.rs`      | 実機デバッグ診断モード向けのフレーム詳細スナップショット（`f32` 値を直接保持）。 |
| `pub struct` | `OverlayRuntimeStatus`   | `src/types/runtime.rs`      | オーバーレイの現在ランタイム状態スナップショット。                               |
| `pub enum`   | `OverlayEvent`           | `src/types/runtime.rs`      | ホストアプリへ通知されるオーバーレイイベント。                                   |

## 4. 公開関数・Tauri コマンド仕様一覧

| 種別     | シグネチャ                                                                                                                    | ファイル                          | 説明                                                                                             |
| :------- | :---------------------------------------------------------------------------------------------------------------------------- | :-------------------------------- | :----------------------------------------------------------------------------------------------- |
| `pub fn` | `pub fn with_tracking(tracking: TrackingSnapshot) -> Self`                                                                    | `src/backend/mod.rs`              | テスト用スナップショットを事前設定した `NullBackend` を作成する。                                |
| `pub fn` | `pub fn set_external_conflicts(&mut self, conflicts: Vec<String>)`                                                            | `src/backend/mod.rs`              | 検出されたことにする外部オーバーレイ名を設定する。                                               |
| `pub fn` | `pub fn applied_flags(&self) -> &[(i32, bool)]`                                                                               | `src/backend/mod.rs`              | 適用されたオーバーレイフラグ履歴 `(flag, enabled)` を返す（テスト検証用）。                      |
| `pub fn` | `pub fn is_steamvr_running() -> bool`                                                                                         | `src/backend/openvr/discovery.rs` | SteamVR コアプロセス (`vrserver.exe`) の稼働を受動検出する（Windows）。                          |
| `pub fn` | `pub fn is_steamvr_running() -> bool`                                                                                         | `src/backend/openvr/discovery.rs` | SteamVR コアプロセス (`vrserver`) の稼働を `/proc` から受動検出する（Linux）。                   |
| `pub fn` | `pub fn is_steamvr_running() -> bool`                                                                                         | `src/backend/openvr/discovery.rs` | 非対応 OS では常に SteamVR 未起動として扱う。                                                    |
| `pub fn` | `pub fn now_unix_ms() -> u64`                                                                                                 | `src/coordinator.rs`              | 現在の UNIX エポック時刻 [ms] を返す。                                                           |
| `pub fn` | `pub fn new(identity: AppIdentity, dir_override: Option<&str>) -> Result<Self, OverlayError>`                                 | `src/coordinator.rs`              | 新しいコーディネータを生成する。                                                                 |
| `pub fn` | `pub fn sync(&mut self, preset: MountPreset, now_ms: u64) -> CoordinationSnapshot`                                            | `src/coordinator.rs`              | 自分のハートビートを更新し、同じ手のピア一覧とアクティブ状態を同期する。                         |
| `pub fn` | `pub fn set_active_peer( &self, hand: HandSide, target_app_id: &str, now_ms: u64,`                                            | `src/coordinator.rs`              | 指定した手のアクティブアプリを切り替える。                                                       |
| `pub fn` | `pub fn cleanup(&self)`                                                                                                       | `src/coordinator.rs`              | 終了時に自分のピア登録ファイルを削除する。                                                       |
| `pub fn` | `pub fn is_finite(self) -> bool`                                                                                              | `src/gesture.rs`                  | すべての計測値が有限値かどうかを返す。                                                           |
| `pub fn` | `pub fn compute_watch_gesture_metrics( hmd_world: &Mat34, panel_world: &Mat34, ) -> WatchGestureMetrics`                      | `src/gesture.rs`                  | HMD とパネルのワールド姿勢からチラ見距離・法線角度・視線角度を算出する。                         |
| `pub fn` | `pub fn reset(&mut self)`                                                                                                     | `src/gesture.rs`                  | 状態を強制的に非表示へリセットする（コントローラロスト時等）。                                   |
| `pub fn` | `pub fn update( &mut self, hmd_world: &Mat34, panel_world: &Mat34, cfg: &WatchGestureConfig,`                                 | `src/gesture.rs`                  | HMD とパネルのワールド姿勢から可視状態を更新し、最新の可視状態を返す。                           |
| `pub fn` | `pub fn update_with_interaction_lock( &mut self, hmd_world: &Mat34, panel_world: &Mat34, cfg: &WatchGestureConfig,`           | `src/gesture.rs`                  | HMD とパネルのワールド姿勢から可視状態を更新し、最新の可視状態を返す。                           |
| `pub fn` | `pub fn contains(&self, u: f32, v: f32) -> bool`                                                                              | `src/gesture.rs`                  | UV 座標が矩形内に含まれるかを返す。                                                              |
| `pub fn` | `pub fn update(&mut self, value: f32) -> bool`                                                                                | `src/gesture.rs`                  | 押し込み量を反映し、最新の押下状態を返す。非有限値は離したものとして扱う。                       |
| `pub fn` | `pub fn reset(&mut self)`                                                                                                     | `src/gesture.rs`                  | 押下状態を離した状態へ戻す。                                                                     |
| `pub fn` | `pub fn is_hit_in_interaction_zone(hit: PanelRayHit, cfg: &TouchConfig) -> bool`                                              | `src/gesture.rs`                  | 光線の当たり位置がパネルの操作圏内（パネル矩形内かつ最大距離以内）にあるかを返す。               |
| `pub fn` | `pub fn sync_trigger_pressed(&mut self, was_pressed: bool)`                                                                   | `src/gesture.rs`                  | 操作対象の手を切り替えた際、新しい手の前フレーム押下状態へ内部状態を同期する。                   |
| `pub fn` | `pub fn update( &mut self, hit: Option<PanelRayHit>, trigger_pressed: bool, targets: &[TouchTarget],`                         | `src/gesture.rs`                  | 光線の当たり位置・トリガー状態・ターゲット一覧からホバー・押下を判定する。                       |
| `pub fn` | `pub fn update_panel(&self, spec: PanelSpec) -> Result<(), OverlayError>`                                                     | `src/manager/handle.rs`           | パネル表示内容（タイトル・バッジ・ボタン定義等）を更新する。                                     |
| `pub fn` | `pub fn update_config(&self, config: OverlayConfig) -> Result<(), OverlayError>`                                              | `src/manager/handle.rs`           | 動作設定（装着プリセット・共存モード・チラ見設定等）を更新する。                                 |
| `pub fn` | `pub fn switch_active_peer(&self, target_app_id: String) -> Result<(), OverlayError>`                                         | `src/manager/handle.rs`           | 同一手上のアクティブアプリを指定 ID へ切り替える。                                               |
| `pub fn` | `pub fn status(&self) -> OverlayRuntimeStatus`                                                                                | `src/manager/handle.rs`           | 現在のランタイム状態スナップショットを取得する。                                                 |
| `pub fn` | `pub fn diagnostics(&self) -> Option<OverlayDiagnostics>`                                                                     | `src/manager/handle.rs`           | 実機デバッグ診断モードが有効な場合、最新の詳細診断スナップショットを取得する。                   |
| `pub fn` | `pub fn render_preview_png(&self) -> Result<Vec<u8>, OverlayError>`                                                           | `src/manager/handle.rs`           | 現在のパネル描画内容を PNG バイト列として取得する（デスクトップ UI プレビュー用）。              |
| `pub fn` | `pub fn stop(&self)`                                                                                                          | `src/manager/handle.rs`           | オーバーレイを停止し、バックグラウンドスレッドの終了を待機する。                                 |
| `pub fn` | `pub fn start<F>( identity: AppIdentity, initial_panel: PanelSpec, config: OverlayConfig, on_event: F,`                       | `src/manager/handle.rs`           | 標準の `OpenVrBackend` を使ってオーバーレイワーカースレッドを起動する。                          |
| `pub fn` | `pub fn start_passive<F>( identity: AppIdentity, initial_panel: PanelSpec, mut config: OverlayConfig, on_event: F,`           | `src/manager/handle.rs`           | SteamVR プロセス稼働中のみ受動接続するオーバーレイワーカースレッドを起動する。                   |
| `pub fn` | `pub fn start_with_backend<B, F>( identity: AppIdentity, initial_panel: PanelSpec, config: OverlayConfig, backend: B,`        | `src/manager/handle.rs`           | 任意のバックエンド（テスト用 `NullBackend` 等）を注入して起動する。                              |
| `pub fn` | `pub fn render_static_preview( spec: &PanelSpec, config: &OverlayConfig, ) -> Result<Vec<u8>, OverlayError>`                  | `src/manager/handle.rs`           | オーバーレイ未起動時でも利用可能な静的 PNG プレビューを生成する。                                |
| `pub fn` | `pub fn is_finite(self) -> bool`                                                                                              | `src/math.rs`                     | 全成分が有限値（非 `NaN`・非 `±Infinity`）かどうかを返す。                                       |
| `pub fn` | `pub fn scale(self, s: f32) -> Self`                                                                                          | `src/math.rs`                     | スカラー倍。                                                                                     |
| `pub fn` | `pub fn dot(self, rhs: Self) -> f32`                                                                                          | `src/math.rs`                     | 内積。                                                                                           |
| `pub fn` | `pub fn length(self) -> f32`                                                                                                  | `src/math.rs`                     | ノルム（長さ）。                                                                                 |
| `pub fn` | `pub fn normalized(self) -> Option<Self>`                                                                                     | `src/math.rs`                     | 正規化ベクトルを返す（ゼロベクトル・非有限時は `None`）。                                        |
| `pub fn` | `pub fn angle_between_deg(a: Vec3, b: Vec3) -> f32`                                                                           | `src/math.rs`                     | 2 つの単位ベクトル（または非ゼロベクトル）間の角度 [deg] を算出する。                            |
| `pub fn` | `pub fn is_finite(&self) -> bool`                                                                                             | `src/math.rs`                     | 全要素が有限値（非 `NaN`・非 `±Infinity`）かどうかを返す。                                       |
| `pub fn` | `pub fn from_euler_deg(pitch_deg: f32, yaw_deg: f32, roll_deg: f32) -> Self`                                                  | `src/math.rs`                     | オイラー角（Z → X → Y 順、単位: 度）から回転行列を生成する。                                     |
| `pub fn` | `pub fn from_translation_euler_deg( pos: Vec3, pitch_deg: f32, yaw_deg: f32, roll_deg: f32,`                                  | `src/math.rs`                     | 平行移動 + オイラー角から剛体変換行列を生成する。                                                |
| `pub fn` | `pub fn mul_mat(&self, rhs: &Self) -> Self`                                                                                   | `src/math.rs`                     | 行列積 `self * rhs` を計算する。                                                                 |
| `pub fn` | `pub fn inverse_rigid(&self) -> Self`                                                                                         | `src/math.rs`                     | 剛体変換（直交回転 + 平行移動）の逆行列を返す。                                                  |
| `pub fn` | `pub fn transform_point(&self, p: Vec3) -> Vec3`                                                                              | `src/math.rs`                     | 点を変換する。                                                                                   |
| `pub fn` | `pub fn transform_dir(&self, d: Vec3) -> Vec3`                                                                                | `src/math.rs`                     | 方向ベクトルを回転変換する（平行移動を適用しない）。                                             |
| `pub fn` | `pub fn forward_neg_z(&self) -> Vec3`                                                                                         | `src/math.rs`                     | OpenVR HMD / デバイスの前方ベクトル（ローカル `-Z`）を取得する。                                 |
| `pub fn` | `pub fn normal_pos_z(&self) -> Vec3`                                                                                          | `src/math.rs`                     | OpenVR オーバーレイの前面法線（ローカル `+Z`）を取得する。                                       |
| `pub fn` | `pub fn up_pos_y(&self) -> Vec3`                                                                                              | `src/math.rs`                     | オーバーレイの上方向ベクトル（ローカル `+Y`）を取得する。                                        |
| `pub fn` | `pub fn right_pos_x(&self) -> Vec3`                                                                                           | `src/math.rs`                     | オーバーレイの右方向ベクトル（ローカル `+X`）を取得する。                                        |
| `pub fn` | `pub fn is_finite(self) -> bool`                                                                                              | `src/math.rs`                     | 全座標成分が有限値かどうかを返す。                                                               |
| `pub fn` | `pub fn world_point_to_panel_local( panel_world: &Mat34, point_world: Vec3, panel_width_m: f32, panel_height_m: f32,`         | `src/math.rs`                     | ワールド空間の任意の点をパネルローカル UV + 深度に変換する。                                     |
| `pub fn` | `pub fn is_finite(self) -> bool`                                                                                              | `src/math.rs`                     | 全成分が有限値かどうかを返す。                                                                   |
| `pub fn` | `pub fn is_inside_panel(self) -> bool`                                                                                        | `src/math.rs`                     | 当たった位置がパネルの矩形内かどうかを返す。                                                     |
| `pub fn` | `pub fn local_xy_m(self, panel_width_m: f32, panel_height_m: f32) -> (f32, f32)`                                              | `src/math.rs`                     | パネル中心を原点とするローカル平面座標 [m] (X: 右、Y: 上) を返す。                               |
| `pub fn` | `pub fn world_ray_to_panel_hit( panel_world: &Mat34, origin_world: Vec3, dir_world: Vec3, panel_width_m: f32,`                | `src/math.rs`                     | ワールド座標の光線（始点 `origin` から方向 `dir`）がパネル前面に当たる位置を求める。             |
| `pub fn` | `pub fn compute_mount_matrix( preset: MountPreset, custom: &CustomOffset, stack_index: usize, panel_height_m: f32,`           | `src/math.rs`                     | 装着プリセット・微調整オフセット・並列スタック番号から                                           |
| `pub fn` | `pub fn head_locked_panel_matrix( side: ScreenSide, horizontal_deg: f32, vertical_deg: f32, distance_m: f32,`                 | `src/math.rs`                     | 視線の正面から `side` 側へ `horizontal_deg`、上へ `vertical_deg` 振った方向へ、                  |
| `pub fn` | `pub fn compute_head_locked_layout( cfg: &HeadLockedConfig, buttons_height_m: f32, info_height_m: f32, ) -> HeadLockedLayout` | `src/math.rs`                     | 視界固定設定から、ボタン群と情報欄の HMD 基準姿勢を算出する。                                    |
| `pub fn` | `pub fn compute_head_locked_info_only_pose(cfg: &HeadLockedConfig) -> Option<Mat34>`                                          | `src/math.rs`                     | ボタンなしパッシブ視界固定時の情報欄 HMD 基準姿勢を返す。                                        |
| `pub fn` | `pub fn hud_buttons_height(spec: &PanelSpec) -> u32`                                                                          | `src/renderer/hud.rs`             | 視界固定時のボタン群画像の高さ [px] を返す（ボタンが無い場合も 1 個分の高さを確保する）。        |
| `pub fn` | `pub fn hud_info_height(spec: &PanelSpec) -> u32`                                                                             | `src/renderer/hud.rs`             | 視界固定時の情報欄画像の高さ [px] を返す。                                                       |
| `pub fn` | `pub fn render_hud_buttons( &self, spec: &PanelSpec, hovered_id: Option<&str>, idle_alpha: f32,`                              | `src/renderer/hud.rs`             | 視界固定時のボタン群を、透明な背景へ縦に並べて描画する。                                         |
| `pub fn` | `pub fn render_hud_info(&self, spec: &PanelSpec, alpha: f32) -> RenderedPanel`                                                | `src/renderer/hud.rs`             | 視界固定時の情報欄（タイトル・サブタイトル・ステータスバッジ・画像・フッター）を描画する。       |
| `pub fn` | `pub fn compose_hud_preview( &self, buttons: &RenderedPanel, info: Option<&RenderedPanel>, side: ScreenSide,`                 | `src/renderer/hud.rs`             | 視界固定時のボタン群と情報欄を、設定した位置関係どおりに 1 枚へ並べたプレビュー画像を返す。      |
| `pub fn` | `pub fn new() -> Self`                                                                                                        | `src/renderer/mod.rs`             | デフォルトフォント（同梱 Noto Sans JP WOFF2 優先）で描画器を初期化する。                         |
| `pub fn` | `pub fn with_font_path(font_path: Option<&str>) -> Self`                                                                      | `src/renderer/mod.rs`             | 任意のカスタムフォントファイル（`.woff2` / `.ttf` / `.otf` 等）を指定して初期化する。            |
| `pub fn` | `pub fn render(&self, ctx: &RenderContext<'_>) -> RenderedPanel`                                                              | `src/renderer/mod.rs`             | 現在の状態から 512x640 RGBA パネルとタッチ領域テーブルを生成する。                               |
| `pub fn` | `pub fn compose_with_cursor( &self, base: &RenderedPanel, cursor_uv: Option<(f32, f32)>, cursor_pressing: bool,`              | `src/renderer/mod.rs`             | キャッシュ済みベースパネル RGBA にカーソルのみを合成した新しいバッファを返す。                   |
| `pub fn` | `pub fn render_cursor_sprite(&self, pressing: bool) -> Vec<u8>`                                                               | `src/renderer/mod.rs`             | カーソル専用オーバーレイ用に、透明背景へカーソルだけを描いた正方形 RGBA を返す。                 |
| `pub fn` | `pub fn encode_png(&self, panel: &RenderedPanel) -> Result<Vec<u8>, OverlayError>`                                            | `src/renderer/mod.rs`             | 描画済みパネルを PNG バイト列へエンコードする（デスクトップ UI プレビュー用）。                  |
| `pub fn` | `pub fn sanitized(&self) -> Self`                                                                                             | `src/types/config.rs`             | 全数値フィールド・配列長を安全な有限範囲へクランプしたコピーを返す。                             |
| `pub fn` | `pub fn sanitized(&self) -> Self`                                                                                             | `src/types/config.rs`             | ホスト専用項目を保持したまま、全 UI 設定フィールドを安全範囲へクランプしたコピーを返す。         |
| `pub fn` | `pub fn into_sanitized(mut self) -> Self`                                                                                     | `src/types/config.rs`             | 所有権を受け取り、ホスト専用項目を保持したまま全 UI 設定フィールドを安全範囲へクランプして返す。 |
| `pub fn` | `pub fn from_ui_config(ui: OverlayUiConfig) -> Self`                                                                          | `src/types/config.rs`             | IPC 境界の [`OverlayUiConfig`] をサニタイズし、既定のホスト専用設定と合成して生成する。          |
| `pub fn` | `pub fn apply_ui_config(&mut self, ui: OverlayUiConfig)`                                                                      | `src/types/config.rs`             | ホスト専用のパス項目・接続方針を保持したまま UI 設定のみをサニタイズ適用する。                   |
| `pub fn` | `pub fn to_ui_config(&self) -> OverlayUiConfig`                                                                               | `src/types/config.rs`             | ホスト専用パス項目を除いた [`OverlayUiConfig`] スナップショットを返す。                          |
| `pub fn` | `pub fn from_raw_le_frame(bytes: &[u8], caption: Option<String>) -> Result<Self, OverlayError>`                               | `src/types/image.rs`              | 先頭 8 バイト Little-Endian ヘッダ（`[width: u32, height: u32]`）+ RGBA8888 を検証・構築する。   |
| `pub fn` | `pub fn from_png_bytes(png_bytes: &[u8], caption: Option<String>) -> Result<Self, OverlayError>`                              | `src/types/image.rs`              | PNG バイト列を検証・デコードし、RGBA8888 の [`PanelImage`] を生成する。                          |
| `pub fn` | `pub fn from_hex(hex: &str) -> Option<Self>`                                                                                  | `src/types/mod.rs`                | `#RRGGBB` または `#RRGGBBAA` 形式の 16 進文字列をパースする。                                    |
| `pub fn` | `pub fn format_summary(&self) -> String`                                                                                      | `src/types/runtime.rs`            | 現在の診断フィールドから人間可読な 1 行要約を生成する。                                          |
| `pub fn` | `pub fn stopped(config: &super::OverlayConfig) -> Self`                                                                       | `src/types/runtime.rs`            | オーバーレイ停止中状態のステータスを生成する。                                                   |
| `pub fn` | `pub fn waiting(config: &super::OverlayConfig) -> Self`                                                                       | `src/types/runtime.rs`            | SteamVR 起動待ち（受動待機）状態のステータスを生成する。                                         |

## 5. 品質メトリクス

### 800 行超ファイル警告

- なし（全モジュールが 800 行以下です）

### doc 未記載の公開要素

- なし（全公開要素に doc コメントが記載されています）

<!-- manual:start -->
<!-- ここにリポジトリ固有の設計メモや運用図を追記できます（再生成時に保持されます） -->
<!-- manual:end -->
