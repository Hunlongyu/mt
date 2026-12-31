//! A local left-button surface. Only the matcher is shared with desktop gestures.
use super::*;
use crate::gestures::{Action, Config, Outcome, Point as Sample, Stroke, TRAIL_RGB, arrows};
use nsh_core::canvas::{LineCap, LineJoin};
use std::time::Instant;

fn trail(points: &[Sample], scale: f32) -> Painter {
    let at = |p: Sample| (p.x as f32 / scale, p.y as f32 / scale);
    let (x, y) = at(points[0]);
    let mut pen = Painter::new()
        .fill_color(rgb(TRAIL_RGB))
        .stroke_color(rgb(TRAIL_RGB))
        .line_width(2.0)
        .line_join(LineJoin::Round)
        .line_cap(LineCap::Round)
        .begin_path()
        .arc(x, y, 3.5, 0.0, std::f32::consts::TAU)
        .fill()
        .begin_path()
        .move_to(x, y);
    for &p in &points[1..] {
        let (x, y) = at(p);
        pen = pen.line_to(x, y);
    }
    // Use a span near the tip rather than the last noisy pixel for the arrow.
    let (x, y) = at(*points.last().unwrap());
    for &p in points.iter().rev().skip(1) {
        let (a, b) = at(p);
        let length = (x - a).hypot(y - b);
        if length >= 9.0 {
            let (u, v) = ((x - a) / length, (y - b) / length);
            pen = pen
                .move_to(x - 8.0 * u + 4.0 * v, y - 8.0 * v - 4.0 * u)
                .line_to(x, y)
                .line_to(x - 8.0 * u - 4.0 * v, y - 8.0 * v + 4.0 * u);
            break;
        }
    }
    pen.stroke()
}

fn action_color(action: Action) -> AdaptiveColor {
    match action {
        Action::Delete | Action::CloseWindow | Action::CloseTab => DANGER,
        Action::NoOp => MUTED,
        _ => INK,
    }
}

#[derive(Clone, PartialEq)]
struct Feedback {
    path: String,
    title: String,
    detail: String,
    color: AdaptiveColor,
}

impl Feedback {
    fn message(title: &str) -> Self {
        Self {
            title: title.into(),
            path: String::new(),
            detail: String::new(),
            color: MUTED,
        }
    }

    fn analyze(config: &Config, process: &str, points: &[Sample], scale: f32) -> Self {
        let Ok(process) = crate::gestures::process_name(process) else {
            return Self::message("请输入程序文件名，例如 chrome.exe");
        };
        let threshold = config.effective_threshold(scale);
        let (analysis, matched) = config.analyze_at(points, &process, threshold);
        let path = analysis
            .path
            .or_else(|| crate::gestures::record_path(points, threshold));
        let mut result = Self::message("未匹配");
        result.path = path.as_deref().map(arrows).unwrap_or_default();
        if !process.is_empty() && !config.permits(&process, false) {
            result.detail = config
                .restriction(&process)
                .unwrap_or("没有适用的手势规则")
                .into();
        } else if let Some(rule) = matched {
            result.title = rule.label();
            result.color = action_color(rule.action);
            let scope = if rule.process.is_empty() {
                "匹配全局规则"
            } else if config.binding(&rule.path, "").is_some() {
                if rule.action == Action::NoOp {
                    "此程序已停用该全局手势"
                } else {
                    "程序规则覆盖全局规则"
                }
            } else {
                "匹配指定程序的规则"
            };
            result.detail = format!("匹配度 {} 分  ·  {}", analysis.score, scope);
        } else {
            // A rejected stroke can still perfectly match a shorter prefix.
            // Showing that prefix's score would imply an action was accepted.
            result.detail = analysis.reason.into();
        }
        result
    }
}

pub(super) fn pad(config: Signal<Config>) -> impl IntoElement {
    let process = signal(String::new());
    let error = signal("");
    let sample = signal(None::<Result<(Vec<Sample>, f32), &'static str>>);
    let feedback = computed(move || {
        if !error.get().is_empty() {
            return Feedback::message(error.get());
        }
        let name = process.get();
        sample.with(|sample| match sample {
            None => Feedback {
                path: arrows("39"),
                title: "试着画一个 V".into(),
                detail: "按住左键试画，松开查看结果。不会执行动作。".into(),
                color: MUTED,
            },
            Some(Err(message)) => Feedback::message(message),
            Some(Ok((points, scale))) => {
                config.with(|c| Feedback::analyze(c, &name, points, *scale))
            }
        })
    });
    let hint = view()
        .gap_1()
        .w_full()
        .items_center()
        .justify_center()
        .child(
            text(move || feedback.with(|f| f.path.clone()))
                .text_size(px(21.0))
                .text_color(ACCENT),
        )
        .child(
            text(move || feedback.with(|f| f.title.clone()))
                .max_w_full()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || feedback.with(|f| f.color))
                .text_size(px(17.0)),
        )
        .child(
            text(move || feedback.with(|f| f.detail.clone()))
                .text_center()
                .text_size(px(13.0))
                .text_color(MUTED),
        );
    let example = move |path: &'static str| {
        let binding = computed(move || {
            let name = process.with(|s| crate::gestures::process_name(s).ok())?;
            config.with(|c| {
                c.binding(path, &name)
                    .map(|r| (r.label(), action_color(r.action)))
            })
        });
        view()
            .flex_row()
            .items_center()
            .min_w(px(0.0))
            .gap_2()
            .child(text(arrows(path)).text_color(ACCENT).text_size(px(17.0)))
            .child(
                text(move || binding.get().map_or_else(|| "未设置".to_owned(), |b| b.0))
                    .truncate()
                    .min_w(px(0.0))
                    .text_color(move || binding.get().map_or(MUTED, |b| b.1))
                    .text_size(px(13.0)),
            )
    };
    view()
        .flex_1()
        .min_h(px(0.0))
        .gap_2()
        .child(
            view()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .child(text("模拟程序").text_size(px(13.0)))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(program_picker(process, error)),
                ),
        )
        .child(surface(config, hint, move |result| {
            error.set("");
            sample.set(Some(result.map(|(points, scale)| (points.to_vec(), scale))));
        }))
        .child(
            view()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .gap_3()
                .child(
                    text("留空试画全局规则")
                        .text_size(px(12.0))
                        .text_color(MUTED),
                )
                .child(view().flex_1().min_w(px(0.0)))
                .child(example("39"))
                .child(view().w(px(1.0)).h(px(14.0)).bg(LINE))
                .child(example("3")),
        )
}

/// Both recording and practice use physical pointer samples and a local
/// responder. The callback only receives a completed stroke, never a command.
pub(super) fn surface(
    config: Signal<Config>,
    hint: impl IntoElement,
    done: impl Fn(Result<(&[Sample], f32), &'static str>) + Copy + 'static,
) -> View {
    let owner = Owner::current();
    let stroke = stored(None::<Stroke>);
    let scale = stored(1.0_f32);
    let pending = stored(None::<Spawned<()>>);
    let drawing = signal(false);
    let painter = signal_with(Painter::new(), SignalEquals::Never);
    let position = move |e: &ResponderEvent| Sample {
        x: (e.location.x.0 * scale.get()).round() as i32,
        y: (e.location.y.0 * scale.get()).round() as i32,
    };
    let stop_timer = move || {
        if let Some(task) = pending.replace(None) {
            task.cancel();
        }
    };
    let clear = move |message: &'static str| {
        stroke.replace(None);
        painter.set(Painter::new());
        drawing.set(false);
        done(Err(message));
    };
    let update = move |e: &ResponderEvent, release: bool| {
        let Some(mut path) = stroke.replace(None) else {
            return;
        };
        let timeout = config.with_untracked(|c| c.timeout_ms);
        let before = path.points.len();
        path.sample(position(e), Instant::now(), timeout);
        if !release
            && path.points.len() == before
            && before > 1
            && path.outcome() != Outcome::Cancelled
        {
            stroke.replace(Some(path));
            return;
        }
        stop_timer();
        if path.outcome() == Outcome::Cancelled {
            clear(if path.points.len() >= crate::gestures::MAX_SAMPLES {
                "轨迹过长，请缩短后重画"
            } else {
                "停顿过久，请重新绘制"
            });
            return;
        }
        painter.set(trail(&path.points, scale.get()));
        if release {
            drawing.set(false);
            if path.outcome() == Outcome::Click {
                done(Err("请按住左键拖动"));
            } else {
                done(Ok((&path.points, scale.get())));
            }
        } else {
            stroke.replace(Some(path));
            if timeout > 0 {
                pending.replace(Some(owner.run(|| {
                    set_timeout(Duration::from_millis(timeout.into()), move || {
                        pending.replace(None);
                        clear("停顿过久，请重新绘制");
                    })
                })));
            }
        }
    };

    view()
        .flex_1()
        .min_h(px(0.0))
        .window_drag(false)
        .cursor(Cursor::Crosshair)
        .rounded(RADIUS)
        .border_1()
        .border_color(move || if drawing.get() { ACCENT } else { LINE })
        .overflow_hidden()
        .bg(SURFACE)
        .claim_touches(TouchClaim::on_start())
        .keep_touches(true)
        .on_responder_grant(move |e: &ResponderEvent| {
            scale.replace(pixel_ratio().max(1.0));
            stroke.replace(Some(Stroke::begin(position(e), Instant::now())));
            drawing.set(true);
            update(e, false);
        })
        .on_responder_move(move |e: &ResponderEvent| update(e, false))
        .on_responder_release(move |e: &ResponderEvent| update(e, true))
        .on_responder_terminate(move |_: &ResponderEvent| {
            stop_timer();
            clear("已取消，请重新绘制");
        })
        .child(
            canvas(painter)
                .flex_1()
                .pointer_events(nsh_core::PointerEvents::None)
                .opacity(move || if drawing.get() { 1.0_f32 } else { 0.0 })
                .transition_opacity()
                .duration(move || {
                    if drawing.get() {
                        0.0
                    } else {
                        motion(180).as_millis() as f32
                    }
                }),
        )
        .child(
            view()
                .absolute()
                .inset(px(0.0))
                .px_3()
                .gap_1()
                .items_center()
                .justify_center()
                .pointer_events(nsh_core::PointerEvents::None)
                .opacity(move || if drawing.get() { 0.0_f32 } else { 1.0 })
                .child(hint),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn practice_reports_process_override_score_and_rejection() {
        let path = [
            Sample { x: 10, y: 10 },
            Sample { x: 10, y: 120 },
            Sample { x: 130, y: 120 },
        ];
        let feedback = |name| Feedback::analyze(&Config::default(), name, &path, 1.0);
        assert_eq!(feedback("").title, "关闭窗口");
        assert_eq!(feedback("Chrome.EXE").title, "关闭标签页");
        assert!(feedback("chrome.exe").detail.contains("匹配度"));
        let short = Feedback::analyze(
            &Config::default(),
            "",
            &[path[0], Sample { x: 15, y: 11 }],
            1.0,
        );
        assert_eq!(short.title, "未匹配");
        assert!(!short.detail.is_empty());
        let partial = Feedback::analyze(
            &Config::default(),
            "",
            &[
                path[0],
                Sample { x: 120, y: 120 },
                Sample { x: 131, y: 109 },
            ],
            1.0,
        );
        assert_eq!(partial.title, "未匹配");
        assert_eq!(partial.detail, "右上回折未完成");
    }

    #[test]
    fn practice_explains_exclusions_and_explicit_overrides() {
        let path = [Sample { x: 0, y: 0 }, Sample { x: 100, y: 100 }];
        let mut config = Config::default();
        let feedback = |c: &Config| Feedback::analyze(c, "App.EXE", &path, 1.0);
        config.allowed.push("other.exe".into());
        assert!(feedback(&config).detail.contains("允许名单"));
        config.allowed.push("app.exe".into());
        config.excluded.push("app.exe".into());
        assert!(feedback(&config).detail.contains("排除名单"));
        config.excluded.clear();
        config
            .rules
            .push(crate::gestures::Rule::new("3", Action::NoOp, "app.exe").unwrap());
        assert!(feedback(&config).detail.contains("已停用"));
    }
}
