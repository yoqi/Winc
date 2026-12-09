//! 预览中滚动、选择、查找以及与源代码相互定位的测试。

use super::*;

#[test]
fn preview_text_can_be_selected_and_copied() {
    use super::editor::navigation::press;
    use crate::keymap::KeyCode::Char;

    // 分栏时点击了预览：选择的是排版后的文字。可编辑的预览中选的是原文，见
    // `the_full_preview_edits_the_document`。
    let (mut app, dir) = readme("md-select", false, PreviewMode::Split);
    let area = app.preview.markdown.area;
    super::click(&mut app, (area.x + 5.0, area.bottom() - 5.0));
    assert!(app.markdown_focused());
    // ⌘A ⌘C：复制整份文字，段落之间换行，中文软换行处不插入空格，代码保持原样。
    assert!(press(&mut app, &["cmd"], Char('a')));
    assert!(press(&mut app, &["cmd"], Char('c')));
    let all = app.clipboard.copied.clone().unwrap();
    assert!(
        all.starts_with("winc 编辑器\n一个用 Rust 写的轻量编辑器，启动快"),
        "{all}"
    );
    assert!(all.contains("混排时按字换行，链接比如 GitHub 和 安装。"));
    assert!(all.contains("fn main() {\n    // 打印一行\n"));
    assert!(all.contains("下载发行版\n解压到 /Applications\n"));

    // 拖动选择一段（从「Rust」的 R 之后开始）；双击选中一个词。
    let at = all[..all.find("Rust").unwrap()].chars().count() + 1;
    let (x, y) = point_of(&app, at);
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Left);
    // 拖到「混排」之后：按字的位置查找，不按行数计算（各系统的字体宽度不同，折行的位置也不同）。
    let end = all[..all.find("混排").unwrap()].chars().count() + 2;
    let (end_x, end_y) = point_of(&app, end);
    app.on_mouse_move(end_x, end_y);
    app.on_mouse_up(MouseButton::Left);
    let dragged = app.markdown_selected_text().unwrap();
    assert!(
        dragged.starts_with("ust 写的") && dragged.contains("混排"),
        "{dragged}"
    );
    // 拖动的按下在起点，再点一次即为双击：第二次按下紧接着第一次，与拖动用了多久无关。
    if let Some(last) = &mut app.pointer.last_click {
        last.at = std::time::Instant::now();
    }
    super::click(&mut app, (x, y));
    assert_eq!(app.markdown_selected_text().as_deref(), Some("Rust"));
    // 第三次选中整段。
    app.pointer.last_click.as_mut().unwrap().at = std::time::Instant::now();
    super::click(&mut app, (x, y));
    let line = app.markdown_selected_text().unwrap();
    assert!(
        line.starts_with("一个用 Rust 写的") && !line.contains('\n'),
        "{line}"
    );
    // 双击后按住拖动按词扩展：起点所在的词保持完整。
    app.pointer.last_click = None;
    super::click(&mut app, (x, y));
    app.pointer.last_click.as_mut().unwrap().at = std::time::Instant::now();
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(end_x, end_y);
    app.on_mouse_up(MouseButton::Left);
    let words = app.markdown_selected_text().unwrap();
    assert!(
        words.starts_with("Rust 写的") && words.contains("混排时按字换行"),
        "{words}"
    );

    // 点击预览外部（文件树）：清除选区。
    let tree = app.layout.tree;
    super::click(&mut app, (tree.x + 10.0, tree.y + 10.0));
    assert!(app.preview.markdown.selection.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preview_and_source_point_at_each_other() {
    use super::editor::navigation::press;
    use crate::keymap::KeyCode::Char;

    let (mut app, dir) = readme("md-locate", false, PreviewMode::Split);
    assert!(press(&mut app, &["cmd"], Char('a')));
    let shown = crate::app::preview::markdown::laid::full_text(&app).unwrap();
    // 样式标记、嵌套列表、代码块、表格、引用中的软换行和脚注都能对应到原文；点击链接会打开
    // 链接，不在此列。
    for target in [
        "启动快",
        "旧的写法",
        "第一次打开",
        "打印一行",
        "隔行铺底色",
        "可以有多行",
        "这是脚注",
    ] {
        let at = shown[..shown.find(target).unwrap()].chars().count();
        // 先滚动到可见位置。
        app.select_in_markdown(at, at + 1);
        paint(&mut app);
        let (x, y) = point_of(&app, at);
        app.on_mouse_move(x, y);
        app.on_mouse_down(MouseButton::Left);
        app.on_mouse_up(MouseButton::Left);
        paint(&mut app);
        let expected = SAMPLE[..SAMPLE.find(target).unwrap()].chars().count();
        let doc = app.editor.active().unwrap();
        assert_eq!(doc.selection, Selection::point(expected), "{target}");

        // 反向：光标所在的字在预览上落在点中的那一行。
        let source = app.markdown_caret_source().unwrap();
        let laid = app.preview.markdown.layout.as_ref().unwrap();
        let (_, top, _) =
            crate::app::preview::markdown::laid::point_of(laid, source).expect(target);
        let line = crate::app::preview::markdown::laid::offset_top(&app, at).expect(target);
        assert_eq!(top, line, "{target}");
    }

    // 只看预览时右键「在源代码中显示」：改为分栏，光标放到点中的字上。
    app.set_preview_mode(PreviewMode::Preview);
    settle(&mut app);
    let at = shown[..shown.find("打印一行").unwrap()].chars().count();
    app.select_in_markdown(at, at + 1);
    paint(&mut app);
    let (x, y) = point_of(&app, at);
    assert!(app.markdown_context_target(x, y));
    app.reveal_markdown_source();
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.preview_mode(), PreviewMode::Split);
    let expected = SAMPLE[..SAMPLE.find("打印一行").unwrap()].chars().count();
    assert_eq!(doc.selection, Selection::point(expected));
    assert!(!app.preview.markdown.focused);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn command_f_searches_the_rendered_preview() {
    // 分栏时点击了预览：查找排版后的文字。
    let (mut app, dir) = readme("md-find", false, PreviewMode::Split);
    let area = app.preview.markdown.area;
    super::click(&mut app, (area.x + 5.0, area.bottom() - 5.0));
    assert!(app.markdown_focused());
    app.open_search(false);
    assert!(app.bars.find.open);
    app.bars.find.input.set_text("预览");
    app.bars.search.query = "预览".into();
    app.search_changed();
    paint(&mut app);
    // 「预览」在渲染后的文字里出现两次（表格一格、提示块一句），源码中的写法不计入。
    assert_eq!(app.bars.search.matches().len(), 2);
    assert_eq!(app.markdown_selected_text().as_deref(), Some("预览"));
    let first = app.preview.markdown.selection;
    app.find_next(false);
    assert_ne!(app.preview.markdown.selection, first);
    // 第二处在表格里，预览滚动到它的位置。
    assert!(app.preview.markdown.scroll() > 0.0);
    app.find_next(false);
    assert_eq!(app.preview.markdown.selection, first);
    // 预览没有「行」的概念：「只显示匹配的行」不生效。
    app.press_search_button(crate::layout::SearchButton::Filter);
    assert!(!app.bars.find.filter_lines);
    // 排版后的文字不可修改：不展开替换。
    app.close_search();
    app.open_search(true);
    assert!(!app.bars.find.replace_open);
    app.close_search();

    // 点击左侧文字后查找文字。
    let text = app.layout.text;
    super::click(&mut app, (text.x + 40.0, text.y + 5.0));
    assert!(!app.markdown_focused());
    app.open_search(false);
    app.search_changed();
    assert_eq!(
        app.bars.search.document(),
        app.editor.active().map(|d| d.id)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 回归：分栏时文字滚到底，预览中折行较多的内容还没有到底。
#[test]
fn the_split_preview_reaches_its_end_with_the_text() {
    let item = format!("- {}\n", "lorem ipsum dolor sit amet ".repeat(40));
    let (mut app, dir) = live_doc("md-split-end", &item.repeat(120));
    app.set_preview_mode(PreviewMode::Split);
    settle(&mut app);
    let max = app.max_scroll_line();
    let scrolled = |app: &mut App, row: f64| {
        app.set_active_scroll(row);
        settle(app);
        let preview = &app.preview.markdown;
        (preview.scroll(), preview.max_scroll())
    };
    let (at, bottom) = scrolled(&mut app, max);
    assert!(max > 0.0 && bottom > 0.0);
    assert!((at - bottom).abs() < 1.0, "{at} {bottom}");
    // 最后一屏之前按行对应，位置随文字单调变化。
    let (half, _) = scrolled(&mut app, max / 2.0);
    assert!(half > 0.0 && half < at, "{half} {at}");
    assert_eq!(scrolled(&mut app, 0.0).0, 0.0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `markdown.font` 只更换预览正文的字体，界面文字不变；清空后与界面字体相同。
#[cfg(target_os = "macos")]
#[test]
fn the_preview_font_setting_changes_only_the_preview_body() {
    use cpui_render::FontKind;
    let (mut app, dir) = readme("md-font", false, PreviewMode::Split);
    let widths = |app: &App| {
        let renderer = app.frame.renderer.as_ref().unwrap();
        let width = |kind| {
            renderer
                .font_system()
                .measure(Font::new(kind, 13.0), "winc 编辑器 Preview")
        };
        (width(PROSE_FONT), width(FontKind::Ui))
    };
    let (body, ui) = widths(&app);
    assert_eq!(body, ui);

    app.config.markdown_font = Some("Courier New".to_owned());
    app.apply_fonts().unwrap();
    paint(&mut app);
    let (changed, same) = widths(&app);
    assert_ne!(changed, body);
    assert_eq!(same, ui);

    app.config.markdown_font = None;
    app.apply_fonts().unwrap();
    assert_eq!(widths(&app), (body, ui));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 回归：只看预览时跳转到尚未排版的文档，预览停在开头。
#[test]
fn a_jump_scrolls_a_preview_that_is_not_laid_out_yet() {
    let dir = sample_folder("preview-jump");
    let file = dir.join("long.md");
    let text: String = (0..200).map(|i| format!("paragraph {i}\n\n")).collect();
    std::fs::write(&file, text).unwrap();
    let mut app = app_with(&dir.join("short.rs"), false);
    app.editor.preview_defaults = [PreviewMode::Preview; winc_editor::PreviewKind::ALL.len()];
    app.open_path_then(&file, |app| app.jump_to(300, 0, 0));
    settle(&mut app);
    paint(&mut app);
    assert!(app.preview.markdown.scroll() > 0.0);
    let _ = std::fs::remove_dir_all(&dir);
}
