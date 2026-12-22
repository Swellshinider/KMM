//! Coordinate space agents work in: pixels of a target's default (reduced) screenshot.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

const MAX_VIEW_EDGE: u32 = 1280;
/// Vision models bill one token per started 28x28 patch and downscale images above this count.
const MAX_VIEW_PATCHES: u32 = 1568;

/// Scales `width`x`height` down so the long edge is at most `max_edge`; never upscales.
pub(crate) fn output_size(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let limit = max_edge.max(1);
    let edge = width.max(height);
    if edge <= limit {
        return (width, height);
    }
    let scale = |v: u32| (u64::from(v) * u64::from(limit) / u64::from(edge)).max(1) as u32;
    (scale(width), scale(height))
}

/// Size of the default screenshot for a `width`x`height` source.
pub(crate) fn view_size(width: u32, height: u32) -> (u32, u32) {
    let mut edge = MAX_VIEW_EDGE.min(width.max(height));
    loop {
        let (w, h) = output_size(width, height, edge);
        if w.div_ceil(28) * h.div_ceil(28) <= MAX_VIEW_PATCHES {
            return (w, h);
        }
        edge -= 1;
    }
}

/// Maps image pixels to target-relative physical pixels: `src` physical pixels starting at
/// `offset` inside the target were saved as an `img`-sized picture. Text form: `SWxSH:IWxIH+X,Y`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct CoordMap {
    pub src: (u32, u32),
    pub img: (u32, u32),
    pub offset: (u32, u32),
}

/// Rescales a pixel index through its center, rounding down (also below zero).
fn rescale(value: i64, from: u32, to: u32) -> i64 {
    ((2 * value + 1) * i64::from(to)).div_euclid(2 * i64::from(from.max(1)))
}

impl CoordMap {
    /// Map of the default screenshot of a whole target.
    pub(crate) fn view(width: u32, height: u32) -> Self {
        Self {
            src: (width, height),
            img: view_size(width, height),
            offset: (0, 0),
        }
    }

    pub(crate) fn fits(&self, width: u32, height: u32) -> bool {
        u64::from(self.src.0) + u64::from(self.offset.0) <= u64::from(width)
            && u64::from(self.src.1) + u64::from(self.offset.1) <= u64::from(height)
    }

    /// Image pixel to target-relative physical pixel; `None` outside the image.
    pub(crate) fn to_target(self, x: i32, y: i32) -> Option<(i64, i64)> {
        let (x, y) = (i64::from(x), i64::from(y));
        if x < 0 || y < 0 || x >= i64::from(self.img.0) || y >= i64::from(self.img.1) {
            return None;
        }
        Some((
            i64::from(self.offset.0) + rescale(x, self.img.0, self.src.0),
            i64::from(self.offset.1) + rescale(y, self.img.1, self.src.1),
        ))
    }

    /// Target-relative physical pixel to image pixel; may be negative or past the image.
    pub(crate) fn to_image(self, x: i64, y: i64) -> (i64, i64) {
        (
            rescale(x - i64::from(self.offset.0), self.src.0, self.img.0),
            rescale(y - i64::from(self.offset.1), self.src.1, self.img.1),
        )
    }
}

impl fmt::Display for CoordMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { src, img, offset } = self;
        write!(
            f,
            "{}x{}:{}x{}+{},{}",
            src.0, src.1, img.0, img.1, offset.0, offset.1
        )
    }
}

impl From<CoordMap> for String {
    fn from(map: CoordMap) -> Self {
        map.to_string()
    }
}

impl TryFrom<String> for CoordMap {
    type Error = String;

    fn try_from(raw: String) -> Result<Self, String> {
        raw.parse()
    }
}

impl FromStr for CoordMap {
    type Err = String;

    /// Accepts the text printed by `kmm screenshot`; a missing `+X,Y` means no offset.
    fn from_str(raw: &str) -> Result<Self, String> {
        // u16 covers every desktop size and keeps the i64 pixel math far from overflow.
        let pair = |s: &str, separator: char| {
            let (a, b) = s.split_once(separator)?;
            let number = |v: &str| {
                v.bytes()
                    .all(|b| b.is_ascii_digit())
                    .then(|| v.parse::<u16>().ok().map(u32::from))?
            };
            Some((number(a)?, number(b)?))
        };
        let parse = || {
            let (sizes, offset) = raw.split_once('+').unwrap_or((raw, "0,0"));
            let (src, img) = sizes.split_once(':')?;
            let map = Self {
                src: pair(src, 'x')?,
                img: pair(img, 'x')?,
                offset: pair(offset, ',')?,
            };
            let nonempty = [map.src.0, map.src.1, map.img.0, map.img.1]
                .iter()
                .all(|&edge| edge > 0);
            nonempty.then_some(map)
        };
        parse().ok_or_else(|| {
            format!(
                "Invalid map '{raw}': expected SWxSH:IWxIH+X,Y as printed by screenshot (e.g. 800x600:800x600+400,200)"
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_size_scales_the_long_edge_down_only() {
        assert_eq!(output_size(2560, 1440, 1600), (1600, 900));
        assert_eq!(output_size(2560, 1440, 4000), (2560, 1440));
        assert_eq!(output_size(1, 10_000, 1600), (1, 1600));
    }

    #[test]
    fn view_size_respects_edge_and_patch_limits_without_upscaling() {
        assert_eq!(view_size(2560, 1440), (1280, 720));
        assert_eq!(view_size(3840, 2160), (1280, 720));
        assert_eq!(view_size(1080, 1920), (720, 1280));
        assert_eq!(view_size(800, 600), (800, 600));
        assert_eq!(view_size(0, 0), (0, 0));
        for (w, h) in [(1200, 1200), (3000, 3000), (1600, 1200), (1, 10_000)] {
            let (vw, vh) = view_size(w, h);
            assert!(vw.max(vh) <= 1280 && vw.div_ceil(28) * vh.div_ceil(28) <= 1568);
            assert!(vw <= w && vh <= h);
        }
        assert!(view_size(1200, 1200).0 < 1200);
    }

    #[test]
    fn every_image_pixel_round_trips_through_the_target() {
        let crop = CoordMap {
            src: (2000, 1001),
            img: view_size(2000, 1001),
            offset: (401, 203),
        };
        for map in [
            CoordMap::view(2560, 1440),
            CoordMap::view(1366, 768),
            CoordMap::view(1080, 1920),
            CoordMap::view(2001, 2001),
            CoordMap::view(800, 600),
            crop,
        ] {
            for i in 0..map.img.0.max(map.img.1) {
                let x = i.min(map.img.0 - 1) as i32;
                let y = i.min(map.img.1 - 1) as i32;
                let (tx, ty) = map.to_target(x, y).unwrap();
                let (dx, dy) = (tx - i64::from(map.offset.0), ty - i64::from(map.offset.1));
                assert!((0..i64::from(map.src.0)).contains(&dx));
                assert!((0..i64::from(map.src.1)).contains(&dy));
                assert_eq!(map.to_image(tx, ty), (x.into(), y.into()), "{map}");
            }
            assert_eq!(map.to_target(map.img.0 as i32, 0), None);
            assert_eq!(map.to_target(0, map.img.1 as i32), None);
            assert_eq!(map.to_target(-1, 0), None);
        }
        // Left of or above the target rounds away from zero, never onto pixel 0.
        assert_eq!(CoordMap::view(2560, 1440).to_image(-1, -3), (-1, -2));
    }

    #[test]
    fn map_text_round_trips_and_bad_text_is_rejected() {
        let text = "800x600:400x300+40,20";
        let map: CoordMap = text.parse().unwrap();
        assert_eq!(map.to_string(), text);
        assert!(map.fits(840, 620) && !map.fits(839, 620) && !map.fits(840, 619));
        assert_eq!(
            "800x600:400x300".parse::<CoordMap>().unwrap().offset,
            (0, 0)
        );
        for bad in [
            "",
            "800x600",
            "800x600:400",
            "0x600:400x300",
            "800x600:400x0+0,0",
            "800x600:400x300+4",
            "800x600:400x300++4,5",
            "800x600:400x300+-4,5",
            "800x600:400x300+1,2,3",
            "99999x600:400x300+0,0",
            " 800x600:400x300",
        ] {
            assert!(bad.parse::<CoordMap>().is_err(), "{bad:?}");
        }
    }
}
