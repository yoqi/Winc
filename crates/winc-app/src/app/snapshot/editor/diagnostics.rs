//! 行内诊断（`editor.inlineDiagnostics`）：行尾的说明和整行的浅色。
//!
//! 诊断以运行命令的诊断装入，不启动语言服务器：行内诊断只经文档的诊断查询读取，与来源无关。

use super::*;
use crate::app::hits::DiagnosticHit;
use winc_lsp::{Diagnostic, Position, Range, Severity};

/// 测试文件的内容：前两行各有诊断，第三行没有，光标停在末尾的空行上。
const TEXT: &str = "let x = 1;\nlet y = 2;\nlet z = 3;\n";

/// 第 `line` 行第 `from` 到 `to` 列、级别为 `severity` 的诊断。
fn item(line: usize, (from, to): (usize, usize), severity: Severity, message: &str) -> Diagnostic {
    let at = |character| Position { line, character };
    Diagnostic {
        range: Range {
            start: at(from),
            end: at(to),
        },
        severity: Some(severity),
        message: message.into(),
        source: Some("cargo".into()),
        code: None,
        tags: Default::default(),
    }
}

/// 开启行内诊断，打开测试文件并装入诊断：第 0 行一条提示、一条错误（起点在后），第 1 行一条跨到
/// 第 2 行的警告。
fn diagnosed(name: &str, dark: bool) -> (App, PathBuf) {
    let dir = sample_folder(name);
    let file = dir.join("diag.rs");
    std::fs::write(&file, TEXT).unwrap();
    let mut app = app_with(&file, dark);
    app.config.inline_diagnostics = Some(true);
    paint(&mut app);
    let mut items = vec![
        item(0, (0, 3), Severity::Hint, "a hint"),
        item(
            0,
            (4, 5),
            Severity::Error,
            "cannot find value `x`\nsecond line",
        ),
        item(1, (4, 5), Severity::Warning, "unused variable `y`"),
    ];
    items[2].range.end = Position {
        line: 2,
        character: 3,
    };
    let doc = app.editor.active_mut().unwrap();
    assert!(doc.set_run_diagnostics(1, items));
    doc.selection = winc_core::Selection::point(TEXT.chars().count());
    (app, dir)
}

/// 第 `line` 行行尾的 x 坐标（测试文件各行都是 10 个字符）。
fn line_end(app: &App) -> f32 {
    app.layout.text.x + app.text_pad() + 10.0 * app.metrics.cell
}

/// 写在行尾之后的诊断命中区域：行内诊断的说明。
fn messages(app: &App) -> Vec<DiagnosticHit> {
    let end = line_end(app);
    (app.hits.lsp_diagnostics.iter())
        .filter(|hit| !hit.gutter && hit.rect.x > end)
        .copied()
        .collect()
}

/// 第 `line` 行的竖直中线，取自该行下划线的命中区域。
fn middle(app: &App, line: usize) -> f32 {
    let hit = (app.hits.lsp_diagnostics.iter())
        .find(|hit| !hit.gutter && hit.line == line.min(1))
        .unwrap();
    hit.rect.y + hit.rect.h / 2.0 + (line - line.min(1)) as f32 * app.fonts.line_height
}

/// 当前帧的全部像素和每行的像素数。
fn pixels(app: &App) -> (Vec<u32>, usize) {
    let image = app.frame.renderer.as_ref().unwrap().snapshot().unwrap();
    (image.pixels.clone(), image.width as usize)
}

/// 返回帧 `image` 中逻辑坐标 `(x, y)` 处的像素。
fn at((pixels, width): &(Vec<u32>, usize), (x, y): (f32, f32)) -> u32 {
    pixels[(y * SCALE) as usize * width + (x * SCALE) as usize]
}

/// 打开时说明写在行尾之后（只写首行），整行铺上级别的浅色，跨行的诊断只标起始行。关闭时与原来
/// 的画面相同：行尾之后只有底色，没有说明的命中区域。浅色和深色主题都检查。
#[test]
fn inline_diagnostics_write_the_message_and_tint_the_line() {
    for dark in [true, false] {
        let theme = if dark { "dark" } else { "light" };
        let (mut app, dir) = diagnosed(&format!("inline-diagnostics-{theme}"), dark);
        shoot_if_asked(&mut app, &format!("inline-diagnostics-{theme}"));
        let on = pixels(&app);
        let shown = messages(&app);
        let (cell, end) = (app.metrics.cell, line_end(&app));
        assert_eq!(shown.len(), 2, "{theme}");
        assert_eq!((shown[0].line, shown[0].nth), (0, 1));
        assert_eq!((shown[1].line, shown[1].nth), (1, 0));
        assert!(shown.iter().all(|hit| hit.rect.x >= end + 2.0 * cell - 0.5));
        let rows = [0, 1, 2].map(|line| middle(&app, line));

        app.config.inline_diagnostics = Some(false);
        paint(&mut app);
        let off = pixels(&app);
        assert!(messages(&app).is_empty());

        // 说明的范围内画了文字，行尾与说明之间是浅色，没有诊断起点的一行不变。
        let rect = shown[0].rect;
        let inside = (0..rect.w as usize).filter(|&dx| {
            let point = (rect.x + dx as f32, rows[0]);
            at(&on, point) != at(&off, point)
        });
        assert!(inside.count() > 4, "{theme}");
        let gap = |row: f32| (end + cell, row);
        assert_ne!(at(&on, gap(rows[0])), at(&off, gap(rows[0])));
        assert_ne!(at(&on, gap(rows[1])), at(&off, gap(rows[1])));
        assert_ne!(at(&on, gap(rows[0])), at(&on, gap(rows[1])));
        assert_eq!(at(&on, gap(rows[2])), at(&off, gap(rows[2])));

        // 关闭时行尾之后与没有诊断的一行相同。
        let right = app.layout.text.right() - 40.0;
        let background = at(&off, (right, rows[2]));
        for row in &rows[..2] {
            let mut x = end + cell;
            while x < right {
                assert_eq!(at(&off, (x, *row)), background, "{theme} {x}");
                x += 1.0;
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
