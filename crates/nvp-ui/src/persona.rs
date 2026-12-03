//! Personas switch the tool set and some panels, as in the Vector / Pixel / Layout workflow.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Persona {
    Vector,
    #[default]
    Pixel,
    Layout,
    Export,
}

impl Persona {
    pub const ALL: [Persona; 4] = [
        Persona::Vector,
        Persona::Pixel,
        Persona::Layout,
        Persona::Export,
    ];

    /// How many personas there are (the size of every per-persona setting).
    pub const COUNT: usize = Persona::ALL.len();

    /// The persona with this label (`Vector`, `Pixel`, `Layout`, `Export`, any case).
    pub fn from_label(label: &str) -> Option<Persona> {
        Persona::ALL
            .into_iter()
            .find(|p| p.label().eq_ignore_ascii_case(label.trim()))
    }

    /// Position in `ALL` (for settings kept per persona).
    pub fn index(self) -> usize {
        match self {
            Persona::Vector => 0,
            Persona::Pixel => 1,
            Persona::Layout => 2,
            Persona::Export => 3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Persona::Vector => "Vector",
            Persona::Pixel => "Pixel",
            Persona::Layout => "Layout",
            Persona::Export => "Export",
        }
    }

    /// Accent colour per persona (sRGB).
    pub fn accent(self) -> [u8; 3] {
        match self {
            Persona::Vector => [0x22, 0xB8, 0xCF],
            Persona::Pixel => [0xB1, 0x6A, 0xF0],
            Persona::Layout => [0xF0, 0x7B, 0x63],
            Persona::Export => [0xE8, 0xB4, 0x3C],
        }
    }

    /// Tools in the left column.
    pub fn tools(self) -> &'static [Tool] {
        use Tool::*;
        match self {
            Persona::Vector => &[
                Move,
                Artboard,
                Node,
                Corner,
                ShapeBuilder,
                Knife,
                Scissors,
                Pen,
                Pencil,
                Shape,
                Text,
                TextOnPath,
                Eyedropper,
                Hand,
            ],
            Persona::Pixel => &[
                Move,
                Crop,
                Perspective,
                MeshWarp,
                Marquee,
                Lasso,
                MagicWand,
                QuickSelect,
                Brush,
                Eraser,
                CloneStamp,
                Heal,
                SpotHeal,
                Patch,
                Liquify,
                Dodge,
                Burn,
                Sponge,
                Smudge,
                BlurBrush,
                SharpenBrush,
                RedEye,
                ColourReplace,
                Fill,
                Shape,
                Text,
                Eyedropper,
                Hand,
            ],
            Persona::Layout => &[
                Move,
                Node,
                TextFrame,
                Table,
                Shape,
                PictureFrame,
                Eyedropper,
                Hand,
            ],
            Persona::Export => &[Move, Slice, Hand],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Tool {
    #[default]
    Move,
    Artboard,
    Node,
    Corner,
    ShapeBuilder,
    TextOnPath,
    Pen,
    Pencil,
    Shape,
    Text,
    Eyedropper,
    Crop,
    Marquee,
    Lasso,
    MagicWand,
    QuickSelect,
    Brush,
    Eraser,
    CloneStamp,
    Heal,
    SpotHeal,
    Patch,
    Liquify,
    Dodge,
    Burn,
    Sponge,
    Smudge,
    BlurBrush,
    SharpenBrush,
    RedEye,
    ColourReplace,
    Fill,
    Hand,
    TextFrame,
    Table,
    PictureFrame,
    Perspective,
    MeshWarp,
    Slice,
    Knife,
    Scissors,
}

impl Tool {
    /// Every tool, in the order the shortcut editor lists them.
    pub const ALL: [Tool; 41] = [
        Tool::Move,
        Tool::Artboard,
        Tool::Node,
        Tool::Corner,
        Tool::ShapeBuilder,
        Tool::TextOnPath,
        Tool::Pen,
        Tool::Pencil,
        Tool::Shape,
        Tool::Text,
        Tool::Eyedropper,
        Tool::Crop,
        Tool::Perspective,
        Tool::MeshWarp,
        Tool::Marquee,
        Tool::Lasso,
        Tool::MagicWand,
        Tool::QuickSelect,
        Tool::Brush,
        Tool::Eraser,
        Tool::CloneStamp,
        Tool::Heal,
        Tool::SpotHeal,
        Tool::Patch,
        Tool::Liquify,
        Tool::Dodge,
        Tool::Burn,
        Tool::Sponge,
        Tool::Smudge,
        Tool::BlurBrush,
        Tool::SharpenBrush,
        Tool::RedEye,
        Tool::ColourReplace,
        Tool::Fill,
        Tool::Hand,
        Tool::TextFrame,
        Tool::Table,
        Tool::PictureFrame,
        Tool::Slice,
        Tool::Knife,
        Tool::Scissors,
    ];

    /// The name used in files.
    pub fn id(self) -> String {
        format!("{self:?}")
    }

    pub fn from_id(id: &str) -> Option<Tool> {
        Tool::ALL.into_iter().find(|t| t.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Move => "Move",
            Tool::Artboard => "Artboard",
            Tool::Node => "Node",
            Tool::Corner => "Corner",
            Tool::ShapeBuilder => "Shape Builder",
            Tool::TextOnPath => "Text on Path",
            Tool::Pen => "Pen",
            Tool::Pencil => "Pencil",
            Tool::Shape => "Shape",
            Tool::Text => "Text",
            Tool::Eyedropper => "Eyedropper",
            Tool::Crop => "Crop",
            Tool::Marquee => "Marquee",
            Tool::Lasso => "Lasso",
            Tool::MagicWand => "Flood Select (Magic Wand)",
            Tool::QuickSelect => "Quick Selection",
            Tool::Brush => "Brush",
            Tool::Eraser => "Eraser",
            Tool::CloneStamp => "Clone",
            Tool::Heal => "Heal",
            Tool::SpotHeal => "Spot Heal",
            Tool::Patch => "Patch",
            Tool::Liquify => "Liquify",
            Tool::Dodge => "Dodge",
            Tool::Burn => "Burn",
            Tool::Sponge => "Sponge",
            Tool::Smudge => "Smudge",
            Tool::BlurBrush => "Blur",
            Tool::SharpenBrush => "Sharpen",
            Tool::RedEye => "Red Eye",
            Tool::ColourReplace => "Colour Replace",
            Tool::Fill => "Flood Fill (Bucket)",
            Tool::Hand => "Hand",
            Tool::TextFrame => "Text Frame",
            Tool::Table => "Table",
            Tool::PictureFrame => "Picture Frame",
            Tool::Perspective => "Perspective",
            Tool::MeshWarp => "Mesh Warp",
            Tool::Slice => "Slice",
            Tool::Knife => "Knife",
            Tool::Scissors => "Scissors",
        }
    }

    /// The id of the Help Topics page that explains this tool (`assets/help/<id>.md`).
    /// The family a tool belongs to; the tool column draws a short line where the family
    /// changes from one tool to the next (arrange, select, paint, retouch, draw, type, look).
    pub fn family(self) -> u8 {
        use Tool::*;
        match self {
            Move | Artboard | Crop | Perspective | MeshWarp | Slice => 0,
            Marquee | Lasso | MagicWand | QuickSelect => 1,
            Brush | Eraser | CloneStamp | Heal | SpotHeal | Patch => 2,
            Liquify | Dodge | Burn | Sponge | Smudge | BlurBrush | SharpenBrush | RedEye
            | ColourReplace => 3,
            Fill | Node | Corner | ShapeBuilder | Knife | Scissors | Pen | Pencil | Shape => 4,
            Text | TextOnPath | TextFrame | Table | PictureFrame => 5,
            Eyedropper | Hand => 6,
        }
    }

    pub fn help_topic(self) -> &'static str {
        match self {
            Tool::Move | Tool::Perspective | Tool::MeshWarp | Tool::Liquify => "layers-and-masks",
            Tool::Artboard | Tool::Slice => "export-and-slices",
            Tool::Node
            | Tool::Corner
            | Tool::ShapeBuilder
            | Tool::Knife
            | Tool::Scissors
            | Tool::Pen
            | Tool::Pencil
            | Tool::Shape => "vector-tools",
            Tool::Text | Tool::TextOnPath | Tool::TextFrame | Tool::Table => "text-and-typography",
            Tool::PictureFrame => "files-and-formats",
            Tool::Eyedropper => "colour-and-lab",
            Tool::Marquee | Tool::Lasso | Tool::MagicWand | Tool::QuickSelect => "selections",
            Tool::Brush
            | Tool::Eraser
            | Tool::CloneStamp
            | Tool::Heal
            | Tool::SpotHeal
            | Tool::Patch
            | Tool::Dodge
            | Tool::Burn
            | Tool::Sponge
            | Tool::Smudge
            | Tool::BlurBrush
            | Tool::SharpenBrush
            | Tool::RedEye
            | Tool::ColourReplace
            | Tool::Fill => "brushes",
            Tool::Crop | Tool::Hand => "getting-started",
        }
    }

    /// A few sentences on what the tool does and how to use it, shown when the user
    /// middle-clicks the tool's button.
    pub fn description(self) -> &'static str {
        match self {
            Tool::Move => {
                "Moves, scales and rotates the selected layer. Drag the layer to move it; drag a corner handle to scale it (the proportions are kept, hold Shift to stretch freely); drag a side handle to scale one direction; drag just outside a corner to rotate (Shift snaps to 15 degrees). With Auto-select on, clicking a picture picks the layer under the pointer."
            }
            Tool::Artboard => {
                "Makes artboards: several pages of different sizes in one document. Drag on empty canvas to draw a new artboard; click an artboard to select it; drag it to move it (the layers inside go along); drag a handle of the selected one to resize it. Everything outside the artboards is dimmed. The Artboards panel lists them, renames, sizes and deletes them, and File > Export Artboards saves each one as its own picture."
            }
            Tool::Node => {
                "Edits the points and handles of the selected shape. Drag a point or a handle to move it (Alt pulls a handle on its own). Double-click the outline to add a point. Delete removes the selected point. Click another shape to switch to it. The bar above has the buttons for corner, smooth, open / close path and the other node operations."
            }
            Tool::Corner => {
                "Rounds the corners of the selected shape. Click a sharp corner to round it with the radius in the bar above; 'Round all corners' does every straight corner of the shape. Corners next to curves, and the ends of open paths, are left alone."
            }
            Tool::ShapeBuilder => {
                "Shape Builder: select two or more overlapping shapes, then click or drag across the pieces their outlines make to merge them into one shape. Alt-click or Alt-drag removes a piece. Pieces that are not touched stay as separate shapes. Everything is one undo step; Esc leaves the tool."
            }
            Tool::TextOnPath => {
                "Text on Path: hover a shape or path to see the line the letters will follow, then click it and type; the text starts where you clicked. Click existing path text to edit it. The bar above sets where the text starts, which side of the line it stands on, its alignment, letter space and direction. Esc or a click on empty canvas finishes; the text stays locked to its shape."
            }
            Tool::Pen => {
                "Draws a path. Click for a corner point, click and drag for a smooth curve. Click the first point to close the path; Enter or double-click finishes an open path, Esc cancels, Backspace removes the last point. The result is a shape layer."
            }
            Tool::Pencil => {
                "Draws a freehand line that becomes a smooth shape layer. Drag on the canvas; Smoothing sets how closely the curve follows your hand (higher = fewer points). Finish near the start to close the line. Edit the result with the Node tool."
            }
            Tool::Shape => {
                "Draws a rectangle, rounded rectangle, ellipse, polygon, star or line by dragging. Shift keeps it square, round or at a fixed angle; Alt draws from the centre. Polygons and stars are drawn from the centre. The result is a shape layer that stays sharp when scaled; change its fill and stroke in the Shape panel."
            }
            Tool::Text => {
                "Adds and edits text. Click the canvas to start new text, or click existing text to edit it. A window opens where you type and choose the font (every font installed on the system), size, colour, alignment, spacing, an outline and a drop shadow. The result is an ordinary layer: move, scale and rotate it with the Move tool. Done keeps it, Esc cancels. Use Layer > Rasterise Text to turn it into plain pixels."
            }
            Tool::Eyedropper => {
                "Takes a colour from the picture. Click (or drag) on the canvas to pick; the paint colour is set to what is under the pointer. Sample sets how many pixels around the pointer are averaged (good for photos and noisy areas), and whether it looks at everything you see or only the selected layer. Set can send the colour to the fill or outline of the selected shapes instead. The bar shows the colour code and can copy it."
            }
            Tool::Crop => {
                "Changes the size of the canvas. Drag on the canvas to draw the area you want to keep, drag the handles to adjust it, or type exact numbers in the bar above. Enter applies it, Esc starts over. A box that reaches outside the canvas makes the canvas larger."
            }
            Tool::Marquee => {
                "Selects a rectangle or an ellipse. Drag on the canvas. Shift adds to the selection, Alt takes away from it, Shift and Alt together keep only what overlaps. A click without dragging removes the selection."
            }
            Tool::Lasso => {
                "Selects an area you draw freehand. Drag around what you want; the outline closes by itself when you let go. Shift adds, Alt subtracts."
            }
            Tool::MagicWand => {
                "Flood Select: click a colour and everything of a similar colour next to it is selected. Tolerance sets how similar; 'Contiguous' off selects the colour everywhere on the layer. Shift adds, Alt subtracts. It looks at the layer where it is on the canvas, also after you have moved it."
            }
            Tool::QuickSelect => {
                "Quick Selection: paint over what you want to select and the selection grows to the region your strokes ask for, stopping at the edges of the picture. Keep painting to add more; hold Alt (or press Subtract) to paint away what should not be selected. Size sets the brush, 'Sample all layers' looks at the whole picture instead of the selected layer, 'Auto-enhance' refines the edge afterwards. Each stroke is one undo step."
            }
            Tool::Brush => {
                "Paints with the current brush on the selected pixel layer (or on its mask when 'Edit mask' is on). Choose and edit brushes in the Brushes panel. A selection limits where you can paint."
            }
            Tool::Eraser => {
                "Rubs out paint from the selected layer, using the current brush shape. On a layer mask it hides nothing but reveals again."
            }
            Tool::CloneStamp => {
                "Copies pixels from one place to another on the same layer. Alt+click where to copy from, then paint where you want the copy. 'Aligned' keeps the distance between strokes."
            }
            Tool::Heal => {
                "Like the clone stamp, but it keeps the surrounding colour and brightness, so repairs blend in. Alt+click where to copy from, then paint over the flaw."
            }
            Tool::SpotHeal => {
                "Removes a small blemish with one click or a short stroke: the program looks around the spot for the place that matches its surroundings best, copies it over and blends in the colour. Make the brush a little larger than the flaw. A selection limits it. Works on the selected pixel layer."
            }
            Tool::Patch => {
                "Repairs a larger flaw with a patch of clean picture. Draw around the flaw with the tool (or make a selection first), then drag the selection onto a clean area: when you let go, the flaw is replaced by the clean pixels, with their colour and tone matched to the surroundings so the repair blends in (switch Heal off to copy them as they are). In Source mode the selection is the flaw and you drag it to the clean area; in Destination mode the selection is the clean area and you drag it onto the flaw. Works on the selected pixel layer; the whole repair is one undo step."
            }
            Tool::Liquify => {
                "Pushes pixels around like wet paint: drag over them. Push drags them along the stroke (Density 100 % makes them follow the brush fully), Twirl turns them around the brush, Pucker pulls them in, Bloat pushes them out, Reconstruct brings the original back, Freeze protects an area and Thaw releases it. The result shows at once but is one undo step: press Apply (or Enter, or choose another tool) to keep it, Reset (or Esc) to throw it away. Works on pixel layers; text, shapes and smart objects are turned into pixels first, and a moved or turned layer with a selection has its transform applied first, all in the same undo step."
            }
            Tool::Dodge => {
                "Lightens parts of the picture by painting over them, like holding back light under an enlarger. Range chooses whether shadows, midtones or highlights are lightened most; Exposure sets how strong each stroke is. A selection limits it. Works on the selected pixel layer."
            }
            Tool::Burn => {
                "Darkens parts of the picture by painting over them, like giving extra light under an enlarger. Range chooses whether shadows, midtones or highlights are darkened most; Exposure sets how strong each stroke is. A selection limits it."
            }
            Tool::Sponge => {
                "Changes how colourful the picture is where you paint, without changing its brightness. Mode chooses Saturate (stronger colours) or Desaturate (towards grey); Flow sets how strong each stroke is."
            }
            Tool::Smudge => {
                "Drags colour along with the brush, like a finger in wet paint. The colour under the start of the stroke is carried and mixed into what the brush passes. Strength sets how far the colour is carried."
            }
            Tool::BlurBrush => {
                "Softens detail where you paint, for smoothing skin or a distracting background. Strength sets how much each stroke blurs. A selection limits it."
            }
            Tool::SharpenBrush => {
                "Makes edges and fine detail crisper where you paint by raising local contrast. Strength sets how much each stroke sharpens; too much shows as halos and noise. A selection limits it."
            }
            Tool::RedEye => {
                "Removes red eye: paint over the red pupils. Only pixels where red clearly dominates are changed, so the rest of the eye and the skin stay as they are. 'Red from' sets how red a pixel must be, Darken makes the pupil darker as well, Strength sets how much each stroke does. A selection limits it."
            }
            Tool::ColourReplace => {
                "Changes one colour into another: the colour under the start of the stroke is the one that is replaced, wherever you paint over it. Tolerance sets how close a colour must be to count; Hue, Saturation and Lightness say how it changes. A selection limits it."
            }
            Tool::Fill => {
                "Flood Fill: click to fill the area of similar colour around the point with the paint colour. Tolerance and 'Contiguous' work as for Flood Select. A selection limits the fill."
            }
            Tool::Hand => {
                "Moves the view. Drag to pan. (Scrolling, or dragging with the middle or right mouse button, pans with any tool.)"
            }
            Tool::TextFrame => {
                "Text Frame: drag to make a fixed frame for text and type into it. The frame has insets and vertical alignment; text that does not fit is clipped and marked with a red +. Drag the handles to resize."
            }
            Tool::Table => {
                "Table: drag to make a table (set rows and columns in the options bar first), click a cell to select it (drag or Shift+click for more), double-click to type in it, drag a line to resize a row or column. Merge cells, set fills, lines, a header and banding. Paste text from a spreadsheet (Ctrl+V) to make a table or fill cells."
            }
            Tool::Slice => {
                "Slice: drag on the canvas to mark a rectangle that is saved as its own picture. Click a slice to select it, drag it to move it, drag the handles of the selected slice to resize it. Names, sizes and which export presets (format, size, quality) each slice uses are in the Export panel; Export slices writes them all."
            }
            Tool::Knife => {
                "Knife: drag a line across one or more shapes to cut them into separate shapes. Filled shapes are cut along the line with curves kept as curves; shapes with only an outline are cut at the exact points where the line crosses them. It cuts the selected shapes, or every unlocked shape the line crosses when nothing is selected. The line must go all the way across a shape (enter and leave it). Shift keeps the line at 15 degree steps; Esc drops the line. One undo step."
            }
            Tool::Scissors => {
                "Scissors: click on the outline of a shape to split its path at that point. A closed path is opened there; an open path becomes two separate shapes. The point that would be cut is marked while you hover. One undo step."
            }
            Tool::Perspective => {
                "Perspective: tilts the selected pixel layer as if it stood in space. Click the canvas to start, then drag the four corners; the layer is shown warped at once and the original pixels are kept, so you can keep adjusting. Apply makes it permanent, Reset takes the warp off. Text, shapes and frames are turned into pixels first; a layer mask bends with the picture."
            }
            Tool::MeshWarp => {
                "Mesh Warp: bends the selected pixel layer with a grid of points. Click the canvas to put a grid over the layer, then drag the points; the picture follows smoothly. Columns and Rows set the grid (2 to 8 points per side). The original pixels are kept until you press Apply; Reset takes the warp off. A layer mask bends with the picture."
            }
            Tool::PictureFrame => {
                "Picture Frame: drag to make a frame, then put a picture in it (double-click, or File > Place Image with the frame selected). Fill, Fit, Stretch or Original; drag the picture to move it; zoom it; cut it to a rectangle, ellipse or rounded shape. The frame can be resized without losing any of the picture."
            }
        }
    }
}

#[cfg(test)]
mod description_tests {
    use super::*;

    #[test]
    fn every_tool_in_the_column_explains_itself() {
        for persona in Persona::ALL {
            for tool in persona.tools() {
                let text = tool.description();
                assert!(text.len() > 40, "{} has too little text", tool.label());
                assert!(
                    !text.contains('\u{2192}'),
                    "{}: only plain characters",
                    tool.label()
                );
                // Every tool in a column is built: no promise of later work, no menu that
                // does not exist, no rule that is no longer true.
                for stale in ["Planned", "not built", "Layer > Node", "cannot be warped"] {
                    assert!(
                        !text.contains(stale),
                        "{}: description says {stale:?}",
                        tool.label()
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod persona_tests {
    use super::*;

    #[test]
    fn four_personas_and_none_of_them_is_an_empty_ai_column() {
        let labels: Vec<&str> = Persona::ALL.iter().map(|p| p.label()).collect();
        assert_eq!(labels, ["Vector", "Pixel", "Layout", "Export"]);
        assert_eq!(Persona::COUNT, 4);
        for (i, p) in Persona::ALL.into_iter().enumerate() {
            assert_eq!(p.index(), i);
        }
        assert_eq!(Persona::from_label("ai"), None);
        assert_eq!(Persona::from_label(" export "), Some(Persona::Export));
    }

    #[test]
    fn every_tool_in_a_column_is_a_real_tool() {
        for persona in Persona::ALL {
            for tool in persona.tools() {
                assert!(Tool::ALL.contains(tool), "{} is not listed", tool.label());
            }
        }
        assert_eq!(Tool::from_id("Image"), None);
        assert_eq!(Tool::from_id("Measure"), None);
    }
}
