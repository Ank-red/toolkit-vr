//! `renderer` モジュールの単体テスト。

use super::canvas::IMAGE_BG_COLOR;
use super::hud::{HUD_INFO_IMAGE_MAX_HEIGHT, HUD_INFO_IMAGE_MIN_HEIGHT};
use super::image_layout::{
    GRID_BUTTON_COL_GAP, GRID_BUTTON_WIDTH, IMAGE_CAPTION_HEIGHT, WRIST_COMPACT_MAP_HEIGHT,
};
use super::*;
use crate::types::{HandSide, HudInfoPosition, OverlayButton, PanelImage, ScreenSide, StatusBadge};

fn sample_spec() -> PanelSpec {
    PanelSpec {
        title: "VR Overlay Demo".to_string(),
        subtitle: "20261205_0100".to_string(),
        accent_hex: "#006494".to_string(),
        badges: vec![
            StatusBadge {
                label: "OSC".to_string(),
                value: "受信中".to_string(),
                tone: BadgeTone::Success,
            },
            StatusBadge {
                label: "記録地点".to_string(),
                value: "12 件".to_string(),
                tone: BadgeTone::Info,
            },
        ],
        buttons: vec![
            OverlayButton {
                id: "record_point".to_string(),
                label: "現在地を記録".to_string(),
                sub_label: Some("OSC 座標を即保存".to_string()),
                style: ButtonStyle::Primary,
                active: false,
                enabled: true,
            },
            OverlayButton {
                id: "toggle_track".to_string(),
                label: "ルート記録開始".to_string(),
                sub_label: None,
                style: ButtonStyle::Success,
                active: true,
                enabled: true,
            },
        ],
        footer_note: None,
        image: None,
    }
}

#[test]
fn renders_valid_rgba_and_png_with_peer_tabs() {
    let renderer = PanelRenderer::new();
    let spec = sample_spec();
    let peers = vec![
        PeerInfo {
            app_id: "app-alpha".to_string(),
            display_name: "Alpha App".to_string(),
            short_label: "Alpha".to_string(),
            accent_hex: "#006494".to_string(),
            hand: HandSide::Left,
            mount_preset: MountPreset::LeftInnerWrist,
            pid: 100,
            updated_at_ms: 1,
        },
        PeerInfo {
            app_id: "app-beta".to_string(),
            display_name: "Beta App".to_string(),
            short_label: "Beta".to_string(),
            accent_hex: "#15803d".to_string(),
            hand: HandSide::Left,
            mount_preset: MountPreset::LeftInnerWrist,
            pid: 200,
            updated_at_ms: 1,
        },
    ];

    let ctx = RenderContext {
        spec: &spec,
        peers: &peers,
        active_peer_id: Some("app-alpha"),
        mount_preset: MountPreset::LeftInnerWrist,
        coexistence_mode: CoexistenceMode::ExclusiveTab,
        external_conflicts: &[],
        hovered_id: Some("record_point"),
        cursor_uv: Some((0.5, 0.6)),
        cursor_pressing: false,
    };

    let panel = renderer.render(&ctx);
    assert_eq!(panel.rgba.len(), (PANEL_WIDTH * PANEL_HEIGHT * 4) as usize);
    assert!(panel.targets.iter().any(|t| t.id == "record_point"));
    assert!(panel.targets.iter().any(|t| t.id == TARGET_MOUNT_CYCLE));
    assert!(panel.targets.iter().any(|t| t.id == TARGET_MODE_TOGGLE));
    let beta_tab = format!("{TARGET_PEER_PREFIX}app-beta");
    assert!(panel.targets.iter().any(|t| t.id == beta_tab));

    let png = renderer.encode_png(&panel).expect("png encode");
    assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
}

#[test]
fn bundled_font_decodes_japanese_when_embedded() {
    if has_bundled_font() {
        let renderer = PanelRenderer::new();
        let font = renderer.active_font().expect("bundled font must decode");
        for ch in ['A', 'あ', 'ア', '町', '…'] {
            let (metrics, bitmap) = font.rasterize(ch, 24.0);
            assert!(
                metrics.width > 0 && metrics.height > 0,
                "グリフ '{ch}' の寸法が正であること"
            );
            assert!(
                !bitmap.is_empty(),
                "グリフ '{ch}' のビットマップが空でないこと"
            );
        }
        // Variable フォント（fvar テーブル）かどうかも展開後バイト列で検査可能にする
        #[cfg(toolkit_vr_has_bundled_font)]
        {
            const BUNDLED_BYTES: &[u8] = include_bytes!(env!("TOOLKIT_VR_BUNDLED_FONT_PATH"));
            let decoded = wuff::decompress_woff2(BUNDLED_BYTES).expect("woff2 decompress");
            let num_tables = u16::from_be_bytes([decoded[4], decoded[5]]) as usize;
            let mut has_fvar = false;
            for i in 0..num_tables {
                let off = 12 + i * 16;
                if &decoded[off..off + 4] == b"fvar" {
                    has_fvar = true;
                }
            }
            eprintln!(
                "[font-check] bundled NotoSansJP-Medium.woff2: tables={num_tables}, is_variable={has_fvar}"
            );
        }
    }
}

#[test]
fn buttons_never_overflow_bottom_bar_with_peer_tabs_three_badge_rows_and_five_buttons() {
    let renderer = PanelRenderer::new();
    let spec = PanelSpec {
        title: "非常に長いアプリケーションタイトルの表示省略テスト".to_string(),
        subtitle: "20261207_session_overflow_check".to_string(),
        accent_hex: "#006494".to_string(),
        badges: (0..6)
            .map(|i| StatusBadge {
                label: format!("項目{i}"),
                value: format!("値 {i} / 非常に長いステータス値"),
                tone: BadgeTone::Info,
            })
            .collect(),
        buttons: (0..5)
            .map(|i| OverlayButton {
                id: format!("btn_{i}"),
                label: format!("アクションボタン {i} の長いラベル"),
                sub_label: if i % 2 == 0 {
                    Some(format!("補足テキスト {i}"))
                } else {
                    None
                },
                style: ButtonStyle::Primary,
                active: i == 0,
                enabled: true,
            })
            .collect(),
        footer_note: Some("非常に長いフッター補足メッセージの表示テスト".to_string()),
        image: None,
    };
    let peers = vec![
        PeerInfo {
            app_id: "app-alpha".to_string(),
            display_name: "Alpha".to_string(),
            short_label: "AlphaLongName".to_string(),
            accent_hex: "#006494".to_string(),
            hand: HandSide::Left,
            mount_preset: MountPreset::LeftInnerWrist,
            pid: 100,
            updated_at_ms: 1,
        },
        PeerInfo {
            app_id: "app-beta".to_string(),
            display_name: "Beta".to_string(),
            short_label: "BetaLongName".to_string(),
            accent_hex: "#15803d".to_string(),
            hand: HandSide::Left,
            mount_preset: MountPreset::LeftInnerWrist,
            pid: 200,
            updated_at_ms: 1,
        },
    ];

    let panel = renderer.render(&RenderContext {
        spec: &spec,
        peers: &peers,
        active_peer_id: Some("app-alpha"),
        mount_preset: MountPreset::LeftInnerWrist,
        coexistence_mode: CoexistenceMode::ExclusiveTab,
        external_conflicts: &[],
        hovered_id: None,
        cursor_uv: None,
        cursor_pressing: false,
    });

    let bottom_target = panel
        .targets
        .iter()
        .find(|t| t.id == TARGET_MOUNT_CYCLE)
        .expect("bottom mount target");

    let btn_targets: Vec<&TouchTarget> = (0..5)
        .map(|i| {
            let id = format!("btn_{i}");
            panel
                .targets
                .iter()
                .find(|t| t.id == id)
                .expect("button target must exist")
        })
        .collect();

    let max_allowed_v = (BOTTOM_BAR_Y - BUTTON_BOTTOM_MARGIN) as f32 / PANEL_HEIGHT as f32;
    for (idx, t) in btn_targets.iter().enumerate() {
        assert!(t.v_min < t.v_max, "btn_{idx} height must be positive");
        assert!(
            t.v_max < bottom_target.v_min,
            "btn_{idx} bottom ({}) must be strictly above bottom bar top ({})",
            t.v_max,
            bottom_target.v_min
        );
        assert!(
            t.v_max <= max_allowed_v + 1e-5,
            "btn_{idx} bottom ({}) must stay within bottom margin ({})",
            t.v_max,
            max_allowed_v
        );
        if idx > 0 {
            assert!(
                btn_targets[idx - 1].v_max <= t.v_min + 1e-5,
                "btn_{} and btn_{idx} must not overlap",
                idx - 1
            );
        }
    }
}

#[test]
fn hud_buttons_turn_opaque_only_under_the_cursor() {
    let renderer = PanelRenderer::new();
    let spec = sample_spec();
    let count = spec.buttons.len().min(HUD_MAX_BUTTONS);
    assert!(count >= 2, "ボタンが 2 個以上あること");
    let first = spec.buttons[0].id.clone();

    let idle = renderer.render_hud_buttons(&spec, None, 0.4);
    let hovered = renderer.render_hud_buttons(&spec, Some(&first), 0.4);
    assert_eq!(idle.width, HUD_WIDTH);
    assert_eq!(idle.height, hud_buttons_height(&spec));
    assert_eq!(idle.rgba.len(), (idle.width * idle.height * 4) as usize);
    assert_eq!(idle.targets.len(), count);

    // ボタン中央付近（文字のない右寄り）の不透明度を比べる
    let alpha_at = |panel: &RenderedPanel, target: &TouchTarget| {
        let x = (target.u_max * panel.width as f32) as u32 - 20;
        let y = (f32::midpoint(target.v_min, target.v_max) * panel.height as f32) as u32;
        panel.rgba[((y * panel.width + x) * 4 + 3) as usize]
    };
    let first_idle = alpha_at(&idle, &idle.targets[0]);
    let first_hover = alpha_at(&hovered, &hovered.targets[0]);
    let second_hover = alpha_at(&hovered, &hovered.targets[1]);
    assert!(first_hover >= 245, "カーソル下は不透明 ({first_hover})");
    assert!(first_idle < 120, "カーソルが無いと半透明 ({first_idle})");
    assert!(
        second_hover < 120,
        "他のボタンは半透明のまま ({second_hover})"
    );

    // ボタンの間は透明
    let gap_y = (idle.targets[0].v_max * idle.height as f32) as u32 + HUD_BUTTON_GAP as u32 / 2;
    assert_eq!(idle.rgba[((gap_y * idle.width + 256) * 4 + 3) as usize], 0);
}

#[test]
fn hud_info_height_matches_badges_and_applies_alpha() {
    let renderer = PanelRenderer::new();
    let spec = sample_spec();
    let info = renderer.render_hud_info(&spec, 0.5);
    assert_eq!(info.width, HUD_WIDTH);
    assert_eq!(info.height, hud_info_height(&spec));
    assert_eq!(info.targets, []);
    let center = ((info.height / 2 * info.width + 4) * 4 + 3) as usize;
    let a = info.rgba[center];
    assert!((100..=135).contains(&a), "背景は指定の不透明度 ({a})");

    let mut no_badges = spec.clone();
    no_badges.badges.clear();
    assert!(hud_info_height(&no_badges) < info.height);
}

#[test]
fn cursor_sprite_is_transparent_outside_the_reticle() {
    let renderer = PanelRenderer::new();
    for pressing in [false, true] {
        let sprite = renderer.render_cursor_sprite(pressing);
        let size = CURSOR_SPRITE_SIZE as usize;
        assert_eq!(sprite.len(), size * size * 4);
        // 四隅は透明、中心は不透明
        assert_eq!(sprite[3], 0);
        let center = (size / 2 * size + size / 2) * 4;
        assert!(sprite[center + 3] > 200);
    }
}

#[test]
fn cursor_reticle_handles_non_finite_and_out_of_range_uv_without_panic() {
    let renderer = PanelRenderer::new();
    let spec = sample_spec();
    let base = renderer.render(&RenderContext {
        spec: &spec,
        peers: &[],
        active_peer_id: None,
        mount_preset: MountPreset::LeftInnerWrist,
        coexistence_mode: CoexistenceMode::ExclusiveTab,
        external_conflicts: &[],
        hovered_id: None,
        cursor_uv: Some((f32::NAN, f32::INFINITY)),
        cursor_pressing: true,
    });
    assert_eq!(base.rgba.len(), (PANEL_WIDTH * PANEL_HEIGHT * 4) as usize);

    for uv in [
        (f32::NAN, 0.5),
        (0.5, f32::NEG_INFINITY),
        (1e30, -1e30),
        (-5.0, 5.0),
    ] {
        let composed = renderer.compose_with_cursor(&base, Some(uv), true);
        assert_eq!(composed.len(), (PANEL_WIDTH * PANEL_HEIGHT * 4) as usize);
    }
}

#[test]
fn truncate_text_appends_ellipsis_when_exceeding_max_width() {
    // 1 文字幅 10px として 50px 以内に収まる文字はそのまま
    assert_eq!(
        truncate_text_with_ellipsis("ABCDE", 50.0, "…", |_| 10.0),
        "ABCDE"
    );
    // 超過時は末尾に省略記号が付与され幅上限以内に収まる
    let truncated = truncate_text_with_ellipsis("あいうえおかきくけこ", 50.0, "…", |_| 10.0);
    assert_eq!(truncated, "あいうえ…");
    assert!(truncated.ends_with('…'));

    // 実フォントが利用可能なら fontdue メトリクスでも省略記号と幅制限を検証
    let renderer = PanelRenderer::new();
    if let Some(font) = renderer.active_font() {
        let ellipsis = if font.lookup_glyph_index('…') != 0 {
            "…"
        } else {
            "..."
        };
        let max_w = 80.0;
        let fitted = truncate_text_with_ellipsis(
            "非常に長い日本語とEnglishの混在ラベル文字列",
            max_w,
            ellipsis,
            |ch| font.metrics(ch, 18.0).advance_width,
        );
        assert!(fitted.ends_with(ellipsis));
        let rendered_w: f32 = fitted
            .chars()
            .map(|ch| font.metrics(ch, 18.0).advance_width)
            .sum();
        assert!(rendered_w <= max_w + 1e-3);
    }
}

fn solid_panel_image(
    width: u32,
    height: u32,
    r: u8,
    g: u8,
    b: u8,
    caption: Option<&str>,
) -> PanelImage {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        rgba.extend_from_slice(&[r, g, b, 255]);
    }
    PanelImage {
        width,
        height,
        rgba,
        caption: caption.map(ToString::to_string),
    }
}

#[test]
fn wrist_with_image_and_no_buttons_allocates_large_map_above_bottom_bar() {
    let renderer = PanelRenderer::new();
    let spec = PanelSpec {
        title: "次は右折 120m".to_string(),
        subtitle: "駅前ターミナル".to_string(),
        accent_hex: "#006494".to_string(),
        badges: vec![StatusBadge {
            label: "残距離".to_string(),
            value: "1.2 km".to_string(),
            tone: BadgeTone::Info,
        }],
        buttons: Vec::new(),
        footer_note: None,
        image: Some(solid_panel_image(
            200,
            400,
            220,
            80,
            40,
            Some("120m 先を右折"),
        )),
    };

    let panel = renderer.render(&RenderContext {
        spec: &spec,
        peers: &[],
        active_peer_id: None,
        mount_preset: MountPreset::LeftInnerWrist,
        coexistence_mode: CoexistenceMode::ExclusiveTab,
        external_conflicts: &[],
        hovered_id: None,
        cursor_uv: None,
        cursor_pressing: false,
    });

    assert_eq!(panel.rgba.len(), (PANEL_WIDTH * PANEL_HEIGHT * 4) as usize);
    // 操作ボタンがないため下部バーの装着位置切替ターゲットのみ
    let ids: Vec<&str> = panel.targets.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec![TARGET_MOUNT_CYCLE]);

    // 地図領域（ヘッダー 22+52+7 + バッジ 44 = 125）の左右余白は #0b1220、中央は元画像の色
    let map_top = 125_usize;
    let map_bottom = (BOTTOM_BAR_Y - BUTTON_BOTTOM_MARGIN) as usize;
    assert!(
        map_bottom - map_top >= 380,
        "大型ミニマップ高さが十分あること"
    );
    let map_mid_y = usize::midpoint(map_top, map_bottom);
    let mid_idx = (map_mid_y * PANEL_WIDTH as usize + 256) * 4;
    assert!(
        panel.rgba[mid_idx] > 180,
        "地図画像の中央画素が描画されること"
    );

    let pad_idx = (map_mid_y * PANEL_WIDTH as usize + 40) * 4;
    assert_eq!(panel.rgba[pad_idx], IMAGE_BG_COLOR.r);
    assert_eq!(panel.rgba[pad_idx + 1], IMAGE_BG_COLOR.g);
    assert_eq!(panel.rgba[pad_idx + 2], IMAGE_BG_COLOR.b);

    // 縦長画像の上端中央には半透明濃紺キャプション帯（34px）が重なり元画像より暗く赤みが残る
    let cap_in_idx =
        ((map_top + IMAGE_CAPTION_HEIGHT as usize - 1) * PANEL_WIDTH as usize + 256) * 4;
    let cap_out_idx = ((map_top + IMAGE_CAPTION_HEIGHT as usize) * PANEL_WIDTH as usize + 256) * 4;
    assert!(
        (25..=100).contains(&panel.rgba[cap_in_idx]),
        "キャプション帯下端内側が半透明合成されること (r={})",
        panel.rgba[cap_in_idx]
    );
    assert!(
        panel.rgba[cap_out_idx] > 180,
        "キャプション帯直下は元画像色が保たれること (r={})",
        panel.rgba[cap_out_idx]
    );
}

#[test]
fn wrist_with_image_and_four_buttons_uses_two_column_grid_without_overflow() {
    let renderer = PanelRenderer::new();
    let spec = PanelSpec {
        title: "運行パネル".to_string(),
        subtitle: "路線 A".to_string(),
        accent_hex: "#006494".to_string(),
        badges: (0..4)
            .map(|i| StatusBadge {
                label: format!("項目{i}"),
                value: format!("値{i}"),
                tone: BadgeTone::Success,
            })
            .collect(),
        buttons: (0..4)
            .map(|i| OverlayButton {
                id: format!("act_{i}"),
                label: format!("操作 {i}"),
                sub_label: Some(format!("補足 {i}")),
                style: ButtonStyle::Primary,
                active: i == 0,
                enabled: true,
            })
            .collect(),
        footer_note: None,
        image: Some(solid_panel_image(
            464,
            164,
            30,
            140,
            200,
            Some("ルート表示"),
        )),
    };
    let peers = vec![
        PeerInfo {
            app_id: "driver".to_string(),
            display_name: "Driver".to_string(),
            short_label: "DRV".to_string(),
            accent_hex: "#006494".to_string(),
            hand: HandSide::Left,
            mount_preset: MountPreset::LeftInnerWrist,
            pid: 1,
            updated_at_ms: 1,
        },
        PeerInfo {
            app_id: "nav".to_string(),
            display_name: "Navigator".to_string(),
            short_label: "NAV".to_string(),
            accent_hex: "#15803d".to_string(),
            hand: HandSide::Left,
            mount_preset: MountPreset::LeftInnerWrist,
            pid: 2,
            updated_at_ms: 1,
        },
    ];

    let panel = renderer.render(&RenderContext {
        spec: &spec,
        peers: &peers,
        active_peer_id: Some("driver"),
        mount_preset: MountPreset::LeftInnerWrist,
        coexistence_mode: CoexistenceMode::ExclusiveTab,
        external_conflicts: &[],
        hovered_id: None,
        cursor_uv: None,
        cursor_pressing: false,
    });

    let bottom_target = panel
        .targets
        .iter()
        .find(|t| t.id == TARGET_MOUNT_CYCLE)
        .expect("bottom bar");
    let max_allowed_v = (BOTTOM_BAR_Y - BUTTON_BOTTOM_MARGIN) as f32 / PANEL_HEIGHT as f32;

    let btns: Vec<&TouchTarget> = (0..4)
        .map(|i| {
            let id = format!("act_{i}");
            panel
                .targets
                .iter()
                .find(|t| t.id == id)
                .expect("grid button target")
        })
        .collect();

    let expected_w = GRID_BUTTON_WIDTH as f32 / PANEL_WIDTH as f32;
    let expected_col1_u =
        (24 + GRID_BUTTON_WIDTH + GRID_BUTTON_COL_GAP) as f32 / PANEL_WIDTH as f32;
    assert!((btns[0].u_max - btns[0].u_min - expected_w).abs() < 1e-4);
    assert!((btns[1].u_min - expected_col1_u).abs() < 1e-4);
    assert!((btns[0].v_min - btns[1].v_min).abs() < 1e-4);
    assert!((btns[2].v_min - btns[3].v_min).abs() < 1e-4);
    assert!(btns[0].v_max < btns[2].v_min);
    assert!(btns[0].u_max < btns[1].u_min);

    for t in &btns {
        assert!(t.v_max <= max_allowed_v + 1e-5);
        assert!(t.v_max < bottom_target.v_min);
    }

    // 地図領域のピクセル高さが 164px で描画されていること
    let map_top = 22 + 54 + 52 + 7 + 88;
    let map_mid_y = map_top + WRIST_COMPACT_MAP_HEIGHT / 2;
    let idx = (map_mid_y as usize * PANEL_WIDTH as usize + 256) * 4;
    assert!(panel.rgba[idx + 2] > 160, "地図の中央が青系で描かれること");
}

#[test]
fn hud_info_renders_image_and_footer_with_clamped_height() {
    let renderer = PanelRenderer::new();
    let mut base = sample_spec();
    base.footer_note = None;
    let no_img_h = hud_info_height(&base);

    // 横長 -> 最小 220px にクランプ
    let mut wide = base.clone();
    wide.image = Some(solid_panel_image(1000, 100, 40, 180, 100, Some("横長")));
    let wide_h = hud_info_height(&wide);
    assert_eq!(wide_h, no_img_h + 14 + HUD_INFO_IMAGE_MIN_HEIGHT as u32);
    let wide_panel = renderer.render_hud_info(&wide, 1.0);
    assert_eq!(wide_panel.height, wide_h);

    // 正方形 -> 最大 360px にクランプ
    let mut square = base.clone();
    square.image = Some(solid_panel_image(500, 500, 40, 120, 220, None));
    let square_h = hud_info_height(&square);
    assert_eq!(square_h, no_img_h + 14 + HUD_INFO_IMAGE_MAX_HEIGHT as u32);

    // ちょうど中間アスペクト (472x300) + footer_note
    let mut with_footer = base.clone();
    with_footer.image = Some(solid_panel_image(472, 300, 200, 100, 40, None));
    with_footer.footer_note = Some("次は終点です".to_string());
    let footer_h = hud_info_height(&with_footer);
    assert_eq!(footer_h, no_img_h + 14 + 300 + 14 + 34);
    let rendered = renderer.render_hud_info(&with_footer, 0.9);
    assert_eq!(rendered.height, footer_h);
    assert_eq!(rendered.targets, []);
}

#[test]
fn compose_hud_preview_returns_info_only_when_buttons_empty() {
    let renderer = PanelRenderer::new();
    let mut spec = sample_spec();
    spec.buttons.clear();
    spec.image = Some(solid_panel_image(472, 260, 50, 120, 200, None));

    let empty_buttons = renderer.render_hud_buttons(&spec, None, 0.45);
    let info = renderer.render_hud_info(&spec, 0.85);
    assert_eq!(empty_buttons.targets, []);

    for pos in [
        HudInfoPosition::Above,
        HudInfoPosition::Below,
        HudInfoPosition::OppositeSide,
    ] {
        let preview =
            renderer.compose_hud_preview(&empty_buttons, Some(&info), ScreenSide::Right, pos);
        assert_eq!((preview.width, preview.height), (info.width, info.height));
        assert_eq!(preview.rgba, info.rgba);
    }
}
