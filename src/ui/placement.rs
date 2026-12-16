//! Use display-relative logical pixels. A monitor can disappear or change
//! resolution while the app is closed. Keep the whole title bar reachable.
use super::*;
use gpui::{DisplayId, Pixels, Size};

pub(super) fn minimum() -> Size<Pixels> {
    size(px(760.), px(510.))
}

fn fit(bounds: Bounds<Pixels>, visible: Bounds<Pixels>, cascade: bool) -> Bounds<Pixels> {
    let size = bounds.size.max(&minimum()).min(&visible.size);
    let upper = point(
        visible.origin.x + visible.size.width - size.width,
        visible.origin.y + visible.size.height - size.height,
    );
    let mut origin = bounds.origin.clamp(&visible.origin, &upper);
    if cascade {
        let next = |at: Pixels, min: Pixels, max: Pixels| {
            let shifted = at + px(25.);
            if shifted > max { min } else { shifted }
        };
        origin = point(
            next(origin.x, visible.origin.x, upper.x),
            next(origin.y, visible.origin.y, upper.y),
        );
    }
    Bounds::new(origin, size)
}

pub(super) fn restore(
    saved: Option<&Placement>,
    additional: bool,
    cx: &App,
) -> (WindowBounds, Option<DisplayId>) {
    let preferred = saved.and_then(|p| p.display.as_deref()).and_then(|key| {
        cx.displays()
            .into_iter()
            .find(|d| d.uuid().is_ok_and(|id| id.to_string() == key))
    });
    let same = preferred.is_some() || saved.is_some_and(|p| p.display.is_none());
    let display = preferred.or_else(|| cx.primary_display());
    let id = display.as_ref().map(|d| d.id());
    let size = saved.map_or(size(px(1340.), px(846.)), |p| {
        size(px(p.width), px(p.height))
    });
    let mut bounds = Bounds::centered(id, size, cx);
    if let Some(display) = display {
        if same && let Some(saved) = saved {
            bounds.origin = point(px(saved.x), px(saved.y));
        }
        bounds = fit(bounds, display.visible_bounds(), additional);
    }
    let initial = if !additional && saved.is_some_and(|p| p.maximized) {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    (initial, id)
}

impl Desktop {
    pub(super) fn observe_placement(&mut self, w: &mut Window, cx: &mut Cx) {
        if !w.is_window_active() {
            return;
        }
        let state = w.inner_window_bounds();
        if matches!(state, WindowBounds::Fullscreen(_)) {
            return;
        }
        let bounds = state.get_bounds();
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return;
        }
        let saved = Placement {
            display: w
                .display(cx)
                .and_then(|d| d.uuid().ok())
                .map(|id| id.to_string()),
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
            maximized: matches!(state, WindowBounds::Maximized(_)),
        };
        if self.services.prefs.borrow().placement.as_ref() != Some(&saved) {
            self.services.prefs.borrow_mut().placement = Some(saved);
            self.persist(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn window_survives_monitor_removal_small_screens_and_cascading() {
        let space = Bounds::new(point(px(0.), px(32.)), size(px(1280.), px(745.)));
        let far = Bounds::new(point(px(-1200.), px(840.)), size(px(1860.), px(1050.)));
        assert_eq!(fit(far, space, false), space);
        let small = Bounds::new(point(px(440.), px(237.)), size(px(840.), px(540.)));
        assert_eq!(fit(small, space, true).origin, space.origin);
        let tiny = Bounds::new(space.origin, size(px(30.), px(25.)));
        assert_eq!(fit(tiny, space, false).size, minimum());
        assert_eq!(fit(small, tiny, false), tiny);
        assert_eq!(fit(tiny, space, true).origin, point(px(25.), px(57.)));
    }
}
