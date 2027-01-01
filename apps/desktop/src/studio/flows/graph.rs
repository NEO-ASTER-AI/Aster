use aster_protocol::Node;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug)]
pub(super) struct Layout {
    positions: HashMap<String, Point>,
    pub zoom: f32,
    pub pan: Point,
    pub fit_requested: bool,
    pub page_start: Option<usize>,
    viewport: Option<(i32, usize, Vec<String>)>,
    pub dragging: Option<String>,
    last_pointer: Option<Point>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            positions: HashMap::new(),
            zoom: 1.,
            pan: Point { x: 0., y: 0. },
            fit_requested: true,
            page_start: None,
            viewport: None,
            dragging: None,
            last_pointer: None,
        }
    }
}

impl Layout {
    pub fn position(&mut self, node: &Node, page_index: usize, columns: usize) -> Point {
        *self
            .positions
            .entry(node.key.clone())
            .or_insert_with(|| Point {
                x: 95. + (page_index % columns) as f32 * 185.,
                y: 92. + (page_index / columns) as f32 * 135.,
            })
    }

    pub fn fit(&mut self, visible: &[&Node], width: f32, height: f32, columns: usize) {
        if visible.is_empty() || width <= 0. || height <= 0. {
            return;
        }
        let points: Vec<_> = visible
            .iter()
            .enumerate()
            .map(|(index, node)| self.position(node, index, columns))
            .collect();
        let min_x = points
            .iter()
            .map(|point| point.x)
            .fold(f32::INFINITY, f32::min);
        let max_x = points
            .iter()
            .map(|point| point.x)
            .fold(f32::NEG_INFINITY, f32::max);
        let min_y = points
            .iter()
            .map(|point| point.y)
            .fold(f32::INFINITY, f32::min);
        let max_y = points
            .iter()
            .map(|point| point.y)
            .fold(f32::NEG_INFINITY, f32::max);
        self.zoom = ((width - 32.) / (max_x - min_x + 170.))
            .min((height - 32.) / (max_y - min_y + 95.))
            .clamp(0.45, 1.6);
        self.pan = Point {
            x: width / 2. - (min_x + max_x) * self.zoom / 2.,
            y: height / 2. - (min_y + max_y) * self.zoom / 2.,
        };
        self.fit_requested = false;
    }

    pub fn screen(&mut self, node: &Node, page_index: usize, columns: usize) -> Point {
        let point = self.position(node, page_index, columns);
        Point {
            x: self.pan.x + point.x * self.zoom,
            y: self.pan.y + point.y * self.zoom,
        }
    }

    pub fn move_node(&mut self, key: &str, screen_delta: Point) {
        if let Some(point) = self.positions.get_mut(key) {
            point.x += screen_delta.x / self.zoom;
            point.y += screen_delta.y / self.zoom;
        }
    }

    pub fn zoom_by(&mut self, amount: f32) {
        self.zoom = (self.zoom + amount).clamp(0.45, 1.6);
        self.fit_requested = false;
    }

    pub fn shift(&mut self, delta: Point) {
        self.pan.x += delta.x;
        self.pan.y += delta.y;
    }

    pub fn begin_drag(&mut self, key: String, pointer: Point) {
        self.dragging = Some(key);
        self.last_pointer = Some(pointer);
    }

    pub fn set_pointer(&mut self, pointer: Point) -> Option<Point> {
        let delta = self.last_pointer.map(|previous| Point {
            x: pointer.x - previous.x,
            y: pointer.y - previous.y,
        });
        self.last_pointer = Some(pointer);
        delta
    }

    pub fn finish_drag(&mut self) {
        self.dragging = None;
        self.last_pointer = None;
    }

    pub fn update_viewport(&mut self, width: f32, columns: usize, visible: &[&Node]) {
        // CPUI reports the window width on the first layout pass and the measured
        // panel on subsequent passes. Fit again once that measurement settles.
        let keys: Vec<_> = visible.iter().map(|n| n.key.clone()).collect();
        if let Some((previous, count, old_keys)) = &self.viewport {
            if *count != columns || *old_keys != keys {
                self.positions.clear();
                self.finish_drag();
                self.fit_requested = true;
            } else if *previous != width.round() as i32 {
                self.fit_requested = true;
            }
        }
        self.viewport = Some((width.round() as i32, columns, keys));
    }

    pub fn use_page(&mut self, start: usize) {
        if self.page_start != Some(start) {
            self.page_start = Some(start);
            self.fit_requested = true;
        }
    }

    #[cfg(test)]
    pub fn set_position(&mut self, key: &str, position: Point) {
        self.positions.insert(key.into(), position);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{Node, Step};

    fn node(key: &str) -> Node {
        Node {
            key: key.into(),
            next: None,
            step: Step::Question {
                question: "What next?".into(),
            },
        }
    }

    #[test]
    fn measured_width_refits_without_resetting_a_manual_zoom_each_frame() {
        let nodes: Vec<_> = (0..5).map(|i| node(&format!("N{i}"))).collect();
        let visible: Vec<_> = nodes.iter().collect();
        let mut layout = Layout::default();
        for width in [1240., 865., 714.] {
            layout.update_viewport(width, 5, &visible);
            assert!(layout.fit_requested);
            layout.fit(&visible, width, 190., 5);
            let last = layout.screen(&nodes[4], 4, 5);
            assert!(last.x + layout.zoom * 72.5 <= width);
        }
        layout.zoom_by(0.1);
        layout.update_viewport(714., 5, &visible);
        assert!(!layout.fit_requested);
    }

    #[test]
    fn graph_layout_fits_moves_and_keeps_nodes_separate() {
        let first = node("N1");
        let second = node("N2");
        let mut layout = Layout::default();
        layout.set_position("N1", Point { x: 30., y: 40. });
        layout.set_position("N2", Point { x: 220., y: 40. });
        layout.fit(&[&first, &second], 520., 220., 2);
        assert!((0.45..=1.6).contains(&layout.zoom));
        let before = layout.screen(&first, 0, 2);
        layout.move_node("N1", Point { x: 16., y: -8. });
        let after = layout.screen(&first, 0, 2);
        assert!((after.x - before.x - 16.).abs() < 0.01);
        assert!((after.y - before.y + 8.).abs() < 0.01);
        assert!(layout.screen(&second, 1, 2).x > after.x);
    }
}
