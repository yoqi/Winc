//! 滚轮与触控板的滚动：换算滚动量（按住 `Alt` 时鼠标滚轮加快）、按手势锁定方向、鼠标滚轮的
//! 过渡，以及按屏幕刷新安排绘制。
//!
//! 按住主修饰键时的缩放与调整字号在 `input/mouse.rs` 中处理，其余的滚轮事件交给
//! [`App::on_wheel`] 或带手势信息的 [`App::scroll_by_wheel`]。

use super::*;

use winit::event::{MouseScrollDelta, TouchPhase};

use crate::app::animation::ease_out;

/// 非 Windows 系统上鼠标滚轮一格滚动的行数，横向滚动时为字符数。
///
/// macOS 与 Linux 窗口接口不提供每格行数与字符数的系统查询，统一取桌面常见默认值 3（与 Windows
/// 默认设置一致），避免横向每格固定 120 逻辑像素在窄视图或 VNC 触控板步进下一格跳到行尾。
#[cfg(not(windows))]
const WHEEL_LINES: u32 = 3;

/// X11 无 `XIScrollClass` 的指针（如 `TigerVNC`、`noVNC`）上，同一滚轮按钮按下与松开的最大配对间隔。
///
/// `winit` 在 X11 上将按钮 4..=7 的 `XI_ButtonPress` 与紧随其后的 `XI_ButtonRelease` 都转换为整格
/// `MouseWheel` 事件，使每步滚动翻倍；配对消重只忽略成对到达的第二次事件。
const X11_WHEEL_RELEASE_GAP: Duration = Duration::from_millis(10);

/// 按住 `Alt`（`⌥`）转动鼠标滚轮时每格滚动距离的倍数。
///
/// 取自调参：每格 3 行时加倍为 15 行，仍少于一屏的行数，连续转动时经过的内容不会整屏跳过。
const FAST_WHEEL: f32 = 5.0;

/// 两次触控板滚动事件的间隔超过该值时视为新的手势（毫秒）。
///
/// 取自调参：用于没有手势阶段信息的事件，远长于手势进行中相邻事件的间隔。
pub(in crate::app) const WHEEL_GESTURE_GAP: Duration = Duration::from_millis(150);

/// 最近一次触控板或触摸滚动之后保持逐帧绘制的时长（毫秒）。
///
/// 长于 60 Hz 屏幕的一帧（16.7 毫秒）：事件按刷新的节奏送达时，手势进行中显示链接不在两次事件
/// 之间暂停；手势结束后在 120 Hz 屏幕上至多多绘制 3 帧。
const SCROLL_INPUT_HOLD: Duration = Duration::from_millis(20);

/// 鼠标滚轮一段过渡的基础时长，取跳转式滚动的时长。
///
/// 同方向连续滚动时，新一段的时长为此值与上一段已运行时间之和，速度不在每格之间从零重新开始。
const WHEEL_GLIDE_DURATION: Duration = crate::app::animation::SCROLL_GLIDE;

/// 锁定或切换触控板滚动方向所需的最小近期位移（逻辑像素）。
///
/// 取自调参：过滤双指落指与抬手时的亚像素抖动，避免初始微小偏移误锁整个手势的滚动方向。
const AXIS_LOCK_MIN: f32 = 3.0;

/// 触控板同一手势中途切换滚动方向所需的主次方向近期位移之比。
///
/// 取自调参：偏角不足约 63° 的斜向抖动保持原方向（长行在竖直滚动时不左右晃动），明确转向另一轴时
/// 无需抬指即可在上下与左右滚动之间切换。
const AXIS_SWITCH_RATIO: f32 = 2.0;

/// 统计触控板近期双轴位移的指数衰减时间常数（毫秒）。
///
/// 取自调参：覆盖两至三帧的输入间隔，使双轴合并上报（macOS、Wayland）与拆成两条事件上报
/// （Windows `WM_MOUSEWHEEL`/`WM_MOUSEHWHEEL`、X11 `XInput2`）具有一致的方向判定。
const AXIS_WINDOW: Duration = Duration::from_millis(40);

/// 触控板手势锁定的滚动方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
    /// 只横向滚动。
    Horizontal,
    /// 只竖直滚动。
    Vertical,
}

impl Axis {
    /// 返回位移 (`dx`, `dy`) 的主方向；两者相等时取竖直方向。
    fn of(dx: f32, dy: f32) -> Axis {
        if dy.abs() >= dx.abs() {
            Axis::Vertical
        } else {
            Axis::Horizontal
        }
    }

    /// 只保留位移 (`dx`, `dy`) 中本方向的分量。
    pub(in crate::app) fn keep(self, dx: f32, dy: f32) -> (f32, f32) {
        match self {
            Axis::Vertical => (0.0, dy),
            Axis::Horizontal => (dx, 0.0),
        }
    }
}

/// 鼠标滚轮的过渡状态：一次或连续多格滚动的距离分多帧完成。
///
/// 开始时记下滚动的区域，各帧都滚动该区域；鼠标移到其他区域后不改变。
#[derive(Debug, Clone)]
pub struct WheelGlide {
    /// 本段过渡的起点到目标的总距离（横，纵），单位为逻辑像素。
    distance: (f32, f32),
    /// 本段已经应用的比例（缓出之后），取值 0 到 1。
    applied: f32,
    /// 本段过渡的开始时刻；同方向续接时为上一帧的时刻。
    started: Instant,
    /// 本段过渡的时长；同方向续接时随上一段已运行的时间延长。
    duration: Duration,
    /// 上一帧应用距离的时刻，续接新一段时作为起点。
    sampled: Instant,
    /// 滚动的区域。
    pub(crate) target: ScrollTarget,
    /// 开始时鼠标的位置（逻辑像素），见 [`App::scroll_target_by`]。
    pub(crate) origin: (f32, f32),
    /// 是否按住 `Shift`：竖直滚动按横向处理。
    pub(crate) shift: bool,
    /// 开始时的前台窗格：在其他窗格上滚动时临时换到前台的那个。
    pub(crate) pane: winc_editor::panes::PaneId,
}

impl WheelGlide {
    /// 返回尚未完成的距离（横，纵）（逻辑像素）。
    fn rest(&self) -> (f32, f32) {
        let left = 1.0 - self.applied;
        (self.distance.0 * left, self.distance.1 * left)
    }

    /// 同方向的新滚动到达时，把尚未完成的距离与新距离合并，并从上一帧的位置继续。
    ///
    /// 新一段的时长包含上一段已经运行的时间，见 [`WHEEL_GLIDE_DURATION`]。方向相反、切换到另一轴或
    /// 上一段已经结束（没有余下的距离）时返回 `false`，由调用方从当前画面位置开始新一段过渡。
    fn extend(&mut self, delta: (f32, f32)) -> bool {
        let left = self.rest();
        if left.0 * delta.0 + left.1 * delta.1 <= 0.0 {
            return false;
        }
        let ran = self.sampled.saturating_duration_since(self.started);
        self.distance = (left.0 + delta.0, left.1 + delta.1);
        self.applied = 0.0;
        self.started = self.sampled;
        self.duration = WHEEL_GLIDE_DURATION + ran;
        true
    }

    /// 在时刻 `now` 应用本帧应滚动的距离，返回该距离以及过渡是否已经结束。
    fn take_step(&mut self, now: Instant) -> ((f32, f32), bool) {
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        let progress = (elapsed / self.duration.as_secs_f32()).min(1.0);
        let applied = ease_out(progress);
        let fraction = applied - self.applied;
        self.applied = applied;
        self.sampled = now;
        let delta = (self.distance.0 * fraction, self.distance.1 * fraction);
        (delta, progress >= 1.0)
    }
}

/// `delta` 本身是否为触控板等高精度连续滚动输入。
///
/// - `PixelDelta` 来自 macOS 触控板、Magic Mouse 或 Wayland 触控板。
/// - 非 macOS 平台（Windows 高精度触控板的 `WM_MOUSEWHEEL`/`WM_MOUSEHWHEEL`、X11 `XInput2` 平滑滚动）
///   的触控板以带小数的 `LineDelta` 上报；macOS 的物理鼠标滚轮慢滚时也会上报小数 `LineDelta`，因此
///   在 macOS 上仍只把 `PixelDelta` 视为触控板。
fn is_precise_delta(delta: MouseScrollDelta) -> bool {
    match delta {
        MouseScrollDelta::PixelDelta(_) => true,
        MouseScrollDelta::LineDelta(x, y) => {
            !cfg!(target_os = "macos") && (x.fract() != 0.0 || y.fract() != 0.0)
        }
    }
}

/// 滚轮与触控板滚动的状态。
#[derive(Default)]
pub struct Wheel {
    /// 鼠标滚轮滚动的过渡状态；没有进行中的过渡时为 `None`。
    pub(crate) glide: Option<WheelGlide>,
    /// 调整字号时累计的滚动量（档），满一档调整一次。
    pub(in crate::app) zoom: f32,
    /// 双指捏合调整字号时累计的缩放量（相对变化），满一档调整一次。
    pub(in crate::app) pinch: f32,
    /// 当前的触控板手势是否用于调整字号。
    pub(in crate::app) zooming: bool,
    /// 上一次触控板滚动事件的时刻，用于区分两次手势。
    pub(in crate::app) pixel_at: Option<Instant>,
    /// 当前事件或进行中的手势是否来自触控板（`PixelDelta` 或非 macOS 上的高精度 `LineDelta`）。
    pub(in crate::app) precise: bool,
    /// 进行中的触控板手势是否由高精度 `LineDelta` 发起：手势未超时期间偶发的整数采样仍归入该手势。
    precise_line: bool,
    /// 当前触控板手势锁定的方向；手势位移尚未超过 [`AXIS_LOCK_MIN`] 时为 `None`。
    pub(crate) axis: Option<Axis>,
    /// 触控板手势近期的（横，纵）位移幅值（逻辑像素），按 [`AXIS_WINDOW`] 衰减。
    recent: (f32, f32),
    /// 上一次更新 `recent` 的时刻。
    recent_at: Option<Instant>,
    /// 当前触控板手势是否开始于可以滚动的语言提示卡片上；只有这样的手势滚动卡片。
    pub(in crate::app) on_tip: bool,
    /// 最近一次触控板或触摸滚动的时刻，见 [`SCROLL_INPUT_HOLD`]。
    pub(in crate::app) input_at: Option<Instant>,
    /// 编辑区横向滚动中尚未体现在滚动位置上的距离（逻辑像素）。
    pub(in crate::app) carry_x: f64,
    /// X11 滚轮按钮（4..=7）按下事件登记的待配对松开事件：（整格位移，到达时刻）。
    x11_release: Option<((f32, f32), Instant)>,
}

impl Wheel {
    /// 判断时刻 `now` 到达的 X11 滚轮事件 `delta` 是否为按钮 4..=7 成对的 `XI_ButtonRelease` 重复事件。
    ///
    /// 仅对整格单轴单位位移 `(±1, 0)` / `(0, ±1)` 配对：首次到达记下并放行，[`X11_WHEEL_RELEASE_GAP`]
    /// 内再次收到相同位移时判定为对应的松开事件并清除记录（使紧接其后的下一格按下仍正常放行）。
    pub(in crate::app) fn take_x11_button_release(
        &mut self,
        delta: MouseScrollDelta,
        now: Instant,
    ) -> bool {
        let MouseScrollDelta::LineDelta(x, y) = delta else {
            self.x11_release = None;
            return false;
        };
        let unit = matches!((x, y), (0.0, 1.0 | -1.0) | (1.0 | -1.0, 0.0));
        if !unit {
            self.x11_release = None;
            return false;
        }
        if let Some((prev, at)) = self.x11_release
            && prev == (x, y)
            && now.saturating_duration_since(at) <= X11_WHEEL_RELEASE_GAP
        {
            self.x11_release = None;
            return true;
        }
        self.x11_release = Some(((x, y), now));
        false
    }
    /// 重置触控板手势的方向锁定与近期位移统计。
    pub(in crate::app) fn reset_axis(&mut self) {
        self.axis = None;
        self.recent = (0.0, 0.0);
        self.recent_at = None;
    }

    /// 根据时刻 `now` 收到的位移 (`dx`, `dy`)（逻辑像素）更新并返回本次触控板滚动的主方向。
    ///
    /// 落指初期总位移不足 [`AXIS_LOCK_MIN`] 时不锁定方向，防止亚像素抖动误锁；锁定后忽略小幅的交叉轴
    /// 偏移，明确转向另一方向（超过 [`AXIS_SWITCH_RATIO`] 倍且达到 [`AXIS_LOCK_MIN`]）时切换到新方向。
    pub(in crate::app) fn choose_axis(&mut self, dx: f32, dy: f32, now: Instant) -> Axis {
        let decay = self.recent_at.map_or(0.0, |at| {
            let dt = now.saturating_duration_since(at).as_secs_f32();
            (-dt / AXIS_WINDOW.as_secs_f32()).exp()
        });
        self.recent = (
            self.recent.0 * decay + dx.abs(),
            self.recent.1 * decay + dy.abs(),
        );
        self.recent_at = Some(now);
        let (rx, ry) = self.recent;
        match self.axis {
            None => {
                let major = Axis::of(rx, ry);
                if rx.hypot(ry) >= AXIS_LOCK_MIN {
                    self.axis = Some(major);
                    major
                } else if (dx, dy) != (0.0, 0.0) {
                    Axis::of(dx, dy)
                } else {
                    major
                }
            }
            Some(Axis::Vertical) => {
                if rx >= AXIS_LOCK_MIN && rx > ry * AXIS_SWITCH_RATIO {
                    self.axis = Some(Axis::Horizontal);
                    Axis::Horizontal
                } else {
                    Axis::Vertical
                }
            }
            Some(Axis::Horizontal) => {
                if ry >= AXIS_LOCK_MIN && ry > rx * AXIS_SWITCH_RATIO {
                    self.axis = Some(Axis::Vertical);
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                }
            }
        }
    }
}

impl App {
    /// X11 窗口上过滤 `winit` 因滚轮按钮（4..=7）松开而重复发出的第二次滚轮事件。
    pub(in crate::app) fn drop_x11_wheel_release(&mut self, delta: MouseScrollDelta) -> bool {
        #[cfg(all(unix, not(target_os = "macos")))]
        if self
            .window
            .handle
            .as_ref()
            .is_some_and(|w| !crate::wayland::is_wayland(w))
        {
            return self
                .scroll
                .wheel
                .take_x11_button_release(delta, Instant::now());
        }
        let _ = delta;
        false
    }

    /// 记录一次滚轮事件 `delta` 的手势阶段 `phase`，返回是否开始了新的触控板手势。
    ///
    /// 触控板的事件带 `TouchPhase::Started`，或与上一事件的间隔超过 [`WHEEL_GESTURE_GAP`] 时为新
    /// 手势，此时解除方向的锁定。鼠标滚轮的事件返回 `false`。
    pub(in crate::app) fn note_wheel_gesture(
        &mut self,
        delta: MouseScrollDelta,
        phase: TouchPhase,
    ) -> bool {
        let now = Instant::now();
        let within_gap = self
            .scroll
            .wheel
            .pixel_at
            .is_some_and(|at| now.saturating_duration_since(at) <= WHEEL_GESTURE_GAP);
        let is_touchpad = match delta {
            MouseScrollDelta::PixelDelta(_) => {
                self.scroll.wheel.precise_line = false;
                true
            }
            MouseScrollDelta::LineDelta(..) if is_precise_delta(delta) => {
                self.scroll.wheel.precise_line = true;
                true
            }
            MouseScrollDelta::LineDelta(..) => {
                if !within_gap {
                    self.scroll.wheel.precise_line = false;
                }
                self.scroll.wheel.precise_line && within_gap
            }
        };
        self.scroll.wheel.precise = is_touchpad;
        if !is_touchpad {
            return false;
        }
        let last = self.scroll.wheel.pixel_at.replace(now);
        let fresh = phase == TouchPhase::Started
            || last.is_none_or(|at| now.saturating_duration_since(at) > WHEEL_GESTURE_GAP);
        if fresh {
            self.scroll.wheel.reset_axis();
        }
        fresh
    }

    /// 处理滚轮事件 `delta`：滚动鼠标所在区域对应的内容，每个事件只按位移较大的方向滚动。
    ///
    /// 用于没有手势信息的来源（触摸滚动）；窗口的滚轮事件经 [`Self::scroll_by_wheel`] 处理。
    pub(in crate::app) fn on_wheel(&mut self, delta: MouseScrollDelta) {
        if self.lsp_tip_wheel(delta) {
            return;
        }
        self.dismiss_hover_card();
        self.scroll_by_wheel(delta, false);
    }

    /// 处理滚轮事件 `delta`：滚动鼠标所在区域对应的内容。
    ///
    /// `gesture` 为 `true` 时触控板的滚动抑制副方向的抖动，并在明确转向时切换上下/左右方向（见
    /// [`Wheel::choose_axis`]）；鼠标滚轮按每个事件的主方向。鼠标滚轮的整格滚动分多帧完成
    /// （[`WheelGlide`]），触控板的滚动量立即生效。
    pub(in crate::app) fn scroll_by_wheel(&mut self, delta: MouseScrollDelta, gesture: bool) {
        self.dismiss_hint();
        self.dismiss_lsp_hover();
        let precise = is_precise_delta(delta) || (gesture && self.scroll.wheel.precise);
        let discrete_line = matches!(delta, MouseScrollDelta::LineDelta(..)) && !precise;
        let scale = self
            .frame
            .renderer
            .as_ref()
            .map_or(1.0, |renderer| renderer.scale());
        let (dx, dy) = match delta {
            MouseScrollDelta::LineDelta(x, y) => {
                let (step_x, step_y) = self.wheel_step();
                let speed = if discrete_line {
                    self.wheel_speed()
                } else {
                    1.0
                };
                (x * step_x * speed, y * step_y * speed)
            }
            MouseScrollDelta::PixelDelta(p) => (p.x as f32 / scale, p.y as f32 / scale),
        };
        // 鼠标位于全屏查看的图上时，滚动用于平移或缩放图，不再传给被遮住的预览。
        if self.diagram_view_wheel(dx, dy) {
            self.pace_wheel_frame();
            return;
        }
        let now = Instant::now();
        if precise {
            self.scroll.wheel.input_at = Some(now);
        }
        // 触控板滚动时常伴有少量交叉轴位移；按近期位移锁定主方向并允许明确转向，避免长行在竖直
        // 滚动时左右抖动，同时支持单次双指手势顺畅进行上下、左右滚动。
        let axis = if gesture && precise {
            self.scroll.wheel.choose_axis(dx, dy, now)
        } else {
            Axis::of(dx, dy)
        };
        let (dx, dy) = axis.keep(dx, dy);

        let origin = self.pointer.mouse;
        let target = self.scroll_target_at(origin.0, origin.1);
        // 滚轮和触控板由用户直接控制：该区域的跳转过渡停在屏幕上显示的位置，从该位置继续。
        self.settle_glide_of(target);
        self.scroll.fling = None;
        if discrete_line && self.wheel_glides(delta) && self.next_wheel_glide() {
            self.start_wheel_glide((dx, dy));
        } else {
            let shift = self.wheel_shift(dx, discrete_line);
            self.scroll_target_by(target, origin, shift, (dx, dy));
        }
        self.pace_wheel_frame();
    }

    /// 是否把竖直滚动按横向处理：按住 `Shift` 转动鼠标滚轮，或鼠标滚轮直接指向水平滚动栏。
    ///
    /// 只用于离散鼠标滚轮（`discrete_line`）。触控板本身支持双指横向与纵向滚动，手指离开后仍持续
    /// 发出惯性滚动事件；此时按 `⇧Tab` 等组合键或指针移过底部水平滚动栏，惯性滚动不会被误转为横向。
    fn wheel_shift(&self, dx: f32, discrete_line: bool) -> bool {
        if !discrete_line || dx != 0.0 {
            return false;
        }
        self.pointer.modifiers.shift_key()
            || self
                .hovered_scrollbar()
                .is_some_and(crate::app::ScrollArea::horizontal)
    }

    /// 鼠标滚轮每格滚动距离的倍数：按住 `Alt`（`⌥`）时为 [`FAST_WHEEL`]，否则为 1。
    ///
    /// 只用于鼠标滚轮，触控板不加倍，原因同 [`Self::wheel_shift`]。终端中不加倍：滚轮可能上报给
    /// 终端中的程序，修饰键的含义由程序决定。
    fn wheel_speed(&self) -> f32 {
        let (x, y) = self.pointer.mouse;
        if self.pointer.modifiers.alt_key() && !self.terminal_contains(x, y) {
            FAST_WHEEL
        } else {
            1.0
        }
    }

    /// 是否对滚动量 `delta` 使用过渡：仅限鼠标滚轮的整格滚动。
    ///
    /// 不足一格的滚动来自高精度设备，例如 Windows 的高精度触控板，事件已足够密集。鼠标位于终端时
    /// 不使用过渡：终端把每格滚动转换为发给程序的按键，不可拆分。
    pub(in crate::app) fn wheel_glides(&self, delta: MouseScrollDelta) -> bool {
        if self.scroll.wheel.precise || is_precise_delta(delta) {
            return false;
        }
        let MouseScrollDelta::LineDelta(x, y) = delta else {
            return false;
        };
        let (mouse_x, mouse_y) = self.pointer.mouse;
        (x.abs() >= 1.0 || y.abs() >= 1.0) && !self.terminal_contains(mouse_x, mouse_y)
    }

    /// 鼠标滚轮滚动一格的距离（逻辑像素），依次为横向和竖直。
    ///
    /// - 终端中为 3 行：每行作为一次滚轮事件发给终端中的程序。
    /// - Windows 上为系统设置的行数与字符数；设置为一次滚动一屏时为编辑区的一屏。
    /// - macOS 与其他系统上为 3 行、横向 3 个字符（`WHEEL_LINES`），每行一个编辑区行高、每字符一个字宽。
    pub(in crate::app) fn wheel_step(&self) -> (f32, f32) {
        let (x, y) = self.pointer.mouse;
        if self.terminal_contains(x, y) {
            return (
                self.metrics.terminal_cell * 3.0,
                self.fonts.terminal_line_height * 3.0,
            );
        }
        #[cfg(windows)]
        let (rows, chars) = crate::windows::wheel_scroll_amounts();
        #[cfg(not(windows))]
        let (rows, chars) = (Some(WHEEL_LINES), Some(WHEEL_LINES));
        let line = self.fonts.line_height;
        let cell = self.metrics.cell;
        let page_y = (self.layout.text.h - line).max(line);
        let page_x = (self.layout.text.w - cell).max(cell);
        let x = chars.map_or(page_x, |chars| chars as f32 * cell);
        let y = rows.map_or(page_y, |rows| rows as f32 * line);
        (x, y)
    }

    /// 是否对鼠标滚轮（及 X11/VNC 步进式触控板事件）使用平滑滚动过渡。
    ///
    /// 开启平滑滚动（`editor.smoothScrolling`）与界面动画、且存在系统窗口时使用过渡：macOS 与
    /// Windows 在有显示链接时跟随屏幕刷新，Linux（Wayland 帧回调 / X11 刷新间隔调度）按窗口的
    /// `frame_interval` 均匀推进各帧。
    fn next_wheel_glide(&self) -> bool {
        #[cfg(any(target_os = "macos", windows))]
        let follows_refresh = self.frame.display_link.is_some();
        #[cfg(not(any(target_os = "macos", windows)))]
        let follows_refresh = true;
        follows_refresh
            && self.smooth_scrolling()
            && self.window.handle.is_some()
            && self.animations_on()
    }

    /// 鼠标滚轮是否平滑滚动（`editor.smoothScrolling`，没写时为是）。
    pub(in crate::app) fn smooth_scrolling(&self) -> bool {
        self.config.smooth_scrolling != Some(false)
    }

    /// 在鼠标所在的区域追加滚动距离 `delta`（逻辑像素）。
    ///
    /// 进行中的过渡滚动同一区域且方向相同时，从当前画面位置继续并累积目标；方向相反时从当前
    /// 位置重新开始。滚动其他区域时，未完成的距离立即作用于原来的区域，原来的区域在另一个
    /// 窗格里时丢掉。
    fn start_wheel_glide(&mut self, delta: (f32, f32)) {
        let origin = self.pointer.mouse;
        let target = self.scroll_target_at(origin.0, origin.1);
        let shift = self.wheel_shift(delta.0, true);
        let now = Instant::now();
        let pane = self.editor.panes.focused;
        let mut continued = false;
        if let Some(mut glide) = self.scroll.wheel.glide.take().filter(|g| g.pane == pane) {
            let same_place = glide.target == target && glide.shift == shift;
            if same_place && glide.extend(delta) {
                self.scroll.wheel.glide = Some(glide);
                continued = true;
            } else if !same_place {
                self.scroll_target_by(glide.target, glide.origin, glide.shift, glide.rest());
            }
        }
        if !continued {
            self.scroll.wheel.glide = Some(WheelGlide {
                distance: delta,
                applied: 0.0,
                started: now,
                duration: WHEEL_GLIDE_DURATION,
                sampled: now,
                target,
                origin,
                shift,
                pane,
            });
        }
        self.request_redraw();
    }

    /// 应用本帧对应的滚动距离，绘制前调用；过渡结束时清除过渡状态。
    ///
    /// 记下的区域已不可滚动时（切换了标签页、关闭了面板）丢弃余下的距离。
    pub(in crate::app) fn advance_wheel_glide(&mut self) {
        let Some(pane) = self.scroll.wheel.glide.as_ref().map(|g| g.pane) else {
            return;
        };
        if pane != self.editor.panes.focused {
            // 在其他窗格上开始的：换到那个窗格里继续滚。
            let known = self.panes.rects.iter().any(|r| r.id == pane);
            if known {
                self.with_pane(pane, Self::step_wheel_glide);
            } else {
                self.scroll.wheel.glide = None;
            }
            return;
        }
        self.step_wheel_glide();
    }

    /// 应用本帧的一段滚动距离。
    fn step_wheel_glide(&mut self) {
        let Some(glide) = &mut self.scroll.wheel.glide else {
            return;
        };
        let (target, origin, shift) = (glide.target, glide.origin, glide.shift);
        let now = Instant::now();
        let (delta, done) = glide.take_step(now);
        let gone = self.scroll_target_at(origin.0, origin.1) != target;
        if done || gone {
            self.scroll.wheel.glide = None;
        }
        if !gone {
            self.scroll_target_by(target, origin, shift, delta);
        }
    }

    /// 是否在触控板或触摸滚动之后的 [`SCROLL_INPUT_HOLD`] 之内，需要继续逐帧绘制。
    pub(in crate::app) fn scroll_input_live(&self) -> bool {
        (self.scroll.wheel.input_at).is_some_and(|at| at.elapsed() < SCROLL_INPUT_HOLD)
    }

    /// 把滚轮事件引起的绘制推迟到下一次屏幕刷新，每次刷新最多绘制一帧。
    ///
    /// winit 收到重绘请求后在处理完当前事件时绘制，不等待屏幕刷新。滚轮事件与刷新不同步时，
    /// 部分刷新周期绘制两帧，部分周期没有新帧，滚动出现抖动。没有显示链接（macOS 14 以下，或
    /// Windows 上无法启动其线程）或窗口不可见时不推迟。
    pub(in crate::app) fn pace_wheel_frame(&mut self) {
        #[cfg(any(target_os = "macos", windows))]
        if self.frame.display_link.is_some() && !self.unseen() {
            self.frame.dirty = false;
            self.retry_frame(Instant::now());
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        if self.window.handle.is_some() && !self.unseen() {
            if self.frame.next_frame.is_some() {
                self.frame.dirty = false;
            } else if self.scroll.wheel.glide.is_some() {
                self.frame.dirty = false;
                self.retry_frame(Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_glide(distance: (f32, f32), started: Instant) -> WheelGlide {
        WheelGlide {
            distance,
            applied: 0.0,
            started,
            duration: WHEEL_GLIDE_DURATION,
            sampled: started,
            target: ScrollTarget::Nothing,
            origin: (0.0, 0.0),
            shift: false,
            pane: winc_editor::panes::Panes::default().focused,
        }
    }

    #[test]
    fn landing_jitter_does_not_block_horizontal_two_finger_swipe() {
        let mut wheel = Wheel::default();
        let t0 = Instant::now();
        // 双指落指时的亚像素纵向抖动不会锁死为纵向。
        assert_eq!(wheel.choose_axis(0.0, -0.6, t0), Axis::Vertical);
        assert_eq!(wheel.axis, None);
        // 随后双指左右滑动，正常锁定为横向。
        let axis = wheel.choose_axis(-18.0, -0.4, t0 + Duration::from_millis(8));
        assert_eq!(axis, Axis::Horizontal);
        assert_eq!(wheel.axis, Some(Axis::Horizontal));
    }

    #[test]
    fn vertical_swipe_suppresses_cross_axis_drift_including_split_events() {
        let mut wheel = Wheel::default();
        let t0 = Instant::now();
        // 模拟 Windows/X11 将一次偏斜的双指纵向滑动拆成纵向和横向两条事件先后上报。
        assert_eq!(wheel.choose_axis(0.0, -24.0, t0), Axis::Vertical);
        assert_eq!(wheel.choose_axis(-4.0, 0.0, t0), Axis::Vertical);
        assert_eq!(
            wheel.choose_axis(0.0, -20.0, t0 + Duration::from_millis(16)),
            Axis::Vertical
        );
        assert_eq!(
            wheel.choose_axis(-3.5, 0.0, t0 + Duration::from_millis(16)),
            Axis::Vertical
        );
    }

    #[test]
    fn single_two_finger_gesture_can_switch_between_vertical_and_horizontal() {
        let mut wheel = Wheel::default();
        let t0 = Instant::now();
        // 先上下滑动。
        assert_eq!(wheel.choose_axis(0.5, -24.0, t0), Axis::Vertical);
        // 不抬指直接改为左右滑动，方向随之切换为横向。
        assert_eq!(
            wheel.choose_axis(-20.0, -0.5, t0 + Duration::from_millis(60)),
            Axis::Horizontal
        );
        assert_eq!(
            wheel.choose_axis(-22.0, 0.0, t0 + Duration::from_millis(76)),
            Axis::Horizontal
        );
        // 再次改为上下滑动，方向切回纵向。
        assert_eq!(
            wheel.choose_axis(0.0, 26.0, t0 + Duration::from_millis(140)),
            Axis::Vertical
        );
    }

    #[test]
    fn wheel_glide_accumulates_same_direction_and_restarts_on_axis_or_reverse() {
        let t0 = Instant::now();
        let mut glide = sample_glide((-30.0, 0.0), t0);
        let (_, done) = glide.take_step(t0 + Duration::from_millis(20));
        assert!(!done);
        let left_x = glide.rest().0;
        assert!(left_x < 0.0);
        // 同方向连续滚动累加剩余距离，速度平滑延续。
        assert!(glide.extend((-30.0, 0.0)));
        assert!((glide.rest().0 - (left_x - 30.0)).abs() < 1e-4);
        // 反向或正交切换时停止旧过渡，从当前画面位置开始新过渡。
        assert!(!glide.extend((30.0, 0.0)));
        assert!(!glide.extend((0.0, -30.0)));
    }

    #[test]
    fn x11_button_press_release_pairs_are_deduplicated_without_dropping_batches() {
        let mut wheel = Wheel::default();
        let t0 = Instant::now();
        let right = MouseScrollDelta::LineDelta(-1.0, 0.0);
        // 同一批次到达的两次（按下+松开，按下+松开）只放行两次按下。
        assert!(!wheel.take_x11_button_release(right, t0));
        assert!(wheel.take_x11_button_release(right, t0 + Duration::from_micros(50)));
        assert!(!wheel.take_x11_button_release(right, t0 + Duration::from_micros(100)));
        assert!(wheel.take_x11_button_release(right, t0 + Duration::from_micros(150)));
        // 间隔超过配对窗口的两次独立单事件都正常放行。
        let down = MouseScrollDelta::LineDelta(0.0, -1.0);
        assert!(!wheel.take_x11_button_release(down, t0 + Duration::from_millis(30)));
        assert!(!wheel.take_x11_button_release(down, t0 + Duration::from_millis(60)));
    }
}
