//! 多个窗口共用语言服务器进程的测试：同一工作区只启动一个进程，诊断、应答和编辑请求交给对应的
//! 窗口；关闭窗口、停止服务器、关闭模块和退出时按使用情况关闭进程。

use crate::winc::{Winc, WindowKey};

use super::*;

/// 一个 Cargo 工作区及为每个打开的文档发布诊断的测试服务器。
struct Workspace {
    /// 工作区根目录，其中有 `short.rs` 和成员 `crates/core`。
    dir: PathBuf,
    /// 服务器收到的消息记录。
    trace: PathBuf,
    /// 配置中的服务器命令。
    command: String,
    /// 以工作区根目录为根的服务器。
    key: ServerKey,
}

/// 创建工作区 `name`：根目录的 `Cargo.toml` 声明成员 `crates/*`，成员 `core` 中有 `src/lib.rs`。
fn workspace(name: &str) -> Workspace {
    let dir = sample_folder(name);
    std::fs::write(
        dir.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\n",
    )
    .unwrap();
    let member = dir.join("crates/core");
    std::fs::create_dir_all(member.join("src")).unwrap();
    std::fs::write(member.join("Cargo.toml"), "[package]\nname = \"core\"\n").unwrap();
    std::fs::write(member.join("src/lib.rs"), "fn member() {}\n").unwrap();
    let script = dir.join("fake-ls");
    let trace = dir.join("messages.jsonl");
    winc_backend::testing::write_script(&script, SERVER);
    let uri = winc_lsp::file_uri(&dir.join("short.rs")).unwrap();
    let command = format!(
        "\"{}\" \"{uri}\" \"{}\" every",
        script.display(),
        trace.display()
    );
    let key = ServerKey {
        root: dir.clone(),
        program: script,
        args: vec![uri.into(), trace.clone().into_os_string(), "every".into()],
        options: None,
        user_options: None,
        env: Vec::new(),
    };
    Workspace {
        dir,
        trace,
        command,
        key,
    }
}

/// 加入一个开着目录 `folder` 和其中文件 `file` 的窗口，语言服务器模块开启并使用测试命令。
fn window(winc: &mut Winc, ws: &Workspace, folder: &Path, file: &Path) -> WindowKey {
    let key = winc.add_detached(blank_app(false));
    let app = winc.app(key);
    app.config.lsp_enabled = Some(true);
    (app.config.lsp_commands).insert("rust".into(), vec![ws.command.clone()]);
    app.open_path(folder);
    app.open_path(file);
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    key
}

/// 两个窗口：`a` 开着工作区根目录并已启动服务器，`b` 开着成员目录中的文件，两者的文档都已
/// 收到诊断。
fn shared_windows(name: &str) -> (Winc, Workspace, WindowKey, WindowKey) {
    let ws = workspace(name);
    let mut winc = Winc::new(None, None);
    let a = window(&mut winc, &ws, &ws.dir, &ws.dir.join("short.rs"));
    winc.app(a).enable_lsp(ws.key.clone());
    wait(&mut winc, |winc| diagnosed(winc.app(a)));
    let member = ws.dir.join("crates/core");
    let b = window(&mut winc, &ws, &member, &member.join("src/lib.rs"));
    wait(&mut winc, |winc| diagnosed(winc.app(b)));
    (winc, ws, a, b)
}

/// 交给各窗口协议事件，直到条件满足。
fn wait(winc: &mut Winc, mut done: impl FnMut(&mut Winc) -> bool) {
    let until = Instant::now() + TIMEOUT;
    loop {
        winc.poll_lsp_for_test();
        if done(winc) {
            return;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 当前文档是否已收到测试服务器的两条诊断。
fn diagnosed(app: &App) -> bool {
    app.editor.active().unwrap().lsp_diagnostics(0..2).count() == 2
}

/// 停止全部服务器，等到进程退出后删除样本。
fn finish(mut winc: Winc, ws: Workspace) {
    for key in winc.keys() {
        winc.app(key).stop_all_lsp();
    }
    wait(&mut winc, |winc| !winc.lsp_running_for_test());
    drop(winc);
    std::fs::remove_dir_all(ws.dir).unwrap();
}

#[test]
fn windows_on_one_workspace_share_one_server() {
    let (mut winc, ws, a, b) = shared_windows("lsp-windows-share");
    // 成员目录自身的根是成员；运行中的同一命令的服务器的根包含该文件，直接使用，不给出启用提示。
    let id = winc.app(b).editor.active().unwrap().id;
    assert_eq!(winc.app(b).lsp_probed_server(id), Some(&ws.key));
    assert!(winc.app(b).notices.top().is_none());
    assert_eq!(starts(&ws.trace), 1);
    assert!(diagnosed(winc.app(a)));
    // 进度属于服务器，两个窗口的状态栏相同。
    for key in [a, b] {
        assert_eq!(winc.app(key).lsp_status().as_deref(), Some("fake-ls · 45%"));
    }
    finish(winc, ws);
}

#[test]
fn responses_and_edit_requests_go_to_the_requesting_window() {
    let (mut winc, ws, a, b) = shared_windows("lsp-windows-requests");
    winc.app(a).jump_to(0, 3, 0);
    winc.app(a).go_to_definition();
    wait(&mut winc, |winc| {
        winc.app(a).overlays.picker.places.is_some()
    });
    assert!(winc.app(b).overlays.picker.places.is_none());
    winc.app(a).close_picker();

    // 执行命令的窗口不是当前窗口时，服务器随后发来的编辑仍交给执行命令的窗口。
    winc.app(a).jump_to(0, 7, 0);
    winc.app(a).show_lsp_actions();
    wait(&mut winc, |winc| {
        winc.app(a).overlays.context_menu.is_some()
    });
    winc.set_active(b);
    winc.app(a).run_menu_command(MenuCommand::LspApplyAction(0));
    let text = |app: &App| {
        app.editor
            .active()
            .unwrap()
            .text()
            .rope()
            .unwrap()
            .to_string()
    };
    wait(&mut winc, |winc| text(winc.app(a)).starts_with("fn fixed("));
    assert!(text(winc.app(b)).starts_with("fn member("));
    assert_eq!(winc.app(b).editor.documents.len(), 1);
    finish(winc, ws);
}

#[test]
fn closing_a_window_keeps_the_server_until_the_last_user_closes() {
    let (mut winc, ws, a, b) = shared_windows("lsp-windows-close");
    let blank = winc.add_detached(blank_app(false));
    winc.app(b).request_close_window();
    winc.settle_for_test();
    assert_eq!(winc.keys(), [a, blank]);
    assert!(winc.lsp_running_for_test());
    wait(&mut winc, |_| {
        methods(&ws.trace)
            .iter()
            .any(|m| m == "textDocument/didClose")
    });
    assert!(winc.app(a).editor.active().unwrap().lsp_attached());

    // 最后一个使用者关闭后服务器开始关闭；窗口不为等待关闭握手而保留。
    winc.app(a).request_close_window();
    winc.settle_for_test();
    assert_eq!(winc.keys(), [blank]);
    wait(&mut winc, |winc| !winc.lsp_running_for_test());
    let calls = methods(&ws.trace);
    assert_eq!(calls[calls.len() - 2..], ["shutdown", "exit"]);
    assert_eq!(starts(&ws.trace), 1);
    std::fs::remove_dir_all(ws.dir).unwrap();
}

#[test]
fn stopping_in_one_window_stops_the_server_for_both() {
    let (mut winc, ws, a, b) = shared_windows("lsp-windows-stop");
    let key = ws.key.clone();
    winc.app(b).stop_lsp(&key, false);
    winc.settle_for_test();
    for window in [a, b] {
        assert!(!winc.app(window).editor.active().unwrap().lsp_attached());
    }
    let stopping = t!("lsp-stopping", server = "fake-ls");
    assert_eq!(winc.app(a).lsp_status(), Some(stopping));
    // 第二个窗口的文档改用的是包含它的服务器，此时回到自己尚未启动的服务器。
    let idle = t!("lsp-idle-name", server = "fake-ls");
    assert_eq!(winc.app(b).lsp_status(), Some(idle));
    wait(&mut winc, |winc| !winc.lsp_running_for_test());
    let idle = t!("lsp-idle-name", server = "fake-ls");
    assert_eq!(winc.app(a).lsp_status(), Some(idle));
    finish(winc, ws);
}

#[test]
fn revoking_in_one_window_stops_the_shared_server() {
    let (mut winc, ws, a, b) = shared_windows("lsp-windows-revoke");
    let id = winc.app(b).editor.active().unwrap().id;
    // 第二个窗口的文档改用了第一个窗口启用的服务器：停用的是该服务器。
    assert_eq!(winc.app(b).lsp_probed_server(id), Some(&ws.key));
    winc.app(b).run_lsp_command(MenuCommand::LspRevoke, id);
    winc.settle_for_test();
    for window in [a, b] {
        assert!(!winc.app(window).editor.active().unwrap().lsp_attached());
    }
    wait(&mut winc, |winc| !winc.lsp_running_for_test());
    assert_eq!(starts(&ws.trace), 1);
    assert_eq!(methods(&ws.trace).last().map(String::as_str), Some("exit"));
    finish(winc, ws);
}

#[test]
fn switching_the_module_off_stops_servers_in_every_window() {
    let (mut winc, ws, a, b) = shared_windows("lsp-windows-module");
    winc.app(a).settings_toggle(Setting::LspModule);
    winc.settle_for_test();
    assert!(!winc.app(b).lsp_enabled());
    for window in [a, b] {
        assert!(!winc.app(window).editor.active().unwrap().lsp_attached());
    }
    wait(&mut winc, |winc| !winc.lsp_running_for_test());
    assert_eq!(methods(&ws.trace).last().map(String::as_str), Some("exit"));
    std::fs::remove_dir_all(ws.dir).unwrap();
}

#[test]
fn quitting_waits_for_language_servers_to_exit() {
    let (mut winc, ws, a, _) = shared_windows("lsp-windows-quit");
    winc.set_active(a);
    // 放弃修改后退出：之后窗口隐藏、失去焦点，自动保存不得写入放弃的内容。
    let file = ws.dir.join("short.rs");
    let saved = std::fs::read_to_string(&file).unwrap();
    let app = winc.app(a);
    app.config.hot_exit = Some(false);
    app.config.auto_save = Some(winc_config::AutoSave::OnFocusChange);
    app.run(Command::Insert("x".into()));
    app.request_quit();
    app.answer_save_prompt(SaveChoice::Discard);
    let (_, exit) = winc.settle_for_test();
    assert!(!exit, "关闭握手完成之前不结束事件循环");
    winc.app(a).focus_changed(false);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
    let until = Instant::now() + TIMEOUT;
    loop {
        winc.poll_lsp_for_test();
        if winc.settle_for_test().1 {
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!winc.lsp_running_for_test());
    assert_eq!(methods(&ws.trace).last().map(String::as_str), Some("exit"));
    std::fs::remove_dir_all(ws.dir).unwrap();
}

/// 返回服务器收到的打开和关闭通知中涉及 `uri` 的方法，按收到的顺序。
fn opened_and_closed(trace: &Path, uri: &str) -> Vec<String> {
    let frames = std::fs::read_to_string(trace).unwrap_or_default();
    let frames = frames.lines().filter(|line| line.contains(uri));
    let frames = frames.filter_map(|line| {
        let json = winc_config::Json::parse(line)?;
        Some(json.get("method")?.as_str()?.to_owned())
    });
    let open_close = |m: &String| m == "textDocument/didOpen" || m == "textDocument/didClose";
    frames.filter(open_close).collect()
}

#[test]
fn a_file_open_in_two_windows_is_served_in_one_and_handed_over_on_close() {
    let ws = workspace("lsp-windows-same-file");
    let mut winc = Winc::new(None, None);
    let file = ws.dir.join("short.rs");
    let a = window(&mut winc, &ws, &ws.dir, &file);
    winc.app(a).enable_lsp(ws.key.clone());
    wait(&mut winc, |winc| diagnosed(winc.app(a)));
    // 没有打开目录的窗口打开同一工作区中的同一文件。
    let b = winc.add_detached(blank_app(false));
    let app = winc.app(b);
    app.config.lsp_enabled = Some(true);
    (app.config.lsp_commands).insert("rust".into(), vec![ws.command.clone()]);
    app.open_path(&file);
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    winc.settle_for_test();

    let uri = winc_lsp::file_uri(&file).unwrap();
    assert_eq!(opened_and_closed(&ws.trace, &uri), ["textDocument/didOpen"]);
    let app = winc.app(b);
    assert!(!app.editor.active().unwrap().lsp_attached());
    assert_eq!(
        app.lsp_status(),
        Some(t!("lsp-elsewhere-short", server = "fake-ls"))
    );
    assert_eq!(app.lsp_status_tip().as_deref(), Some(t!("lsp-elsewhere")));
    // 未向服务器打开该文件的窗口不能就地重命名，只提示无法重命名。
    app.show_lsp_rename();
    assert!(!app.lsp_renaming());
    let hint = (app.jumps.name_hint.as_ref()).map(|hint| hint.text.as_str());
    assert_eq!(hint, Some(t!("lsp-rename-unavailable")));

    // 第一个窗口关闭该文档后，第二个窗口中的文档以其当前文本重新打开。
    winc.app(b).run(winc_editor::Command::Insert("x".into()));
    let ida = winc.app(a).editor.active().unwrap().id;
    winc.app(a).close_documents(&[ida]);
    winc.settle_for_test();
    assert!(winc.app(b).editor.active().unwrap().lsp_attached());
    wait(&mut winc, |winc| diagnosed(winc.app(b)));
    let calls = opened_and_closed(&ws.trace, &uri);
    assert_eq!(
        calls,
        [
            "textDocument/didOpen",
            "textDocument/didClose",
            "textDocument/didOpen"
        ]
    );
    let frames = std::fs::read_to_string(&ws.trace).unwrap();
    assert!(frames.contains(r#""text":"xfn main()"#), "{frames}");
    finish(winc, ws);
}

#[test]
fn problems_list_this_window_s_files_and_edits_to_other_windows_files_are_refused() {
    let (mut winc, ws, a, b) = shared_windows("lsp-windows-problems");
    // 每个窗口只列出自己关联的文件；另一个窗口关联的文件由该窗口列出。
    for (window, name) in [(a, "short.rs"), (b, "lib.rs")] {
        let app = winc.app(window);
        let id = app.editor.active().unwrap().id;
        app.run_lsp_command(MenuCommand::LspProblems, id);
        let files: Vec<_> = (menu_commands(app).into_iter())
            .filter(|(command, _)| matches!(command, MenuCommand::LspProblemFile(_)))
            .collect();
        assert_eq!(files.len(), 1);
        assert!(app.lsp_problem_file(0).title.ends_with(name));
        app.dismiss_popup();
    }

    // 第二个窗口执行的命令修改第一个窗口关联的文件：整组编辑被拒绝，不在第二个窗口中打开该文件。
    winc.app(b).jump_to(0, 7, 0);
    winc.app(b).show_lsp_actions();
    wait(&mut winc, |winc| {
        winc.app(b).overlays.context_menu.is_some()
    });
    winc.app(b).run_menu_command(MenuCommand::LspApplyAction(0));
    wait(&mut winc, |_| {
        let frames = std::fs::read_to_string(&ws.trace).unwrap_or_default();
        frames.contains(r#""id":"apply-1","result":{"applied":false"#)
    });
    assert_eq!(winc.app(b).editor.documents.len(), 1);
    let text = winc
        .app(a)
        .editor
        .active()
        .unwrap()
        .text()
        .rope()
        .unwrap()
        .to_string();
    assert!(text.starts_with("fn main("));
    finish(winc, ws);
}

#[test]
fn edits_to_files_open_in_another_window_are_refused_even_when_not_attached() {
    let ws = workspace("lsp-windows-unattached-edit");
    let mut winc = Winc::new(None, None);
    let file = ws.dir.join("short.rs");
    let a = window(&mut winc, &ws, &ws.dir, &file);
    winc.app(a).enable_lsp(ws.key.clone());
    wait(&mut winc, |winc| diagnosed(winc.app(a)));
    // 第二个窗口打开重命名会修改的文本文件：该文件不由语言服务器提供功能。
    let b = winc.add_detached(blank_app(false));
    let other = ws.dir.join("a.txt");
    winc.app(b).open_path(&other);
    winc.app(b).run(winc_editor::Command::Insert("x".into()));
    winc.settle_for_test();
    assert!(!winc.app(b).editor.active().unwrap().lsp_attached());

    let app = winc.app(a);
    app.jump_to(0, 5, 0);
    app.show_lsp_rename();
    wait(&mut winc, |winc| winc.app(a).lsp_renaming());
    winc.app(a)
        .run(winc_editor::Command::Insert("renamed".into()));
    winc.app(a).commit_lsp_rename();
    let failed = |app: &App| {
        (app.jumps.name_hint.as_ref()).is_some_and(|hint| hint.text == t!("lsp-edit-failed"))
    };
    wait(&mut winc, |winc| failed(winc.app(a)));
    let text = |app: &App| {
        app.editor
            .active()
            .unwrap()
            .text()
            .rope()
            .unwrap()
            .to_string()
    };
    assert!(text(winc.app(a)).starts_with("fn main("));
    assert_eq!(winc.app(a).editor.documents.len(), 1);
    assert!(text(winc.app(b)).starts_with("xfn main("));
    finish(winc, ws);
}

#[test]
fn a_document_returns_to_its_own_server_when_the_reused_one_stops() {
    let (mut winc, ws, a, b) = shared_windows("lsp-windows-reuse-stop");
    let id = winc.app(b).editor.active().unwrap().id;
    let own = ServerKey {
        root: ws.dir.join("crates/core"),
        ..ws.key.clone()
    };
    winc.app(a).stop_lsp(&ws.key, false);
    winc.settle_for_test();
    assert_eq!(winc.app(b).lsp_probed_server(id), Some(&own));
    wait(&mut winc, |winc| !winc.lsp_running_for_test());
    let idle = t!("lsp-idle-name", server = "fake-ls");
    assert_eq!(winc.app(b).lsp_status(), Some(idle));
    // 从状态栏重新给出的启用提示针对文档自己的服务器。
    assert!(winc.app(b).reoffer_lsp(id));
    let offered = winc.app(b).notices.cards().iter().any(|notice| {
        matches!(&notice.action, Some(crate::app::NoticeAction::EnableLsp(key)) if *key == own)
    });
    assert!(offered);

    // 包含它的服务器再次运行后，文档重新改用该服务器。
    winc.app(a).enable_lsp(ws.key.clone());
    wait(&mut winc, |winc| diagnosed(winc.app(b)));
    assert_eq!(winc.app(b).lsp_probed_server(id), Some(&ws.key));
    assert_eq!(starts(&ws.trace), 2);
    finish(winc, ws);
}

#[test]
fn a_restart_requested_by_a_closed_window_passes_to_the_remaining_user() {
    let (mut winc, ws, a, b) = shared_windows("lsp-windows-restart-close");
    let blank = winc.add_detached(blank_app(false));
    winc.app(a).stop_lsp(&ws.key, true);
    winc.app(a).request_close_window();
    winc.settle_for_test();
    assert_eq!(winc.keys(), [b, blank]);
    wait(&mut winc, |winc| diagnosed(winc.app(b)));
    assert_eq!(starts(&ws.trace), 2);

    // 最后一个使用者关闭后服务器关闭，已关闭的窗口不再算作使用者。
    winc.app(b).request_close_window();
    winc.settle_for_test();
    wait(&mut winc, |winc| !winc.lsp_running_for_test());
    std::fs::remove_dir_all(ws.dir).unwrap();
}

#[test]
fn a_server_still_shutting_down_starts_again_when_enabled() {
    let ws = workspace("lsp-windows-reopen");
    let mut winc = Winc::new(None, None);
    let file = ws.dir.join("short.rs");
    let a = window(&mut winc, &ws, &ws.dir, &file);
    let blank = winc.add_detached(blank_app(false));
    winc.app(a).enable_lsp(ws.key.clone());
    wait(&mut winc, |winc| diagnosed(winc.app(a)));
    winc.app(a).request_close_window();
    winc.settle_for_test();
    assert_eq!(winc.keys(), [blank]);

    // 关闭握手完成之前重新打开同一目录：状态栏仍可给出启用提示（本次运行已询问过，不自动
    // 给出），启用后旧进程退出时重新启动。
    let b = window(&mut winc, &ws, &ws.dir, &file);
    let id = winc.app(b).editor.active().unwrap().id;
    assert!(winc.app(b).reoffer_lsp(id));
    let offered = winc.app(b).notices.cards().iter().any(|notice| {
        matches!(&notice.action, Some(crate::app::NoticeAction::EnableLsp(key)) if *key == ws.key)
    });
    assert!(offered);
    winc.app(b).run_top_notice_action();
    wait(&mut winc, |winc| diagnosed(winc.app(b)));
    assert_eq!(starts(&ws.trace), 2);
    finish(winc, ws);
}

#[test]
fn a_silenced_project_is_not_served_by_an_outer_server() {
    let ws = workspace("lsp-windows-silenced");
    let mut winc = Winc::new(None, None);
    let a = window(&mut winc, &ws, &ws.dir, &ws.dir.join("short.rs"));
    winc.app(a).enable_lsp(ws.key.clone());
    wait(&mut winc, |winc| diagnosed(winc.app(a)));
    let member = ws.dir.join("crates/core");
    let b = winc.add_detached(blank_app(false));
    let app = winc.app(b);
    app.state.lsp_ignored.push(member.clone());
    app.config.lsp_enabled = Some(true);
    (app.config.lsp_commands).insert("rust".into(), vec![ws.command.clone()]);
    app.open_path(&member);
    app.open_path(&member.join("src/lib.rs"));
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    winc.settle_for_test();
    winc.poll_lsp_for_test();
    let own = ServerKey {
        root: member.clone(),
        ..ws.key.clone()
    };
    assert_eq!(winc.app(b).lsp_probed_server(id), Some(&own));
    assert!(!winc.app(b).editor.active().unwrap().lsp_attached());
    let uri = winc_lsp::file_uri(&member.join("src/lib.rs")).unwrap();
    assert!(opened_and_closed(&ws.trace, &uri).is_empty());
    finish(winc, ws);
}

#[test]
fn a_window_linked_before_the_server_is_ready_follows_its_stop() {
    let ws = workspace("lsp-windows-early-link");
    let mut winc = Winc::new(None, None);
    let a = window(&mut winc, &ws, &ws.dir, &ws.dir.join("short.rs"));
    winc.app(a).enable_lsp(ws.key.clone());
    // 服务器尚未就绪时第二个窗口改用它，此时还没有关联任何文档。
    let member = ws.dir.join("crates/core");
    let b = window(&mut winc, &ws, &member, &member.join("src/lib.rs"));
    let id = winc.app(b).editor.active().unwrap().id;
    assert_eq!(winc.app(b).lsp_probed_server(id), Some(&ws.key));
    winc.app(a).stop_lsp(&ws.key, false);
    winc.settle_for_test();
    let own = ServerKey {
        root: member,
        ..ws.key.clone()
    };
    assert_eq!(winc.app(b).lsp_probed_server(id), Some(&own));
    finish(winc, ws);
}

#[test]
fn edit_requests_queued_for_a_closing_window_are_answered() {
    // 名称中的 `lsp-stale-edit` 使测试服务器在执行命令 0.5 秒后才发来编辑请求。
    let (mut winc, ws, _, b) = shared_windows("lsp-stale-edit-windows");
    let blank = winc.add_detached(blank_app(false));
    winc.app(b).jump_to(0, 7, 0);
    winc.app(b).show_lsp_actions();
    wait(&mut winc, |winc| {
        winc.app(b).overlays.context_menu.is_some()
    });
    winc.app(b).run_menu_command(MenuCommand::LspApplyAction(0));
    wait(&mut winc, |_| {
        methods(&ws.trace)
            .iter()
            .any(|m| m == "workspace/executeCommand")
    });
    // 编辑请求已交给第二个窗口、尚未处理时该窗口关闭。
    std::thread::sleep(Duration::from_secs(1));
    let shared = std::rc::Rc::clone(&winc.app(blank).link.shared);
    shared.lsp.borrow_mut().drain(None);
    winc.app(b).request_close_window();
    winc.settle_for_test();
    wait(&mut winc, |_| {
        let frames = std::fs::read_to_string(&ws.trace).unwrap_or_default();
        frames.contains(r#""id":"apply-1","result":{"applied":false"#)
    });
    finish(winc, ws);
}
