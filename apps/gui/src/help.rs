//! The "?" button in the picture's bottom-right corner and its panel: what the editor can do,
//! and the keys and mouse moves for it. F1 or ? opens it too; Escape closes it.

use rune::{Color, El, ScrollSpec, col, el, row, text};
use rune_kit::Button;

use crate::state::Gui;
use crate::theme::*;

/// (what, how) rows by section.
const SECTIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "Tools",
        &[
            ("Select and move", "V"),
            ("Ring (click a player: fits them)", "R"),
            ("Pass / run / dribble arrow", "P / A / W"),
            ("Straight line", "N"),
            ("Zone: corners, or a rectangle, ellipse or circle in one drag", "Z"),
            ("Link (click players, Enter)", "K"),
            ("Distance", "D"),
            ("Label (snaps to rings and players)", "T"),
            ("Spotlight", "S"),
            ("Freehand (Shift: straight)", "F"),
            ("Camera fit", "C"),
        ],
    ),
    (
        "Mouse",
        &[
            ("Select a drawing, in any tool", "Click it"),
            ("Move a drawing's point, in any tool", "Drag its dot"),
            ("Edit a label's text", "Double-click"),
            ("Options for what is under the pointer", "Right-click"),
            ("Finish a zone or link", "Right-click / double-click"),
            ("Zoom at the pointer", "Wheel"),
            ("Select several", "Drag a box on empty space"),
            ("Add or remove one", "Shift-click"),
            ("Pan", "Ctrl-drag / Shift+wheel"),
        ],
    ),
    (
        "Drawings",
        &[
            ("Undo / redo", "Ctrl+Z / Ctrl+Y"),
            ("Copy / paste (also into another picture)", "Ctrl+C / Ctrl+V"),
            ("Duplicate", "Ctrl+D"),
            ("Copy a drawing's style / paste it on the selected", "Ctrl+Shift+C / Ctrl+Shift+V"),
            ("New drawings start with the last style of their kind", "Change one"),
            ("An exact width, size, opacity…", "Type it beside the slider, Enter"),
            ("Select every drawing", "Ctrl+A"),
            ("Delete (all selected)", "Delete"),
            ("Join two links into one", "Drag an end onto the other's end"),
            ("Step through the drawings list", "↑ / ↓"),
            ("Deselect, cancel", "Esc"),
            ("A ring's label follows the ring", "Drag the ring"),
            ("Name, spotlight or glow a ring", "Right-click it"),
            ("Vision cone: where a player looks", "E, drag from them"),
            ("Write on the grass (as PRESS)", "G, click the pitch"),
            ("Put a label's text on the grass", "Inspector: On the grass"),
            ("Turn / widen a vision cone", "Drag its far dot / corner dot"),
            ("Ring and name a player at once", "Right-click them"),
        ],
    ),
    (
        "View",
        &[
            ("Fit the picture", "Ctrl+0"),
            ("Actual pixels", "Ctrl+1"),
            ("Zoom in / out", "+ / −"),
            ("Lock the view", "L"),
            ("Every player's id tag (click one to pick them)", "I"),
        ],
    ),
    (
        "Clips",
        &[
            ("Make a clip of the camera shot shown", "Make clip… under the video"),
            ("Play / pause", "Space"),
            ("One frame back / on (ten)", ", / .  (< / >)"),
            ("First / last frame", "Home / End"),
            ("A ring, label or spotlight follows the player", "Put it on them"),
            ("Arrow ends, link points, zone corners on players follow them", "Draw on them"),
            ("A drawing on empty grass stays on that spot", "Draw there"),
            ("Point on a player: round handle; on the pitch: square", "Select the drawing"),
            ("Put a point on a player or the pitch", "Right-click it / Player, Pitch"),
            ("Fix a player whose id changed or swapped", "Click them, Tracking"),
            ("Paint their route on the grass", "Select it, Paint their route"),
            ("Move it to the right player after a swap", "Drag it onto them"),
            ("Write the clip as a video", "Export video…"),
        ],
    ),
    (
        "Camera tool",
        &[
            ("Fix a point or a found line", "Drag it"),
            ("Move a pitch line sideways", "Drag the line"),
            ("Turn a pitch line", "Drag a square handle"),
            ("Remove a hand-placed point", "Click it, Delete"),
        ],
    ),
    (
        "Files",
        &[
            ("Open", "Ctrl+O"),
            ("Save", "Ctrl+S"),
            ("Export", "Ctrl+E"),
            ("Editor / gallery", "Ctrl+G"),
            ("Previous / next picture", "Page Up / Page Down"),
            ("Draw on a picture taken from a video", "Click it in the strip"),
            ("Back to the video", "◀ in the strip"),
        ],
    ),
];

/// The "?" button, bottom right of the picture area.
pub fn button(g: &Gui) -> El {
    let k = kit();
    el().key("help-corner").absolute((g.viewport[0] - 44.0).max(0.0), (g.viewport[1] - 44.0).max(0.0)).child(
        Button::new("?")
            .pressed(g.help_open)
            .on_press(|g: &mut Gui| g.help_open = !g.help_open)
            .help("Features and shortcuts (F1)")
            .build(&k)
            .key("help"),
    )
}

/// The panel, above the button.
pub fn panel(g: &Gui) -> Option<El> {
    if !g.help_open {
        return None;
    }
    let k = kit();
    let w = 380.0f32.min(g.viewport[0] - 24.0).max(200.0);
    let h = 560.0f32.min(g.viewport[1] - 70.0).max(120.0);
    let mut body = col().key("help-body").gap(14.0);
    for (title, rows) in SECTIONS {
        let mut s = col().key(format!("help-{}", title.to_lowercase().replace(' ', "-"))).gap(4.0).child(heading(*title));
        for (i, (what, how)) in rows.iter().enumerate() {
            s = s.child(
                row()
                    .key(format!("help-{title}-{i}"))
                    .gap(10.0)
                    .child(small(*what).wrap().grow(1.0).min_w(0.0).shrink())
                    .child(text(*how).font(rune::TextStyle::new(12.0, 600.0)).color(text_color())),
            );
        }
        body = body.child(s);
    }
    Some(
        col()
            .key("help-panel")
            .absolute((g.viewport[0] - w - 12.0).max(0.0), (g.viewport[1] - h - 56.0).max(0.0))
            .size(w, h)
            .radius(10.0)
            .fill(Color { a: 0.97, ..card() })
            .border(1.0, border())
            .child(
                row()
                    .key("help-head")
                    .padding(12.0)
                    .center_y()
                    .child(label("Features and shortcuts").grow(1.0))
                    .child(Button::new("Close").on_press(|g: &mut Gui| g.help_open = false).build(&k).key("help-close")),
            )
            .child(col().key("help-scroll").grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).px(14.0).pb(14.0).child(body)),
    )
}
