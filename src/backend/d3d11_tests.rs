//! `d3d11` モジュールの単体テスト。

use super::*;

#[test]
fn texture_desc_and_dxgi_layouts_match_windows_spec() {
    assert_eq!(std::mem::size_of::<SampleDesc>(), 8);
    assert_eq!(std::mem::size_of::<Texture2dDesc>(), 44);
    assert_eq!(std::mem::size_of::<Guid>(), 16);
    assert_eq!(std::mem::size_of::<Luid>(), 8);
    #[cfg(target_pointer_width = "64")]
    {
        assert_eq!(std::mem::size_of::<DxgiAdapterDesc1>(), 312);
        assert_eq!(std::mem::offset_of!(DxgiAdapterDesc1, adapter_luid), 296);
    }
}

#[test]
fn triple_buffer_ring_index_cycles_through_three_slots() {
    assert_eq!(TEXTURE_COUNT, 3);
    let mut idx = 0;
    let mut seq = Vec::new();
    for _ in 0..7 {
        seq.push(idx);
        idx = next_ring_index(idx);
    }
    assert_eq!(seq, vec![0, 1, 2, 0, 1, 2, 0]);
}

#[test]
fn adapter_hint_normalizes_invalid_raw_values() {
    let empty = AdapterHint::from_raw(0, -1);
    assert!(empty.is_empty());
    assert_eq!(empty.luid, None);
    assert_eq!(empty.index, None);

    let with_luid = AdapterHint::from_raw(0x0000_0001_0000_ABCD, -1);
    assert!(!with_luid.is_empty());
    assert_eq!(with_luid.luid, Some(0x0000_0001_0000_ABCD));
    assert_eq!(with_luid.index, None);

    let with_idx = AdapterHint::from_raw(0, 2);
    assert_eq!(with_idx.luid, None);
    assert_eq!(with_idx.index, Some(2));
}

#[test]
fn writes_cycle_across_three_textures_and_enable_multithread_when_available() {
    // GPU のない CI 環境ではデバイスを作れないため、その場合は検証を省略する
    let dev = match D3d11Device::new() {
        Ok(dev) => dev,
        Err(e) => {
            eprintln!("D3D11 デバイスを作れないため検証を省略します: {e}");
            return;
        }
    };
    assert!(
        dev.multithread_protected_enabled(),
        "ID3D10Multithread の有効化に成功すること"
    );
    assert_eq!(dev.query_multithread_protected(), Some(true));

    let mut slot = D3d11TextureSlot::new();
    let rgba = vec![255_u8; 8 * 4 * 4];
    let first = slot.write(&dev, 8, 4, &rgba).expect("first write");
    let second = slot.write(&dev, 8, 4, &rgba).expect("second write");
    let third = slot.write(&dev, 8, 4, &rgba).expect("third write");
    let fourth = slot.write(&dev, 8, 4, &rgba).expect("fourth write");
    assert_ne!(first, second);
    assert_ne!(second, third);
    assert_ne!(first, third);
    assert_eq!(first, fourth);
    assert!(slot.write(&dev, 8, 4, &rgba[..10]).is_err());
}

#[test]
fn nonexistent_adapter_hint_falls_back_to_default_hardware_device() {
    let hint = AdapterHint::from_raw(0xDEAD_BEEF_CAFE_BABE, 999);
    match D3d11Device::new_with_adapter_hint(hint) {
        Ok(dev) => {
            assert!(dev.multithread_protected_enabled());
        }
        Err(e) => {
            eprintln!("D3D11 デバイスを作れない環境のため検証を省略します: {e}");
        }
    }
}

#[test]
fn shared_device_drives_three_independent_triple_buffered_slots_with_resize() {
    // GPU のない CI 環境ではデバイスを作れないため、その場合は検証を省略する
    let dev = match D3d11Device::new() {
        Ok(dev) => dev,
        Err(e) => {
            eprintln!("D3D11 デバイスを作れないため検証を省略します: {e}");
            return;
        }
    };
    let mut main_slot = D3d11TextureSlot::new();
    let mut info_slot = D3d11TextureSlot::new();
    let mut cursor_slot = D3d11TextureSlot::new();

    let main_rgba = vec![200_u8; 512 * 484 * 4];
    let info_rgba = vec![150_u8; 512 * 642 * 4];
    let cursor_rgba = vec![255_u8; 28 * 28 * 4];

    let m1 = main_slot
        .write(&dev, 512, 484, &main_rgba)
        .expect("main write 1");
    let m2 = main_slot
        .write(&dev, 512, 484, &main_rgba)
        .expect("main write 2");
    let m3 = main_slot
        .write(&dev, 512, 484, &main_rgba)
        .expect("main write 3");
    let i1 = info_slot
        .write(&dev, 512, 642, &info_rgba)
        .expect("info write 1");
    let i2 = info_slot
        .write(&dev, 512, 642, &info_rgba)
        .expect("info write 2");
    let i3 = info_slot
        .write(&dev, 512, 642, &info_rgba)
        .expect("info write 3");
    let c1 = cursor_slot
        .write(&dev, 28, 28, &cursor_rgba)
        .expect("cursor write 1");
    let c2 = cursor_slot
        .write(&dev, 28, 28, &cursor_rgba)
        .expect("cursor write 2");
    let c3 = cursor_slot
        .write(&dev, 28, 28, &cursor_rgba)
        .expect("cursor write 3");

    // 各スロットのトリプルバッファは独立し、9 枚のポインタがすべて異なること
    let all = [m1, m2, m3, i1, i2, i3, c1, c2, c3];
    for (idx, a) in all.iter().enumerate() {
        for b in &all[idx + 1..] {
            assert_ne!(a, b);
        }
    }
    assert_eq!(main_slot.size(), (512, 484));
    assert_eq!(info_slot.size(), (512, 642));
    assert_eq!(cursor_slot.size(), (28, 28));

    // info スロットをリサイズしても他スロットのサイズと循環バッファが維持されること
    let resized_rgba = vec![100_u8; 512 * 320 * 4];
    let ir1 = info_slot
        .write(&dev, 512, 320, &resized_rgba)
        .expect("info resize 1");
    let ir2 = info_slot
        .write(&dev, 512, 320, &resized_rgba)
        .expect("info resize 2");
    let ir3 = info_slot
        .write(&dev, 512, 320, &resized_rgba)
        .expect("info resize 3");
    assert_ne!(ir1, ir2);
    assert_ne!(ir2, ir3);
    assert_ne!(ir1, ir3);
    assert_eq!(info_slot.size(), (512, 320));
    assert_eq!(main_slot.size(), (512, 484));
    assert_eq!(cursor_slot.size(), (28, 28));
    assert_eq!(
        main_slot
            .write(&dev, 512, 484, &main_rgba)
            .expect("main write 4"),
        m1
    );
    assert_eq!(
        cursor_slot
            .write(&dev, 28, 28, &cursor_rgba)
            .expect("cursor write 4"),
        c1
    );

    // 明示的にスロットをデバイスより先に破棄して安全な解放を確認する
    drop(cursor_slot);
    drop(info_slot);
    drop(main_slot);
    drop(dev);
}
