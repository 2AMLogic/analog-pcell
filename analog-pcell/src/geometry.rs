//! Local geometry the placer and the router share: a block's rectangle and
//! its pins oriented about the block's local origin.
//!
//! The convention is the one [`Orientation`] defines in the model: `mirror_x`
//! negates x, `mirror_y` negates y and `rotate_180` negates both. A block is
//! oriented first and translated to its placed origin afterwards. A mirror
//! swaps the low and high ends of an axis, so an oriented box is normalised
//! from the images of its two corners. The checkers keep their own
//! calculations of the same convention, so that they can judge a result.

use crate::model::{Orientation, Rect};

/// Orients about the local origin.
pub(crate) fn orient(local: Rect, o: Orientation) -> Rect {
    let (a, b) = (
        orient_point(local.x0, local.y0, o),
        orient_point(local.x1, local.y1, o),
    );
    Rect {
        x0: a.0.min(b.0),
        y0: a.1.min(b.1),
        x1: a.0.max(b.0),
        y1: a.1.max(b.1),
    }
}

/// Orients a point about the local origin.
pub(crate) fn orient_point(x: i64, y: i64, o: Orientation) -> (i64, i64) {
    match o {
        Orientation::None => (x, y),
        Orientation::MirrorX => (-x, y),
        Orientation::MirrorY => (x, -y),
        Orientation::Rotate180 => (-x, -y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_off_the_origin_keeps_its_corners_in_order_under_every_orientation() {
        let local = Rect {
            x0: 3,
            y0: -5,
            x1: 10,
            y1: 2,
        };
        let pin = (7, -1);
        for (o, x0, y0, x1, y1, px, py) in [
            (Orientation::None, 3, -5, 10, 2, 7, -1),
            (Orientation::MirrorX, -10, -5, -3, 2, -7, -1),
            (Orientation::MirrorY, 3, -2, 10, 5, 7, 1),
            (Orientation::Rotate180, -10, -2, -3, 5, -7, 1),
        ] {
            let got = orient(local, o);
            assert_eq!((got.x0, got.y0, got.x1, got.y1), (x0, y0, x1, y1), "{o:?}");
            assert_eq!(orient_point(pin.0, pin.1, o), (px, py), "{o:?}");
            assert!(x0 <= px && px <= x1 && y0 <= py && py <= y1, "{o:?}");
            assert_eq!(orient(got, o), local, "{o:?}");
            assert_eq!(orient_point(px, py, o), pin, "{o:?}");
        }
    }
}
