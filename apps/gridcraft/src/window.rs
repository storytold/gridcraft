//! Main-window geometry stored alongside the existing desktop preferences.

use egui::{Pos2, Vec2, ViewportBuilder, ViewportInfo};
use serde_json::Value as Json;

#[derive(Clone, Copy, Default)]
pub struct WindowState {
    size: Option<Vec2>,
    position: Option<Pos2>,
    maximized: bool,
    scale: Option<f32>,
}

impl WindowState {
    pub fn from_prefs(prefs: &Json) -> Self {
        let saved = prefs.get("window").unwrap_or(&Json::Null);
        let pair = |key: &str| -> Option<[f32; 2]> {
            let [x, y] = saved.get(key)?.as_array()?.as_slice() else { return None };
            let pair = [x.as_f64()? as f32, y.as_f64()? as f32];
            pair.iter().all(|v| v.is_finite()).then_some(pair)
        };
        Self {
            size: pair("size").filter(|s| s.iter().all(|v| *v > 0.0 && *v <= 16384.0)).map(Vec2::from),
            scale: saved.get("scale").and_then(Json::as_f64).map(|s| s as f32).filter(|s| (0.5..=8.0).contains(s)),
            position: pair("position").map(Pos2::from),
            maximized: saved.get("maximized").and_then(Json::as_bool).unwrap_or(false),
        }
    }

    #[cfg(test)]
    fn update(&mut self, info: &ViewportInfo, zoom_factor: f32) {
        self.update_geometry(info, zoom_factor, Vec2::ZERO, None);
    }

    pub fn update_geometry(&mut self, info: &ViewportInfo, zoom_factor: f32, content: Vec2, live_maximized: Option<bool>) {
        if info.minimized == Some(true) || info.fullscreen == Some(true) || !zoom_factor.is_finite() || zoom_factor <= 0.0 {
            return;
        }
        self.maximized = live_maximized.or(info.maximized).unwrap_or(self.maximized);
        if self.maximized {
            return;
        }
        // Wayland can supply a content size without a desktop position.
        let size = info.inner_rect.map_or(content, |rect| rect.size()) * zoom_factor;
        if size.x.is_finite() && size.y.is_finite() && size.x > 0.0 && size.y > 0.0 && size.x <= 16384.0 && size.y <= 16384.0 {
            self.size = Some(size);
        }
        if let Some(rect) = info.outer_rect {
            let position = rect.min * zoom_factor;
            if position.x.is_finite() && position.y.is_finite() {
                self.position = Some(position);
                self.scale = info.native_pixels_per_point;
            }
        }
    }

    // Let Windows choose a reachable position after a monitor is disconnected.
    #[cfg(windows)]
    pub fn visible(mut self) -> Self {
        use winsafe::{HMONITOR, POINT, co};
        self.position = self.position.filter(|p| {
            let scale = self.scale.unwrap_or(1.0);
            let point = POINT { x: ((p.x + 40.0) * scale) as i32, y: ((p.y + 20.0) * scale) as i32 };
            HMONITOR::MonitorFromPoint(point, co::MONITOR::DEFAULTTONULL).GetMonitorInfo().is_ok()
        });
        self
    }

    #[cfg(not(windows))]
    pub fn visible(self) -> Self {
        self
    }

    pub fn apply(&self, mut viewport: ViewportBuilder) -> ViewportBuilder {
        if let Some(size) = self.size {
            viewport = viewport.with_inner_size(size);
        }
        if let Some(position) = self.position {
            viewport = viewport.with_position(position);
        }
        viewport.with_maximized(self.maximized)
    }

    pub fn store(&self, prefs: &mut Json) {
        if let Some(prefs) = prefs.as_object_mut() {
            prefs.insert(
                "window".into(),
                serde_json::json!({
                    "size": self.size.map(|s| [s.x, s.y]),
                    "position": self.position.map(|p| [p.x, p.y]),
                    "maximized": self.maximized,
                    "scale": self.scale,
                }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use egui::{Rect, pos2, vec2};
    use serde_json::json;

    fn normal() -> ViewportInfo {
        ViewportInfo {
            inner_rect: Some(Rect::from_min_size(pos2(-1200.0, 180.0), vec2(1100.0, 700.0))),
            outer_rect: Some(Rect::from_min_size(pos2(-1208.0, 150.0), vec2(1116.0, 738.0))),
            maximized: Some(false),
            ..Default::default()
        }
    }

    #[test]
    fn geometry_survives_the_preferences_round_trip() {
        let mut state = WindowState::default();
        state.update(&normal(), 1.0);
        let mut prefs = serde_json::to_value(gridcraft_engine::Prefs::default()).unwrap();
        state.store(&mut prefs);
        let saved = serde_json::to_vec(&prefs).unwrap();
        let loaded: Json = serde_json::from_slice(&saved).unwrap();
        assert!(serde_json::from_value::<gridcraft_engine::Prefs>(loaded.clone()).is_ok());
        let viewport = WindowState::from_prefs(&loaded).apply(ViewportBuilder::default());
        assert_eq!(viewport.inner_size, Some(vec2(1100.0, 700.0)));
        assert_eq!(viewport.position, Some(pos2(-1208.0, 150.0)));
    }

    #[test]
    fn maximized_and_minimized_windows_keep_the_normal_bounds() {
        let mut state = WindowState::default();
        state.update(&normal(), 1.0);
        state.update(
            &ViewportInfo { inner_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0))), maximized: Some(true), ..Default::default() },
            1.0,
        );
        state.update(&ViewportInfo { inner_rect: Some(Rect::ZERO), minimized: Some(true), maximized: Some(false), ..Default::default() }, 1.0);
        let mut prefs = json!({});
        state.store(&mut prefs);
        let viewport = WindowState::from_prefs(&prefs).apply(ViewportBuilder::default());
        assert_eq!(viewport.inner_size, Some(vec2(1100.0, 700.0)));
        assert_eq!(viewport.position, Some(pos2(-1208.0, 150.0)));
        assert_eq!(viewport.maximized, Some(true));
    }

    #[test]
    #[cfg(windows)]
    fn disconnected_monitor_releases_position() {
        let prefs = json!({"window": {"size": [950,650], "position": [90000,90000], "scale": 1.5}});
        let viewport = WindowState::from_prefs(&prefs).visible().apply(ViewportBuilder::default());
        assert_eq!(viewport.position, None);
        assert_eq!(viewport.inner_size, Some(vec2(950.0, 650.0)));
    }

    #[test]
    fn malformed_geometry_keeps_the_default_window() {
        let prefs = json!({"window": {"size": [-1, 0], "position": [1e99, 0], "maximized": "yes"}});
        let viewport = WindowState::from_prefs(&prefs).apply(ViewportBuilder::default().with_inner_size([1440.0, 900.0]));
        assert_eq!(viewport.inner_size, Some(vec2(1440.0, 900.0)));
        assert_eq!(viewport.position, None);
    }

    #[test]
    fn interface_scale_does_not_shrink_saved_native_bounds() {
        let mut info = normal();
        info.inner_rect = info.inner_rect.map(|r| Rect::from_min_max(r.min * 0.5, r.max * 0.5));
        info.outer_rect = info.outer_rect.map(|r| Rect::from_min_max(r.min * 0.5, r.max * 0.5));
        let mut state = WindowState::default();
        state.update(&info, 2.0);
        let mut prefs = json!({});
        state.store(&mut prefs);
        let viewport = WindowState::from_prefs(&prefs).apply(ViewportBuilder::default());
        assert_eq!(viewport.inner_size, Some(vec2(1100.0, 700.0)));
        assert_eq!(viewport.position, Some(pos2(-1208.0, 150.0)));
    }
    #[test]
    fn review5394_size_without_position() {
        let mut w = WindowState::default();
        w.update_geometry(&ViewportInfo::default(), 2.0, vec2(550.0, 350.0), None);
        assert_eq!(w.size, Some(vec2(1100.0, 700.0)));
        assert_eq!(w.position, None);
    }
    #[test]
    fn review5394_live_zoom_wins_over_stale_state() {
        let mut w = WindowState::default();
        w.update_geometry(&normal(), 1.0, Vec2::ZERO, None);
        let mut i = normal();
        i.inner_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1900.0, 1000.0)));
        w.update_geometry(&i, 1.0, Vec2::ZERO, Some(true));
        assert!(w.maximized);
        assert_eq!(w.size, Some(vec2(1100.0, 700.0)));
        i.maximized = Some(true);
        w.update_geometry(&i, 1.0, Vec2::ZERO, Some(false));
        assert!(!w.maximized);
        assert_eq!(w.size, Some(vec2(1900.0, 1000.0)));
    }
}
