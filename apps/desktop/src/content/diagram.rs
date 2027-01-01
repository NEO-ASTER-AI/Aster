//! Small, safe Mermaid flowchart subset. Unsupported source stays available as code.
use cpui::{Font, IconName as I, Rect, Sizing, Ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    LeftRight,
    RightLeft,
    TopDown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Node {
    id: String,
    label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Edge {
    from: usize,
    to: usize,
    label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Flowchart {
    direction: Direction,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

const MAX_NODES: usize = 16;
const MAX_EDGES: usize = 32;
const MAX_LABEL: usize = 120;

pub(super) fn parse(source: &str) -> Option<Flowchart> {
    if source.len() > 8192 || source.contains('\0') {
        return None;
    }
    let mut lines = source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let header = lines.find(|line| !line.starts_with("%%"))?;
    let direction = match header.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["flowchart", "LR"] | ["graph", "LR"] => Direction::LeftRight,
        ["flowchart", "RL"] | ["graph", "RL"] => Direction::RightLeft,
        ["flowchart", "TB" | "TD"] | ["graph", "TB" | "TD"] => Direction::TopDown,
        _ => return None,
    };

    let mut nodes: Vec<Node> = Vec::new();
    let mut edges = Vec::new();
    for line in lines {
        if line.starts_with("%%") {
            continue;
        }
        let mut rest = line;
        let mut previous = node(rest, &mut nodes)?;
        rest = rest[previous.1..].trim_start();
        let mut from = previous.0;
        while !rest.is_empty() {
            if rest.starts_with(';') || rest.starts_with('|') {
                return None;
            }
            let (consumed, label) = connector(rest)?;
            rest = rest[consumed..].trim_start();
            previous = node(rest, &mut nodes)?;
            rest = rest[previous.1..].trim_start();
            if edges.len() >= MAX_EDGES {
                return None;
            }
            edges.push(Edge {
                from,
                to: previous.0,
                label,
            });
            from = previous.0;
        }
    }
    if nodes.is_empty() {
        return None;
    }
    Some(Flowchart {
        direction,
        nodes,
        edges,
    })
}

fn node(input: &str, nodes: &mut Vec<Node>) -> Option<(usize, usize)> {
    let input = input.trim_start();
    let offset = input.len() - input.trim_start().len();
    let bytes = input.as_bytes();
    let first = *bytes.first()?;
    if !first.is_ascii_alphabetic() && first != b'_' {
        return None;
    }
    let mut end = 1;
    while bytes
        .get(end)
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'_' | b'-'))
    {
        end += 1;
    }
    let id = input[..end].to_owned();
    let mut after_id = end;
    while input
        .as_bytes()
        .get(after_id)
        .is_some_and(u8::is_ascii_whitespace)
    {
        after_id += 1;
    }
    let mut label = id.clone();
    let mut consumed = end;
    if let Some(open) = input.as_bytes().get(after_id).copied()
        && let Some(close) = match open {
            b'[' => Some(b']'),
            b'(' => Some(b')'),
            b'{' => Some(b'}'),
            _ => None,
        }
    {
        let start = after_id + 1;
        let mut quoted = false;
        let mut escaped = false;
        let mut finish = None;
        for (index, ch) in input[start..].char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' && quoted {
                escaped = true;
            } else if ch == '"' {
                quoted = !quoted;
            } else if !quoted && ch as u32 == close as u32 {
                finish = Some(start + index);
                break;
            }
        }
        let finish = finish?;
        let raw = input[start..finish].trim();
        let raw = raw
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or(raw);
        if raw.trim().is_empty() || raw.chars().count() > MAX_LABEL {
            return None;
        }
        label = raw.to_owned();
        consumed = finish + 1;
    }
    let index = if let Some(index) = nodes.iter().position(|node| node.id == id) {
        if label != id {
            nodes[index].label = label;
        }
        index
    } else {
        if nodes.len() >= MAX_NODES {
            return None;
        }
        nodes.push(Node { id, label });
        nodes.len() - 1
    };
    Some((index, offset + consumed))
}

fn connector(input: &str) -> Option<(usize, Option<String>)> {
    let input = input.trim_start();
    let offset = input.len() - input.trim_start().len();
    let (operator, mut consumed) =
        ["-.->", "==>", "-->", "---"]
            .into_iter()
            .find_map(|operator| {
                input
                    .starts_with(operator)
                    .then_some((operator, operator.len()))
            })?;
    let _ = operator;
    let mut label = None;
    if input.as_bytes().get(consumed) == Some(&b'|') {
        let start = consumed + 1;
        let finish = input[start..].find('|')? + start;
        let text = input[start..finish].trim();
        if text.is_empty() || text.chars().count() > MAX_LABEL {
            return None;
        }
        label = Some(text.to_owned());
        consumed = finish + 1;
    }
    Some((offset + consumed, label))
}

impl Flowchart {
    pub(super) fn show(&self, ui: &mut Ui<'_>) {
        let direction = self.direction;
        let nodes = self.nodes.clone();
        let edges = self.edges.clone();
        let vertical = direction == Direction::TopDown;
        let height = if vertical {
            18. + nodes.len() as f32 * 68.
        } else {
            let width = ui.available_width().max(320.);
            let columns = ((width - 24.) / 156.).floor().max(1.) as usize;
            18. + nodes.len().div_ceil(columns) as f32 * 76.
        };
        let theme = ui.theme();
        ui.canvas(Sizing::FILL, height)
            .aria_label("Mermaid 流程图")
            .paint(|p| {
                let (width, _) = p.size();
                let columns = if vertical {
                    1
                } else {
                    ((width - 24.) / 156.).floor().max(1.) as usize
                };
                let mut points = vec![(0., 0.); nodes.len()];
                let node_w = if vertical {
                    (width - 36.).clamp(150., 260.)
                } else {
                    ((width - 24. - (columns - 1) as f32 * 18.) / columns as f32).clamp(88., 180.)
                };
                let node_h = 46.;
                for (index, _) in nodes.iter().enumerate() {
                    let row = if vertical { index } else { index / columns };
                    let column = if vertical { 0 } else { index % columns };
                    let column = if direction == Direction::RightLeft {
                        columns - 1 - column
                    } else {
                        column
                    };
                    let center = if vertical {
                        (width * 0.5, 32. + row as f32 * 68.)
                    } else {
                        let active_in_row = (nodes.len() - row * columns).min(columns);
                        let row_w = active_in_row as f32 * node_w
                            + active_in_row.saturating_sub(1) as f32 * 18.;
                        let left = (width - row_w) * 0.5;
                        (
                            left + column as f32 * (node_w + 18.) + node_w * 0.5,
                            34. + row as f32 * 76.,
                        )
                    };
                    points[index] = center;
                }
                for edge in &edges {
                    let from = points[edge.from];
                    let to = points[edge.to];
                    let dx = to.0 - from.0;
                    let dy = to.1 - from.1;
                    let horizontal = dx.abs() / node_w >= dy.abs() / node_h;
                    let (sx, sy, ex, ey) = if horizontal {
                        (
                            from.0 + dx.signum() * node_w * 0.5,
                            from.1,
                            to.0 - dx.signum() * node_w * 0.5,
                            to.1,
                        )
                    } else {
                        (
                            from.0,
                            from.1 + dy.signum() * node_h * 0.5,
                            to.0,
                            to.1 - dy.signum() * node_h * 0.5,
                        )
                    };
                    let color = theme.border_strong;
                    p.line((sx, sy), (ex, ey), 1.5, color);
                    let icon = if !horizontal {
                        if ey >= sy {
                            I::ChevronDown
                        } else {
                            I::ChevronUp
                        }
                    } else if ex >= sx {
                        I::ChevronRight
                    } else {
                        I::ChevronLeft
                    };
                    p.icon(icon, Rect::new(ex - 7., ey - 7., 14., 14.), theme.accent);
                    if let Some(label) = &edge.label {
                        let font = Font::ui(10.).bold();
                        let label_width = p.measure(font, label);
                        p.text(
                            font,
                            (
                                (from.0 + to.0 - label_width) * 0.5,
                                (from.1 + to.1) * 0.5 - 10.,
                            ),
                            label,
                            theme.muted_foreground,
                        );
                    }
                }
                for (index, node) in nodes.iter().enumerate() {
                    let center = points[index];
                    let rect = Rect::new(
                        center.0 - node_w * 0.5,
                        center.1 - node_h * 0.5,
                        node_w,
                        node_h,
                    );
                    p.rounded(
                        Rect::new(rect.x, rect.y, rect.w, rect.h),
                        9.,
                        theme.border_strong,
                    );
                    p.rounded(
                        Rect::new(rect.x + 1., rect.y + 1., rect.w - 2., rect.h - 2.),
                        8.,
                        theme.surface,
                    );
                    let font = Font::ui(13.).bold();
                    let mut label = String::new();
                    let mut truncated = false;
                    for character in node.label.chars() {
                        let mut candidate = label.clone();
                        candidate.push(character);
                        if p.measure(font, &candidate) > node_w - 20. {
                            truncated = true;
                            break;
                        }
                        label.push(character);
                    }
                    if truncated {
                        while !label.is_empty()
                            && p.measure(font, &format!("{label}…")) > node_w - 20.
                        {
                            label.pop();
                        }
                        label.push('…');
                    }
                    let label_width = p.measure(font, &label);
                    p.text(
                        font,
                        (center.0 - label_width * 0.5, center.1 - 4.),
                        &label,
                        theme.foreground,
                    );
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lr_chain_shapes_labels_and_comments() {
        let chart =
            parse("flowchart LR\n%% simple flow\nA[Start] -->|yes| B(Review) --> C{Done?} --> D")
                .unwrap();
        assert_eq!(chart.direction, Direction::LeftRight);
        assert_eq!(
            chart
                .nodes
                .iter()
                .map(|node| node.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Start", "Review", "Done?", "D"]
        );
        assert_eq!(chart.edges.len(), 3);
        assert_eq!(chart.edges[0].label.as_deref(), Some("yes"));
    }

    #[test]
    fn accepts_graph_td_and_mermaid_common_arrow_styles() {
        let chart = parse("graph TD\nA -.-> B\nB ==> C\nC --- D").unwrap();
        assert_eq!(chart.direction, Direction::TopDown);
        assert_eq!(chart.edges.len(), 3);
        assert_eq!(
            parse("flowchart RL\nA --> B").unwrap().direction,
            Direction::RightLeft
        );
        assert_eq!(
            parse("flowchart TB\nA --> B").unwrap().direction,
            Direction::TopDown
        );
    }

    #[test]
    fn rejects_unsupported_or_unsafe_syntax_for_source_fallback() {
        assert!(parse("sequenceDiagram\nA->>B: hello").is_none());
        assert!(parse("flowchart LR\nA --> B\nclassDef x fill:red").is_none());
        let inert_text = parse("flowchart LR\nA[<script>alert(1)</script>] --> B").unwrap();
        assert_eq!(inert_text.nodes[0].label, "<script>alert(1)</script>");
        assert!(parse(&format!("flowchart LR\n{}", "A --> B\n".repeat(40))).is_none());
    }
}
