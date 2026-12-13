# toolkit-vr

![toolkit-vr 概要](./README/img/overview.svg)

**toolkit-vr** は、SteamVR / OpenVR 向けの腕時計型オーバーレイを提供する純粋 Rust ライブラリクレートです。  
Tauri や特定アプリの業務ロジックに依存せず、ビルド時に CMake や C++ SDK も要求しないため、さまざまな VR コンパニオンアプリへ手軽に組み込めます。

---

## 主な特徴

- **腕時計チラ見ジェスチャー表示**: HMD の視線と手首パネルの法線角度・距離をヒステリシス付きで判定し、腕を顔に向けたときだけ自動で表示・操作有効化します（常時表示切替および操作中の角度ロック対応）。
- **反対の手で指してトリガーで押す操作**: 反対側コントローラ先端から前方へ伸ばした光線がパネルに当たった位置へカーソルを表示し、トリガーを引いた瞬間にカーソル下のボタンを押下して触覚ハプティクスを返します。パネルへ近づけたり重ねたりしただけでは押下せず、トリガーを引いたままボタンへ重ねた場合も押下しません。光線は SteamVR のレーザーと同じくコントローラの先端部品（`tip`）から出し、先端部品を取得できない機種では本体姿勢に `TouchConfig::pointer_offset_m` を加えた位置から出します。光線の届く距離は `TouchConfig::ray_max_distance_m`（既定 0.6m）で調整できます。
- **視界固定表示**: `OverlayConfig::placement` を `PanelPlacement::HeadLocked` にすると、手首ではなく視界の端（頭の動きに追従する位置）へボタン群と情報欄を表示します。ボタン群を置く左右・情報欄の位置（ボタンの上 / 下 / 反対側 / 非表示）・角度・距離・大きさを `HeadLockedConfig` で調整でき、ボタンはカーソルが合っているときだけ不透明になります。運転中など両手がふさがりやすい場面向けで、左右どちらの手でも指してトリガーで押せます。
- **ちらつきを抑えた描画**: カーソルはパネルとは別の小さなオーバーレイとして重ねて表示し、パネル画像は内容が変わったときだけ SteamVR へ送ります。Windows では 2 枚の Direct3D 11 テクスチャへ交互に書き込んで渡し（`d3d11.dll` を実行時に読み込むため追加の依存はありません）、使えない環境では `SetOverlayRaw` で送ります。
- **2 階層の競合回避システム**:
  1. **本クレート採用アプリ間**: `%LOCALAPPDATA%/toolkit-vr/peers/` を介して複数アプリを自動検知し、同じ手に競合した場合はパネル上部にアプリ切替タブ（排他タブ表示 / 肘側スタック並列表示）を自動生成します。
  2. **外部オーバーレイ（VRCX / XSOverlay / OVR Toolkit 等）**: 手首競合検知時に `LeftInnerWrist` → `LeftForearm` へ自動退避＋描画順ブースト（`auto_evade_external` / `evade_sort_order_boost`）を適用します。パネルを指している間はワープを抑止し、操作完了後に安全へ退避します。
- **Noto Sans JP（WOFF2）同梱描画**: 純粋 Rust の WOFF2 デコーダ（`wuff`）＋ `fontdue` により日本語テキストを鮮明に描画します。表示領域に応じたボタン高さの動的調整や幅超過時の省略記号 `…` 付与に対応し、`default-features = false` 指定時は OS フォントへ自動フォールバックします。
- **実機デバッグ診断モード**: `diagnostics_enabled` / `diagnostics_log_path` により、HMD・コントローラ姿勢・カーソル位置・トリガー状態・チラ見角度・競合状態を `VrOverlayHandle::diagnostics()` やログファイル（`.log` / `.jsonl`）へ安全に出力できます。
- **ゼロ CMake / 動的 OpenVR ロード**: `libloading` により実行時に `openvr_api.dll` または SteamVR 本体の `vrclient_x64.dll` を動的ロードします。非 VR 環境でもパニック・クラッシュしません。

---

## 導入方法（`Cargo.toml` / MSRV: Rust 1.90+）

```toml
[dependencies]
toolkit-vr = { git = "https://github.com/Ank-red/toolkit-vr.git", tag = "v1.0.0-pre.5" }
```

同梱フォント（Noto Sans JP WOFF2）を無効化してバイナリサイズを抑え、OS フォントのみ使う場合：

```toml
[dependencies]
toolkit-vr = { git = "https://github.com/Ank-red/toolkit-vr.git", tag = "v1.0.0-pre.5", default-features = false }
```

---

## クイックスタート

```rust
use toolkit_vr::{
    AppIdentity, BadgeTone, ButtonStyle, OverlayButton, OverlayConfig, OverlayEvent, PanelSpec,
    StatusBadge, VrOverlayManager,
};

fn main() -> Result<(), toolkit_vr::OverlayError> {
    let identity = AppIdentity {
        app_id: "my-vr-tool".to_string(),
        display_name: "My VR Tool".to_string(),
        short_label: "MyTool".to_string(),
        accent_hex: "#006494".to_string(),
    };

    let panel = PanelSpec {
        title: "My VR Tool".to_string(),
        subtitle: "Session 01".to_string(),
        accent_hex: "#006494".to_string(),
        badges: vec![StatusBadge {
            label: "状態".to_string(),
            value: "待機中".to_string(),
            tone: BadgeTone::Info,
        }],
        buttons: vec![OverlayButton {
            id: "record".to_string(),
            label: "現在地を記録".to_string(),
            sub_label: Some("反対の手で指してトリガーで実行".to_string()),
            style: ButtonStyle::Primary,
            active: false,
            enabled: true,
        }],
        footer_note: None,
    };

    let handle = VrOverlayManager::start(identity, panel, OverlayConfig::default(), |event| {
        if let OverlayEvent::ButtonPressed { button_id } = event {
            println!("ボタン押下: {button_id}");
        }
    })?;

    // デスクトップ UI 用プレビュー PNG の取得や状態参照が可能
    let _status = handle.status();
    let _png_bytes = handle.render_preview_png()?;

    handle.stop();
    Ok(())
}
```

---

## 装着プリセットと SteamVR ランタイム検出順

### 装着プリセット（`MountPreset`）

パネル下部のシステムバーから VR 空間内でワンタッチ切替できます：

- `LeftInnerWrist`: 左手首・内側（標準の腕時計スタイル）
- `LeftForearm`: 左前腕・肘寄り（外部オーバーレイ競合時の自動退避先）
- `LeftBackHand`: 左手・甲側（手の甲の外側に貼り付く）
- `RightInnerWrist`: 右手首・内側（操作判定とオフセットを左右ミラー反転）

どのプリセットも、腕を体の前へ伸ばして手首の内側（甲側は手の甲）を顔へ向けたときに、パネルの上端が指先側・前面が顔側を向くよう配置されます。パネルの縦辺は前腕に沿い、手首の幅方向へははみ出しません。装着位置・角度は微調整オフセット（`CustomOffset`）でパネル基準に補正できます。

### 視界固定表示（`PanelPlacement::HeadLocked`）

`placement` を `HeadLocked` にすると、パネルを HMD 基準で視界の同じ位置へ表示します。手首の装着プリセット・チラ見判定・複数アプリのタブ切替・外部オーバーレイ退避は使わず、常に表示します。

```rust
use toolkit_vr::{HudInfoPosition, OverlayConfig, PanelPlacement, PointerHand, ScreenSide};

let mut config = OverlayConfig {
    placement: PanelPlacement::HeadLocked,
    ..OverlayConfig::default()
};
config.head_locked.side = ScreenSide::Left; // ボタン群を視界の左側へ
config.head_locked.info_position = HudInfoPosition::OppositeSide; // 情報欄は右側へ
config.head_locked.pointer_hand = PointerHand::Either; // 左右どちらの手でも押せる
```

- **ボタン群**: `PanelSpec::buttons`（最大 6 個）を縦に並べます。カーソルが合っていないボタンは `idle_alpha`（既定 0.45）の不透明度で描き、カーソルが合うと不透明になります。
- **情報欄**: `PanelSpec::title` / `subtitle` / `badges`（最大 6 個）を表示します。現在時刻などの時刻表示は、アプリ側でバッジの値を更新してください。
- **置き方**: `horizontal_angle_deg`（正面から `side` 側へ振る角度、既定 24°）・`vertical_angle_deg`（上が正、既定 -10°）・`distance_m`（既定 0.9m）・`buttons_width_m` / `info_width_m`（既定 0.20m）で調整します。
- **操作**: `pointer_hand` で許可した手のうち、光線がボタン群に当たっている手で指し、その手のトリガーで押します。光線の届く距離は `ray_max_distance_m`（既定 2.5m）です。
- **プレビュー**: `render_static_preview` / `render_preview_png` は、ボタン群と情報欄を設定どおりの位置関係で 1 枚に並べた画像を返します。

### SteamVR ランタイムの自動検出順

1. `OverlayConfig::openvr_dll_path` の明示パス
2. 環境変数 `OPENVR_API_PATH`
3. 実行ファイルと同ディレクトリの `openvr_api.dll`（Linux は `libopenvr_api.so`）
4. システム `PATH` 上の `openvr_api.dll`
5. SteamVR ランタイムの `%LOCALAPPDATA%\openvr\openvrpaths.vrpath` に記載された `vrclient_x64.dll`（`openvr_api.dll` 同梱不要）

---

## ドキュメント

- [開発・ビルド・リリースガイド (`README/DEVELOPMENT.md`)](./README/DEVELOPMENT.md)
- [固有コーディング規約 (`README/CODING_STANDARDS.md`)](./README/CODING_STANDARDS.md)
- [更新履歴 (`README/CHANGELOG.md`)](./README/CHANGELOG.md)

---

## ライセンス

- **クレート本体**: デュアルライセンス **`MPL-2.0 OR GPL-3.0-only`**（利用者の選択によりいずれかを適用できます。詳細は [LICENSE](./LICENSE)・[LICENSE-MPL-2.0](./LICENSE-MPL-2.0)・[LICENSE-GPL-3.0](./LICENSE-GPL-3.0) を参照してください）
- **同梱フォント（Noto Sans JP）**: `SIL Open Font License 1.1`（[assets/fonts/OFL.txt](./assets/fonts/OFL.txt)）
