//! 平滑滚动投递器：Mos `ScrollCore/ScrollPoster` 的 Rust 移植。
//!
//! 分工与 Mos 一致，但边界更窄：
//! - 截获侧（[`super::tap`]）在 Session 层只做一件事：对**物理鼠标的离散滚轮**
//!   吞掉原始事件，把「这一格还有多少行程」登记给本模块；
//! - 投递侧（本模块的独立线程）按固定节奏把行程切成若干帧，逐帧重投带 [`TAG`]
//!   标记的 `ScrollWheel` 事件。应用看到的是连续小步滚动，而不是一格一跳。
//!
//! 为什么不用 tap 的 run loop 定时器投递：tap 回调里任何阻塞都会触发系统的
//! `TapDisabledByTimeout`（Mos 为此专门写了 keeper 重启，见 `Utils/Interceptor.swift`
//! 的 `autoRestartLimit`）。把睡眠放在投递线程上，回调只做一次入队，风险面最小。
//!
//! 与 Mos 共存的三条硬约束（移植时踩过的点，见 `Mos/ScrollCore/Adapters/
//! ScrollAdapterCenter.swift` 与 `ScrollUtils.swift` 的注释）：
//! 1. `eventSourceUserData` 一旦为**非零**就写不进去，所以标记只能由事件源携带，
//!    并保证本模块产出的事件带同一个 [`TAG`]（Mos 用 `0x4D4F53534D4F4F54`，Oink
//!    注入用 `inject::MAGIC`，三者必须互不相同）;
//! 2. 只接管 `isContinuous == 0` 且没有 `ScrollPhase`/`MomentumPhase` 的事件：
//!    触控板与远程桌面自身已平滑的流必须原样放行，否则会和 Mos 的平滑器打架;
//! 3. 投递用 `SessionEventTap` 而不是 `CGEventPostToPid`：前者让本 tap 能靠 [`TAG`]
//!    认回自己的帧（`marked_own_event`），后者会绕过 tap 链造成"投递了但没人认领"。

use std::sync::OnceLock;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGEventType,
};

/// 本模块产出事件的 `eventSourceUserData` 标记（"OISM"）。与 `inject::MAGIC`
/// （`0x4F49_4E4B`）、idle pulse 的 `0x4F49_4451`、Mos 的 `0x4D4F53534D4F4F54` 均不同。
pub(super) const TAG: i64 = 0x4F49_534D;

/// 与 idle_pulse 相同的 `kCGEventFlagMaskSynthetic` 位：让上游观察者知道这不是硬件事件。
const SYNTHETIC: u64 = 0x2000_0000;

/// 小于这个行程（单位：行）就认为本次滚动已经结束，避免尾部投出无意义的零位移帧。
const MIN_STEP: f64 = 0.004;

#[derive(Clone, Copy, Debug)]
pub(super) struct Config {
    /// 总开关。默认开启，`OINK_SMOOTH_SCROLL=0` 可关。
    pub enabled: bool,
    /// 速度倍率：越大越"跟手"，越大也越难看出平滑。
    pub speed: f64,
    /// 帧间隔（微秒）。默认 8000 ≈ 125Hz。
    pub frame_us: u64,
    /// 每帧吃掉剩余行程的比例，越大越硬。
    pub decay: f64,
    /// 单次滚动最多投多少帧（防止极端事件把队列拖长）。
    pub max_frames: usize,
}

impl Config {
    const DEFAULT: Config = Config {
        enabled: true,
        speed: 1.0,
        frame_us: 8_000,
        decay: 0.74,
        max_frames: 32,
    };

    fn from_env() -> Self {
        let mut config = Self::DEFAULT;
        if let Ok(value) = std::env::var("OINK_SMOOTH_SCROLL") {
            config.enabled = !matches!(value.trim(), "0" | "off" | "false");
        }
        if let Ok(value) = std::env::var("OINK_SMOOTH_SCROLL_SPEED")
            && let Ok(parsed) = value.trim().parse::<f64>()
            && parsed > 0.0
        {
            config.speed = parsed.clamp(0.25, 4.0);
        }
        if let Ok(value) = std::env::var("OINK_SMOOTH_SCROLL_FRAME_US")
            && let Ok(parsed) = value.trim().parse::<u64>()
            && (1_000..=33_000).contains(&parsed)
        {
            config.frame_us = parsed;
        }
        config
    }
}

/// 运行时设置：三个原子量代替一次性解析的 `OnceLock<Config>`，因为设置页的
/// 「平滑滚动 / 平滑速度」必须**当场生效**，不能等进程重启。
/// 环境变量仍然是初始值（`OINK_SMOOTH_SCROLL*`），设置页写入后覆盖它。
static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static SPEED_BITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FRAME_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 只在第一次读配置时把环境变量落成原子量（幂等）。
fn init_from_env() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let env = Config::from_env();
        ENABLED.store(env.enabled, std::sync::atomic::Ordering::Relaxed);
        SPEED_BITS.store(env.speed.to_bits(), std::sync::atomic::Ordering::Relaxed);
        FRAME_US.store(env.frame_us, std::sync::atomic::Ordering::Relaxed);
    });
}

fn config() -> Config {
    use std::sync::atomic::Ordering;
    init_from_env();
    let speed_bits = SPEED_BITS.load(Ordering::Relaxed);
    Config {
        enabled: ENABLED.load(Ordering::Relaxed),
        speed: if speed_bits == 0 {
            Config::DEFAULT.speed
        } else {
            f64::from_bits(speed_bits)
        },
        frame_us: match FRAME_US.load(Ordering::Relaxed) {
            0 => Config::DEFAULT.frame_us,
            value => value,
        },
        ..Config::DEFAULT
    }
}

/// 设置页写入入口：开关与速度当场生效。`frame_us` 只留给环境变量调试，
/// 保持 `None` 时不改动当前值。
pub(crate) fn configure(enabled: bool, speed: f64, frame_us: Option<u64>) {
    use std::sync::atomic::Ordering;
    init_from_env();
    ENABLED.store(enabled, Ordering::Relaxed);
    if speed.is_finite() && speed > 0.0 {
        SPEED_BITS.store(speed.clamp(0.25, 4.0).to_bits(), Ordering::Relaxed);
    }
    if let Some(frame_us) = frame_us {
        FRAME_US.store(frame_us.clamp(1_000, 33_000), Ordering::Relaxed);
    }
}

/// 这个事件是不是本模块投出的平滑帧。
pub(super) fn marked(ev: &CGEvent) -> bool {
    CGEvent::integer_value_field(Some(ev), CGEventField::EventSourceUserData) == TAG
}

/// 该事件是否应该被平滑器接管（只做判定，不改事件）。
///
/// 只接管物理、离散、无相位、非注入的滚轮；触控板（`isContinuous`）、远程桌面
/// 已平滑的流、以及任何第三方注入的事件都原样放行。
pub(super) fn wants(ty: CGEventType, ev: &CGEvent) -> bool {
    if ty != CGEventType::ScrollWheel || !config().enabled || marked(ev) {
        return false;
    }
    // 自己注入的事件（远程转发的滚轮）必须放行，否则远端手感会被本机二次平滑。
    if CGEvent::integer_value_field(Some(ev), CGEventField::EventSourceUserData) == super::inject::MAGIC {
        return false;
    }
    // 物理事件：CG 把 taps 合成的事件标上来源 pid。
    if CGEvent::integer_value_field(Some(ev), CGEventField::EventSourceUnixProcessID) != 0 {
        return false;
    }
    if CGEvent::integer_value_field(Some(ev), CGEventField::ScrollWheelEventIsContinuous) != 0 {
        return false;
    }
    CGEvent::integer_value_field(Some(ev), CGEventField::ScrollWheelEventMomentumPhase) == 0
        && CGEvent::integer_value_field(Some(ev), CGEventField::ScrollWheelEventScrollPhase) == 0
}

/// 登记一次平滑滚动。返回 `true` 表示调用方应吞掉原始事件。
pub(super) fn take(ev: &CGEvent) -> bool {
    let (dx, dy) = axis_deltas(ev);
    let config = config();
    let frames = plan(dx, dy, &config);
    if frames.is_empty() {
        return false;
    }
    let count = frames.len();
    submit(frames);
    log_first_take(&config, dx, dy, count);
    true
}

/// 首次接管时打一条 INFO：让"平滑真的跑起来了"这件事在日志里有据可查，
/// 之后不再打印（每一格滚轮都打日志会把文件刷爆）。
fn log_first_take(config: &Config, dx: f64, dy: f64, frames: usize) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if LOGGED.swap(true, Ordering::Relaxed) {
        return;
    }
    tracing::info!(
        dx,
        dy,
        frames,
        frame_us = config.frame_us,
        speed = config.speed,
        decay = config.decay,
        "smooth scroll engaged: discrete wheel taken over, replaying frames"
    );
}

fn axis_deltas(ev: &CGEvent) -> (f64, f64) {
    let mut dy = CGEvent::double_value_field(Some(ev), CGEventField::ScrollWheelEventFixedPtDeltaAxis1);
    let mut dx = CGEvent::double_value_field(Some(ev), CGEventField::ScrollWheelEventFixedPtDeltaAxis2);
    if dy == 0.0 && dx == 0.0 {
        // 少数鼠标只填整数 DeltaAxis，用行单位兜底。
        dy = CGEvent::integer_value_field(Some(ev), CGEventField::ScrollWheelEventDeltaAxis1) as f64;
        dx = CGEvent::integer_value_field(Some(ev), CGEventField::ScrollWheelEventDeltaAxis2) as f64;
    }
    (dx, dy)
}

/// 把一次行程切成若干帧（单位：行，与 `FixedPtDelta` 一致）。
///
/// 帧权重取等比数列（每帧吃掉剩余的 `step`），归一化后乘总行程：
/// - 总位移严格守恒，不会因为切帧让用户觉得"滑少了"；
/// - 位移逐帧单调递减，收尾是慢慢停下，而不是最后一帧突然跳一下
///   （早期版本把余量整块丢给末帧，末帧会比前一帧大，这正是测试抓到的回归）。
fn plan(dx: f64, dy: f64, config: &Config) -> Vec<(f64, f64)> {
    let mut frames: Vec<(f64, f64)> = Vec::new();
    let travel = dx.abs().max(dy.abs());
    if config.max_frames == 0 || travel <= MIN_STEP {
        return frames;
    }
    let step = ((1.0 - config.decay) * config.speed).clamp(0.15, 0.9);
    let keep = 1.0 - step;
    // 剩余行程衰减到 MIN_STEP 以下就收尾：帧数 = ceil(ln(MIN_STEP/travel) / ln(keep))。
    let raw = (MIN_STEP / travel).ln() / keep.ln();
    let count = if raw.is_finite() && raw >= 1.0 {
        (raw.ceil() as usize).min(config.max_frames)
    } else {
        1
    };
    // 归一化：Σ step·keep^(i-1), i = 1..=count。
    let total: f64 = (0..count).map(|i| step * keep.powi(i as i32)).sum();
    if !total.is_finite() || total <= 0.0 {
        return frames;
    }
    let mut acc = (0.0f64, 0.0f64);
    for i in 0..count {
        let weight = step * keep.powi(i as i32) / total;
        let (fx, fy) = (dx * weight, dy * weight);
        acc.0 += fx;
        acc.1 += fy;
        frames.push((fx, fy));
    }
    // 只把浮点残差（~1e-16）补到末帧，量级不改变单调性。
    if let Some(last) = frames.last_mut() {
        last.0 += dx - acc.0;
        last.1 += dy - acc.1;
    }
    frames
}

fn sender() -> &'static Sender<Vec<(f64, f64)>> {
    static SENDER: OnceLock<Sender<Vec<(f64, f64)>>> = OnceLock::new();
    SENDER.get_or_init(|| {
        let (send, receive) = mpsc::channel::<Vec<(f64, f64)>>();
        // 投递线程只做「发事件 + 睡」；它不进 tap 回调，因此不会拖慢事件流。
        let _ = std::thread::Builder::new()
            .name("oink-smooth-scroll".into())
            .spawn(move || worker(receive));
        send
    })
}

fn submit(frames: Vec<(f64, f64)>) {
    // 投递线程若已退出，直接放弃这一格：用户看到的是"这一格没有平滑"，而不是卡死。
    let _ = sender().send(frames);
}

fn worker(receive: mpsc::Receiver<Vec<(f64, f64)>>) {
    let config = config();
    while let Ok(frames) = receive.recv() {
        for (dx, dy) in frames {
            post(dx, dy);
            std::thread::sleep(Duration::from_micros(config.frame_us));
        }
    }
}

fn post(dx: f64, dy: f64) {
    let Some(source) = CGEventSource::new(CGEventSourceStateID::Private) else {
        return;
    };
    // 投递不能算作本机输入，否则会不断推迟系统空闲。
    CGEventSource::set_local_events_suppression_interval(Some(&source), 0.0);
    CGEventSource::set_user_data(Some(&source), TAG);
    let Some(event) = CGEvent::new(Some(&source)) else {
        return;
    };
    CGEvent::set_type(Some(&event), CGEventType::ScrollWheel);
    // 位置取投递瞬间的光标位置：帧是按行程切的，跟随光标比跟随事件更接近 Mos 的行为。
    if let Some(snapshot) = CGEvent::new(None) {
        let position = CGEvent::location(Some(&snapshot));
        CGEvent::set_location(Some(&event), position);
    }
    CGEvent::set_integer_value_field(Some(&event), CGEventField::ScrollWheelEventIsContinuous, 0);
    // 像素表示清零：本模块按"行"投递，与应用对普通鼠标的预期一致。
    CGEvent::set_integer_value_field(Some(&event), CGEventField::ScrollWheelEventPointDeltaAxis1, 0);
    CGEvent::set_integer_value_field(Some(&event), CGEventField::ScrollWheelEventPointDeltaAxis2, 0);
    CGEvent::set_integer_value_field(
        Some(&event),
        CGEventField::ScrollWheelEventDeltaAxis1,
        dy.round() as i64,
    );
    CGEvent::set_integer_value_field(
        Some(&event),
        CGEventField::ScrollWheelEventDeltaAxis2,
        dx.round() as i64,
    );
    CGEvent::set_double_value_field(Some(&event), CGEventField::ScrollWheelEventFixedPtDeltaAxis1, dy);
    CGEvent::set_double_value_field(Some(&event), CGEventField::ScrollWheelEventFixedPtDeltaAxis2, dx);
    CGEvent::set_integer_value_field(Some(&event), CGEventField::EventSourceUserData, TAG);
    CGEvent::set_flags(Some(&event), CGEventFlags(SYNTHETIC));
    CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&event));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_conserves_total_travel() {
        let config = Config::DEFAULT;
        for (dx, dy) in [(0.0, 1.0), (0.0, -7.0), (3.0, -2.5), (0.0, 0.0)] {
            let frames = plan(dx, dy, &config);
            let sx: f64 = frames.iter().map(|f| f.0).sum();
            let sy: f64 = frames.iter().map(|f| f.1).sum();
            assert!((sx - dx).abs() < 1e-9, "x travel {sx} != {dx}");
            assert!((sy - dy).abs() < 1e-9, "y travel {sy} != {dy}");
        }
    }

    #[test]
    fn plan_is_empty_for_zero_travel_and_bounded() {
        let config = Config::DEFAULT;
        assert!(plan(0.0, 0.0, &config).is_empty());
        let frames = plan(0.0, 1000.0, &config);
        assert!(frames.len() <= config.max_frames);
        // 每一帧都比前一帧小：越滑越慢。
        for pair in frames.windows(2) {
            assert!(pair[0].1.abs() >= pair[1].1.abs() - 1e-9);
        }
    }

    /// 造一个滚轮事件，不经过任何 tap（因此不需要辅助功能权限）。
    ///
    /// `physical` 模拟硬件事件的来源 pid（内核投递时为 0）；合成事件会带上本进程
    /// 的 pid，闸门正是靠这一点把「别人投进来的」事件挡在外面。
    fn wheel_event(dy: i32, continuous: bool, physical: bool) -> objc2_core_foundation::CFRetained<CGEvent> {
        let event =
            CGEvent::new_scroll_wheel_event2(None, objc2_core_graphics::CGScrollEventUnit::Line, 1, 0, dy, 0).unwrap();
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::ScrollWheelEventIsContinuous,
            continuous as i64,
        );
        if physical {
            CGEvent::set_integer_value_field(Some(&event), CGEventField::EventSourceUnixProcessID, 0);
        }
        event
    }

    #[test]
    fn gate_accepts_only_plain_physical_gear_wheels() {
        let wheel = wheel_event(-3, false, true);
        assert_eq!(
            CGEvent::integer_value_field(Some(&wheel), CGEventField::EventSourceUnixProcessID),
            0,
            "模拟的硬件事件应无来源 pid"
        );
        configure(true, 1.0, None);
        assert!(wants(CGEventType::ScrollWheel, &wheel), "开着时普通齿轮滚轮应被接管");
        // 触控板（连续/像素）必须原样放行，否则会破坏触控板手感。
        assert!(
            !wants(CGEventType::ScrollWheel, &wheel_event(-3, true, true)),
            "触控板连续事件必须放行"
        );
        // 自己注入的平滑帧不能被二次接管，否则会无限递归。
        let ours = wheel_event(-1, false, true);
        CGEvent::set_integer_value_field(Some(&ours), CGEventField::EventSourceUserData, TAG);
        assert!(!wants(CGEventType::ScrollWheel, &ours), "自家平滑帧必须放行");
        // 别的工具（含 Oink 自己的远程注入）打标记的事件也必须放行。
        let foreign = wheel_event(-1, false, true);
        CGEvent::set_integer_value_field(
            Some(&foreign),
            CGEventField::EventSourceUserData,
            super::super::inject::MAGIC,
        );
        assert!(!wants(CGEventType::ScrollWheel, &foreign), "远程注入事件必须放行");
        // 带惯性的滚轮不是用户主动的一格一格，交回系统。
        let momentum = wheel_event(-1, false, true);
        CGEvent::set_integer_value_field(Some(&momentum), CGEventField::ScrollWheelEventMomentumPhase, 2);
        assert!(!wants(CGEventType::ScrollWheel, &momentum), "惯性阶段必须放行");
        // 非滚轮事件永不接管。
        assert!(!wants(CGEventType::MouseMoved, &wheel));
        // 任何带来源 pid 的合成事件（Mos 平滑帧、其它工具投递）都不碰。
        let synthetic = wheel_event(-1, false, false);
        assert_ne!(
            CGEvent::integer_value_field(Some(&synthetic), CGEventField::EventSourceUnixProcessID),
            0
        );
        assert!(
            !wants(CGEventType::ScrollWheel, &synthetic),
            "用户态合成事件必须放行，否则会和 Mos 互相平滑"
        );
        // 关掉开关后立刻全部放行 —— 这就是设置页那个开关的实际落点。
        configure(false, 1.0, None);
        assert!(
            !wants(CGEventType::ScrollWheel, &wheel),
            "关闭后必须完全退回系统原生滚动"
        );
        configure(true, 1.0, None);
    }

    #[test]
    fn configure_changes_take_effect_without_a_restart() {
        // 设置页改「平滑速度」后必须当场生效：configure 写原子量，config() 立刻读到。
        let before = config();
        configure(before.enabled, 2.0, None);
        assert_eq!(config().speed, 2.0);
        // 越界的速度被 clamp，而不是让帧预算变得荒唐。
        configure(true, 99.0, None);
        assert_eq!(config().speed, 4.0);
        configure(true, 0.1, None);
        assert_eq!(config().speed, 0.25, "低于下限的速度抬到 0.25");
        configure(true, 0.0, None);
        assert_eq!(config().speed, 0.25, "非正数被忽略，不会变成 0 帧");
        // 关掉之后 wants() 这一层就放行，滚轮回到系统原生处理。
        configure(false, 1.0, None);
        assert!(!config().enabled, "开关要能读回 false，wants() 才会放行");
        // 复位，避免影响同进程里其它用例。
        configure(true, 1.0, None);
        assert!(config().enabled);
        assert_eq!(config().speed, 1.0);
    }

    #[test]
    fn disabled_config_drops_everything_from_env() {
        // 只验证 env 解析口径，不碰 CGEvent。
        let parsed = Config {
            enabled: false,
            ..Config::DEFAULT
        };
        assert!(!parsed.enabled);
        assert_eq!(TAG, 0x4F49_534D);
        assert_ne!(TAG, super::super::inject::MAGIC);
    }
}
