//! ECMA-376 shape presets: the complete `ST_ShapeType` list (187 values), English labels,
//! Excel gallery categories and the shared geometry contract.
//!
//! This crate is the dependency-light source of truth for shape geometry: the model, the XLSX
//! reader/writer and every painter consume the same [`Path`] values, so a preset renders the same
//! in the gallery, on the sheet and in PDF output.
//!
//! Geometry is authored in a local, y-down frame: presets receive the shape's width and height in
//! the caller's units (points for shapes) and return polylines whose coordinates lie in
//! `[0, width] x [0, height]` with the origin at the top-left corner of the shape's box.
#![forbid(unsafe_code)]

pub mod categories;
pub mod triangulate;

/// Number of ECMA-376 `ST_ShapeType` presets.
pub const PRESET_COUNT: usize = 187;

/// Excel's Insert > Shapes gallery sections, in gallery order.
///
/// `Recent` has no presets of its own (it is the dynamic recent list), so `ShapePreset::ALL`
/// starts at [`Category::Lines`]. Action-button and chart-placeholder presets are hidden from the
/// gallery and grouped with [`Category::BasicShapes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Recent,
    Lines,
    BasicShapes,
    BlockArrows,
    Rectangles,
    EquationShapes,
    Flowchart,
    StarsAndBanners,
    Callouts,
}

/// One polyline of a preset's geometry.
///
/// Coordinates are in the shape's local frame (points, y down), clamped to
/// `[0, width] x [0, height]`. `closed = false` means stroke only (line, connector, arc);
/// `closed = true` means fill plus stroke. Shapes with holes or several strokes (`donut`,
/// `frame`, `smileyFace`, ...) are several `Path` values.
///
/// A contour with `hole = true` is cut out of the filled outline immediately before it, so a
/// donut's centre shows the sheet or page beneath instead of the shape's own fill. Painters fill
/// the outline minus its holes and stroke every contour, holes included.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub points: Vec<[f32; 2]>,
    pub closed: bool,
    /// `true` for a closed contour that subtracts from the outline before it.
    pub hole: bool,
    /// How this contour's fill relates to the shape's fill (`a:path/@fill`).
    pub fill: PathFill,
}

/// The DrawingML path fill mode (`a:path/@fill`): a preset contour painted with the shape's fill
/// unchanged, or a darkened/lightened variant of it. Action-button glyphs, the can's top, the
/// cube's faces and the folded corner use distinct modes, so a solid fill with no outline still
/// shows them as separate areas instead of one flat silhouette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PathFill {
    /// The shape's fill colour unchanged (`norm`).
    #[default]
    Normal,
    /// Darkened towards black (`darken`): 25 %.
    Darken,
    /// Darkened towards black (`darkenLess`): 10 %.
    DarkenLess,
    /// Lightened towards white (`lighten`): 25 %.
    Lighten,
    /// Lightened towards white (`lightenLess`): 10 %.
    LightenLess,
    /// No fill (`none`): stroke only.
    None,
}

impl PathFill {
    /// Whether the mode fills the contour at all.
    pub fn paints(self) -> bool {
        self != PathFill::None
    }

    /// One colour channel adjusted for the mode (alpha is never changed).
    pub fn channel(self, c: u8) -> u8 {
        let c = u16::from(c);
        match self {
            PathFill::Normal | PathFill::None => c as u8,
            PathFill::Darken => (c * 3 / 4) as u8,
            PathFill::DarkenLess => (c * 9 / 10) as u8,
            PathFill::Lighten => (c + (255 - c) / 4) as u8,
            PathFill::LightenLess => (c + (255 - c) / 10) as u8,
        }
    }
}

/// The indices of the contours cut out of `paths[outline]`: the run of `hole` contours after it.
///
/// `outline` is an index into the same slice [`geometry`] returned. A hole always follows the
/// contour it is cut from, so the run stops at the first contour that is not a hole.
pub fn holes(paths: &[Path], outline: usize) -> Vec<usize> {
    let mut run = vec![];
    for path in paths.iter().skip(outline + 1) {
        if !(path.closed && path.hole) {
            break;
        }
        run.push(run.len() + outline + 1);
    }
    run
}

macro_rules! presets {
    ($(($variant:ident, $xml:literal, $label:literal, $category:ident, $visible:literal)),+ $(,)?) => {
        /// An ECMA-376 `ST_ShapeType` preset. Serialised as its `a:prstGeom/@prst` token.
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
        )]
        pub enum ShapePreset {
            $(
                #[serde(rename = $xml)]
                $variant,
            )+
        }

        impl ShapePreset {
            /// Every preset, in Excel gallery order (see [`Category`]).
            pub const ALL: [ShapePreset; PRESET_COUNT] = [$(ShapePreset::$variant),+];

            /// The `a:prstGeom/@prst` token, e.g. `roundRect`, `star5`, `flowChartDecision`.
            pub fn xml_name(self) -> &'static str {
                match self {
                    $(ShapePreset::$variant => $xml,)+
                }
            }

            /// The English label shown in the shape gallery.
            pub fn label(self) -> &'static str {
                match self {
                    $(ShapePreset::$variant => $label,)+
                }
            }

            /// The gallery section this preset belongs to.
            pub fn category(self) -> Category {
                match self {
                    $(ShapePreset::$variant => Category::$category,)+
                }
            }

            /// Whether Excel's Insert > Shapes gallery shows this preset; `false` presets exist for
            /// file fidelity only.
            pub fn excel_visible(self) -> bool {
                match self {
                    $(ShapePreset::$variant => $visible,)+
                }
            }
        }
    };
}

// Order is Excel gallery order: Lines, Basic Shapes (action buttons and chart placeholders are
// hidden and appended at the end of the group), Block Arrows, Rectangles, Equation Shapes,
// Flowchart, Stars and Banners, Callouts.
presets! {
    // Lines — 12
    (Line, "line", "Line", Lines, true),
    (StraightConnector1, "straightConnector1", "Straight Connector", Lines, false),
    (LineInv, "lineInv", "Line Inverse", Lines, false),
    (BentConnector2, "bentConnector2", "Elbow Connector 2", Lines, false),
    (BentConnector3, "bentConnector3", "Elbow Connector", Lines, true),
    (BentConnector4, "bentConnector4", "Elbow Connector 4", Lines, false),
    (BentConnector5, "bentConnector5", "Elbow Connector 5", Lines, false),
    (CurvedConnector2, "curvedConnector2", "Curved Connector 2", Lines, false),
    (CurvedConnector3, "curvedConnector3", "Curved Connector", Lines, true),
    (CurvedConnector4, "curvedConnector4", "Curved Connector 4", Lines, false),
    (CurvedConnector5, "curvedConnector5", "Curved Connector 5", Lines, false),
    (Arc, "arc", "Arc", Lines, true),

    // Basic Shapes — 48
    (Ellipse, "ellipse", "Oval", BasicShapes, true),
    (Triangle, "triangle", "Isosceles Triangle", BasicShapes, true),
    (RtTriangle, "rtTriangle", "Right Triangle", BasicShapes, true),
    (Parallelogram, "parallelogram", "Parallelogram", BasicShapes, true),
    (Trapezoid, "trapezoid", "Trapezoid", BasicShapes, true),
    (NonIsoscelesTrapezoid, "nonIsoscelesTrapezoid", "Non-Isosceles Trapezoid", BasicShapes, false),
    (Diamond, "diamond", "Diamond", BasicShapes, true),
    (Pentagon, "pentagon", "Regular Pentagon", BasicShapes, true),
    (Hexagon, "hexagon", "Hexagon", BasicShapes, true),
    (Heptagon, "heptagon", "Heptagon", BasicShapes, true),
    (Octagon, "octagon", "Octagon", BasicShapes, true),
    (Decagon, "decagon", "Decagon", BasicShapes, true),
    (Dodecagon, "dodecagon", "Dodecagon", BasicShapes, true),
    (Pie, "pie", "Pie", BasicShapes, true),
    (PieWedge, "pieWedge", "Pie Wedge", BasicShapes, false),
    (Chord, "chord", "Chord", BasicShapes, true),
    (Teardrop, "teardrop", "Teardrop", BasicShapes, true),
    (Frame, "frame", "Frame", BasicShapes, true),
    (HalfFrame, "halfFrame", "Half Frame", BasicShapes, true),
    (Corner, "corner", "Corner", BasicShapes, true),
    (DiagStripe, "diagStripe", "Diagonal Stripe", BasicShapes, true),
    (Plus, "plus", "Cross", BasicShapes, true),
    (Plaque, "plaque", "Plaque", BasicShapes, true),
    (PlaqueTabs, "plaqueTabs", "Plaque Tabs", BasicShapes, false),
    (SquareTabs, "squareTabs", "Square Tabs", BasicShapes, false),
    (CornerTabs, "cornerTabs", "Corner Tabs", BasicShapes, false),
    (Can, "can", "Can", BasicShapes, true),
    (Cube, "cube", "Cube", BasicShapes, true),
    (Bevel, "bevel", "Bevel", BasicShapes, true),
    (BlockArc, "blockArc", "Block Arc", BasicShapes, true),
    (SmileyFace, "smileyFace", "Smiley Face", BasicShapes, true),
    (Heart, "heart", "Heart", BasicShapes, true),
    (LightningBolt, "lightningBolt", "Lightning Bolt", BasicShapes, true),
    (Sun, "sun", "Sun", BasicShapes, true),
    (Moon, "moon", "Moon", BasicShapes, true),
    (Cloud, "cloud", "Cloud", BasicShapes, true),
    (Donut, "donut", "Donut", BasicShapes, true),
    (NoSmoking, "noSmoking", "No Smoking", BasicShapes, true),
    (FoldedCorner, "foldedCorner", "Folded Corner", BasicShapes, true),
    (LeftBrace, "leftBrace", "Left Brace", BasicShapes, true),
    (RightBrace, "rightBrace", "Right Brace", BasicShapes, true),
    (LeftBracket, "leftBracket", "Left Bracket", BasicShapes, true),
    (RightBracket, "rightBracket", "Right Bracket", BasicShapes, true),
    (BracePair, "bracePair", "Brace Pair", BasicShapes, true),
    (BracketPair, "bracketPair", "Bracket Pair", BasicShapes, true),
    (Gear6, "gear6", "Gear 6", BasicShapes, false),
    (Gear9, "gear9", "Gear 9", BasicShapes, false),
    (Funnel, "funnel", "Funnel", BasicShapes, false),

    // Action Buttons — 12 (hidden from the gallery)
    (ActionButtonBackPrevious, "actionButtonBackPrevious", "Action Button: Back or Previous", BasicShapes, false),
    (ActionButtonBeginning, "actionButtonBeginning", "Action Button: Beginning", BasicShapes, false),
    (ActionButtonBlank, "actionButtonBlank", "Action Button: Blank", BasicShapes, false),
    (ActionButtonDocument, "actionButtonDocument", "Action Button: Document", BasicShapes, false),
    (ActionButtonEnd, "actionButtonEnd", "Action Button: End", BasicShapes, false),
    (ActionButtonForwardNext, "actionButtonForwardNext", "Action Button: Forward or Next", BasicShapes, false),
    (ActionButtonHelp, "actionButtonHelp", "Action Button: Help", BasicShapes, false),
    (ActionButtonHome, "actionButtonHome", "Action Button: Home", BasicShapes, false),
    (ActionButtonInformation, "actionButtonInformation", "Action Button: Information", BasicShapes, false),
    (ActionButtonMovie, "actionButtonMovie", "Action Button: Movie", BasicShapes, false),
    (ActionButtonReturn, "actionButtonReturn", "Action Button: Return", BasicShapes, false),
    (ActionButtonSound, "actionButtonSound", "Action Button: Sound", BasicShapes, false),

    // Chart placeholders — 3 (hidden from the gallery)
    (ChartPlus, "chartPlus", "Chart Plus", BasicShapes, false),
    (ChartStar, "chartStar", "Chart Star", BasicShapes, false),
    (ChartX, "chartX", "Chart X", BasicShapes, false),

    // Block Arrows — 24
    (RightArrow, "rightArrow", "Right Arrow", BlockArrows, true),
    (LeftArrow, "leftArrow", "Left Arrow", BlockArrows, true),
    (UpArrow, "upArrow", "Up Arrow", BlockArrows, true),
    (DownArrow, "downArrow", "Down Arrow", BlockArrows, true),
    (LeftRightArrow, "leftRightArrow", "Left-Right Arrow", BlockArrows, true),
    (UpDownArrow, "upDownArrow", "Up-Down Arrow", BlockArrows, true),
    (QuadArrow, "quadArrow", "Quad Arrow", BlockArrows, true),
    (LeftRightUpArrow, "leftRightUpArrow", "Left-Right-Up Arrow", BlockArrows, true),
    (LeftUpArrow, "leftUpArrow", "Left-Up Arrow", BlockArrows, true),
    (BentArrow, "bentArrow", "Bent Arrow", BlockArrows, true),
    (BentUpArrow, "bentUpArrow", "Bent-Up Arrow", BlockArrows, true),
    (UturnArrow, "uturnArrow", "U-Turn Arrow", BlockArrows, true),
    (CurvedRightArrow, "curvedRightArrow", "Curved Right Arrow", BlockArrows, true),
    (CurvedLeftArrow, "curvedLeftArrow", "Curved Left Arrow", BlockArrows, true),
    (CurvedUpArrow, "curvedUpArrow", "Curved Up Arrow", BlockArrows, true),
    (CurvedDownArrow, "curvedDownArrow", "Curved Down Arrow", BlockArrows, true),
    (StripedRightArrow, "stripedRightArrow", "Striped Right Arrow", BlockArrows, true),
    (NotchedRightArrow, "notchedRightArrow", "Notched Right Arrow", BlockArrows, true),
    (HomePlate, "homePlate", "Home Plate", BlockArrows, true),
    (Chevron, "chevron", "Chevron", BlockArrows, true),
    (CircularArrow, "circularArrow", "Circular Arrow", BlockArrows, true),
    (LeftCircularArrow, "leftCircularArrow", "Left Circular Arrow", BlockArrows, false),
    (LeftRightCircularArrow, "leftRightCircularArrow", "Left-Right Circular Arrow", BlockArrows, false),
    (SwooshArrow, "swooshArrow", "Swoosh Arrow", BlockArrows, false),

    // Rectangles — 9
    (Rect, "rect", "Rectangle", Rectangles, true),
    (RoundRect, "roundRect", "Rounded Rectangle", Rectangles, true),
    (Snip1Rect, "snip1Rect", "Snip Single Corner Rectangle", Rectangles, true),
    (Snip2SameRect, "snip2SameRect", "Snip Same Side Corner Rectangle", Rectangles, true),
    (Snip2DiagRect, "snip2DiagRect", "Snip Diagonal Corner Rectangle", Rectangles, true),
    (SnipRoundRect, "snipRoundRect", "Snip and Round Single Corner Rectangle", Rectangles, true),
    (Round1Rect, "round1Rect", "Round Single Corner Rectangle", Rectangles, true),
    (Round2SameRect, "round2SameRect", "Round Same Side Corner Rectangle", Rectangles, true),
    (Round2DiagRect, "round2DiagRect", "Round Diagonal Corner Rectangle", Rectangles, true),

    // Equation Shapes — 6
    (MathPlus, "mathPlus", "Addition", EquationShapes, true),
    (MathMinus, "mathMinus", "Subtraction", EquationShapes, true),
    (MathMultiply, "mathMultiply", "Multiplication", EquationShapes, true),
    (MathDivide, "mathDivide", "Division", EquationShapes, true),
    (MathEqual, "mathEqual", "Equal", EquationShapes, true),
    (MathNotEqual, "mathNotEqual", "Not Equal", EquationShapes, true),

    // Flowchart — 29
    (FlowChartProcess, "flowChartProcess", "Process", Flowchart, true),
    (FlowChartAlternateProcess, "flowChartAlternateProcess", "Alternate Process", Flowchart, true),
    (FlowChartDecision, "flowChartDecision", "Decision", Flowchart, true),
    (FlowChartInputOutput, "flowChartInputOutput", "Data", Flowchart, true),
    (FlowChartPredefinedProcess, "flowChartPredefinedProcess", "Predefined Process", Flowchart, true),
    (FlowChartInternalStorage, "flowChartInternalStorage", "Internal Storage", Flowchart, true),
    (FlowChartDocument, "flowChartDocument", "Document", Flowchart, true),
    (FlowChartMultidocument, "flowChartMultidocument", "Multidocument", Flowchart, true),
    (FlowChartTerminator, "flowChartTerminator", "Terminator", Flowchart, true),
    (FlowChartPreparation, "flowChartPreparation", "Preparation", Flowchart, true),
    (FlowChartManualInput, "flowChartManualInput", "Manual Input", Flowchart, true),
    (FlowChartManualOperation, "flowChartManualOperation", "Manual Operation", Flowchart, true),
    (FlowChartConnector, "flowChartConnector", "Connector", Flowchart, true),
    (FlowChartOffpageConnector, "flowChartOffpageConnector", "Off-Page Connector", Flowchart, true),
    (FlowChartPunchedCard, "flowChartPunchedCard", "Card", Flowchart, true),
    (FlowChartPunchedTape, "flowChartPunchedTape", "Punched Tape", Flowchart, true),
    (FlowChartSummingJunction, "flowChartSummingJunction", "Summing Junction", Flowchart, true),
    (FlowChartOr, "flowChartOr", "Or", Flowchart, true),
    (FlowChartCollate, "flowChartCollate", "Collate", Flowchart, true),
    (FlowChartSort, "flowChartSort", "Sort", Flowchart, true),
    (FlowChartExtract, "flowChartExtract", "Extract", Flowchart, true),
    (FlowChartMerge, "flowChartMerge", "Merge", Flowchart, true),
    (FlowChartOnlineStorage, "flowChartOnlineStorage", "Online Storage", Flowchart, true),
    (FlowChartDelay, "flowChartDelay", "Delay", Flowchart, true),
    (FlowChartMagneticTape, "flowChartMagneticTape", "Magnetic Tape", Flowchart, true),
    (FlowChartMagneticDisk, "flowChartMagneticDisk", "Magnetic Disk", Flowchart, true),
    (FlowChartMagneticDrum, "flowChartMagneticDrum", "Magnetic Drum", Flowchart, false),
    (FlowChartOfflineStorage, "flowChartOfflineStorage", "Offline Storage", Flowchart, true),
    (FlowChartDisplay, "flowChartDisplay", "Display", Flowchart, true),

    // Stars and Banners — 21
    (IrregularSeal1, "irregularSeal1", "Irregular Seal 1", StarsAndBanners, true),
    (IrregularSeal2, "irregularSeal2", "Irregular Seal 2", StarsAndBanners, true),
    (Star4, "star4", "4-Point Star", StarsAndBanners, true),
    (Star5, "star5", "5-Point Star", StarsAndBanners, true),
    (Star6, "star6", "6-Point Star", StarsAndBanners, true),
    (Star7, "star7", "7-Point Star", StarsAndBanners, true),
    (Star8, "star8", "8-Point Star", StarsAndBanners, true),
    (Star10, "star10", "10-Point Star", StarsAndBanners, true),
    (Star12, "star12", "12-Point Star", StarsAndBanners, true),
    (Star16, "star16", "16-Point Star", StarsAndBanners, true),
    (Star24, "star24", "24-Point Star", StarsAndBanners, true),
    (Star32, "star32", "32-Point Star", StarsAndBanners, true),
    (Ribbon, "ribbon", "Ribbon", StarsAndBanners, true),
    (Ribbon2, "ribbon2", "Ribbon 2", StarsAndBanners, true),
    (EllipseRibbon, "ellipseRibbon", "Ellipse Ribbon", StarsAndBanners, true),
    (EllipseRibbon2, "ellipseRibbon2", "Ellipse Ribbon 2", StarsAndBanners, true),
    (VerticalScroll, "verticalScroll", "Vertical Scroll", StarsAndBanners, true),
    (HorizontalScroll, "horizontalScroll", "Horizontal Scroll", StarsAndBanners, true),
    (Wave, "wave", "Wave", StarsAndBanners, true),
    (DoubleWave, "doubleWave", "Double Wave", StarsAndBanners, true),
    (LeftRightRibbon, "leftRightRibbon", "Left-Right Ribbon", StarsAndBanners, false),

    // Callouts — 23
    (Callout1, "callout1", "Line Callout 1", Callouts, true),
    (Callout2, "callout2", "Line Callout 2", Callouts, true),
    (Callout3, "callout3", "Line Callout 3", Callouts, true),
    (BorderCallout1, "borderCallout1", "Line with Border Callout 1", Callouts, true),
    (BorderCallout2, "borderCallout2", "Line with Border Callout 2", Callouts, true),
    (BorderCallout3, "borderCallout3", "Line with Border Callout 3", Callouts, true),
    (AccentCallout1, "accentCallout1", "Accent Callout 1", Callouts, true),
    (AccentCallout2, "accentCallout2", "Accent Callout 2", Callouts, true),
    (AccentCallout3, "accentCallout3", "Accent Callout 3", Callouts, true),
    (AccentBorderCallout1, "accentBorderCallout1", "Accent Border Callout 1", Callouts, true),
    (AccentBorderCallout2, "accentBorderCallout2", "Accent Border Callout 2", Callouts, true),
    (AccentBorderCallout3, "accentBorderCallout3", "Accent Border Callout 3", Callouts, true),
    (WedgeRectCallout, "wedgeRectCallout", "Rectangular Callout", Callouts, true),
    (WedgeRoundRectCallout, "wedgeRoundRectCallout", "Rounded Rectangular Callout", Callouts, true),
    (WedgeEllipseCallout, "wedgeEllipseCallout", "Oval Callout", Callouts, true),
    (CloudCallout, "cloudCallout", "Cloud Callout", Callouts, true),
    (RightArrowCallout, "rightArrowCallout", "Right Arrow Callout", Callouts, true),
    (LeftArrowCallout, "leftArrowCallout", "Left Arrow Callout", Callouts, true),
    (UpArrowCallout, "upArrowCallout", "Up Arrow Callout", Callouts, true),
    (DownArrowCallout, "downArrowCallout", "Down Arrow Callout", Callouts, true),
    (LeftRightArrowCallout, "leftRightArrowCallout", "Left-Right Arrow Callout", Callouts, true),
    (QuadArrowCallout, "quadArrowCallout", "Quad Arrow Callout", Callouts, true),
    (UpDownArrowCallout, "upDownArrowCallout", "Up-Down Arrow Callout", Callouts, false),
}

/// The geometry of `preset` laid out in a `width` x `height` box, in the caller's units.
///
/// Coordinates are local to the shape's box: `(0, 0)` is its top-left, `(width, height)` its
/// bottom-right. The result is never empty; presets whose real path has not landed yet fall back
/// to their bounding rectangle.
///
/// The six legacy model kinds map onto presets as: `rect` -> [`ShapePreset::Rect`], `roundRect` ->
/// [`ShapePreset::RoundRect`], `ellipse` -> [`ShapePreset::Ellipse`], `triangle` ->
/// [`ShapePreset::Triangle`], `line` -> [`ShapePreset::Line`] (open path, stroke only) and `arrow`
/// -> [`ShapePreset::RightArrow`].
pub fn geometry(preset: ShapePreset, width: f32, height: f32) -> Vec<Path> {
    // The category clamping is `point.clamp(0.0, w)`, which panics when the bound is negative
    // (`min > max`). A size the canvas cannot hold has no geometry rather than a panic.
    if !width.is_finite() || !height.is_finite() || width < 0.0 || height < 0.0 {
        return Vec::new();
    }
    categories::geometry(preset, width, height)
}

#[cfg(test)]
mod tests;
