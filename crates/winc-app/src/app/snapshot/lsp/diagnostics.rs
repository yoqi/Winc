//! 诊断的显示：概览标尺上的标记、未使用与弃用的文字样式，以及合并悬停说明和快速修复的
//! 诊断卡片。

use super::interactive::{idle, ready};
use super::*;
use crate::app::input::context_menu::MenuTarget;

/// 统计 `rect` 中颜色接近 `color` 的像素数。
pub(super) fn count(app: &App, rect: Rect, color: Color) -> usize {
    let image = app.frame.renderer.as_ref().unwrap().snapshot().unwrap();
    let rows = (rect.y * SCALE) as usize..(rect.bottom() * SCALE) as usize;
    let columns = (rect.x * SCALE) as usize..(rect.right() * SCALE) as usize;
    let row = |y: usize| &image.pixels[y * image.width as usize..][columns.clone()];
    rows.flat_map(row).filter(|&&px| near(px, color)).count()
}

/// 将指针移到第一条诊断的下划线上，等到说明和卡片位置上的代码操作到达，并绘制卡片。
pub(super) fn hover_card(app: &mut App) {
    wait_for(app, |app| {
        app.editor.active().unwrap().lsp_diagnostics(0..2).count() == 2
    });
    // 光标不在诊断处：卡片自行查询代码操作。
    app.jump_to(1, 0, 0);
    paint(app);
    let hit = *app
        .hits
        .lsp_diagnostics
        .iter()
        .find(|hit| !hit.gutter)
        .unwrap();
    app.pointer.cursor_inside = true;
    app.on_mouse_move(hit.rect.x + 2.0, hit.rect.y + hit.rect.h / 2.0);
    let Hover::LspDiagnostic(index) = app.pointer.hover else {
        panic!("{:?}", app.pointer.hover);
    };
    idle(app);
    wait_for(app, |app| {
        app.lsp_pointer_hover().is_some()
            && app
                .lsp_pointer_card(index)
                .is_some_and(|card| app.lsp_quick_fix_ready(&card))
    });
    app.overlays.tooltip.since = Some(Instant::now() - Duration::from_secs(1));
    paint(app);
}

/// 指针所指的诊断与名字的说明合并为一张卡片：诊断在上，「快速修复」在末尾；点「快速修复」
/// 时光标移到诊断处，按类别分组的代码操作菜单直接打开。
#[test]
fn diagnostic_card_merges_hover_and_opens_quick_fixes() {
    let (mut app, dir, _) = ready("lsp-card");
    hover_card(&mut app);
    let Hover::LspDiagnostic(index) = app.pointer.hover else {
        panic!("{:?}", app.pointer.hover);
    };
    let card = app.lsp_pointer_card(index).unwrap().clone();
    assert_eq!(card.entries[0].detail.as_deref(), Some("fake(E0001)"));
    let hit = app.hits.lsp_diagnostic_card.unwrap();
    assert_eq!(app.hits.lsp_card, Some(hit.zone));
    let fix = hit.fix.unwrap();
    assert!(!app.lsp_tip_layout().borrow().rows.is_empty());

    // 级别圆点在第一行，说明的代码在其下，「快速修复」在最后。
    let p = &*app.palette;
    let top = Rect::new(hit.card.x, hit.card.y, hit.card.w, 28.0);
    assert!(count(&app, top, p.error) > 0);
    let middle = Rect::new(hit.card.x, top.bottom(), hit.card.w, fix.y - top.bottom());
    let keyword = p.token(winc_syntax::TokenKind::Keyword);
    assert!(count(&app, middle, keyword) > 0);
    assert!(count(&app, fix, p.accent) > 0);

    // 指针经过小三角所在的一行移到卡片上时，卡片保持显示。
    let line_h = app.fonts.line_height;
    app.on_mouse_move(hit.zone.x + 4.0, hit.zone.y + line_h / 2.0);
    assert_eq!(app.pointer.hover, Hover::LspDiagnostic(index));
    app.on_mouse_move(fix.x + fix.w / 2.0, fix.y + fix.h / 2.0);
    assert_eq!(app.pointer.hover, Hover::LspDiagnostic(index));
    app.on_mouse_down(MouseButton::Left);
    let menu = app.overlays.context_menu.as_ref().unwrap();
    assert!(matches!(menu.target, MenuTarget::LspActions));
    assert_eq!(
        app.editor.active().unwrap().selection.range(),
        card.at..card.at
    );
    use MenuCommand::{LspActionGroup as Group, LspApplyAction as Apply};
    assert_eq!(
        menu_commands(&app),
        [
            (Group(0), false),
            (Apply(0), true),
            (Group(1), false),
            (Apply(1), false),
            (Group(2), false),
            (Apply(2), true),
        ]
    );
    assert_eq!(
        app.lsp_action_label(0).title,
        "Replace name with a preferred form"
    );
    let disabled = app.lsp_action_label(1);
    assert_eq!(
        disabled.subtitle.as_deref(),
        Some("Select a complete expression")
    );
    assert_eq!(app.lsp_action_group_label(0).title, t!("lsp-quick-fix"));
    finish_server_fixture(app, dir);
}

/// 返回服务器收到的拉取诊断请求的原文，按收到的顺序排列。
fn pulls(trace: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(trace).unwrap_or_default();
    let lines = text
        .lines()
        .filter(|line| line.contains(r#""textDocument/diagnostic""#));
    lines.map(str::to_owned).collect()
}

/// 推进防抖计时，等到拉取请求都已应答并处理。
fn settle(app: &mut App) {
    idle(app);
    wait_for(app, |app| !app.lsp_pulls_waiting());
}

/// 返回当前文档的诊断范围和说明。
fn pulled(app: &App) -> Vec<(std::ops::Range<usize>, String)> {
    let doc = app.editor.active().unwrap();
    let items = doc.lsp_diagnostics(0..usize::MAX);
    items
        .map(|(range, item)| (range, item.message.clone()))
        .collect()
}

/// 声明拉取诊断的服务器（见 `SERVER` 的 `pull`）在文档打开后收到请求，完整结果成为文档的诊断。
/// 编辑后的请求带上前次结果的标识，服务器答复未变时诊断保留。服务器要求刷新诊断时客户端答复
/// 空结果并重新请求，新的完整结果替换原来的诊断。
#[test]
fn pulled_diagnostics_survive_an_unchanged_report_and_follow_a_refresh() {
    let (mut app, dir, key, trace) = server_app("lsp-pull", false);
    let uri = key.args[0].to_string_lossy();
    let program = key.program.display();
    let command = format!("\"{program}\" \"{uri}\" \"{}\" pull", trace.display());
    app.config.lsp_commands.insert("rust".into(), vec![command]);
    app.config.lsp_auto_start = Some(true);
    app.forget_lsp_probes();
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    wait_for(&mut app, |app| app.editor.active().unwrap().lsp_attached());
    settle(&mut app);
    assert_eq!(pulled(&app), [(3..7, "Pulled problem".to_owned())]);
    let first = pulls(&trace);
    assert_eq!(first.len(), 1);
    assert!(first[0].contains(r#""identifier":"fake""#));
    assert!(!first[0].contains("previousResultId"));

    app.jump_to(1, 0, 0);
    app.run(winc_editor::Command::Insert("x".into()));
    settle(&mut app);
    let asked = pulls(&trace);
    assert_eq!(asked.len(), 2);
    assert!(asked[1].contains(r#""previousResultId":"r1""#));
    assert_eq!(pulled(&app), [(3..7, "Pulled problem".to_owned())]);

    app.lsp_saved(id);
    wait_for(&mut app, |app| app.lsp_pulls_waiting());
    settle(&mut app);
    assert_eq!(pulled(&app), [(3..7, "Pulled again".to_owned())]);
    let text = std::fs::read_to_string(&trace).unwrap();
    assert!(text.contains(r#"{"jsonrpc":"2.0","id":"refresh-1","result":null}"#));
    let asked = pulls(&trace);
    assert_eq!(asked.len(), 3);
    assert!(asked[2].contains(r#""previousResultId":"r1""#));
    finish_server_fixture(app, dir);
}

/// 指针在诊断卡片上时按下修饰键卡片保持显示；右上角的按钮复制诊断。
#[test]
fn diagnostic_card_stays_for_modifiers_and_copies_from_its_button() {
    let (mut app, dir, _) = ready("lsp-card-button");
    hover_card(&mut app);
    let Hover::LspDiagnostic(index) = app.pointer.hover else {
        panic!("{:?}", app.pointer.hover);
    };
    let message = app.lsp_pointer_card(index).unwrap().entries[0]
        .message
        .clone();
    let hit = app.hits.lsp_diagnostic_card.unwrap();
    app.on_mouse_move(hit.card.x + hit.card.w / 2.0, hit.card.y + 14.0);
    app.modifiers_changed(winit::keyboard::ModifiersState::CONTROL);
    paint(&mut app);
    let copy = app.hits.lsp_diagnostic_card.unwrap().copy.unwrap();
    click(&mut app, (copy.x + copy.w / 2.0, copy.y + copy.h / 2.0));
    let copied = app.clipboard.copied.clone().unwrap();
    assert!(copied.starts_with(&*message), "{copied}");
    finish_server_fixture(app, dir);
}
