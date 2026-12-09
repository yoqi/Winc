//! 终端中查找的测试：查找条、匹配的高亮与跳转。

use super::*;

#[test]
fn find_walks_up_from_the_newest_match() {
    let dir = sample_folder("terminal-find");
    let mut app = app_with(&dir.join("short.rs"), false);
    let output: String = (1..=40)
        .map(|i| {
            if i % 10 == 0 {
                format!("Warning {i}\r\n")
            } else {
                format!("ok {i}\r\n")
            }
        })
        .collect();
    let term = show_terminal(&mut app, &output);

    assert!(press(&mut app, &["term"], Char('f')));
    assert_eq!(app.focus, Focus::TerminalFind);
    // 没有辅助进程时取不到回滚缓冲：把本地仿真中的内容交给查找，等同于收到回答。
    let tab = app.terminal.tab().unwrap();
    let (start, end) = tab.history;
    let id = tab.id;
    let (start, lines) = term.history(start, end);
    app.terminal_find_loaded(id, start, lines, true);

    // 回归：每改一次查找的词都同步找完整个回滚缓冲。时间预算为零时每次只找一行，
    // 先找到的是最下面的那一处，选中它，其余的在之后的时间片里补上。
    let field = &mut app.terminal.find.as_mut().unwrap().field;
    field.set_text("warning");
    app.restart_terminal_find();
    let count = |app: &App| app.terminal.find.as_ref().unwrap().matches.len();
    while count(&app) == 0 {
        app.continue_terminal_find(std::time::Duration::ZERO);
    }
    assert_eq!(count(&app), 1);
    assert_eq!(app.terminal.find.as_ref().unwrap().current, Some(0));
    let newest = app.terminal.tab().unwrap().selection.unwrap().anchor;
    // 找完以后当前的仍是同一处，序号随前面补上的匹配后移。
    while app.terminal_find_tick() {}
    let find = app.terminal.find.as_ref().unwrap();
    assert_eq!(find.matches.len(), 4);
    assert_eq!(find.current, Some(3));
    assert_eq!(find.matches[3].0, newest);
    let text = |app: &App| {
        let tab = app.terminal.tab().unwrap();
        tab.selected_text().unwrap().unwrap()
    };
    assert_eq!(text(&app), "Warning");

    // ↩ 往上一处，翻到能看见它；绕到最下面。
    app.terminal_find_step(true);
    app.terminal_find_step(true);
    app.terminal_find_step(true);
    serve(&mut app, &term);
    let tab = app.terminal.tab().unwrap();
    let first = app.terminal.find.as_ref().unwrap().matches[0].0;
    assert_eq!(app.terminal.find.as_ref().unwrap().current, Some(0));
    assert!(first.line >= tab.top() && first.line < tab.top() + tab.rows.len() as u64);
    paint(&mut app);
    app.terminal_find_step(true);
    assert_eq!(app.terminal.find.as_ref().unwrap().current, Some(3));
    // 菜单和命令面板中的查找命令作用于终端。
    app.run_action(crate::keymap::Action::FindPrevious);
    assert_eq!(app.terminal.find.as_ref().unwrap().current, Some(2));
    app.close_terminal_find();
    app.run_action(crate::keymap::Action::Find);
    assert_eq!(app.focus, Focus::TerminalFind);

    // 有大写字母时区分大小写。
    app.edit_field(|f| {
        f.set_text("Warning 2");
        true
    });
    assert_eq!(app.terminal.find.as_ref().unwrap().matches.len(), 1);
    app.close_terminal_find();
    assert_eq!(app.focus, Focus::Terminal);

    std::fs::remove_dir_all(&dir).unwrap();
}

/// 查找的选项和编辑区相同：默认不区分大小写，可以区分、全字、用正则；正则有误时没有结果。
#[test]
fn find_options_change_what_matches() {
    use crate::app::terminal::{FindPart, HeaderHit};
    let mut app = blank_app(true);
    let term = show_terminal(&mut app, "Error errors error\r\nerr0r\r\n");
    assert!(press(&mut app, &["term"], Char('f')));
    let tab = app.terminal.tab().unwrap();
    let (start, end, id) = (tab.history.0, tab.history.1, tab.id);
    let (start, lines) = term.history(start, end);
    app.terminal_find_loaded(id, start, lines, true);
    app.edit_field(|field| {
        field.set_text("error");
        true
    });
    let count = |app: &App| app.terminal.find.as_ref().unwrap().matches.len();
    assert_eq!(count(&app), 3, "默认不区分大小写，大写开头的词也算");

    let press_part = |app: &mut App, part| {
        paint(app);
        let hits = &app.hits.terminal;
        let rect = hits
            .iter()
            .find(|(_, h)| *h == HeaderHit::Find(part))
            .unwrap()
            .0;
        click(app, (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
    };
    press_part(&mut app, FindPart::Case);
    assert_eq!(count(&app), 2);
    press_part(&mut app, FindPart::Word);
    assert_eq!(count(&app), 1);
    press_part(&mut app, FindPart::Word);
    press_part(&mut app, FindPart::Case);
    assert_eq!(count(&app), 3);
    assert_eq!(app.focus, Focus::TerminalFind);

    press_part(&mut app, FindPart::Regex);
    app.edit_field(|field| {
        field.set_text("err.r$");
        true
    });
    assert_eq!(count(&app), 2);
    app.edit_field(|field| {
        field.set_text("(");
        true
    });
    assert_eq!(count(&app), 0);
    assert!(app.terminal.find.as_ref().unwrap().invalid);
    paint(&mut app);
}

/// 软换行的内容拼接后查找，匹配可以跨两行；查找条打开期间的新输出也会被查找，当前匹配保持不变。
#[test]
fn find_covers_wrapped_lines_and_new_output() {
    let mut app = blank_app(true);
    show_terminal(&mut app, "");
    let cols = usize::from(app.terminal_size().cols);
    // 「needle」跨在第一行行尾和第二行行首。
    let wrapped = format!("{}needle\r\n", "x".repeat(cols - 3));
    let mut term = add_tab(&mut app, "zsh", &wrapped);
    assert!(press(&mut app, &["term"], Char('f')));
    app.terminal.find.as_mut().unwrap().loaded = true;
    app.edit_field(|field| {
        field.set_text("needle");
        true
    });
    let find = app.terminal.find.as_ref().unwrap();
    assert_eq!(find.matches.len(), 1);
    let (from, to) = find.matches[0];
    assert_eq!((to.line - from.line, from.col, to.col), (1, cols - 3, 3));
    paint(&mut app);

    // 新输出：重新查找后结果增加，当前匹配保持原位置。
    term.feed(b"needle again\r\n");
    let id = app.terminal.tab().unwrap().id;
    app.terminal_message(FromHelper::Frame {
        tab: id,
        frame: term.take_frame().unwrap(),
    });
    app.terminal_find_tick();
    let find = app.terminal.find.as_ref().unwrap();
    assert_eq!(find.matches.len(), 2);
    assert_eq!(find.matches[find.current.unwrap()], (from, to));

    // 间隔内再次输出：暂不查找，也不逐帧重绘，间隔到期时唤醒一次。
    term.feed(b"needle more\r\n");
    app.terminal_message(FromHelper::Frame {
        tab: id,
        frame: term.take_frame().unwrap(),
    });
    assert!(!app.terminal_find_tick());
    assert_eq!(app.terminal.find.as_ref().unwrap().matches.len(), 2);
    let now = std::time::Instant::now();
    let due = app.terminal_find_wake(now).expect("等到间隔结束");
    assert!(due > now && due <= now + std::time::Duration::from_millis(250));
    assert_eq!(
        app.terminal_find_wake(due),
        None,
        "到期后请求重绘，不再等待"
    );
}
