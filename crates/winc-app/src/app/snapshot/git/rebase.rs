//! 交互式变基对话框的测试：从日志发起、调整顺序和处理方式、按键、开始变基。

use winc_editor::git::RebaseAction;

use crate::app::git::form::FormKind;

use super::*;

/// 打开有 `a`、`b`、`c`、`d` 四个提交的仓库，从 `b` 发起交互式变基。
fn rebasing(name: &str) -> Option<(App, PathBuf)> {
    let (mut app, dir) = four_commits(name)?;
    app.start_interactive_rebase(rev(&dir, "HEAD~2"));
    paint(&mut app);
    Some((app, dir))
}

/// 测试仓库 `dir` 里 `rev` 的完整提交号。
pub(super) fn rev(dir: &Path, rev: &str) -> String {
    let oid = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", rev])
        .output()
        .unwrap();
    String::from_utf8(oid.stdout).unwrap().trim().to_owned()
}

/// 打开有 `a`、`b`、`c`、`d` 四个提交的仓库，每个提交新增一个同名的 `.txt` 文件。
pub(super) fn four_commits(name: &str) -> Option<(App, PathBuf)> {
    let dir = search_folder(name);
    let run = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    let mut ready = run(&["init", "-q", "-b", "main"])
        && run(&["config", "user.name", "t"])
        && run(&["config", "user.email", "t@t"])
        && run(&["config", "commit.gpgsign", "false"]);
    for name in ["a", "b", "c", "d"] {
        std::fs::write(dir.join(format!("{name}.txt")), name).unwrap();
        ready = ready && run(&["add", "--all"]) && run(&["commit", "-q", "-m", name]);
    }
    if !ready {
        skip_without_git("无法用 git 建测试仓库");
        return None;
    }
    let mut app = app_with(&dir, false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return None;
    }
    Some((app, dir))
}

fn form(app: &App) -> &crate::app::git::rebase::RebaseForm {
    match &app.overlays.form_dialog.as_ref().unwrap().kind {
        FormKind::Rebase(form) => form,
        _ => panic!("应当是交互式变基对话框"),
    }
}

pub(super) fn subjects(dir: &Path) -> Vec<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["log", "--format=%s"])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    text.lines().map(str::to_owned).collect()
}

fn key(app: &mut App, name: NamedKey) {
    assert!(app.dialog_key(&Key::Named(name), "", false));
}

fn letter(app: &mut App, c: &str) {
    assert!(app.dialog_key(&Key::Character(c.into()), c, false));
}

#[test]
fn keys_select_move_and_set_actions() {
    let Some((mut app, dir)) = rebasing("rebase-keys") else {
        return;
    };
    // 第一个提交不能压缩。
    letter(&mut app, "s");
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    assert!(app.form_plan(dialog).problem.is_some());
    letter(&mut app, "p");

    key(&mut app, NamedKey::ArrowDown);
    assert_eq!(form(&app).selected, 1);
    letter(&mut app, "f");
    assert_eq!(form(&app).rows[1].action, RebaseAction::Fixup);
    key(&mut app, NamedKey::ArrowDown);
    letter(&mut app, "d");
    assert_eq!(form(&app).rows[2].action, RebaseAction::Drop);

    key(&mut app, NamedKey::Enter);
    assert!(app.overlays.form_dialog.is_none());
    assert_eq!(subjects(&dir), ["b", "a"]);
    assert!(dir.join("c.txt").exists() && !dir.join("d.txt").exists());
}

/// 编辑提交说明：长说明打开时从标题行显示，滚轮在信息框上滚动它（#1331）。
#[test]
fn a_long_message_opens_at_its_title_and_scrolls_with_the_wheel() {
    use winit::dpi::PhysicalPosition;
    use winit::event::MouseScrollDelta;

    let Some((mut app, dir)) = four_commits("git-reword-long") else {
        return;
    };
    let body = (1..40).map(|n| format!("第 {n} 行")).collect::<Vec<_>>();
    git_in(
        &dir,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "标题",
            "-m",
            &body.join("\n"),
        ],
    );
    app.git_refresh();
    app.start_reword(rev(&dir, "HEAD"));
    paint(&mut app);
    let field = &app.overlays.form_dialog.as_ref().unwrap().name;
    assert_eq!(field.view.scroll, 0.0);

    let message = app.dialog_layout().branch;
    app.on_mouse_move(message.x + 20.0, message.y + message.h / 2.0);
    app.on_wheel(MouseScrollDelta::PixelDelta(PhysicalPosition::new(
        0.0, -80.0,
    )));
    paint(&mut app);
    let field = &app.overlays.form_dialog.as_ref().unwrap().name;
    assert!(field.view.scroll > 0.0);
}
