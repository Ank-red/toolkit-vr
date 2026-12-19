//! `coordinator` モジュールの単体テスト。

use super::*;

fn test_identity(id: &str, label: &str) -> AppIdentity {
    AppIdentity {
        app_id: id.to_string(),
        display_name: label.to_string(),
        short_label: label.to_string(),
        accent_hex: "#006494".to_string(),
    }
}

#[test]
fn two_peers_discover_switch_and_prune_stale() {
    let dir_name = format!("toolkit_vr_coord_test_{}", std::process::id());
    let dir = std::env::temp_dir().join(dir_name);
    let _ = fs::remove_dir_all(&dir);
    let dir_str = dir.to_string_lossy().to_string();

    let id_a = test_identity("app-alpha", "Alpha");
    let id_b = test_identity("app-beta", "Beta");
    let mut peer_a = PeerCoordinator::new(id_a, Some(&dir_str)).expect("init");
    let mut peer_b = PeerCoordinator::new(id_b, Some(&dir_str)).expect("init");
    peer_a.set_scan_interval(Duration::ZERO);
    peer_b.set_scan_interval(Duration::ZERO);

    let t0 = 100_000;
    let _ = peer_a.sync(MountPreset::LeftInnerWrist, t0);
    let snap_b = peer_b.sync(MountPreset::LeftInnerWrist, t0);
    let snap_a = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 10);

    assert_eq!(snap_a.peers.len(), 2);
    assert_eq!(snap_b.peers.len(), 2);
    assert_eq!(snap_a.active_app_id.as_deref(), Some("app-alpha"));
    assert!(snap_a.is_active);
    assert!(!snap_b.is_active);

    // Beta へタブ切替
    peer_a
        .set_active_peer(HandSide::Left, "app-beta", t0 + 50)
        .expect("switch active peer");
    let snap_a2 = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 60);
    let snap_b2 = peer_b.sync(MountPreset::LeftInnerWrist, t0 + 60);
    assert!(!snap_a2.is_active);
    assert!(snap_b2.is_active);

    // Beta を右手へ移すと左手競合が解消される
    let snap_b_right = peer_b.sync(MountPreset::RightInnerWrist, t0 + 100);
    let snap_a_alone = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 100);
    assert_eq!(snap_b_right.peers.len(), 1);
    assert_eq!(snap_a_alone.peers.len(), 1);
    assert!(snap_a_alone.is_active);

    // 古いピアが 5 秒超で自動削除されることを確認
    let _ = peer_b.sync(MountPreset::LeftInnerWrist, t0 + 200);
    let expired_t = t0 + 200 + PEER_STALE_MS + 100;
    let after_stale = peer_a.sync(MountPreset::LeftInnerWrist, expired_t);
    assert_eq!(after_stale.peers.len(), 1);

    drop(peer_a);
    drop(peer_b);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn scan_cache_throttles_to_500ms_and_refreshes_on_preset_or_active_change() {
    let dir = std::env::temp_dir().join(format!(
        "toolkit_vr_coord_cache_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let dir_str = dir.to_string_lossy().to_string();

    let mut peer_a =
        PeerCoordinator::new(test_identity("app-alpha", "Alpha"), Some(&dir_str)).expect("a");
    let mut peer_b =
        PeerCoordinator::new(test_identity("app-beta", "Beta"), Some(&dir_str)).expect("b");

    let t0_ms = 200_000;
    let inst0 = Instant::now();

    // 1. 初回 sync は即座に走査される
    let snap0 = peer_a.sync_at(MountPreset::LeftInnerWrist, t0_ms, inst0);
    assert_eq!(snap0.peers.len(), 1);

    // 2. peer_b が登録されても 500ms 未満（+499ms）では peer_a はキャッシュを返す
    let _ = peer_b.sync_at(MountPreset::LeftInnerWrist, t0_ms + 10, inst0);
    let snap_cached = peer_a.sync_at(
        MountPreset::LeftInnerWrist,
        t0_ms + 499,
        inst0 + Duration::from_millis(499),
    );
    assert_eq!(snap_cached.peers.len(), 1);

    // 3. 500ms 経過で再走査され peer_b を検知する
    let snap_refreshed = peer_a.sync_at(
        MountPreset::LeftInnerWrist,
        t0_ms + 500,
        inst0 + Duration::from_millis(500),
    );
    assert_eq!(snap_refreshed.peers.len(), 2);

    // 4. set_active_peer 呼び出し時は 500ms 未満でも即時反映される
    peer_a
        .set_active_peer(HandSide::Left, "app-beta", t0_ms + 520)
        .expect("set active");
    let snap_switched = peer_a.sync_at(
        MountPreset::LeftInnerWrist,
        t0_ms + 530,
        inst0 + Duration::from_millis(530),
    );
    assert_eq!(snap_switched.active_app_id.as_deref(), Some("app-beta"));
    assert!(!snap_switched.is_active);

    // 5. プリセット変更時は 500ms 未満でも即時再走査される
    let mut peer_c =
        PeerCoordinator::new(test_identity("app-gamma", "Gamma"), Some(&dir_str)).expect("c");
    let _ = peer_c.sync_at(MountPreset::LeftInnerWrist, t0_ms + 540, inst0);
    let snap_preset_change = peer_a.sync_at(
        MountPreset::LeftForearm,
        t0_ms + 550,
        inst0 + Duration::from_millis(550),
    );
    assert_eq!(snap_preset_change.peers.len(), 3);

    // 6. 明示的な invalidate_cache でも 500ms 未満で即時再走査される
    peer_c.cleanup();
    peer_a.invalidate_cache();
    let snap_invalidated = peer_a.sync_at(
        MountPreset::LeftForearm,
        t0_ms + 560,
        inst0 + Duration::from_millis(560),
    );
    assert_eq!(snap_invalidated.peers.len(), 2);

    drop(peer_a);
    drop(peer_b);
    drop(peer_c);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn oversized_peer_file_over_64kb_is_rejected_and_exact_limit_is_accepted() {
    let dir =
        std::env::temp_dir().join(format!("toolkit_vr_coord_size_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let dir_str = dir.to_string_lossy().to_string();

    let mut peer_a =
        PeerCoordinator::new(test_identity("app-alpha", "Alpha"), Some(&dir_str)).expect("a");
    peer_a.set_scan_interval(Duration::ZERO);

    let t0 = 300_000;
    let peers_dir = dir.join("peers");

    // 64KB + 1 バイトの有効な JSON（空白パディング）は読み込まずスキップされること
    let oversized_info = PeerInfo {
        app_id: "app-oversized".to_string(),
        display_name: "Oversized".to_string(),
        short_label: "Big".to_string(),
        accent_hex: "#ff0000".to_string(),
        hand: HandSide::Left,
        mount_preset: MountPreset::LeftInnerWrist,
        pid: 9999,
        updated_at_ms: t0,
    };
    let mut oversized_json = serde_json::to_string(&oversized_info).expect("serialize");
    let pad_over = (MAX_PEER_FILE_BYTES as usize + 1).saturating_sub(oversized_json.len());
    oversized_json.push_str(&" ".repeat(pad_over));
    assert_eq!(oversized_json.len() as u64, MAX_PEER_FILE_BYTES + 1);
    fs::write(peers_dir.join("app-oversized.json"), oversized_json).expect("write oversized");

    // ちょうど 64KB の有効な JSON は境界値として許容されること
    let boundary_info = PeerInfo {
        app_id: "app-boundary".to_string(),
        display_name: "Boundary".to_string(),
        short_label: "Exact".to_string(),
        accent_hex: "#00ff00".to_string(),
        hand: HandSide::Left,
        mount_preset: MountPreset::LeftInnerWrist,
        pid: 9998,
        updated_at_ms: t0,
    };
    let mut boundary_json = serde_json::to_string(&boundary_info).expect("serialize");
    let pad_exact = (MAX_PEER_FILE_BYTES as usize).saturating_sub(boundary_json.len());
    boundary_json.push_str(&" ".repeat(pad_exact));
    assert_eq!(boundary_json.len() as u64, MAX_PEER_FILE_BYTES);
    fs::write(peers_dir.join("app-boundary.json"), boundary_json).expect("write boundary");

    let snap = peer_a.sync(MountPreset::LeftInnerWrist, t0);
    let ids: Vec<&str> = snap.peers.iter().map(|p| p.app_id.as_str()).collect();
    assert!(ids.contains(&"app-alpha"));
    assert!(ids.contains(&"app-boundary"));
    assert!(
        !ids.contains(&"app-oversized"),
        "64KB 超のピアファイルは拒否されること"
    );

    drop(peer_a);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn symlink_peer_file_is_skipped() {
    let dir = std::env::temp_dir().join(format!(
        "toolkit_vr_coord_symlink_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let dir_str = dir.to_string_lossy().to_string();

    let mut peer_a =
        PeerCoordinator::new(test_identity("app-alpha", "Alpha"), Some(&dir_str)).expect("a");
    peer_a.set_scan_interval(Duration::ZERO);

    let t0 = 350_000;
    let external_file = dir.join("outside_peer.json");
    let linked_info = PeerInfo {
        app_id: "app-symlink".to_string(),
        display_name: "Symlink".to_string(),
        short_label: "Link".to_string(),
        accent_hex: "#123456".to_string(),
        hand: HandSide::Left,
        mount_preset: MountPreset::LeftInnerWrist,
        pid: 8888,
        updated_at_ms: t0,
    };
    fs::write(
        &external_file,
        serde_json::to_string(&linked_info).expect("serialize"),
    )
    .expect("write target");

    let link_path = dir.join("peers").join("app-symlink.json");
    #[cfg(target_os = "windows")]
    let link_res = std::os::windows::fs::symlink_file(&external_file, &link_path);
    #[cfg(not(target_os = "windows"))]
    let link_res = std::os::unix::fs::symlink(&external_file, &link_path);

    if link_res.is_ok() {
        assert!(matches!(
            read_bounded_file(&link_path),
            BoundedRead::Skipped
        ));
        let snap = peer_a.sync(MountPreset::LeftInnerWrist, t0);
        assert!(
            !snap.peers.iter().any(|p| p.app_id == "app-symlink"),
            "シンボリックリンクのピアファイルはスキップされること"
        );
    }

    drop(peer_a);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn transient_read_failures_preserve_existing_peers_and_active_tab() {
    let dir = std::env::temp_dir().join(format!(
        "toolkit_vr_coord_transient_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let dir_str = dir.to_string_lossy().to_string();

    let mut peer_a =
        PeerCoordinator::new(test_identity("app-alpha", "Alpha"), Some(&dir_str)).expect("a");
    let mut peer_b =
        PeerCoordinator::new(test_identity("app-beta", "Beta"), Some(&dir_str)).expect("b");
    peer_a.set_scan_interval(Duration::ZERO);
    peer_b.set_scan_interval(Duration::ZERO);

    let t0 = 400_000;
    let _ = peer_a.sync(MountPreset::LeftInnerWrist, t0);
    let _ = peer_b.sync(MountPreset::LeftInnerWrist, t0);
    peer_a
        .set_active_peer(HandSide::Left, "app-beta", t0 + 10)
        .expect("switch to beta");
    let initial = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 20);
    assert_eq!(initial.peers.len(), 2);
    assert_eq!(initial.active_app_id.as_deref(), Some("app-beta"));
    assert!(!initial.is_active);

    // 1. 一時的な read_dir 失敗（peers ディレクトリを一時退避）でもピア一覧とアクティブタブが維持される
    let peers_dir = dir.join("peers");
    let peers_bak = dir.join("peers_backup");
    fs::rename(&peers_dir, &peers_bak).expect("hide peers dir");
    let during_dir_err = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 100);
    assert_eq!(during_dir_err.peers.len(), 2);
    assert_eq!(during_dir_err.active_app_id.as_deref(), Some("app-beta"));
    assert!(!during_dir_err.is_active);
    // active_peer_left.json も勝手に alpha へ書き戻されていないこと
    let active_raw = fs::read_to_string(dir.join("active_peer_left.json")).expect("active raw");
    assert!(active_raw.contains("app-beta"));
    fs::rename(&peers_bak, &peers_dir).expect("restore peers dir");

    // 2. 個別ピアファイルが一時的に破損（書き込み途中模擬）しても期限内なら既存ピア＆タブを維持する
    let beta_path = peers_dir.join("app-beta.json");
    let beta_valid = fs::read_to_string(&beta_path).expect("read beta");
    fs::write(&beta_path, "{partial").expect("corrupt beta temporarily");
    let during_peer_err = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 200);
    assert_eq!(during_peer_err.peers.len(), 2);
    assert_eq!(during_peer_err.active_app_id.as_deref(), Some("app-beta"));
    fs::write(&beta_path, beta_valid).expect("restore beta");

    // 3. active_peer_left.json が一時的に読取不可（破損）になっても選択中タブを維持し上書きしない
    let active_path = dir.join("active_peer_left.json");
    fs::write(&active_path, "{truncated").expect("corrupt active temporarily");
    let during_active_err = peer_a.sync(MountPreset::LeftInnerWrist, t0 + 300);
    assert_eq!(during_active_err.peers.len(), 2);
    assert_eq!(during_active_err.active_app_id.as_deref(), Some("app-beta"));
    assert_eq!(
        fs::read_to_string(&active_path).expect("still untouched"),
        "{truncated"
    );

    drop(peer_a);
    drop(peer_b);
    let _ = fs::remove_dir_all(&dir);
}
