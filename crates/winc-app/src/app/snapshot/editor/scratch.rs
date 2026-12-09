//! 临时文件的测试：启动页面、新建文件的默认语言、粘贴时识别语言、最近选择的语言。

use super::*;
use winc_config::StartupView;

/// 当前文档的语言标识。
fn language(app: &App) -> &'static str {
    app.editor.active().unwrap().highlighter.language().id
}

/// 新建一个未命名文件并粘贴 `text`，返回粘贴后的语言。
fn pasted(app: &mut App, text: &str) -> &'static str {
    app.new_file();
    app.set_clipboard(text.to_owned(), false);
    app.paste();
    language(app)
}

#[test]
fn pasting_into_a_blank_untitled_file_detects_the_language() {
    let mut app = blank_app(false);
    assert_eq!(pasted(&mut app, "{\"status\":\"ok\",\"count\":2}"), "json");
    assert_eq!(pasted(&mut app, "<?xml version=\"1.0\"?>\n<a/>\n"), "xml");
    assert_eq!(pasted(&mut app, "<!DOCTYPE html>\n<html></html>"), "html");
    assert_eq!(pasted(&mut app, "#!/bin/sh\necho hi\n"), "shell");
    // 没有把握的内容保持纯文本：以方括号开头和结尾但不是 JSON 的文字。
    assert_eq!(pasted(&mut app, "[1] 见注释 [2]"), "text");
    assert_eq!(pasted(&mut app, "普通的一句话"), "text");

    // 已有内容、已选了语言的文档不识别。
    assert_eq!(pasted(&mut app, "{\"a\":1}"), "json");
    app.set_clipboard("<?xml version=\"1.0\"?>".to_owned(), false);
    app.paste();
    assert_eq!(language(&app), "json");
    app.new_file();
    app.use_language(winc_syntax::detect("a.md"));
    app.set_clipboard("{\"a\":1}".to_owned(), false);
    app.paste();
    assert_eq!(language(&app), "markdown");

    // 关闭设置后不识别。
    app.config.detect_language_on_paste = Some(false);
    assert_eq!(pasted(&mut app, "{\"a\":1}"), "text");
}

#[test]
fn new_files_use_the_default_language() {
    let mut app = blank_app(false);
    app.new_file();
    assert_eq!(language(&app), "text");
    app.config.default_language = Some("markdown".to_owned());
    app.new_file();
    assert_eq!(language(&app), "markdown");
    // 设置的默认语言优先于粘贴时的识别。
    assert_eq!(pasted(&mut app, "{\"a\":1}"), "markdown");
    // 没有这种语言时为纯文本。
    app.config.default_language = Some("no-such-language".to_owned());
    app.new_file();
    assert_eq!(language(&app), "text");
}

#[test]
fn the_startup_view_applies_only_when_nothing_is_restored() {
    let mut app = blank_app(false);
    app.show_startup_view();
    assert_eq!(app.editor.tab_count(), 0);
    app.config.startup_view = Some(StartupView::NewFile);
    app.show_startup_view();
    assert_eq!(app.editor.tab_count(), 1);
    assert!(!app.editor.active().unwrap().is_dirty());
    assert!(app.is_blank());
    // 已有标签或打开了目录时不新建。
    app.show_startup_view();
    assert_eq!(app.editor.tab_count(), 1);
    let dir = sample_folder("scratch-startup");
    let mut app = app_with(&dir, false);
    app.config.startup_view = Some(StartupView::NewFile);
    app.show_startup_view();
    assert_eq!(app.editor.tab_count(), 0);
    let _ = std::fs::remove_dir_all(&dir);

    #[cfg(unix)]
    {
        // 终端开在编辑区；终端模块关闭时按开始页处理。
        let dir = sample_folder("scratch-startup-terminal");
        for enabled in [false, true] {
            let mut app = blank_app(false);
            app.config.terminal_enabled = Some(enabled);
            app.config.startup_view = Some(StartupView::Terminal);
            let _helper = app.attach_recording_helper(&dir);
            app.show_startup_view();
            app.open_startup_terminal();
            let opened = app.editor.documents.iter().filter(|doc| doc.terminal);
            assert_eq!(opened.count(), usize::from(enabled), "终端模块：{enabled}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_first_opened_file_or_folder_replaces_the_startup_file() {
    let dir = sample_folder("scratch-replace");
    let started = || {
        let mut app = blank_app(false);
        app.config.startup_view = Some(StartupView::NewFile);
        app.show_startup_view();
        app
    };
    let names = |app: &App| -> Vec<String> {
        let docs = app.editor.documents.iter();
        docs.map(|doc| doc.name().into_owned()).collect()
    };
    let mut app = started();
    app.open_path(&dir.join("a.txt"));
    assert_eq!(names(&app), ["a.txt"]);
    let mut app = started();
    app.open_folder_now(&dir);
    assert!(!names(&app).contains(&"untitled".to_owned()));

    // 修改过的不替换；用户自己新建的文件也不替换。
    let mut app = started();
    app.set_clipboard("x".to_owned(), false);
    app.paste();
    assert!(!app.is_blank());
    app.open_path(&dir.join("a.txt"));
    assert_eq!(names(&app), ["untitled", "a.txt"]);
    let mut app = blank_app(false);
    app.new_file();
    app.open_path(&dir.join("a.txt"));
    assert_eq!(names(&app), ["untitled", "a.txt"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 未命名文件另存时默认的名字带所用语言的扩展名，保存后语言不变；已有名字的沿用。
#[test]
fn saving_an_untitled_file_suggests_the_extension_of_its_language() {
    let dir = sample_folder("scratch-save-name");
    let mut app = blank_app(false);
    app.new_file();
    let id = app.editor.active().unwrap().id;
    assert_eq!(app.save_name(id), "untitled.txt");
    app.use_language(winc_syntax::detect("a.md"));
    assert_eq!(app.save_name(id), "untitled.md");
    app.use_language(winc_syntax::detect("Makefile"));
    assert_eq!(app.save_name(id), "untitled.mk");
    assert_eq!(pasted(&mut app, "{\"a\":1}"), "json");
    let id = app.editor.active().unwrap().id;
    let name = app.save_name(id);
    assert_eq!(name, "untitled.json");
    app.on_picked(Pick::SaveAs(id), Some(dir.join(&name)));
    assert_eq!(language(&app), "json");
    // 已有名字的文件沿用原名，不随所选的语言改。
    app.use_language(winc_syntax::detect("a.md"));
    assert_eq!(app.save_name(id), "untitled.json");
    let _ = std::fs::remove_dir_all(&dir);
}
