/// View transform in physical pixels:
/// window = image * scale + offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub scale: f64,
    pub offset: (f64, f64),
    pub fit: bool,
}

impl View {
    pub fn fit_scale(win_w: f64, win_h: f64, img_w: f64, img_h: f64) -> f64 {
        (win_w / img_w).min(win_h / img_h)
    }

    /// Fit the image to the window, optionally capping the initial scale at
    /// 100% (`cap_at_100`) or enforcing a minimum of 100% (`floor_at_100`).
    pub fn fit_image_with_limits(
        win_w: f64,
        win_h: f64,
        img_w: f64,
        img_h: f64,
        cap_at_100: bool,
        floor_at_100: bool,
    ) -> Self {
        let mut scale = Self::fit_scale(win_w, win_h, img_w, img_h);
        if cap_at_100 && scale > 1.0 {
            scale = 1.0;
        }
        if floor_at_100 && scale < 1.0 {
            scale = 1.0;
        }
        Self {
            scale,
            offset: (
                (win_w - img_w * scale) / 2.0,
                (win_h - img_h * scale) / 2.0,
            ),
            fit: true,
        }
    }

    /// Place the image centered at a fixed scale (didn't auto-fit on resize).
    pub fn at_scale(win_w: f64, win_h: f64, img_w: f64, img_h: f64, scale: f64) -> Self {
        Self {
            scale,
            offset: (
                (win_w - img_w * scale) / 2.0,
                (win_h - img_h * scale) / 2.0,
            ),
            fit: false,
        }
    }

    /// Zoom by `factor` keeping the image point under window position `p` fixed.
    pub fn zoom_at(
        &mut self,
        p: (f64, f64),
        factor: f64,
        win_w: f64,
        win_h: f64,
        img_w: f64,
        img_h: f64,
    ) {
        let fit = Self::fit_scale(win_w, win_h, img_w, img_h);
        let min_scale = fit * 0.05;
        let max_scale = fit * 200.0;
        let new_scale = (self.scale * factor).clamp(min_scale, max_scale);
        let k = new_scale / self.scale;
        self.offset.0 = p.0 - (p.0 - self.offset.0) * k;
        self.offset.1 = p.1 - (p.1 - self.offset.1) * k;
        self.scale = new_scale;
        self.fit = false;
    }

    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.offset.0 += dx;
        self.offset.1 += dy;
        self.fit = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_centers_image() {
        let v = View::fit_image_with_limits(1000.0, 800.0, 400.0, 200.0, false, false);
        assert_eq!(v.scale, 2.5);
        assert_eq!(v.offset, (0.0, 150.0));
        assert!(v.fit);
    }

    #[test]
    fn fit_limits_cap_and_floor_at_100_percent() {
        // Small image in a large window would fit at 250%.
        let capped = View::fit_image_with_limits(1000.0, 800.0, 400.0, 200.0, true, false);
        assert_eq!(capped.scale, 1.0);
        assert_eq!(capped.offset, (300.0, 300.0));

        // Large image in a small window would fit at 50%.
        let floored = View::fit_image_with_limits(1000.0, 800.0, 2000.0, 1600.0, false, true);
        assert_eq!(floored.scale, 1.0);
        assert_eq!(floored.offset, (-500.0, -400.0));

        // Both limits together always produce 100%.
        let both = View::fit_image_with_limits(1000.0, 800.0, 400.0, 200.0, true, true);
        assert_eq!(both.scale, 1.0);
        assert_eq!(both.offset, (300.0, 300.0));
    }

    #[test]
    fn zoom_at_cursor_keeps_point_fixed() {
        let mut v = View::fit_image_with_limits(1000.0, 800.0, 400.0, 200.0, false, false);
        let p = (300.0, 250.0);
        // Image coord under cursor before zoom.
        let img_before = ((p.0 - v.offset.0) / v.scale, (p.1 - v.offset.1) / v.scale);
        v.zoom_at(p, 1.25, 1000.0, 800.0, 400.0, 200.0);
        let img_after = ((p.0 - v.offset.0) / v.scale, (p.1 - v.offset.1) / v.scale);
        assert!((img_before.0 - img_after.0).abs() < 1e-9);
        assert!((img_before.1 - img_after.1).abs() < 1e-9);
        assert!(!v.fit);
    }

    #[test]
    fn clamp_zoom() {
        let mut v = View::fit_image_with_limits(1000.0, 800.0, 400.0, 200.0, false, false);
        let fit = v.scale;
        v.zoom_at((0.0, 0.0), 1e9, 1000.0, 800.0, 400.0, 200.0);
        assert_eq!(v.scale, fit * 200.0);
        v.zoom_at((0.0, 0.0), 1e-9, 1000.0, 800.0, 400.0, 200.0);
        assert_eq!(v.scale, fit * 0.05);
    }

    #[test]
    fn at_scale_centers_image() {
        let v = View::at_scale(1000.0, 800.0, 400.0, 200.0, 0.5);
        assert_eq!(v.scale, 0.5);
        assert_eq!(v.offset, (400.0, 350.0));
        assert!(!v.fit);
    }

    #[test]
    fn pan_moves_offset() {
        let mut v = View::fit_image_with_limits(1000.0, 800.0, 400.0, 200.0, false, false);
        v.pan(10.0, -5.0);
        assert_eq!(v.offset, (10.0, 145.0));
        assert!(!v.fit);
    }
}
