use super::*;

#[test]
fn a_null_successful_frame_waits_but_native_failures_are_not_hidden() {
    assert!(
        frame_result(Err(windows::core::Error::empty()))
            .unwrap()
            .is_none()
    );
    for code in [0x80004003u32, 0x80070005u32] {
        let error = windows::core::Error::new(
            windows::core::HRESULT(code as i32),
            "private target content",
        );
        assert_eq!(
            frame_result(Err(error)).unwrap_err(),
            format!("Window capture frame is unavailable (HRESULT 0x{code:08X})")
        );
    }
}

#[test]
fn crop_validation_rejects_empty_overflowing_and_oversized_sources() {
    assert_eq!(
        validate_region(800, 600, None).unwrap(),
        Region {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        }
    );
    let crop = Region {
        x: 700,
        y: 500,
        width: 100,
        height: 100,
    };
    assert_eq!(validate_region(800, 600, Some(crop)).unwrap(), crop);
    for region in [
        Region { width: 0, ..crop },
        Region { height: 0, ..crop },
        Region { width: 101, ..crop },
        Region {
            y: u32::MAX,
            ..crop
        },
        Region {
            x: u32::MAX,
            width: u32::MAX,
            ..crop
        },
    ] {
        assert!(validate_region(800, 600, Some(region)).is_err());
    }
    for (width, height) in [(0, 1), (1, 0), (u32::MAX, u32::MAX), (4097, 4096)] {
        assert!(validate_region(width, height, None).is_err());
    }
    assert!(validate_region(4096, 4096, None).is_ok());
}

#[test]
fn image_size_limits_preserve_mapping_for_crops_and_thin_regions() {
    for (source, expected) in [
        ((800, 600), (800, 600)),
        ((2560, 1440), (1600, 900)),
        ((1, 10000), (1, 1600)),
        ((10000, 1), (1600, 1)),
    ] {
        let crop = Region {
            x: 50,
            y: 75,
            width: source.0,
            height: source.1,
        };
        let output = output_size(crop);
        assert_eq!(output, expected);
        let scale_x = f64::from(crop.width) / f64::from(output.0);
        let scale_y = f64::from(crop.height) / f64::from(output.1);
        assert_eq!(f64::from(output.0) * scale_x, f64::from(crop.width));
        assert_eq!(f64::from(output.1) * scale_y, f64::from(crop.height));
    }
}

#[test]
fn cancellation_deadline_and_drop_guards_release_work() {
    let token = CancellationToken::new();
    assert!(check(&token, Instant::now() + CAPTURE_TIMEOUT).is_ok());
    assert!(
        check(&token, Instant::now())
            .unwrap_err()
            .contains("timed out")
    );
    {
        let _guard = CancelOnDrop(token.clone());
    }
    assert!(
        check(&token, Instant::now() + CAPTURE_TIMEOUT)
            .unwrap_err()
            .contains("cancelled")
    );
    let busy = Arc::new(AtomicBool::new(true));
    {
        let _guard = BusyGuard(busy.clone());
    }
    assert!(!busy.load(Ordering::Acquire));
}

#[test]
fn native_png_encoder_produces_an_image_without_a_desktop() {
    let _apartment = Apartment::new().unwrap();
    let region = Region {
        x: 0,
        y: 0,
        width: 2,
        height: 2,
    };
    let pixels = [0, 0, 255, 255].repeat(4);
    let encoded = encode_png(&pixels, region, 1, 1).unwrap();
    assert!(encoded.starts_with("iVBORw0KGgo"));
    assert!(!encoded.contains(['\r', '\n', '\0']));
    let wide: Vec<u16> = encoded.encode_utf16().collect();
    let mut length = 0;
    use windows::Win32::Security::Cryptography::CryptStringToBinaryW;
    // SAFETY: both calls pass valid slice lengths; the second output buffer has the queried capacity.
    let png = unsafe {
        CryptStringToBinaryW(&wide, CRYPT_STRING_BASE64, None, &mut length, None, None).unwrap();
        let mut png = vec![0; length as usize];
        CryptStringToBinaryW(
            &wide,
            CRYPT_STRING_BASE64,
            Some(png.as_mut_ptr()),
            &mut length,
            None,
            None,
        )
        .unwrap();
        png
    };
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 1);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 1);
}

#[test]
fn native_png_encoder_refuses_a_payload_above_the_limit() {
    let _apartment = Apartment::new().unwrap();
    let region = Region {
        x: 0,
        y: 0,
        width: 1024,
        height: 1024,
    };
    let mut state = 0x12345678u32;
    let mut pixels = vec![0u8; region.width as usize * region.height as usize * 4];
    for pixel in pixels.as_chunks_mut::<4>().0 {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        pixel.copy_from_slice(&state.to_le_bytes());
        pixel[3] = 255;
    }
    assert!(
        encode_png(&pixels, region, 1024, 1024)
            .unwrap_err()
            .contains("2 MiB")
    );
}

#[test]
fn capture_geometry_must_stay_stable_but_focus_can_change() {
    let before = WindowInfo {
        window_id: "window-1".into(),
        title: "fixture".into(),
        application: "fixture.exe".into(),
        pid: 1,
        bounds: crate::desktop::DesktopBounds {
            x: 100,
            y: 200,
            width: 800,
            height: 600,
        },
        monitor: "primary".into(),
        dpi: 120,
        minimized: false,
        foreground: false,
        single_monitor: true,
        on_primary: true,
    };
    let mut after = before.clone();
    after.foreground = true;
    unchanged(&before, &after).unwrap();
    after.bounds.x += 1;
    assert!(unchanged(&before, &after).is_err());
    after = before.clone();
    after.dpi = 144;
    assert!(unchanged(&before, &after).is_err());
    after = before.clone();
    after.minimized = true;
    assert!(unchanged(&before, &after).is_err());
}
