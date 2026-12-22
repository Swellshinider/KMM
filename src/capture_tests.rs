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
            format!("Capture frame is unavailable (HRESULT 0x{code:08X})")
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
    ] {
        assert!(validate_region(800, 600, Some(region)).is_err());
    }
    for (width, height) in [(0, 1), (1, 0), (u32::MAX, u32::MAX)] {
        assert!(validate_region(width, height, None).is_err());
    }
    assert!(validate_region(3840, 2160, None).is_ok());
}

#[test]
fn capture_plan_reduces_by_default_and_maps_every_other_size() {
    let plan = |crop: Option<[u32; 4]>, max_edge, full| {
        let crop = crop.map(|[x, y, width, height]| Region {
            x,
            y,
            width,
            height,
        });
        plan_capture(2560, 1440, crop, max_edge, full).map(|(region, img, map)| {
            (
                [region.x, region.y, region.width, region.height],
                img,
                map.map(|m| m.to_string()),
            )
        })
    };
    let whole = [0, 0, 2560, 1440];
    assert_eq!(plan(None, None, false).unwrap(), (whole, (1280, 720), None));
    assert_eq!(
        plan(None, None, true).unwrap(),
        (whole, (2560, 1440), Some("2560x1440:2560x1440+0,0".into()))
    );
    assert_eq!(
        plan(None, Some(640), false).unwrap(),
        (whole, (640, 360), Some("2560x1440:640x360+0,0".into()))
    );
    // A small crop keeps native pixels; one touching the far corner stays inside the target.
    assert_eq!(
        plan(Some([880, 420, 400, 300]), None, false).unwrap(),
        (
            [1760, 840, 800, 600],
            (800, 600),
            Some("800x600:800x600+1760,840".into())
        )
    );
    // A crop that is still large is reduced like the default screenshot, unless full.
    let big = Some([0, 0, 1000, 700]);
    assert_eq!(plan(big, None, false).unwrap().1, view_size(2000, 1400));
    assert_eq!(plan(big, None, true).unwrap().1, (2000, 1400));
    // Crops are in screenshot pixels, so physical ones are refused with the right size.
    let err = plan(Some([1760, 840, 800, 600]), None, false).unwrap_err();
    assert!(err.contains("1280x720"), "{err}");
}

#[test]
fn every_crop_at_the_target_edges_is_nonempty_and_inside() {
    for (width, height) in [(1366, 768), (1921, 1081), (1080, 1920), (2001, 2001)] {
        let (vw, vh) = view_size(width, height);
        for size in 1..=40 {
            let crop = Region {
                x: vw - size,
                y: vh - size,
                width: size,
                height: size,
            };
            let (region, ..) = plan_capture(width, height, Some(crop), None, false).unwrap();
            assert_eq!(validate_region(width, height, Some(region)), Ok(region));
            assert_eq!(region.x + region.width, width);
            assert_eq!(region.y + region.height, height);
        }
    }
}

#[test]
fn cancellation_and_deadline_checks_work() {
    let cancel = CancelFlag::new();
    assert!(check(&cancel, Instant::now() + CAPTURE_TIMEOUT).is_ok());
    assert!(
        check(&cancel, Instant::now())
            .unwrap_err()
            .contains("timed out")
    );
    cancel.cancel();
    assert!(
        check(&cancel, Instant::now() + CAPTURE_TIMEOUT)
            .unwrap_err()
            .contains("cancelled")
    );
}

#[test]
fn native_png_encoder_produces_valid_png_bytes_without_a_desktop() {
    let _apartment = Apartment::new().unwrap();
    let region = Region {
        x: 0,
        y: 0,
        width: 2,
        height: 2,
    };
    let pixels = [0, 0, 255, 255].repeat(4);
    let png = encode_png(&pixels, region, 2, 2).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 2);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 2);
}

#[test]
fn capture_geometry_must_stay_stable_but_focus_can_change() {
    let before = WindowInfo {
        id: "1a04f2".into(),
        name: "fixture".into(),
        title: "fixture".into(),
        application: "fixture.exe".into(),
        pid: 1,
        monitor_id: 1,
        monitor_device: "primary".into(),
        bounds: crate::desktop::DesktopBounds {
            x: 100,
            y: 200,
            width: 800,
            height: 600,
        },
        rel_x: 100,
        rel_y: 200,
        dpi: 120,
        minimized: false,
        state: crate::window_ops::WindowState::Normal,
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
