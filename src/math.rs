//! OpenVR 座標系向けの軽量 3D ベクトル・変換行列演算。
//!
//! OpenVR の右手座標系（`+X` 右、`+Y` 上、`-Z` 前方）に準拠し、
//! `Mat34` は `HmdMatrix34_t` と同じ行優先 `[[f32; 4]; 3]` レイアウトを持つ。

use std::ops::{Add, Sub};

use crate::types::{CustomOffset, MountPreset};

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

    /// 正規化ベクトルを返す（ゼロベクトル時は `None`）。
    pub fn normalized(self) -> Option<Self> {
        let len = self.length();
        if len > 1e-6 {
            Some(self.scale(1.0 / len))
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
pub fn angle_between_deg(a: Vec3, b: Vec3) -> f32 {
    let (Some(na), Some(nb)) = (a.normalized(), b.normalized()) else {
        return 180.0;
    };
    na.dot(nb).clamp(-1.0, 1.0).acos().to_degrees()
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

    /// 平行移動行列を生成する。
    pub const fn from_translation(x: f32, y: f32, z: f32) -> Self {
        Self {
            m: [
                [1.0, 0.0, 0.0, x],
                [0.0, 1.0, 0.0, y],
                [0.0, 0.0, 1.0, z],
            ],
        }
    }

    /// オイラー角（Z → X → Y 順、単位: 度）から回転行列を生成する。
    pub fn from_euler_deg(pitch_deg: f32, yaw_deg: f32, roll_deg: f32) -> Self {
        let (sp, cp) = pitch_deg.to_radians().sin_cos();
        let (sy, cy) = yaw_deg.to_radians().sin_cos();
        let (sr, cr) = roll_deg.to_radians().sin_cos();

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
        rot.m[0][3] = pos.x;
        rot.m[1][3] = pos.y;
        rot.m[2][3] = pos.z;
        rot
    }

    /// 行列積 `self * rhs` を計算する。
    pub fn mul_mat(&self, rhs: &Self) -> Self {
        let mut out = [[0.0_f32; 4]; 3];
        for (r, out_row) in out.iter_mut().enumerate() {
            for c in 0..3 {
                out_row[c] = self.m[r][0] * rhs.m[0][c]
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
}

/// パネルローカル空間における指先座標。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelLocalPoint {
    /// 横方向 UV 座標（左端 = `0.0`, 右端 = `1.0`）。
    pub u: f32,
    /// 縦方向 UV 座標（上端 = `0.0`, 下端 = `1.0`）。
    pub v: f32,
    /// パネル前面からの法線方向距離 [m]（前面側が正、裏抜けが負）。
    pub depth_m: f32,
}

/// ワールド空間の指先位置をパネルローカル UV + 深度に変換する。
pub fn world_point_to_panel_local(
    panel_world: &Mat34,
    point_world: Vec3,
    panel_width_m: f32,
    panel_height_m: f32,
) -> PanelLocalPoint {
    let inv = panel_world.inverse_rigid();
    let local = inv.transform_point(point_world);
    let safe_w = panel_width_m.max(1e-4);
    let safe_h = panel_height_m.max(1e-4);
    let u = (local.x / safe_w) + 0.5;
    let v = 0.5 - (local.y / safe_h);
    PanelLocalPoint {
        u,
        v,
        depth_m: local.z,
    }
}

/// 装着プリセット・微調整オフセット・並列スタック番号から
/// コントローラ基準のオーバーレイ変換行列を算出する。
pub fn compute_mount_matrix(
    preset: MountPreset,
    custom: &CustomOffset,
    stack_index: usize,
    panel_height_m: f32,
) -> Mat34 {
    // コントローラローカル座標系: +X 右, +Y 上, +Z 手首〜肘方向
    let (base_pos, pitch, yaw, roll) = match preset {
        MountPreset::LeftInnerWrist => (Vec3::new(0.035, 0.015, 0.095), -25.0, 90.0, 0.0),
        MountPreset::LeftForearm => (Vec3::new(0.035, 0.015, 0.225), -25.0, 90.0, 0.0),
        MountPreset::LeftBackHand => (Vec3::new(0.0, 0.048, 0.085), -85.0, 0.0, 0.0),
        MountPreset::RightInnerWrist => (Vec3::new(-0.035, 0.015, 0.095), -25.0, -90.0, 0.0),
    };

    // StackedOffset 時、2 番目以降のアプリを肘方向（+Z）へ安全に逃がす
    let stack_shift_z = if stack_index > 0 {
        stack_index as f32 * (panel_height_m + 0.025)
    } else {
        0.0
    };

    let pos = Vec3::new(
        base_pos.x + custom.x_m,
        base_pos.y + custom.y_m,
        base_pos.z + custom.z_m + stack_shift_z,
    );
    Mat34::from_translation_euler_deg(
        pos,
        pitch + custom.pitch_deg,
        yaw + custom.yaw_deg,
        roll + custom.roll_deg,
    )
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
    fn stacked_mount_shifts_along_forearm() {
        let m0 = compute_mount_matrix(
            MountPreset::LeftInnerWrist,
            &CustomOffset::default(),
            0,
            0.18,
        );
        let m1 = compute_mount_matrix(
            MountPreset::LeftInnerWrist,
            &CustomOffset::default(),
            1,
            0.18,
        );
        assert!((m1.position().z - m0.position().z - 0.205).abs() < 1e-4);
    }
}
