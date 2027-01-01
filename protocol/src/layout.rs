/// One physical key. Positions and widths are in key units from the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    /// Record number in every per-key table.
    pub index: usize,
    pub label: &'static str,
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

/// Keyboard size in key units.
pub const LAYOUT_SIZE: (f32, f32) = (16.0, 6.15);
/// Center and radius of the volume knob, which has no per-key record.
pub const KNOB: (f32, f32, f32) = (15.35, 0.45, 0.55);

/// A left-to-right run of adjacent keys: y, x, then (index, label, width).
type Run = (f32, f32, &'static [(usize, &'static str, f32)]);

#[rustfmt::skip]
const RUNS: [Run; 12] = [
    (0.0, 0.0, &[(0, "Esc", 1.0)]),
    (0.0, 2.0, &[(1, "F1", 1.0), (2, "F2", 1.0), (3, "F3", 1.0), (4, "F4", 1.0)]),
    (0.0, 6.25, &[(5, "F5", 1.0), (6, "F6", 1.0), (7, "F7", 1.0), (8, "F8", 1.0)]),
    (0.0, 10.5, &[(9, "F9", 1.0), (10, "F10", 1.0), (11, "F11", 1.0), (12, "F12", 1.0)]),
    (1.15, 0.0, &[(16, "`", 1.0), (17, "1", 1.0), (18, "2", 1.0), (19, "3", 1.0), (20, "4", 1.0),
        (21, "5", 1.0), (22, "6", 1.0), (23, "7", 1.0), (24, "8", 1.0), (25, "9", 1.0),
        (26, "0", 1.0), (27, "-", 1.0), (28, "=", 1.0), (92, "Backspace", 2.0)]),
    (2.15, 0.0, &[(32, "Tab", 1.5), (33, "Q", 1.0), (34, "W", 1.0), (35, "E", 1.0), (36, "R", 1.0),
        (37, "T", 1.0), (38, "Y", 1.0), (39, "U", 1.0), (40, "I", 1.0), (41, "O", 1.0),
        (42, "P", 1.0), (43, "[", 1.0), (44, "]", 1.0), (60, "\\", 1.5)]),
    (3.15, 0.0, &[(48, "Caps", 1.75), (49, "A", 1.0), (50, "S", 1.0), (51, "D", 1.0),
        (52, "F", 1.0), (53, "G", 1.0), (54, "H", 1.0), (55, "J", 1.0), (56, "K", 1.0),
        (57, "L", 1.0), (58, ";", 1.0), (59, "'", 1.0), (76, "Enter", 2.25)]),
    (4.15, 0.0, &[(64, "Shift", 2.25), (65, "Z", 1.0), (66, "X", 1.0), (67, "C", 1.0),
        (68, "V", 1.0), (69, "B", 1.0), (70, "N", 1.0), (71, "M", 1.0), (72, ",", 1.0),
        (73, ".", 1.0), (74, "/", 1.0), (75, "Right Shift", 1.75)]),
    (4.15, 14.0, &[(90, "Up", 1.0)]),
    (5.15, 0.0, &[(80, "Ctrl", 1.25), (81, "Win", 1.25), (82, "Alt", 1.25), (83, "Space", 6.25),
        (85, "Fn", 1.25), (87, "Right Ctrl", 1.25)]),
    (5.15, 13.0, &[(88, "Left", 1.0), (89, "Down", 1.0), (91, "Right", 1.0)]),
    // Right column, filled downwards below.
    (1.15, 15.0, &[(106, "Del", 1.0), (105, "PgUp", 1.0), (108, "PgDn", 1.0), (107, "End", 1.0)]),
];

/// The 80 keys of the F75 HE. Spacing follows a photo of the keyboard.
pub fn keys() -> impl Iterator<Item = Key> {
    RUNS.iter().enumerate().flat_map(|(run, &(y, x, keys))| {
        let vertical = run == RUNS.len() - 1;
        keys.iter().scan((x, y), move |at, &(index, label, width)| {
            let key = Key {
                index,
                label,
                x: at.0,
                y: at.1,
                width,
            };
            if vertical {
                at.1 += 1.0;
            } else {
                at.0 += width;
            }
            Some(key)
        })
    })
}
