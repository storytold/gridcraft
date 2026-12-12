//! `craft-metafile` picture -> `vello_cpu` raster.
//!
//! The bitmap premultiplication, path pen and clip handling are adapted from
//! `gcf002c-proof/src/main.rs`, which adapted WordCraft's
//! `crates/render/src/media.rs` and `crates/layout/src/metafile.rs` at commit
//! `300672c538703d08436e67bc871eee78f5612e86` (MIT OR Apache-2.0). See
//! `PROVENANCE.md` in the crate root.

use std::collections::HashMap;
use std::sync::Arc;

use craft_metafile::{Cap, Item, Join, LineStyle, Picture, PlacedClip, PlacedItem};
use kurbo::{Affine, BezPath, Rect, Shape, Stroke};
use vello_cpu::color::PremulRgba8;
use vello_cpu::peniko::{Extend, Fill, ImageQuality, ImageSampler};
use vello_cpu::{Image, ImageSource, Pixmap, RenderContext, Resources};

use crate::text::{FontResolver, TextBudget, TextLimits, TextRun, layout_text_budgeted};
use crate::{MetafileError, ParsedMetafile, Raster, RasterSize, RenderLimits, preflight};

/// Most dashes and gaps one stroke is split into; a pattern that would make more draws solid.
const MAX_METAFILE_DASHES: f64 = 100_000.0;

/// Rasterizes a parsed metafile at `size` without consuming or changing it.
///
/// The encoded file is not read again: the vector model in `parsed` is placed
/// into the target rectangle. The result is straight RGBA8 with a transparent
/// background. Incomplete parses and items the renderer cannot draw are errors.
pub fn rasterize(parsed: &ParsedMetafile, size: RasterSize, limits: &RenderLimits) -> Result<Raster, MetafileError> {
    Ok(rasterize_impl(parsed, size, limits, None)?.0)
}

/// Text losses from one rasterization (GC-EMF-004D-R1 §F001): what the caller may want to
/// warn about once. `fallback_faces`/`substituted_runs` alone are not losses (see has_loss).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextRenderDiagnostics {
    pub missing_glyphs: usize,
    pub skipped_glyphs: usize,
    pub fallback_faces: usize,
    pub substituted_runs: usize,
    pub dx_ignored: bool,
}

impl TextRenderDiagnostics {
    /// True when part of the text did not render as written (missing/skipped glyphs or
    /// ignored explicit advances). Substitution and successful fallback are not losses.
    pub fn has_loss(&self) -> bool {
        self.missing_glyphs > 0 || self.skipped_glyphs > 0 || self.dx_ignored
    }
}

/// Rasterizes with text: like [`rasterize`], but `Item::Text` runs are laid out through
/// `resolver` and drawn as glyph outlines in picture order (004C). Pictures without text
/// behave exactly as [`rasterize`]; a picture with text still fails through `rasterize`
/// (never silently skipped). The UI does not use this yet (004D).
pub fn rasterize_with_fonts(
    parsed: &ParsedMetafile,
    size: RasterSize,
    limits: &RenderLimits,
    resolver: &dyn FontResolver,
    text_limits: &TextLimits,
) -> Result<Raster, MetafileError> {
    Ok(rasterize_with_fonts_detailed(parsed, size, limits, resolver, text_limits)?.0)
}

/// Like [`rasterize_with_fonts`], also returning what text was lost or substituted.
pub fn rasterize_with_fonts_detailed(
    parsed: &ParsedMetafile,
    size: RasterSize,
    limits: &RenderLimits,
    resolver: &dyn FontResolver,
    text_limits: &TextLimits,
) -> Result<(Raster, TextRenderDiagnostics), MetafileError> {
    rasterize_impl(parsed, size, limits, Some((resolver, text_limits)))
}

fn rasterize_impl(
    parsed: &ParsedMetafile,
    size: RasterSize,
    limits: &RenderLimits,
    fonts: Option<(&dyn FontResolver, &TextLimits)>,
) -> Result<(Raster, TextRenderDiagnostics), MetafileError> {
    limits.check_size(size)?;
    parsed.ensure_complete()?;
    let picture = parsed.picture();
    preflight::picture(picture, limits, fonts.map(|(_, t)| t))?;

    let (width, height) = (size.width(), size.height());
    let pw = u16::try_from(width).map_err(|_| MetafileError::SizeOverflow)?;
    let ph = u16::try_from(height).map_err(|_| MetafileError::SizeOverflow)?;

    let target = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
    let placed = picture.place(target, [0.0; 4]);
    if placed.is_empty() {
        return Err(MetafileError::UnsupportedRendering("the picture placed no items"));
    }
    preflight::placed(&placed, limits, fonts.is_some())?;
    let mut pixmaps = Pixmaps::new(picture);
    let mut text_budget = TextBudget::new();
    let mut diagnostics = TextRenderDiagnostics::default();

    let mut ctx = RenderContext::new(pw, ph);
    let mut resources = Resources::new();
    ctx.set_transform(Affine::IDENTITY);
    // Keep every drawn pixel inside the target.
    ctx.push_clip_layer(&target.to_path(0.1));

    let mut drawn = 0usize;
    for item in placed {
        match item {
            PlacedItem::Bitmap { index, rect, transform, region, clips } => {
                let pixmap = pixmaps.get(index)?;
                let (bitmap_w, bitmap_h) = (f64::from(pixmap.width().max(1)), f64::from(pixmap.height().max(1)));
                let finite = rect.x0.is_finite()
                    && rect.y0.is_finite()
                    && rect.width().is_finite()
                    && rect.height().is_finite()
                    && rect.width() > 0.0
                    && rect.height() > 0.0
                    && transform.as_coeffs().iter().all(|v| v.is_finite());
                if !finite {
                    return Err(MetafileError::Malformed("non-finite bitmap geometry".into()));
                }
                clipped(&mut ctx, region.as_deref(), &clips, |ctx| {
                    ctx.set_paint(Image {
                        image: ImageSource::Pixmap(Arc::clone(&pixmap)),
                        sampler: ImageSampler::default().with_quality(ImageQuality::Medium),
                    });
                    let c = transform.as_coeffs();
                    // Upright and not mirrored: the bitmap fills `rect`.
                    if c[1] == 0.0 && c[2] == 0.0 && c[0] > 0.0 && c[3] > 0.0 {
                        ctx.set_paint_transform(
                            Affine::translate((rect.x0, rect.y0)) * Affine::scale_non_uniform(rect.width() / bitmap_w, rect.height() / bitmap_h),
                        );
                        ctx.fill_rect(&rect);
                    } else {
                        // Turned, skewed or mirrored: `transform` maps the unit square onto its place.
                        ctx.set_paint_transform(transform * Affine::scale_non_uniform(1.0 / bitmap_w, 1.0 / bitmap_h));
                        ctx.fill_path(&(transform * Rect::new(0.0, 0.0, 1.0, 1.0).to_path(0.1)));
                    }
                    ctx.reset_paint_transform();
                });
                drawn += 1;
            }
            PlacedItem::Path { path, fill, stroke, line, even_odd, region, clips } => {
                let stroke = match stroke {
                    Some((color, width)) => Some((color, pen(width, device_pixel(Affine::IDENTITY), &line, &path)?)),
                    None => None,
                };
                clipped(&mut ctx, region.as_deref(), &clips, |ctx| {
                    if let Some(color) = fill {
                        ctx.set_paint(rgba_color(color));
                        ctx.set_fill_rule(if even_odd { Fill::EvenOdd } else { Fill::NonZero });
                        ctx.fill_path(&path);
                    }
                    if let Some((color, stroke)) = &stroke {
                        ctx.set_paint(rgba_color(*color));
                        ctx.set_stroke(stroke.clone());
                        ctx.stroke_path(&path);
                    }
                });
                drawn += 1;
            }
            PlacedItem::Pattern { index, path, even_odd, tile, region, clips } => {
                let pixmap = pixmaps.get(index)?;
                if !tile.as_coeffs().iter().all(|v| v.is_finite()) {
                    return Err(MetafileError::Malformed("non-finite pattern transform".into()));
                }
                clipped(&mut ctx, region.as_deref(), &clips, |ctx| {
                    // The tile repeats over the whole target, anchored at the tile transform.
                    ctx.set_paint(Image {
                        image: ImageSource::Pixmap(Arc::clone(&pixmap)),
                        sampler: ImageSampler { x_extend: Extend::Repeat, y_extend: Extend::Repeat, quality: ImageQuality::Low, alpha: 1.0 },
                    });
                    ctx.set_fill_rule(if even_odd { Fill::EvenOdd } else { Fill::NonZero });
                    ctx.set_paint_transform(tile);
                    ctx.fill_path(&path);
                    ctx.reset_paint_transform();
                });
                drawn += 1;
            }
            PlacedItem::Text { index, transform, clip, region, clips } => {
                let Some((resolver, text_limits)) = fonts else {
                    return Err(MetafileError::UnsupportedRendering("text"));
                };
                let t = match picture.items.get(index) {
                    Some(Item::Text(t)) => t,
                    _ => return Err(MetafileError::UnsupportedRendering("placed text index is out of range")),
                };
                let run = text_run_from(t);
                let lay = layout_text_budgeted(&run, resolver, text_limits, &mut text_budget).map_err(|e| match e {
                    crate::text::TextError::Budget { reason, count, limit } => MetafileError::TextLimit { reason, count, limit },
                    crate::text::TextError::TooManyGlyphs => {
                        MetafileError::TextLimit { reason: "glyph placements", count: text_limits.max_glyphs + 1, limit: text_limits.max_glyphs }
                    }
                    other => MetafileError::TextLayout(other.to_string()),
                })?;
                if lay.dx_ignored {
                    return Err(MetafileError::TextLayout("explicit advances do not match the character count".into()));
                }
                diagnostics.missing_glyphs += lay.missing_glyphs;
                diagnostics.skipped_glyphs += lay.skipped_glyphs;
                diagnostics.fallback_faces += lay.fallback_faces;
                diagnostics.substituted_runs += usize::from(lay.substituted);
                // Layout already charged this run against the shared picture budget.
                // Clip layers in order: DC region, clip paths, then the item's ETO_CLIPPED rect.
                let mut pushed = 0usize;
                if let Some(region) = &region {
                    ctx.set_fill_rule(Fill::NonZero);
                    ctx.push_clip_layer(region);
                    pushed += 1;
                }
                for c in &clips {
                    ctx.set_fill_rule(if c.even_odd { Fill::EvenOdd } else { Fill::NonZero });
                    ctx.push_clip_layer(&c.path);
                    pushed += 1;
                }
                if let Some(clip) = clip {
                    ctx.set_fill_rule(Fill::NonZero);
                    ctx.push_clip_layer(&clip.to_path(0.1));
                    pushed += 1;
                }
                // Background cells first, then glyphs, then decorations (GDI order).
                if let (Some(bg), Some(cell)) = (t.background, lay.background_rect) {
                    ctx.set_paint(rgba_color(bg));
                    ctx.set_fill_rule(Fill::NonZero);
                    ctx.set_transform(transform);
                    ctx.fill_path(&Rect::new(cell[0], cell[1], cell[2], cell[3]).to_path(0.1));
                }
                ctx.set_paint(rgba_color(t.color));
                ctx.set_fill_rule(Fill::NonZero);
                for g in &lay.glyphs {
                    ctx.set_transform(transform * g.transform);
                    ctx.fill_path(&g.outline);
                }
                for d in &lay.decorations {
                    ctx.set_transform(transform);
                    ctx.fill_path(&Rect::new(d.rect[0], d.rect[1], d.rect[2], d.rect[3]).to_path(0.1));
                }
                ctx.set_fill_rule(Fill::NonZero);
                ctx.set_transform(Affine::IDENTITY);
                for _ in 0..pushed {
                    ctx.pop_layer();
                }
                drawn += 1;
            }
        }
    }
    ctx.pop_layer();
    ctx.flush();
    if drawn == 0 {
        return Err(MetafileError::UnsupportedRendering("the picture drew no items"));
    }

    let mut target_pixmap = Pixmap::new(pw, ph);
    ctx.render(&mut target_pixmap, &mut resources);

    // vello writes premultiplied RGBA; the public result is straight RGBA8. Converting
    // the premultiplied buffer directly avoids `take_unpremultiplied`'s intermediate
    // `Vec<Rgba8>`, so at most the premultiplied and the straight buffer coexist.
    let expected = usize::try_from(size.checked_rgba_bytes().ok_or(MetafileError::SizeOverflow)?).map_err(|_| MetafileError::SizeOverflow)?;
    let mut rgba = Vec::with_capacity(expected);
    for p in target_pixmap.take() {
        let a = p.a;
        if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let alpha = 255.0 / f32::from(a);
            let unpremultiply = |c: u8| (f32::from(c) * alpha + 0.5) as u8;
            rgba.extend_from_slice(&[unpremultiply(p.r), unpremultiply(p.g), unpremultiply(p.b), a]);
        }
    }
    Ok((Raster::new(size, rgba)?, diagnostics))
}

/// Converts a parsed text item to the layout run. The parser's transform already folds
/// mapping + escapement; layout never re-applies it (the placed transform composes it).
fn text_run_from(t: &craft_metafile::Text) -> TextRun {
    use crate::text::{TextHAlign, TextVAlign};
    TextRun {
        text: t.text.clone(),
        dx: t.dx.clone(),
        family: t.font.family.clone(),
        height: t.font.height,
        width: t.font.width,
        weight: t.font.weight,
        italic: t.font.italic,
        underline: t.font.underline,
        strikeout: t.font.strike,
        charset: t.font.charset,
        color: t.color,
        background: t.background,
        h_align: match t.h_align {
            craft_metafile::HAlign::Left => TextHAlign::Left,
            craft_metafile::HAlign::Center => TextHAlign::Center,
            craft_metafile::HAlign::Right => TextHAlign::Right,
        },
        v_align: match t.v_align {
            craft_metafile::VAlign::Top => TextVAlign::Top,
            craft_metafile::VAlign::Baseline => TextVAlign::Baseline,
            craft_metafile::VAlign::Bottom => TextVAlign::Bottom,
        },
        transform: t.transform,
        clip: t.clip,
    }
}

/// Premultiplied pixmaps made lazily for the bitmap and pattern items a placement
/// actually references; pattern tiles shared by `Arc` identity share one pixmap.
struct Pixmaps<'a> {
    picture: &'a Picture,
    by_item: HashMap<usize, Arc<Pixmap>>,
    by_tile: HashMap<usize, Arc<Pixmap>>,
}

impl<'a> Pixmaps<'a> {
    fn new(picture: &'a Picture) -> Self {
        Self { picture, by_item: HashMap::new(), by_tile: HashMap::new() }
    }

    fn get(&mut self, index: usize) -> Result<Arc<Pixmap>, MetafileError> {
        if let Some(pixmap) = self.by_item.get(&index) {
            return Ok(Arc::clone(pixmap));
        }
        let item = self.picture.items.get(index).ok_or(MetafileError::UnsupportedRendering("placed index is out of range"))?;
        let pixmap = match item {
            Item::Bitmap { width, height, rgba, .. } => Arc::new(premul_pixmap(*width, *height, rgba)?),
            Item::Pattern { tile, .. } => {
                let key = Arc::as_ptr(tile) as usize;
                match self.by_tile.get(&key) {
                    Some(pixmap) => Arc::clone(pixmap),
                    None => {
                        let pixmap = Arc::new(premul_pixmap(tile.width, tile.height, &tile.rgba)?);
                        self.by_tile.insert(key, Arc::clone(&pixmap));
                        pixmap
                    }
                }
            }
            Item::Path { .. } | Item::Text(_) => return Err(MetafileError::UnsupportedRendering("placed item is not drawable")),
        };
        self.by_item.insert(index, Arc::clone(&pixmap));
        Ok(pixmap)
    }
}

/// Straight RGBA8 -> premultiplied vello pixmap, with checked lengths.
fn premul_pixmap(width: u32, height: u32, rgba: &[u8]) -> Result<Pixmap, MetafileError> {
    if width == 0 || height == 0 {
        return Err(MetafileError::ZeroRasterSide);
    }
    let w = u16::try_from(width).map_err(|_| MetafileError::RasterTooLarge { width, height, reason: "bitmap side" })?;
    let h = u16::try_from(height).map_err(|_| MetafileError::RasterTooLarge { width, height, reason: "bitmap side" })?;
    let expected = (width as usize).checked_mul(height as usize).and_then(|pixels| pixels.checked_mul(4)).ok_or(MetafileError::SizeOverflow)?;
    if rgba.len() != expected {
        return Err(MetafileError::RasterLength { expected, actual: rgba.len() });
    }
    let data: Vec<PremulRgba8> = rgba
        .chunks_exact(4)
        .map(|p| {
            let a = u16::from(p[3]);
            let multiply = |c: u8| ((u16::from(c) * a + 127) / 255) as u8;
            PremulRgba8 { r: multiply(p[0]), g: multiply(p[1]), b: multiply(p[2]), a: p[3] }
        })
        .collect();
    Ok(Pixmap::from_parts(data, w, h))
}

fn rgba_color(c: [u8; 4]) -> vello_cpu::peniko::Color {
    vello_cpu::peniko::Color::from_rgba8(c[0], c[1], c[2], c[3])
}

/// One device pixel in target units under `view` (its mean axis scale); 1 for a degenerate
/// transform.
fn device_pixel(view: Affine) -> f64 {
    let c = view.as_coeffs();
    let scale = (c[0].hypot(c[1]) + c[2].hypot(c[3])) / 2.0;
    if scale.is_finite() && scale > 1e-9 { 1.0 / scale } else { 1.0 }
}

fn metafile_miter_limit(limit: f32) -> f32 {
    if limit.is_finite() && limit >= 1.0 { limit } else { 10.0 }
}

fn metafile_dashes(dash: &[f32], cosmetic: bool, pixel: f64, length: f64) -> Option<Vec<f64>> {
    if dash.is_empty() || !pixel.is_finite() || pixel <= 0.0 {
        return None;
    }
    let mut out: Vec<f64> = dash.iter().map(|d| f64::from(*d)).collect();
    if !out.iter().all(|d| d.is_finite() && *d >= 0.0) {
        return None;
    }
    if cosmetic {
        let shortest = out.iter().copied().filter(|d| *d > 0.0).fold(f64::INFINITY, f64::min);
        if !shortest.is_finite() {
            return None;
        }
        let k = pixel / shortest;
        out.iter_mut().for_each(|d| *d *= k);
    }
    let period: f64 = out.iter().sum();
    if !period.is_finite() {
        return None;
    }
    if period < pixel {
        // CR-019: a finite sub-pixel period (a small target scaling a
        // geometric dash down) cannot be drawn as dashes at this size;
        // fall back to a solid stroke instead of refusing the whole
        // picture. An empty result signals that fallback to `pen`.
        return Some(Vec::new());
    }
    let pieces = out.len() as f64 * if length.is_finite() { length.max(0.0) / period } else { f64::INFINITY };
    (pieces <= MAX_METAFILE_DASHES).then_some(out)
}

/// A metafile pen as a kurbo stroke at least one device pixel wide.
fn pen(width: f64, pixel: f64, line: &LineStyle, path: &BezPath) -> Result<Stroke, MetafileError> {
    let cap = match line.cap {
        Cap::Round => kurbo::Cap::Round,
        Cap::Square => kurbo::Cap::Square,
        Cap::Flat => kurbo::Cap::Butt,
    };
    let join = match line.join {
        Join::Round => kurbo::Join::Round,
        Join::Bevel => kurbo::Join::Bevel,
        Join::Miter => kurbo::Join::Miter,
    };
    let stroke = Stroke::new(width.max(pixel)).with_caps(cap).with_join(join).with_miter_limit(f64::from(metafile_miter_limit(line.miter_limit)));
    if line.dash.is_empty() {
        return Ok(stroke);
    }
    let dashes = metafile_dashes(&line.dash, width == 0.0, pixel, path.perimeter(1.0))
        .ok_or(MetafileError::UnsupportedRendering("dash pattern cannot be drawn"))?;
    if dashes.is_empty() {
        // Sub-pixel period fallback (CR-019): draw solid at this size.
        return Ok(stroke);
    }
    Ok(stroke.with_dashes(0.0, dashes))
}

fn clipped(ctx: &mut RenderContext, region: Option<&BezPath>, clips: &[Arc<PlacedClip>], draw: impl FnOnce(&mut RenderContext)) {
    if let Some(region) = region {
        ctx.set_fill_rule(Fill::NonZero);
        ctx.push_clip_layer(region);
    }
    for c in clips {
        ctx.set_fill_rule(if c.even_odd { Fill::EvenOdd } else { Fill::NonZero });
        ctx.push_clip_layer(&c.path);
    }
    ctx.set_fill_rule(Fill::NonZero);
    draw(ctx);
    for _ in 0..clips.len() + usize::from(region.is_some()) {
        ctx.pop_layer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_metafile::LineStyle;

    fn test_path() -> BezPath {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((100.0, 0.0));
        p
    }

    /// GC-EMF-011B CR-019: a geometric dash whose placed period falls
    /// below one device pixel draws solid at that size instead of
    /// refusing the whole picture; a drawable period keeps its dashes,
    /// and a non-finite pattern still errors.
    #[test]
    fn sub_pixel_dash_period_falls_back_to_solid() {
        let line = LineStyle { dash: vec![0.4, 0.4], ..LineStyle::default() };
        let stroke = pen(2.0, 1.0, &line, &test_path()).expect("sub-pixel period must not refuse the picture");
        assert!(stroke.dash_pattern.is_empty(), "sub-pixel period draws solid");

        let line = LineStyle { dash: vec![8.0, 6.0], ..LineStyle::default() };
        let stroke = pen(2.0, 1.0, &line, &test_path()).expect("drawable dash");
        assert_eq!(stroke.dash_pattern.len(), 2, "drawable period keeps its dashes");

        let line = LineStyle { dash: vec![f32::NAN, 1.0], ..LineStyle::default() };
        assert!(pen(2.0, 1.0, &line, &test_path()).is_err(), "non-finite dash still errors");
    }
}
