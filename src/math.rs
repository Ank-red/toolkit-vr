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
fn head_locked_panel_matrix(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rigid_inverse_roundtrip() {
        let m = Mat34::from_translation_euler_deg(Vec3::new(0.4, 1.2, -0.8), 25.0, -60.0, 15.0);
        let inv = m.inverse_rigid();
        let prod = m.mul_mat(&inv);
        let id = Mat34::identity();
        for r in 0..3 {
            for c in 0..4 {
                assert!((prod.m[r][c] - id.m[r][c]).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn world_point_maps_to_expected_panel_uv() {
        let panel = Mat34::from_translation(0.0, 1.0, -0.5);
        // パネル中心の 2cm 手前 (+Z)
        let center = world_point_to_panel_local(&panel, Vec3::new(0.0, 1.0, -0.48), 0.20, 0.25);
        assert!((center.u - 0.5).abs() < 1e-5);
        assert!((center.v - 0.5).abs() < 1e-5);
        assert!((center.depth_m - 0.02).abs() < 1e-5);

        // 左上角 (x = -0.10, y = +0.125)
        let corner = Vec3::new(-0.10, 1.125, -0.5);
        let top_left = world_point_to_panel_local(&panel, corner, 0.20, 0.25);
        assert!(top_left.u.abs() < 1e-5);
        assert!(top_left.v.abs() < 1e-5);
        assert!(top_left.depth_m.abs() < 1e-5);
    }

    #[test]
    fn stacked_mount_shifts_along_forearm_without_overlap() {
        let panel_h = 0.18_f32;

        // どのプリセットも前腕軸（+Z）に沿う寸法はパネル縦幅
        for preset in [
            MountPreset::LeftInnerWrist,
            MountPreset::LeftForearm,
            MountPreset::LeftBackHand,
            MountPreset::RightInnerWrist,
        ] {
            let m0 = compute_mount_matrix(preset, &CustomOffset::default(), 0, panel_h);
            let m1 = compute_mount_matrix(preset, &CustomOffset::default(), 1, panel_h);
            let shift = m1.position().z - m0.position().z;
            assert!(
                (shift - (panel_h + STACK_MARGIN_M)).abs() < 1e-4,
                "{preset:?} の積み重ね間隔がパネル縦幅＋余白であること (shift={shift})"
            );
            // パネル上軸が前腕軸に沿っているため、縦幅分ずらせば重ならない
            assert!(m0.up_pos_y().z.abs() > 0.99);
        }
    }

    /// 腕を体の前へ伸ばして手元を見る姿勢で、パネルが HMD を向き、
    /// 文字が横倒しにならない（上軸が指先・右軸が体の右側）ことを確認する。
    fn assert_readable_from_hmd(label: &str, ctrl: Mat34, preset: MountPreset) {
        // HMD: (0, 1.6, 0) で -Z 前方を見ている
        let hmd_pos = Vec3::new(0.0, 1.60, 0.0);
        let mount = compute_mount_matrix(preset, &CustomOffset::default(), 0, 0.18);
        let panel = ctrl.mul_mat(&mount);
        let to_hmd = (hmd_pos - panel.position())
            .normalized()
            .expect("non-zero vector");
        let normal_angle = angle_between_deg(panel.normal_pos_z(), to_hmd);
        assert!(
            normal_angle < 50.0,
            "{label}: 法線が HMD を向き、表示しきい値 55° に余裕があること (angle={normal_angle})"
        );
        assert!(
            panel.up_pos_y().z < -0.95,
            "{label}: 上軸が指先（前方 -Z）を向くこと (up={:?})",
            panel.up_pos_y()
        );
        assert!(
            panel.right_pos_x().x > 0.95,
            "{label}: 右軸が体の右側（+X）を向くこと (right={:?})",
            panel.right_pos_x()
        );
    }

    #[test]
    fn forward_arm_pose_faces_hmd_with_upright_text() {
        // 左手のひらを上へ向けて腕を前へ伸ばす姿勢
        // （コントローラ +X 手のひら側 → 上、+Y 親指側 → 左、-Z 指先 → 前方）
        let left_palm_up =
            Mat34::from_translation_euler_deg(Vec3::new(-0.15, 1.25, -0.35), 0.0, 0.0, 90.0);
        assert_readable_from_hmd("LeftInnerWrist", left_palm_up, MountPreset::LeftInnerWrist);
        assert_readable_from_hmd("LeftForearm", left_palm_up, MountPreset::LeftForearm);

        // 右手のひらを上へ向けて腕を前へ伸ばす姿勢
        // （コントローラ -X 手のひら側 → 上、+Y 親指側 → 右）
        let right_palm_up =
            Mat34::from_translation_euler_deg(Vec3::new(0.15, 1.25, -0.35), 0.0, 0.0, -90.0);
        assert_readable_from_hmd(
            "RightInnerWrist",
            right_palm_up,
            MountPreset::RightInnerWrist,
        );

        // 左手の甲を上へ向けて腕を前へ伸ばす姿勢
        // （コントローラ -X 手の甲側 → 上、+Y 親指側 → 右）
        let left_back_up =
            Mat34::from_translation_euler_deg(Vec3::new(-0.15, 1.25, -0.35), 0.0, 0.0, -90.0);
        assert_readable_from_hmd("LeftBackHand", left_back_up, MountPreset::LeftBackHand);
    }

    #[test]
    fn mount_presets_sit_on_the_expected_side_of_the_hand() {
        let at = |preset| compute_mount_matrix(preset, &CustomOffset::default(), 0, 0.18);
        // 左手首内側・左前腕は手のひら側（+X）へ向く
        assert!(at(MountPreset::LeftInnerWrist).normal_pos_z().x > 0.9);
        assert!(at(MountPreset::LeftForearm).normal_pos_z().x > 0.9);
        assert!(
            at(MountPreset::LeftForearm).position().z
                > at(MountPreset::LeftInnerWrist).position().z
        );
        // 左手の甲は手の甲側（-X）に貼り付き、外側を向く
        let back = at(MountPreset::LeftBackHand);
        assert!(back.position().x < 0.0);
        assert!(back.normal_pos_z().x < -0.9);
        // 右手首内側は右手の手のひら側（-X）へ向く
        assert!(at(MountPreset::RightInnerWrist).normal_pos_z().x < -0.9);
    }

    #[test]
    fn custom_offset_moves_in_panel_local_space_and_avoids_gimbal_lock() {
        let base = compute_mount_matrix(
            MountPreset::LeftInnerWrist,
            &CustomOffset::default(),
            0,
            0.18,
        );

        // パネルローカル +Z（法線手前方向）へ 3cm 移動
        let moved_z = compute_mount_matrix(
            MountPreset::LeftInnerWrist,
            &CustomOffset {
                z_m: 0.03,
                ..CustomOffset::default()
            },
            0,
            0.18,
        );
        let delta = moved_z.position() - base.position();
        let expected = base.normal_pos_z().scale(0.03);
        assert!((delta.x - expected.x).abs() < 1e-5);
        assert!((delta.y - expected.y).abs() < 1e-5);
        assert!((delta.z - expected.z).abs() < 1e-5);

        // LeftBackHand（基準 yaw=-90°・roll=90°）に対してさらに pitch=-15°・yaw=20°・roll=10° を加えても
        // 直交基底が崩れず（ジンバルロックせず）yaw と roll が独立に効くこと
        let yaw_only = compute_mount_matrix(
            MountPreset::LeftBackHand,
            &CustomOffset {
                pitch_deg: -15.0,
                yaw_deg: 20.0,
                ..CustomOffset::default()
            },
            0,
            0.18,
        );
        let roll_only = compute_mount_matrix(
            MountPreset::LeftBackHand,
            &CustomOffset {
                pitch_deg: -15.0,
                roll_deg: 20.0,
                ..CustomOffset::default()
            },
            0,
            0.18,
        );
        // ジンバルロックしていないので yaw と roll で異なる姿勢になる
        let normal_diff = (yaw_only.normal_pos_z() - roll_only.normal_pos_z()).length();
        assert!(
            normal_diff > 0.25,
            "yaw と roll が独立した回転として効くこと (diff={normal_diff})"
        );
        // 直交性・正規性確認
        assert!((yaw_only.normal_pos_z().length() - 1.0).abs() < 1e-5);
        assert!(yaw_only.normal_pos_z().dot(yaw_only.up_pos_y()).abs() < 1e-5);
    }

    #[test]
    fn right_inner_wrist_mirrors_custom_offset_symmetrically() {
        let custom = CustomOffset {
            x_m: 0.02,
            y_m: 0.01,
            z_m: 0.03,
            pitch_deg: 5.0,
            yaw_deg: 12.0,
            roll_deg: -8.0,
        };
        let left = compute_mount_matrix(MountPreset::LeftInnerWrist, &custom, 0, 0.18);
        let right = compute_mount_matrix(MountPreset::RightInnerWrist, &custom, 0, 0.18);

        let lp = left.position();
        let rp = right.position();
        assert!((lp.x + rp.x).abs() < 1e-5);
        assert!((lp.y - rp.y).abs() < 1e-5);
        assert!((lp.z - rp.z).abs() < 1e-5);

        let ln = left.normal_pos_z();
        let rn = right.normal_pos_z();
        assert!((ln.x + rn.x).abs() < 1e-5);
        assert!((ln.y - rn.y).abs() < 1e-5);
        assert!((ln.z - rn.z).abs() < 1e-5);
    }

    #[test]
    fn non_finite_inputs_fail_safely_in_math_helpers() {
        assert_eq!(
            angle_between_deg(Vec3::new(f32::NAN, 0.0, 1.0), Vec3::new(0.0, 0.0, 1.0)),
            180.0
        );
        assert_eq!(
            angle_between_deg(Vec3::new(f32::INFINITY, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0)),
            180.0
        );
        assert!(Vec3::new(1e30, 1e30, 1e30).normalized().is_none());

        let bad_panel = Mat34::from_translation(f32::NAN, 0.0, 0.0);
        assert!(!bad_panel.is_finite());
        let local = world_point_to_panel_local(&bad_panel, Vec3::new(0.0, 0.0, 0.0), 0.145, 0.18);
        assert!(!local.is_finite());

        let bad_custom = CustomOffset {
            x_m: f32::NAN,
            y_m: f32::INFINITY,
            z_m: f32::NEG_INFINITY,
            pitch_deg: f32::NAN,
            yaw_deg: f32::INFINITY,
            roll_deg: f32::NEG_INFINITY,
        };
        let mount = compute_mount_matrix(MountPreset::LeftInnerWrist, &bad_custom, 0, f32::NAN);
        assert!(mount.is_finite());
    }

    #[test]
    fn head_locked_buttons_sit_on_the_chosen_side_and_face_the_eyes() {
        for side in [ScreenSide::Left, ScreenSide::Right] {
            let cfg = HeadLockedConfig {
                side,
                horizontal_angle_deg: 30.0,
                vertical_angle_deg: -10.0,
                distance_m: 1.0,
                ..HeadLockedConfig::default()
            };
            let layout = compute_head_locked_layout(&cfg, 0.25, 0.12);
            let p = layout.buttons.position();
            // 前方・指定した側・やや下にある
            assert!(p.z < 0.0, "{side:?}: 前方にあること ({p:?})");
            match side {
                ScreenSide::Right => assert!(p.x > 0.3, "右側にあること ({p:?})"),
                ScreenSide::Left => assert!(p.x < -0.3, "左側にあること ({p:?})"),
            }
            assert!(p.y < 0.0, "やや下にあること ({p:?})");
            assert!(
                (p.length() - 1.0).abs() < 1e-4,
                "距離が設定どおりであること"
            );
            // 前面が目（原点）の方を向き、文字が上下逆にならない
            let to_eye = Vec3::new(-p.x, -p.y, -p.z).normalized().expect("dir");
            assert!(layout.buttons.normal_pos_z().dot(to_eye) > 0.999);
            assert!(layout.buttons.up_pos_y().y > 0.9);
        }
    }

    #[test]
    fn head_locked_info_panel_follows_the_chosen_position() {
        let base = HeadLockedConfig {
            side: ScreenSide::Right,
            vertical_angle_deg: 0.0,
            ..HeadLockedConfig::default()
        };
        let bh = 0.25;
        let ih = 0.12;
        let shift = bh / 2.0 + HUD_PANEL_GAP_M + ih / 2.0;

        let above = compute_head_locked_layout(
            &HeadLockedConfig {
                info_position: HudInfoPosition::Above,
                ..base
            },
            bh,
            ih,
        );
        let info = above.info.expect("above");
        let dy = info.position().y - above.buttons.position().y;
        assert!((dy - shift).abs() < 1e-4, "ボタン群のすぐ上 (dy={dy})");

        let below = compute_head_locked_layout(
            &HeadLockedConfig {
                info_position: HudInfoPosition::Below,
                ..base
            },
            bh,
            ih,
        );
        let dy = below.info.expect("below").position().y - below.buttons.position().y;
        assert!((dy + shift).abs() < 1e-4, "ボタン群のすぐ下 (dy={dy})");

        let opposite = compute_head_locked_layout(
            &HeadLockedConfig {
                info_position: HudInfoPosition::OppositeSide,
                ..base
            },
            bh,
            ih,
        );
        let bp = opposite.buttons.position();
        let ip = opposite.info.expect("opposite").position();
        assert!((bp.x + ip.x).abs() < 1e-4 && bp.x > 0.0, "左右対称の位置");
        assert!((bp.y - ip.y).abs() < 1e-4 && (bp.z - ip.z).abs() < 1e-4);

        let hidden = compute_head_locked_layout(
            &HeadLockedConfig {
                info_position: HudInfoPosition::Hidden,
                ..base
            },
            bh,
            ih,
        );
        assert!(hidden.info.is_none());
    }

    #[test]
    fn head_locked_layout_stays_finite_for_broken_settings() {
        let cfg = HeadLockedConfig {
            horizontal_angle_deg: f32::NAN,
            vertical_angle_deg: f32::INFINITY,
            distance_m: -5.0,
            ..HeadLockedConfig::default()
        };
        let layout = compute_head_locked_layout(&cfg, f32::NAN, f32::INFINITY);
        assert!(layout.buttons.is_finite());
        assert!(layout.info.is_some_and(|m| m.is_finite()));
        assert!(layout.buttons.position().length() >= 0.3 - 1e-4);
    }

    #[test]
    fn ray_hits_panel_front_and_rejects_back_or_parallel_rays() {
        // パネル: 原点で +Z（手前）を向く 0.20m x 0.25m
        let panel = Mat34::identity();
        let down = Vec3::new(0.0, 0.0, -1.0);
        // 手前 0.30m から真っ直ぐパネル中心を指す
        let hit = world_ray_to_panel_hit(&panel, Vec3::new(0.0, 0.0, 0.30), down, 0.20, 0.25)
            .expect("front hit");
        assert!((hit.u - 0.5).abs() < 1e-5);
        assert!((hit.v - 0.5).abs() < 1e-5);
        assert!((hit.distance_m - 0.30).abs() < 1e-5);
        assert!(hit.is_inside_panel());

        // 斜め上から右下へ向けて指すと、指した先の位置に当たる
        let slanted = world_ray_to_panel_hit(
            &panel,
            Vec3::new(0.0, 0.10, 0.20),
            Vec3::new(0.05, -0.10, -0.20),
            0.20,
            0.25,
        )
        .expect("slanted hit");
        assert!((slanted.u - 0.75).abs() < 1e-4);
        assert!((slanted.v - 0.5).abs() < 1e-4);

        // パネル裏側からの光線・パネルから離れる光線・平行な光線は当たらない
        let up = Vec3::new(0.0, 0.0, 1.0);
        let behind = Vec3::new(0.0, 0.0, -0.10);
        assert!(world_ray_to_panel_hit(&panel, behind, up, 0.20, 0.25).is_none());
        let front = Vec3::new(0.0, 0.0, 0.10);
        assert!(world_ray_to_panel_hit(&panel, front, up, 0.20, 0.25).is_none());
        let side = Vec3::new(1.0, 0.0, 0.0);
        assert!(world_ray_to_panel_hit(&panel, front, side, 0.20, 0.25).is_none());

        // 非有限値は当たりにしない
        let nan = Vec3::new(f32::NAN, 0.0, 0.3);
        assert!(world_ray_to_panel_hit(&panel, nan, down, 0.20, 0.25).is_none());
    }
}
