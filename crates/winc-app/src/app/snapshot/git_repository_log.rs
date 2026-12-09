//! 从文件树打开仓库日志、与分支比较的跨平台测试。

use std::process::Command as GitCommand;

use super::*;
use crate::keymap::{self, Action, Preset};

/// 文件树菜单和同一个快捷键都打开选中的仓库，支持编辑区和面板两种日志位置。
#[test]
fn repository_log_uses_the_selected_tree_root() {
    let dir = sample_folder("git-repository-log");
    if GitCommand::new("git").arg("--version").output().is_err() {
        assert!(std::env::var_os("CI").is_none(), "CI 上必须能运行 git");
        eprintln!("跳过：无法运行 git");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let repo = |name: &str| {
        let root = dir.join(name);
        let init = GitCommand::new("git")
            .args(["init", "-q", "-b", "main"])
            .arg(&root)
            .output()
            .unwrap();
        assert!(init.status.success(), "{init:?}");
        let commit = GitCommand::new("git")
            .arg("-C")
            .arg(&root)
            .args([
                "-c",
                "user.name=Winc",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "--allow-empty",
                "-qm",
                name,
            ])
            .output()
            .unwrap();
        assert!(commit.status.success(), "{commit:?}");
        root
    };
    let backend = repo("backend");
    let frontend = repo("frontend");
    let menu = MenuCommand::GitAction(Action::GitShowLog);
    let key = if cfg!(target_os = "macos") {
        "cmd+9"
    } else {
        "alt+9"
    };
    let (shortcut, _) = keymap::parse_spec(key).unwrap();
    for placement in [
        winc_config::LogPlacement::Editor,
        winc_config::LogPlacement::Panel,
    ] {
        let mut app = app_with(&dir, false);
        app.config.git_log_placement = Some(placement);
        app.git.panel.docked = placement == winc_config::LogPlacement::Panel;
        app.settings_toggle(Setting::GitModule);
        assert!(app.git.repositories.contains(&frontend));
        app.git_set_root(Some(backend.clone()));
        paint(&mut app);
        let tree_row = |app: &App, path: &Path| {
            let ws = app.editor.workspace.as_ref().unwrap();
            tree_row_center(app, ws.row_of(path).unwrap())
        };
        let ordinary = tree_row(&app, &dir.join("src"));
        right_click(&mut app, ordinary);
        assert!(!menu_commands(&app).contains(&(menu, true)));
        app.dismiss_popup();
        let position = tree_row(&app, &frontend);
        right_click(&mut app, position);
        if std::env::var_os("WINC_SNAPSHOT_DIR").is_some() && !app.git.panel.docked {
            shoot(&mut app, "tree-repository-log");
        }
        assert!(menu_commands(&app).contains(&(menu, true)));
        app.run_menu_command(menu);
        app.poll_log();
        assert_eq!(app.focus, app.log_focus());
        assert_eq!(app.active_log_root(), Some(frontend.as_path()));
        let log = app.log_view().unwrap();
        assert_eq!(log.query.branches, ["main"]);
        assert_eq!(log.commits[0].subject, "frontend");

        paint(&mut app);
        let position = tree_row(&app, &backend);
        click(&mut app, position);
        assert_eq!(app.focus, Focus::Tree);
        keymap::install(Preset::Idea, &Default::default());
        assert!(app.on_shortcut(shortcut));
        app.poll_log();
        assert_eq!(app.focus, app.log_focus());
        assert_eq!(app.active_log_root(), Some(backend.as_path()));
        let log = app.log_view().unwrap();
        assert_eq!(log.query.branches, ["main"]);
        assert_eq!(log.commits[0].subject, "backend");
    }

    // 另一个仓库的根目录上「与分支比较」：选择器列出该仓库的分支，比较显示在它的日志中。
    let compare = MenuCommand::CompareWithBranch;
    let branch = GitCommand::new("git")
        .arg("-C")
        .arg(&frontend)
        .args(["branch", "base"])
        .output()
        .unwrap();
    assert!(branch.status.success(), "{branch:?}");
    let mut app = app_with(&dir, false);
    app.settings_toggle(Setting::GitModule);
    app.git_set_root(Some(backend.clone()));
    app.git_show_log();
    paint(&mut app);
    let row = app.editor.workspace.as_ref().unwrap().row_of(&frontend);
    let position = tree_row_center(&app, row.unwrap());
    right_click(&mut app, position);
    assert!(menu_commands(&app).contains(&(compare, true)));
    app.run_menu_command(compare);
    app.edit_field(|f| f.insert("base"));
    app.picker_accept();
    app.poll_log();
    assert_eq!(app.active_log_root(), Some(frontend.as_path()));
    let sides = app.log_view().unwrap().compare.as_ref();
    let sides = sides.and_then(|c| c.branches.as_ref()).unwrap();
    assert_eq!(
        (sides.current.as_str(), sides.label.as_str()),
        ("main", "base")
    );

    // 分支尚在首次读取时，对当前仓库打开日志要等待分支，首次重绘不会提前加载全部分支。
    let mut app = app_with(&dir, false);
    app.settings_toggle(Setting::GitModule);
    app.git_set_root(Some(backend.clone()));
    app.git.branches.clear();
    app.git.status = None;
    app.set_git_running(true);
    app.git_show_log_for(backend.clone());
    paint(&mut app);
    {
        let log = app.log_view().unwrap();
        assert!(app.log_loading(log));
        assert!(!log.is_loading());
        assert!(log.commits.is_empty());
    }
    app.set_git_running(false);
    app.git_refresh();
    app.poll_git();
    app.poll_log();
    {
        let log = app.log_view().unwrap();
        assert_eq!(log.query.branches, ["main"]);
        assert_eq!(log.commits[0].subject, "backend");
    }

    // 仓库内指向另一已知仓库的符号链接仍识别为目标仓库根目录。
    #[cfg(unix)]
    {
        let link = backend.join("linked-frontend");
        std::os::unix::fs::symlink(&frontend, &link).unwrap();
        assert_eq!(app.git_root_at(&link), Some(frontend));
    }

    let _ = std::fs::remove_dir_all(&dir);
}
