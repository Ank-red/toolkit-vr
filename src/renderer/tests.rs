//! `renderer` モジュールの単体テスト。

use super::*;
use crate::types::{HandSide, OverlayButton, StatusBadge};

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
        let (metrics, bitmap) = font.rasterize('町', 24.0);
        assert!(metrics.width > 0 && metrics.height > 0);
        assert!(!bitmap.is_empty());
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
        let y = ((target.v_min + target.v_max) * 0.5 * panel.height as f32) as u32;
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
    assert!(info.targets.is_empty());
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
