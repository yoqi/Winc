//! 导航与键位的测试：命令面板（⇧⌘P）、转到定义（F12）、查找引用（⇧F12）、转到符号（⌘F12、⇧⌘O）、
//! 后退与前进、快捷键、编辑命令，以及粘滞滚动。

use super::*;
use crate::app::editor::definition::PlacesKind;

/// 将光标放在当前文档中 `word` 第 `nth` 次出现（从 0 起）的位置，偏移为词首之后 1 个字符。
fn caret_on(app: &mut App, word: &str, nth: usize) {
    let text = app
        .editor
        .active()
        .unwrap()
        .text_range(0, usize::MAX)
        .unwrap();
    let at = text.match_indices(word).nth(nth).unwrap().0;
    let pos = text[..at].chars().count() + 1;
    app.select(pos, pos);
}

fn active_name(app: &App) -> String {
    app.editor.active().unwrap().name().into_owned()
}

#[test]
fn a_member_call_goes_to_the_receiver_type_not_the_same_name_here() {
    let dir = winc_config::files::canonicalize(sample_folder("definition-receiver")).unwrap();
    let controller = "class LoginController {
    private final LoginService loginService;
    private final AuditLog audit;
    private final Clock clock;

    public Result loginVerify(String token) {
        audit.record(token);
        clock.record(token);
        return Help.ok(loginService.loginVerify(token), this.loginVerify(token));
    }

    void record(String token) {
    }
}
";
    for (name, text) in [
        ("LoginController.java", controller),
        (
            "LoginService.java",
            "interface LoginService {\n    Token loginVerify(String token);\n}\n",
        ),
        (
            "LoginServiceImpl.java",
            "class LoginServiceImpl implements LoginService {\n    public Token loginVerify(String token) {\n        return null;\n    }\n}\n",
        ),
        (
            "Recorder.java",
            "class Recorder {\n    public void record(String token) {\n    }\n}\n",
        ),
    ] {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let mut app = app_with(&dir, false);
    let open = |app: &mut App| app.open_path(&dir.join("LoginController.java"));
    let listed = |app: &App| -> Vec<(String, usize)> {
        let places = app.overlays.picker.places.as_ref().unwrap();
        assert_eq!(places.kind, PlacesKind::Definitions);
        places
            .items
            .iter()
            .map(|p| (p.relative.clone(), p.line))
            .collect()
    };

    // 接收者的类型是 `LoginService`：只列出以该类型命名的文件，接口中的声明在前；
    // 不列出本类中的同名方法。
    open(&mut app);
    caret_on(&mut app, "loginVerify", 1);
    app.go_to_definition();
    assert_eq!(
        listed(&app),
        [
            ("LoginService.java".to_owned(), 1),
            ("LoginServiceImpl.java".to_owned(), 1),
        ]
    );
    app.close_picker();

    // `this.` 之后的调用仍然跳到本类中的方法。
    caret_on(&mut app, "loginVerify", 2);
    app.go_to_definition();
    assert_eq!(active_name(&app), "LoginController.java");
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().pos_to_line_col(doc.selection.from()).0, 5);

    // 没有以接收者类型命名的文件：本类和其他文件中的同名方法一并列出，本类在前。
    caret_on(&mut app, "record", 0);
    app.go_to_definition();
    assert_eq!(
        listed(&app),
        [
            ("LoginController.java".to_owned(), 11),
            ("Recorder.java".to_owned(), 1),
        ]
    );
    app.close_picker();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn touchpad_two_finger_scrolls_both_axes_and_reveals_scrollbars() {
    use crate::app::ScrollArea;
    use winit::event::TouchPhase;

    let dir =
        winc_config::files::canonicalize(sample_folder("touchpad-two-finger-scroll")).unwrap();
    let long_line = format!("fn demo() {{ let s = \"{}\"; }}", "x".repeat(400));
    let mut content = String::new();
    for i in 0..120 {
        content.push_str(&format!("// row {i}: {long_line}\n"));
    }
    let file = dir.join("wide.rs");
    std::fs::write(&file, content).unwrap();

    let mut app = app_with(&dir, false);
    app.config.word_wrap = Some(false);
    app.open_path(&file);
    paint(&mut app);

    let text = app.layout.text;
    app.on_mouse_move(text.x + 60.0, text.y + 60.0);

    // 双指落指先产生微小纵向抖动，随后左右滑动：正常驱动编辑区横向滚动并唤出水平滚动栏。
    app.on_wheel_event(
        MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -0.5)),
        TouchPhase::Started,
    );
    app.on_wheel_event(
        MouseScrollDelta::PixelDelta(PhysicalPosition::new(-80.0, -0.4)),
        TouchPhase::Moved,
    );
    paint(&mut app);
    let sx = app.editor.active().unwrap().scroll_x;
    assert!(sx > 30.0, "expected horizontal scroll, got {sx}");
    let hlook = app.scrollbar_look(
        ScrollArea::EditorHorizontal,
        app.editor.active().unwrap().id.0,
        sx,
        Some(app.text_hscroll_track()),
    );
    assert!(hlook.opacity > 0.0);

    // 同一手势不抬指，经过短暂转向改为上下滑动：驱动纵向滚动并唤出竖直滚动栏，同时横向位置保持稳定。
    std::thread::sleep(std::time::Duration::from_millis(60));
    app.on_wheel_event(
        MouseScrollDelta::PixelDelta(PhysicalPosition::new(-1.0, -90.0)),
        TouchPhase::Moved,
    );
    app.on_wheel_event(
        MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -90.0)),
        TouchPhase::Moved,
    );
    paint(&mut app);
    let doc = app.editor.active().unwrap();
    assert!(
        doc.scroll_line > 1.0,
        "expected vertical scroll, got {}",
        doc.scroll_line
    );
    assert_eq!(doc.scroll_x, sx);

    // 指针悬停在底部水平滚动栏上时，离散鼠标滚轮无需按住 Shift 即可直接横向滚动。
    let htrack = app.text_hscroll_track();
    app.on_mouse_move(htrack.x + 80.0, htrack.bottom() - 3.0);
    assert_eq!(app.hovered_scrollbar(), Some(ScrollArea::EditorHorizontal));
    app.on_wheel_event(MouseScrollDelta::LineDelta(0.0, -1.0), TouchPhase::Moved);
    assert!(app.editor.active().unwrap().scroll_x > sx);

    #[cfg(not(target_os = "macos"))]
    {
        // 非 macOS 平台（Windows / X11）带小数的 LineDelta 触控板双指横向与纵向事件同样顺畅生效。
        let before_x = app.editor.active().unwrap().scroll_x;
        std::thread::sleep(std::time::Duration::from_millis(160));
        app.on_mouse_move(text.x + 60.0, text.y + 60.0);
        app.on_wheel_event(MouseScrollDelta::LineDelta(-0.5, 0.0), TouchPhase::Moved);
        assert!(app.editor.active().unwrap().scroll_x > before_x);
        assert!(app.scroll.wheel.glide.is_none());
    }

    let _ = std::fs::remove_dir_all(&dir);
}
