use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriftKind {
    RawSpacing,
    RawColor,
    DuplicatedWidget,
}

impl DriftKind {
    pub fn word(self) -> &'static str {
        match self {
            DriftKind::RawSpacing => "raw-spacing",
            DriftKind::RawColor => "raw-color",
            DriftKind::DuplicatedWidget => "duplicated-widget",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriftHit {
    pub kind: DriftKind,
    pub file: String,
    pub line: u64,
    pub detail: String,
    pub lane: &'static str,
}

pub fn lane_for(path: &str) -> &'static str {
    if path.starts_with("dev/") {
        "tools"
    } else {
        "app"
    }
}

fn should_skip(path: &str) -> bool {
    if !Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("rs"))
    {
        return true;
    }
    if path.contains("/tests/") || path.ends_with("/tests.rs") {
        return true;
    }
    if path.starts_with("crates/ui/") || path.ends_with("/theme.rs") || path == "theme.rs" {
        return true;
    }
    false
}

fn has_raw_spacing(line: &str) -> bool {
    if line.contains("theme::") {
        return false;
    }
    for call in [
        "Margin::same(",
        "Margin::symmetric(",
        "add_space(",
        "item_spacing = egui::vec2(",
        "item_spacing = vec2(",
        "inner_margin(",
    ] {
        if let Some(pos) = line.find(call) {
            let arg = line[pos + call.len()..].trim_start();
            if arg.starts_with(|c: char| c.is_ascii_digit()) {
                let num: String = arg
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '.')
                    .collect();
                if !matches!(num.as_str(), "0" | "0.0") {
                    return true;
                }
            }
        }
    }
    false
}

fn has_raw_color(line: &str) -> bool {
    if line.contains("theme::") {
        return false;
    }
    line.contains("Color32::from_rgb(")
        || line.contains("Color32::from_rgba_unmultiplied(")
        || line.contains("Color32::from_rgba_premultiplied(")
        || line.contains("Color32::from_gray(")
        || line.contains("Color32::from_hex(")
}

fn has_duplicated_widget(line: &str) -> bool {
    line.contains("painter().rect_filled(")
        || line.contains("painter.rect_filled(")
        || line.contains("painter().rect_stroke(")
        || line.contains("painter.rect_stroke(")
        || line.contains("painter().circle_filled(")
        || line.contains("painter.circle_filled(")
}

pub fn scan_file(path: &str, content: &str) -> Vec<DriftHit> {
    if should_skip(path) {
        return vec![];
    }
    let lane = lane_for(path);
    let mut hits = Vec::new();
    for (idx, raw) in content.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let line_no = (idx as u64) + 1;
        if has_raw_spacing(line) {
            hits.push(DriftHit {
                kind: DriftKind::RawSpacing,
                file: path.to_string(),
                line: line_no,
                detail: "raw spacing/padding/margin literal bypassing theme:: tokens".to_string(),
                lane,
            });
        }
        if has_raw_color(line) {
            hits.push(DriftHit {
                kind: DriftKind::RawColor,
                file: path.to_string(),
                line: line_no,
                detail: "hardcoded non-token Color32 literal outside theme.rs".to_string(),
                lane,
            });
        }
        if has_duplicated_widget(line) {
            hits.push(DriftHit {
                kind: DriftKind::DuplicatedWidget,
                file: path.to_string(),
                line: line_no,
                detail: "custom widget painting in pane code; unify in shared crates/ui/"
                    .to_string(),
                lane,
            });
        }
    }
    hits
}

pub fn scan_roots(app_repo: &Path, dev_repo: &Path) -> Vec<DriftHit> {
    let mut hits = Vec::new();
    let targets = [
        (app_repo, "crates/window/src"),
        (dev_repo, "dev/board-window/src"),
        (dev_repo, "dev/board-window/crates/ui/src"),
    ];
    for (root, rel) in targets {
        walk_and_scan(&root.join(rel), root, &mut hits);
    }
    hits.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.line.cmp(&b.line)));
    hits
}

fn walk_and_scan(dir: &Path, root: &Path, out: &mut Vec<DriftHit>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = entry.file_name();
            if name != "tests" && name != "target" {
                walk_and_scan(&path, root, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if let Ok(content) = fs::read_to_string(&path) {
                out.extend(scan_file(&rel_str, &content));
            }
        }
    }
}
