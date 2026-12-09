//! `layout` 的测试：命中的区域取靠前一条。

use super::*;

#[test]
fn hit_takes_the_first_region_under_the_point() {
    let regions = [
        (Rect::new(0.0, 0.0, 10.0, 10.0), 'a'),
        (Rect::new(5.0, 5.0, 10.0, 10.0), 'b'),
    ];
    assert_eq!(hit(&regions, 7.0, 7.0), Some('a'));
    assert_eq!(hit(&regions, 12.0, 12.0), Some('b'));
    assert_eq!(hit(&regions, 30.0, 30.0), None);
}

/// 结束标点不放在行首，开始括号不留在行尾；每个字符按 1 个单位宽计算。
#[test]
fn wrapped_text_keeps_punctuation_with_its_neighbours() {
    for (text, width, lines) in [
        ("你好，世界。", 2.0, &["你", "好，", "世", "界。"][..]),
        ("运行（测试）完成", 3.0, &["运行", "（测", "试）完", "成"]),
        (
            "已开启「Python」插件",
            9.0,
            &["已开启", "「Python」插", "件"],
        ),
    ] {
        let wrapped = wrap::wrap_text(text, width, |s| s.chars().count() as f32);
        assert_eq!(wrapped, lines, "{text}");
    }
}
