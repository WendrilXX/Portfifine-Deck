//! Deck orientation. The user can turn the D6 by 90°, 180° or 270°; the editor and the engine
//! always work in *logical* positions (as the user sees the deck), the device in *physical* ones.
//!
//! Physical grid: 5 columns × 3 rows. Turned 90°/270° the user sees 3 columns × 5 rows.
//! `rotation` is how far the deck is turned **clockwise**.

use crate::{COLS, KEY_COUNT, ROWS};

pub fn normalize(rotation: u16) -> u16 {
    match rotation % 360 {
        r if r < 45 || r >= 315 => 0,
        r if r < 135 => 90,
        r if r < 225 => 180,
        _ => 270,
    }
}

/// (columns, rows) of the grid as the user sees it.
pub fn grid(rotation: u16) -> (usize, usize) {
    match normalize(rotation) {
        90 | 270 => (ROWS, COLS),
        _ => (COLS, ROWS),
    }
}

/// Logical (user) column/row of a physical key.
fn user_pos(rotation: u16, prow: usize, pcol: usize) -> (usize, usize) {
    let (w, h) = (COLS, ROWS);
    match normalize(rotation) {
        90 => (h - 1 - prow, pcol),
        180 => (w - 1 - pcol, h - 1 - prow),
        270 => (prow, w - 1 - pcol),
        _ => (pcol, prow),
    }
}

/// Physical reading-order index (row × 5 + column) → logical reading-order index.
pub fn to_logical(rotation: u16, physical: usize) -> usize {
    let (prow, pcol) = (physical / COLS, physical % COLS);
    let (ucol, urow) = user_pos(rotation, prow, pcol);
    urow * grid(rotation).0 + ucol
}

/// Logical index → physical index.
pub fn to_physical(rotation: u16, logical: usize) -> usize {
    (0..KEY_COUNT).find(|&p| to_logical(rotation, p) == logical).unwrap_or(logical)
}

/// Extra clockwise rotation to apply to a key image so it looks upright on a turned deck.
pub fn image_turn(rotation: u16) -> u16 {
    (360 - normalize(rotation)) % 360
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_is_a_bijection_for_every_rotation() {
        for r in [0, 90, 180, 270] {
            let mut seen = vec![false; KEY_COUNT];
            for p in 0..KEY_COUNT {
                let l = to_logical(r, p);
                assert!(l < KEY_COUNT, "rotation {r}");
                assert!(!seen[l], "rotation {r}: duplicate logical {l}");
                seen[l] = true;
                assert_eq!(to_physical(r, l), p);
            }
        }
    }

    #[test]
    fn corners_land_where_expected() {
        // Upright: identity.
        assert_eq!(to_logical(0, 0), 0);
        // Turned 180°: physical top-left is the user's bottom-right.
        assert_eq!(to_logical(180, 0), 14);
        // Turned 90° clockwise: user sees 3 columns × 5 rows; physical top-left goes to the
        // user's top-right, physical bottom-left to the user's top-left.
        assert_eq!(grid(90), (3, 5));
        assert_eq!(to_logical(90, 0), 2);
        assert_eq!(to_logical(90, 10), 0);
        // Turned 270°: physical top-right is the user's top-left.
        assert_eq!(to_logical(270, 4), 0);
        assert_eq!(image_turn(90), 270);
        assert_eq!(normalize(-90i32.rem_euclid(360) as u16), 270);
    }
}
