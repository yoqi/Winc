//! 行尾追溯提示按悬停延迟读取 Git 差异。

use std::process::Command;

use super::*;

#[test]
fn inline_blame_hover_previews_only_after_the_delay() {
    let dir = search_folder("inline-blame-preview");
    let git = |args: &[&str]| {
        Command::new("git")
            .current_dir(&dir)
            .args([
                "-c",
                "user.name=Alice Chen",
                "-c",
                "user.email=alice@example.com",
            ])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .output()
    };
    if !git(&["--version"]).is_ok_and(|out| out.status.success()) {
        assert!(std::env::var_os("CI").is_none(), "CI 上需要 Git");
        return;
    }
    let run = |args: &[&str]| {
        let output = git(args).unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    run(&["init", "-qb", "main"]);
    let path = dir.join("server.rs");
    let content = "fn main() {\n    let addr = \"127.0.0.1:8080\";\n    println!(\"{addr}\");\n}\n";
    std::fs::write(&path, content).unwrap();
    run(&["add", "server.rs"]);
    run(&["commit", "-qm", "Set up the listener"]);
    std::fs::write(&path, content.replace("127.0.0.1", "0.0.0.0")).unwrap();
    run(&[
        "commit",
        "-qam",
        "Listen on all interfaces\n\nAllow requests from the container host.",
    ]);

    let mut app = app_with(&dir, false);
    app.settings_toggle(Setting::GitModule);
    app.open_path(&path);
    let line_start = app.editor.active().unwrap().text().line_start(1);
    app.select(line_start, line_start);
    paint(&mut app);
    let (rect, line) = app.hits.inline_blame.expect("行尾追溯标注可悬停");
    let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    app.on_mouse_move(cx, cy);
    assert_eq!(app.pointer.hover, Hover::InlineBlame(line));
    let delay = crate::theme::TOOLTIP_DELAY;
    let since = app.overlays.tooltip.since.unwrap();
    app.request_inline_blame_preview(since + delay - Duration::from_millis(1));
    assert!(app.inline_blame_preview(line).is_none());
    app.on_mouse_move(1.0, 1.0);
    app.request_inline_blame_preview(since + delay);
    assert!(app.inline_blame_preview(line).is_none());

    app.on_mouse_move(cx, cy);
    app.overlays.tooltip.since = Some(Instant::now() - delay - Duration::from_secs(1));
    shoot_if_asked(&mut app, "inline-blame-before");
    app.tick();
    let preview = app
        .inline_blame_preview(line)
        .expect("悬停到期后应读取差异");
    assert!(preview.modified);
    assert!(
        preview
            .lines
            .contains(&"-    let addr = \"127.0.0.1:8080\";")
    );
    assert!(preview.lines.contains(&"+    let addr = \"0.0.0.0:8080\";"));
    let (_, tip) = app.inline_blame_tip(line).unwrap();
    assert!(
        tip.contains("Allow requests from the container host."),
        "{tip}"
    );
    shoot_if_asked(&mut app, "inline-blame-after");

    app.on_mouse_move(1.0, 1.0);
    app.on_mouse_move(cx, cy);
    assert!(app.inline_blame_preview(line).is_some());
    app.run(winc_editor::Command::Insert("// local edit\n".into()));
    app.select(line_start, line_start);
    paint(&mut app);
    assert!(app.inline_blame_preview(line).is_none());
}
