//! Size and position of the window between runs. Everything is kept in
//! physical pixels, which stay exact on monitors with different scales.
use super::Desktop;
use eframe::egui::{ViewportCommand, ViewportInfo};
use light_qwen_cloud::storage::atomic_write;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub const SIZE: [f32; 2] = [1160., 788.];
pub const MIN_SIZE: [f32; 2] = [760., 560.];
/// Windows counts invisible resize borders as part of the window.
const BORDER: f32 = 8.;
const TITLE: f32 = 32.;
const PAUSE: Duration = Duration::from_secs(2);

/// The window with its frame, as it is when not maximized.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Saved {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    scale: f32,
    maximized: bool,
}

/// The part of a monitor that the taskbar leaves free.
#[derive(Clone, Copy, Debug)]
struct Area {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    scale: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

impl Bounds {
    /// Width and height shared with a work area.
    fn shared(&self, a: &Area) -> (i32, i32) {
        let w = (self.left + self.width).min(a.right) - self.left.max(a.left);
        let h = (self.top + self.height).min(a.bottom) - self.top.max(a.top);
        (w.max(0), h.max(0))
    }
}

fn px(points: f32, scale: f32) -> i32 {
    (points * scale).round() as i32
}

/// Centre a new window in the work area, never larger than it.
fn first(home: &Area, frame: (i32, i32)) -> Bounds {
    let (w, h) = (home.right - home.left, home.bottom - home.top);
    let width = (px(SIZE[0], home.scale) + frame.0).min(w);
    let height = (px(SIZE[1], home.scale) + frame.1).min(h);
    Bounds {
        left: home.left + (w - width) / 2,
        top: home.top + (h - height) / 2,
        width,
        height,
    }
}

/// Put a remembered window back if its title bar can still be reached.
fn again(saved: &Saved, areas: &[Area]) -> Option<Bounds> {
    let mut b = Bounds {
        left: saved.left,
        top: saved.top,
        width: saved.width,
        height: saved.height,
    };
    if b.width <= 0 || b.height <= 0 || !(0.5..=8.).contains(&saved.scale) {
        return None;
    }
    let title = Bounds {
        height: px(TITLE, saved.scale),
        ..b
    };
    let visible = |a: &&Area| {
        let (w, h) = title.shared(a);
        w >= px(140., saved.scale).min(b.width / 2) && h >= title.height / 2
    };
    let area = areas
        .iter()
        .filter(visible)
        .max_by_key(|a| title.shared(a).0)?;
    // A window that spans two monitors is fully visible and stays as it is.
    let total: i64 = areas
        .iter()
        .map(|a| b.shared(a))
        .map(|(w, h)| i64::from(w) * i64::from(h))
        .sum();
    if total * 100 >= i64::from(b.width) * i64::from(b.height) * 97 && area.scale == saved.scale {
        return Some(b);
    }
    let ratio = area.scale / saved.scale;
    let slack = px(BORDER, area.scale);
    let (left, right) = (area.left - slack, area.right + slack);
    let bottom = area.bottom + slack;
    b.width = px(b.width as f32, ratio).min(right - left);
    b.height = px(b.height as f32, ratio).min(bottom - area.top);
    b.left = b.left.clamp(left, right - b.width);
    b.top = b.top.clamp(area.top, bottom - b.height);
    Some(b)
}

#[cfg(windows)]
fn work_area(monitor: Area) -> Area {
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint},
    };
    let center = POINT {
        x: (monitor.left + monitor.right) / 2,
        y: (monitor.top + monitor.bottom) / 2,
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: both calls only read a monitor, and `info` has the size it states.
    let found = unsafe {
        let handle = MonitorFromPoint(center, MONITOR_DEFAULTTONULL);
        !handle.is_null() && GetMonitorInfoW(handle, &mut info) != 0
    };
    let work = info.rcWork;
    if !found || work.right <= work.left || work.bottom <= work.top {
        return monitor;
    }
    Area {
        left: work.left,
        top: work.top,
        right: work.right,
        bottom: work.bottom,
        ..monitor
    }
}
#[cfg(not(windows))]
fn work_area(monitor: Area) -> Area {
    monitor
}

#[derive(Default)]
pub(super) struct Memory {
    file: Option<PathBuf>,
    stored: Option<Saved>,
    seen: Option<Saved>,
    changed: Option<Instant>,
}

impl Memory {
    pub fn load(root: &Path) -> Self {
        let file = root.join("window.json");
        let stored = std::fs::metadata(&file)
            .ok()
            .filter(|m| m.is_file() && m.len() < 4096)
            .and_then(|_| std::fs::read(&file).ok())
            .and_then(|data| serde_json::from_slice(&data).ok());
        Self {
            file: Some(file),
            stored,
            seen: stored,
            changed: None,
        }
    }
    pub fn watch(&mut self, info: &ViewportInfo, zoom: f32) {
        if info.minimized == Some(true) || info.fullscreen == Some(true) {
            return;
        }
        let current = if info.maximized == Some(true) {
            self.seen.map(|s| Saved {
                maximized: true,
                ..s
            })
        } else {
            info.outer_rect
                .zip(info.native_pixels_per_point)
                .map(|(r, scale)| {
                    let p = |v: f32| px(v, scale * zoom);
                    Saved {
                        left: p(r.left()),
                        top: p(r.top()),
                        width: p(r.width()),
                        height: p(r.height()),
                        scale,
                        maximized: false,
                    }
                })
        };
        if current.is_some() && current != self.seen {
            self.seen = current;
            self.changed = Some(Instant::now());
        }
    }
    pub fn due(&self) -> Option<Duration> {
        self.changed.map(|at| PAUSE.saturating_sub(at.elapsed()))
    }
    /// Losing the window position is not worth a message.
    pub fn save(&mut self) {
        self.changed = None;
        if let (Some(file), Some(seen)) = (&self.file, self.seen)
            && self.stored != self.seen
            && let Ok(data) = serde_json::to_vec(&seen)
            && atomic_write(file, &data).is_ok()
        {
            self.stored = self.seen;
        }
    }
}

impl Desktop {
    /// Runs after the window exists and before it is shown for the first time.
    pub fn restore_window(&mut self, cc: &eframe::CreationContext<'_>) {
        let saved = self.window.stored;
        // Other systems do not report the free area, eframe centres there.
        if saved.is_none() && !cfg!(windows) {
            return;
        }
        let Some(window) = cc.winit_window() else {
            return;
        };
        let Ok(mut at) = window.outer_position() else {
            return;
        };
        let mut areas = Vec::new();
        for m in window
            .primary_monitor()
            .into_iter()
            .chain(window.available_monitors())
        {
            let (p, s) = (m.position(), m.size());
            areas.push(work_area(Area {
                left: p.x,
                top: p.y,
                right: p.x + s.width as i32,
                bottom: p.y + s.height as i32,
                scale: m.scale_factor() as f32,
            }));
        }
        let frame = || {
            let (outer, inner) = (window.outer_size(), window.inner_size());
            (
                outer.width.saturating_sub(inner.width) as i32,
                outer.height.saturating_sub(inner.height) as i32,
            )
        };
        // The primary monitor is listed twice, which would count it double.
        let all = if window.primary_monitor().is_some() {
            areas.get(1..).unwrap_or_default()
        } else {
            &areas[..]
        };
        let Some(bounds) = saved
            .and_then(|s| again(&s, all))
            .or_else(|| cfg!(windows).then(|| areas.first().map(|a| first(a, frame())))?)
        else {
            return;
        };
        (at.x, at.y) = (bounds.left, bounds.top);
        window.set_outer_position(at);
        // The monitor decides the scale and with it the frame, so size comes second.
        let (fw, fh) = frame();
        let mut size = window.inner_size();
        size.width = (bounds.width - fw).max(1) as u32;
        size.height = (bounds.height - fh).max(1) as u32;
        let mut least = size;
        let scale = window.scale_factor() as f32;
        least.width = least.width.min(px(MIN_SIZE[0], scale) as u32);
        least.height = least.height.min(px(MIN_SIZE[1], scale) as u32);
        if (least.width, least.height)
            != (px(MIN_SIZE[0], scale) as u32, px(MIN_SIZE[1], scale) as u32)
        {
            window.set_min_inner_size(Some(least));
        }
        let _ = window.request_inner_size(size);
        window.set_outer_position(at);
        if saved.is_some_and(|s| s.maximized) {
            cc.egui_ctx
                .send_viewport_cmd(ViewportCommand::Maximized(true));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Rect, pos2, vec2};

    const FRAME: (i32, i32) = (16, 39);
    fn area(left: i32, top: i32, w: i32, h: i32, scale: f32) -> Area {
        Area {
            left,
            top,
            right: left + w,
            bottom: top + h,
            scale,
        }
    }
    fn saved(left: i32, top: i32, width: i32, height: i32) -> Saved {
        Saved {
            left,
            top,
            width,
            height,
            scale: 1.,
            maximized: false,
        }
    }

    #[test]
    fn a_new_window_stays_above_the_taskbar() {
        // 1080p at 150 %, 125 % and 100 %, then a small 125 % laptop.
        for (a, scale) in [
            (area(0, 0, 1920, 1008, 1.5), 1.5),
            (area(0, 0, 1920, 1020, 1.25), 1.25),
            (area(0, 0, 1920, 1032, 1.), 1.),
            (area(0, 0, 1366, 708, 1.25), 1.25),
            (area(64, 0, 1856, 1080, 1.), 1.),
        ] {
            let frame = (px(16., scale), px(39., scale));
            let b = first(&a, frame);
            assert!(b.left >= a.left && b.left + b.width <= a.right, "{b:?}");
            assert!(b.top >= a.top && b.top + b.height <= a.bottom, "{b:?}");
        }
        let b = first(&area(0, 0, 2560, 1392, 1.), FRAME);
        assert_eq!((b.width, b.height), (1176, 827));
        assert_eq!((b.left, b.top), (692, 282));
    }

    #[test]
    fn a_remembered_window_returns_only_where_it_can_be_reached() {
        let left = area(0, 0, 1920, 1032, 1.);
        let right = area(1920, 0, 2560, 1392, 1.);
        let s = saved(2100, 80, 1200, 900);
        let same = Bounds {
            left: 2100,
            top: 80,
            width: 1200,
            height: 900,
        };
        assert_eq!(again(&s, &[left, right]), Some(same));
        // The second monitor is gone.
        assert_eq!(again(&s, &[left]), None);
        // Across both monitors, or snapped with its invisible borders.
        let span = saved(1500, 40, 1000, 800);
        assert_eq!(again(&span, &[left, right]).unwrap().left, 1500);
        let snapped = saved(-7, 0, 974, 1039);
        assert_eq!(again(&snapped, &[left]).unwrap().left, -7);
        // A smaller screen cuts the window down and pulls it back in.
        let b = again(&saved(900, 200, 1200, 900), &[area(0, 0, 1280, 680, 1.)]).unwrap();
        assert!(b.top == 0 && b.height <= 688 && b.left + b.width <= 1288);
        // The title bar above the screen cannot be dragged.
        assert_eq!(again(&saved(100, -400, 900, 700), &[left]), None);
        // The same monitor with a different scale keeps the size in points.
        let b = again(&saved(0, 0, 800, 600), &[area(0, 0, 2560, 1400, 1.5)]).unwrap();
        assert_eq!((b.width, b.height), (1200, 900));
        assert_eq!(again(&saved(0, 0, 0, 600), &[left]), None);
    }

    #[test]
    fn maximizing_remembers_the_normal_size() {
        let temp = tempfile::tempdir().unwrap();
        let mut m = Memory::load(temp.path());
        assert!(m.stored.is_none());
        let mut info = ViewportInfo {
            outer_rect: Some(Rect::from_min_size(pos2(80., 40.), vec2(800., 600.))),
            native_pixels_per_point: Some(1.5),
            ..Default::default()
        };
        m.watch(&info, 1.);
        assert!(m.due().is_some());
        info.maximized = Some(true);
        info.outer_rect = Some(Rect::from_min_size(pos2(0., 0.), vec2(1280., 680.)));
        m.watch(&info, 1.);
        info.minimized = Some(true);
        info.outer_rect = None;
        m.watch(&info, 1.);
        m.save();
        assert!(m.due().is_none());
        let back = Memory::load(temp.path()).stored.unwrap();
        assert!(back.maximized);
        assert_eq!((back.left, back.top), (120, 60));
        assert_eq!((back.width, back.height), (1200, 900));
        std::fs::write(temp.path().join("window.json"), "[]").unwrap();
        assert!(Memory::load(temp.path()).stored.is_none());
    }
}
