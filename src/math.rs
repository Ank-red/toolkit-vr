//! OpenVR 座標系向けの軽量 3D ベクトル・変換行列演算。
//!
//! OpenVR の右手座標系（`+X` 右、`+Y` 上、`-Z` 前方）に準拠し、
//! `Mat34` は `HmdMatrix34_t` と同じ行優先 `[[f32; 4]; 3]` レイアウトを持つ。

use std::ops::{Add, Sub};

use crate::renderer::{PANEL_HEIGHT, PANEL_WIDTH};
use crate::types::{
    CustomOffset, HeadLockedConfig, HudInfoPosition, MountPreset, OverlayConfig, ScreenSide,
    sanitize_f32,
};

/// 並列スタック表示（`StackedOffset`）時のパネル間余白 [m]。
const STACK_MARGIN_M: f32 = 0.020;

/// 3 次元ベクトル。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec3 {
    /// X 成分。
    pub x: f32,
    /// Y 成分。
    pub y: f32,
    /// Z 成分。
    pub z: f32,
}

impl Vec3 {
    /// 新しいベクトルを生成する。
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    /// 全成分が有限値（非 `NaN`・非 `±Infinity`）かどうかを返す。
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    /// スカラー倍。
    #[must_use]
    pub fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    /// 内積。
    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y + self.z * rhs.z
    }

    /// ノルム（長さ）。
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    /// 正規化ベクトルを返す（ゼロベクトル・非有限時は `None`）。
    pub fn normalized(self) -> Option<Self> {
        if !self.is_finite() {
            return None;
        }
        let len = self.length();
        if len.is_finite() && len > 1e-6 {
            let scaled = self.scale(1.0 / len);
            scaled.is_finite().then_some(scaled)
        } else {
            None
        }
    }
}

impl Add for Vec3 {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl Sub for Vec3 {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self::Output {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

/// 2 つの単位ベクトル（または非ゼロベクトル）間の角度 [deg] を算出する。
///
/// 非有限値やゼロベクトルが含まれる場合は安全側の `180.0` を返す。
pub fn angle_between_deg(a: Vec3, b: Vec3) -> f32 {
    let (Some(na), Some(nb)) = (a.normalized(), b.normalized()) else {
        return 180.0;
    };
    let dot = na.dot(nb);
    if !dot.is_finite() {
        return 180.0;
    }
    dot.clamp(-1.0, 1.0).acos().to_degrees()
}

/// 3x4 剛体アフィン変換行列（OpenVR `HmdMatrix34_t` 互換）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat34 {
    /// 行優先 3x4 配列。
    pub m: [[f32; 4]; 3],
}

impl Default for Mat34 {
    fn default() -> Self {
        Self::identity()
    }
}

impl Mat34 {
    /// 単位行列を返す。
    pub const fn identity() -> Self {
        Self {
            m: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
        }
    }

    /// 全要素が有限値（非 `NaN`・非 `±Infinity`）かどうかを返す。
    pub fn is_finite(&self) -> bool {
        self.m.iter().flatten().all(|v| v.is_finite())
    }

    /// 平行移動行列を生成する。
    pub const fn from_translation(x: f32, y: f32, z: f32) -> Self {
        Self {
            m: [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]],
        }
    }

    /// オイラー角（Z → X → Y 順、単位: 度）から回転行列を生成する。
    pub fn from_euler_deg(pitch_deg: f32, yaw_deg: f32, roll_deg: f32) -> Self {
        let safe_pitch = if pitch_deg.is_finite() {
            pitch_deg
        } else {
            0.0
        };
        let safe_yaw = if yaw_deg.is_finite() { yaw_deg } else { 0.0 };
        let safe_roll = if roll_deg.is_finite() { roll_deg } else { 0.0 };
        let (sp, cp) = safe_pitch.to_radians().sin_cos();
        let (sy, cy) = safe_yaw.to_radians().sin_cos();
        let (sr, cr) = safe_roll.to_radians().sin_cos();

        let rx = Self {
            m: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, cp, -sp, 0.0],
                [0.0, sp, cp, 0.0],
            ],
        };
        let ry = Self {
            m: [
                [cy, 0.0, sy, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [-sy, 0.0, cy, 0.0],
            ],
        };
        let rz = Self {
            m: [
                [cr, -sr, 0.0, 0.0],
                [sr, cr, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
        };
        ry.mul_mat(&rx).mul_mat(&rz)
    }

    /// 平行移動 + オイラー角から剛体変換行列を生成する。
    pub fn from_translation_euler_deg(
        pos: Vec3,
        pitch_deg: f32,
        yaw_deg: f32,
        roll_deg: f32,
    ) -> Self {
        let mut rot = Self::from_euler_deg(pitch_deg, yaw_deg, roll_deg);
        rot.m[0][3] = if pos.x.is_finite() { pos.x } else { 0.0 };
        rot.m[1][3] = if pos.y.is_finite() { pos.y } else { 0.0 };
        rot.m[2][3] = if pos.z.is_finite() { pos.z } else { 0.0 };
        rot
    }

    /// 行列積 `self * rhs` を計算する。
    #[must_use]
    pub fn mul_mat(&self, rhs: &Self) -> Self {
        let mut out = [[0.0_f32; 4]; 3];
        for (r, out_row) in out.iter_mut().enumerate() {
            for (c, cell) in out_row.iter_mut().enumerate().take(3) {
                *cell = self.m[r][0] * rhs.m[0][c]
                    + self.m[r][1] * rhs.m[1][c]
                    + self.m[r][2] * rhs.m[2][c];
            }
            out_row[3] = self.m[r][0] * rhs.m[0][3]
                + self.m[r][1] * rhs.m[1][3]
                + self.m[r][2] * rhs.m[2][3]
                + self.m[r][3];
        }
        Self { m: out }
    }

    /// 剛体変換（直交回転 + 平行移動）の逆行列を返す。
    #[must_use]
    pub fn inverse_rigid(&self) -> Self {
        let r = &self.m;
        let tx = r[0][3];
        let ty = r[1][3];
        let tz = r[2][3];
        let inv_tx = -(r[0][0] * tx + r[1][0] * ty + r[2][0] * tz);
        let inv_ty = -(r[0][1] * tx + r[1][1] * ty + r[2][1] * tz);
        let inv_tz = -(r[0][2] * tx + r[1][2] * ty + r[2][2] * tz);
        Self {
            m: [
                [r[0][0], r[1][0], r[2][0], inv_tx],
                [r[0][1], r[1][1], r[2][1], inv_ty],
                [r[0][2], r[1][2], r[2][2], inv_tz],
            ],
        }
    }

    /// 点を変換する。
    pub fn transform_point(&self, p: Vec3) -> Vec3 {
        Vec3::new(
            self.m[0][0] * p.x + self.m[0][1] * p.y + self.m[0][2] * p.z + self.m[0][3],
            self.m[1][0] * p.x + self.m[1][1] * p.y + self.m[1][2] * p.z + self.m[1][3],
            self.m[2][0] * p.x + self.m[2][1] * p.y + self.m[2][2] * p.z + self.m[2][3],
        )
    }

    /// 方向ベクトルを回転変換する（平行移動を適用しない）。
    pub fn transform_dir(&self, d: Vec3) -> Vec3 {
        Vec3::new(
            self.m[0][0] * d.x + self.m[0][1] * d.y + self.m[0][2] * d.z,
            self.m[1][0] * d.x + self.m[1][1] * d.y + self.m[1][2] * d.z,
            self.m[2][0] * d.x + self.m[2][1] * d.y + self.m[2][2] * d.z,
        )
    }

    /// 平行移動成分（ワールド位置）を取得する。
    pub const fn position(&self) -> Vec3 {
        Vec3::new(self.m[0][3], self.m[1][3], self.m[2][3])
    }

    /// OpenVR HMD / デバイスの前方ベクトル（ローカル `-Z`）を取得する。
    pub fn forward_neg_z(&self) -> Vec3 {
        Vec3::new(-self.m[0][2], -self.m[1][2], -self.m[2][2])
    }

    /// OpenVR オーバーレイの前面法線（ローカル `+Z`）を取得する。
    pub fn normal_pos_z(&self) -> Vec3 {
        Vec3::new(self.m[0][2], self.m[1][2], self.m[2][2])
    }

    /// オーバーレイの上方向ベクトル（ローカル `+Y`）を取得する。
    pub fn up_pos_y(&self) -> Vec3 {
        Vec3::new(self.m[0][1], self.m[1][1], self.m[2][1])
    }

    /// オーバーレイの右方向ベクトル（ローカル `+X`）を取得する。
    pub fn right_pos_x(&self) -> Vec3 {
        Vec3::new(self.m[0][0], self.m[1][0], self.m[2][0])
    }
}

/// パネルローカル空間における任意の 3D 点の投影座標。
///
/// 通常の光線ポインティング判定には [`PanelRayHit`] および [`world_ray_to_panel_hit`] を使用する。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelLocalPoint {
    /// 横方向 UV 座標（左端 = `0.0`, 右端 = `1.0`）。
    pub u: f32,
    /// 縦方向 UV 座標（上端 = `0.0`, 下端 = `1.0`）。
    pub v: f32,
    /// パネル前面からの法線方向距離 [m]（前面側が正、裏抜けが負）。
    pub depth_m: f32,
}

impl PanelLocalPoint {
    /// 全座標成分が有限値かどうかを返す。
    pub fn is_finite(self) -> bool {
        self.u.is_finite() && self.v.is_finite() && self.depth_m.is_finite()
    }
}

/// ワールド空間の任意の点をパネルローカル UV + 深度に変換する。
///
/// コントローラ光線とパネル面の交点判定には [`world_ray_to_panel_hit`] を使用する。
pub fn world_point_to_panel_local(
    panel_world: &Mat34,
    point_world: Vec3,
    panel_width_m: f32,
    panel_height_m: f32,
) -> PanelLocalPoint {
    if !panel_world.is_finite() || !point_world.is_finite() {
        return PanelLocalPoint {
            u: f32::NAN,
            v: f32::NAN,
            depth_m: f32::NAN,
        };
    }
    let inv = panel_world.inverse_rigid();
    let local = inv.transform_point(point_world);
    if !local.is_finite() {
        return PanelLocalPoint {
            u: f32::NAN,
            v: f32::NAN,
            depth_m: f32::NAN,
        };
    }
    let default_w = OverlayConfig::default().width_m;
    let default_h = default_w * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
    let safe_w = sanitize_f32(panel_width_m, default_w, 1e-4, 10.0);
    let safe_h = sanitize_f32(panel_height_m, default_h, 1e-4, 10.0);
    let u = (local.x / safe_w) + 0.5;
    let v = 0.5 - (local.y / safe_h);
    PanelLocalPoint {
        u,
        v,
        depth_m: local.z,
    }
}

/// 光線がパネル面に当たった位置。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelRayHit {
    /// 横方向 UV 座標（左端 = `0.0`, 右端 = `1.0`、パネル外は範囲外の値）。
    pub u: f32,
    /// 縦方向 UV 座標（上端 = `0.0`, 下端 = `1.0`、パネル外は範囲外の値）。
    pub v: f32,
    /// 光線始点からパネル面までの距離 [m]。
    pub distance_m: f32,
}

impl PanelRayHit {
    /// 全成分が有限値かどうかを返す。
    pub fn is_finite(self) -> bool {
        self.u.is_finite() && self.v.is_finite() && self.distance_m.is_finite()
    }

    /// 当たった位置がパネルの矩形内かどうかを返す。
    pub fn is_inside_panel(self) -> bool {
        (0.0..=1.0).contains(&self.u) && (0.0..=1.0).contains(&self.v)
    }

    /// パネル中心を原点とするローカル平面座標 [m] (X: 右、Y: 上) を返す。
    pub fn local_xy_m(self, panel_width_m: f32, panel_height_m: f32) -> (f32, f32) {
        (
            (self.u - 0.5) * panel_width_m,
            (0.5 - self.v) * panel_height_m,
        )
    }
}

/// ワールド座標の光線（始点 `origin` から方向 `dir`）がパネル前面に当たる位置を求める。
///
/// 光線始点がパネル前面側にあり、光線がパネル面へ向かっている場合のみ `Some` を返す。
/// パネル裏側からの光線やパネル面と平行な光線は `None` とする。
pub fn world_ray_to_panel_hit(
    panel_world: &Mat34,
    origin_world: Vec3,
    dir_world: Vec3,
    panel_width_m: f32,
    panel_height_m: f32,
) -> Option<PanelRayHit> {
    if !panel_world.is_finite() || !origin_world.is_finite() || !dir_world.is_finite() {
        return None;
    }
    let inv = panel_world.inverse_rigid();
    let o = inv.transform_point(origin_world);
    let d = inv.transform_dir(dir_world).normalized()?;
    // 始点がパネル前面側にあり、光線がパネル面へ向かっているときだけ当たりとする
    if o.z <= 0.0 || d.z >= -1e-3 {
        return None;
    }
    let t = -o.z / d.z;
    let hit_x = o.x + d.x * t;
    let hit_y = o.y + d.y * t;
    let default_w = OverlayConfig::default().width_m;
    let default_h = default_w * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
    let safe_w = sanitize_f32(panel_width_m, default_w, 1e-4, 10.0);
    let safe_h = sanitize_f32(panel_height_m, default_h, 1e-4, 10.0);
    let hit = PanelRayHit {
        u: (hit_x / safe_w) + 0.5,
        v: 0.5 - (hit_y / safe_h),
        distance_m: t,
    };
    hit.is_finite().then_some(hit)
}

/// 装着プリセット・微調整オフセット・並列スタック番号から
/// コントローラ基準のオーバーレイ変換行列を算出する。
///
/// `custom` はコントローラ絶対座標ではなく、各プリセット基準のパネルローカル空間
/// （`+X` 右、`+Y` 上、`+Z` パネル前面）での相対移動・相対回転として合成する。
/// これにより `LeftBackHand` 等の大きな基準角でもジンバルロックや軸ねじれを防ぐ。
/// `RightInnerWrist` では左手プリセットと直感的に左右鏡像対称になるよう
/// `x_m` / `yaw_deg` / `roll_deg` の符号をミラー反転する。
pub fn compute_mount_matrix(
    preset: MountPreset,
    custom: &CustomOffset,
    stack_index: usize,
    panel_height_m: f32,
) -> Mat34 {
    // コントローラローカル座標系: +X 右, +Y 上（親指側）, -Z 指先前方, +Z 手首〜肘方向。
    // 左手で握った場合、手のひら・手首内側は +X、手の甲は -X を向く（右手はその鏡像）。
    //
    // 基準姿勢は「腕を体の前へ伸ばし、手首内側（または手の甲）を顔へ向けた姿勢」で
    // パネル前面法線 +Z_panel が HMD 側、+Y_panel が指先方向（-Z）、
    // +X_panel が体の中心側を向くように定める。パネルの縦辺が前腕に沿うため、
    // 縦長パネルが手首の幅方向へはみ出さない。pitch ±15° は前面を体の中心側へ傾ける。
    let (base_pos, pitch, yaw, roll) = match preset {
        MountPreset::LeftInnerWrist => (Vec3::new(0.040, -0.015, 0.090), 15.0, 90.0, -90.0),
        MountPreset::LeftForearm => (Vec3::new(0.040, -0.015, 0.220), 15.0, 90.0, -90.0),
        MountPreset::LeftBackHand => (Vec3::new(-0.045, -0.015, 0.060), -15.0, -90.0, 90.0),
        MountPreset::RightInnerWrist => (Vec3::new(-0.040, -0.015, 0.090), 15.0, -90.0, 90.0),
    };

    // StackedOffset 時、前腕軸（+Z）に沿って並ぶパネル縦寸法＋余白で肘側へ逃がす
    let default_h = OverlayConfig::default().width_m * (PANEL_HEIGHT as f32 / PANEL_WIDTH as f32);
    let safe_panel_height_m = sanitize_f32(panel_height_m, default_h, 0.01, 2.0);
    let clamped_stack_index = stack_index.min(16);
    let stack_shift_z = if clamped_stack_index > 0 {
        clamped_stack_index as f32 * (safe_panel_height_m + STACK_MARGIN_M)
    } else {
        0.0
    };

    let base_mat = Mat34::from_translation_euler_deg(
        Vec3::new(base_pos.x, base_pos.y, base_pos.z + stack_shift_z),
        pitch,
        yaw,
        roll,
    );

    let safe_custom = custom.sanitized();
    let (cx, cyaw, croll) = match preset {
        MountPreset::RightInnerWrist => (
            -safe_custom.x_m,
            -safe_custom.yaw_deg,
            -safe_custom.roll_deg,
        ),
        MountPreset::LeftInnerWrist | MountPreset::LeftForearm | MountPreset::LeftBackHand => {
            (safe_custom.x_m, safe_custom.yaw_deg, safe_custom.roll_deg)
        }
    };
    let custom_local_mat = Mat34::from_translation_euler_deg(
        Vec3::new(cx, safe_custom.y_m, safe_custom.z_m),
        safe_custom.pitch_deg,
        cyaw,
        croll,
    );

    base_mat.mul_mat(&custom_local_mat)
}

/// 視界固定時に、ボタン群と情報欄の間に空ける余白 [m]。
pub const HUD_PANEL_GAP_M: f32 = 0.015;

/// 視界固定時の各パネルの HMD 基準の相対姿勢。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadLockedLayout {
    /// ボタン群の HMD 基準姿勢。
    pub buttons: Mat34,
    /// 情報欄の HMD 基準姿勢（表示しない場合は `None`）。
    pub info: Option<Mat34>,
}

/// 視線の正面から `side` 側へ `horizontal_deg`、上へ `vertical_deg` 振った方向へ、
/// 距離 `distance_m` の位置に、目の方を向けたパネルの HMD 基準姿勢を返す。
pub fn head_locked_panel_matrix(
    side: ScreenSide,
    horizontal_deg: f32,
    vertical_deg: f32,
    distance_m: f32,
) -> Mat34 {
    // HMD ローカル座標系: +X 右, +Y 上, -Z 視線前方。
    // Y 軸回りの正の回転は前方 (-Z) を左 (-X) へ振るため、右側へ置くときは負の角度にする。
    let yaw = match side {
        ScreenSide::Right => -horizontal_deg,
        ScreenSide::Left => horizontal_deg,
    };
    let rot = Mat34::from_euler_deg(vertical_deg, yaw, 0.0);
    let pos = rot.transform_point(Vec3::new(0.0, 0.0, -distance_m));
    Mat34::from_translation_euler_deg(pos, vertical_deg, yaw, 0.0)
}

/// 視界固定設定から、ボタン群と情報欄の HMD 基準姿勢を算出する。
///
/// `buttons_height_m` / `info_height_m` は各パネルの縦寸法 [m]。情報欄を上下に置く場合は
/// ボタン群と同じ面の上で縦方向へずらし、反対側に置く場合は左右対称の位置へ置く。
pub fn compute_head_locked_layout(
    cfg: &HeadLockedConfig,
    buttons_height_m: f32,
    info_height_m: f32,
) -> HeadLockedLayout {
    let safe = cfg.sanitized();
    let buttons = head_locked_panel_matrix(
        safe.side,
        safe.horizontal_angle_deg,
        safe.vertical_angle_deg,
        safe.distance_m,
    );
    let bh = sanitize_f32(buttons_height_m, 0.25, 0.01, 2.0);
    let ih = sanitize_f32(info_height_m, 0.12, 0.01, 2.0);
    let shift = bh / 2.0 + HUD_PANEL_GAP_M + ih / 2.0;
    let info = match safe.info_position {
        HudInfoPosition::Above => Some(buttons.mul_mat(&Mat34::from_translation(0.0, shift, 0.0))),
        HudInfoPosition::Below => Some(buttons.mul_mat(&Mat34::from_translation(0.0, -shift, 0.0))),
        HudInfoPosition::OppositeSide => Some(head_locked_panel_matrix(
            safe.side.opposite(),
            safe.horizontal_angle_deg,
            safe.vertical_angle_deg,
            safe.distance_m,
        )),
        HudInfoPosition::Hidden => None,
    };
    HeadLockedLayout { buttons, info }
}

/// ボタンなしパッシブ視界固定時の情報欄 HMD 基準姿勢を返す。
///
/// `OppositeSide` の場合は反対側、`Above` / `Below` の場合は存在しないボタン枠の分を
/// ずらさず基準側（`side`）へそのまま配置する。`Hidden` の場合は `None` を返す。
pub fn compute_head_locked_info_only_pose(cfg: &HeadLockedConfig) -> Option<Mat34> {
    let safe = cfg.sanitized();
    match safe.info_position {
        HudInfoPosition::Hidden => None,
        HudInfoPosition::OppositeSide => Some(head_locked_panel_matrix(
            safe.side.opposite(),
            safe.horizontal_angle_deg,
            safe.vertical_angle_deg,
            safe.distance_m,
        )),
        HudInfoPosition::Above | HudInfoPosition::Below => Some(head_locked_panel_matrix(
            safe.side,
            safe.horizontal_angle_deg,
            safe.vertical_angle_deg,
            safe.distance_m,
        )),
    }
}

#[cfg(test)]
#[path = "math_tests.rs"]
mod tests;
