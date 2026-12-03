//! Replay: the start picker, the floating transport and the chart's cutoff.
//!
//! The session runs on the active chart's loaded history. The chart keeps every bar and shows
//! only those the cursor completed, so stepping forward reveals the bars one at a time.

use super::core::Direction;
use super::layout::Region;
use super::{Action, Terminal};
use chrono::{DateTime, TimeDelta, Utc};
use egui::{Color32, pos2};
use egui_charts::services::UserSettings;
use egui_charts::ui::floating_replay_control::{FloatingReplayControl, ReplayControlAction};
use egui_charts::ui::replay::{
    ReplayAction, ReplayController, ReplayStartAction, ReplayStartPicker, paint_start_line,
};
use egui_charts::ui::top_toolbar::TopToolbarAction;
use egui_charts::widget::{ChartEvent, ChartPointer, SeriesId};

#[derive(Default)]
pub(super) struct State {
    /// The session on the chart's history, `None` while choosing where it starts.
    controller: Option<ReplayController>,
    control: FloatingReplayControl,
    start: ReplayStartPicker,
    /// Waiting for a click on a chart bar to choose the start.
    selecting: bool,
    /// The chart's crosshair, which lasts while the pointer rests, as the cut line does.
    hover: Option<ChartPointer>,
    /// The slot the history came from; a symbol or interval change stops the session.
    slot: usize,
}

impl Terminal {
    pub(super) fn replay_init(&mut self) {}

    pub(super) fn replay_poll(&mut self, _ctx: &egui::Context) {}

    pub(super) fn replay_show(&mut self, ui: &mut egui::Ui, region: Region) {
        if region != Region::Chart {
            return;
        }
        let ctx = ui.ctx().clone();
        self.update_replay_hover();
        if self.replay.selecting
            && let Some(time) = self.replay_click()
        {
            self.start_replay(Some(time));
        }
        if self.replay.selecting {
            self.paint_start(ui);
        }
        let start = self.replay.start.show(&ctx);
        if start != ReplayStartAction::None {
            self.apply_replay_start(start);
        }
        match &self.replay.controller {
            Some(replay) => {
                let (playing, speed) = (replay.state.is_playing(), replay.state.speed.multiplier());
                let (bar, total) = (replay.state.curr_bar, replay.state.total_bars);
                self.replay.control.sync_from(true, playing, speed, bar, total);
            }
            None => {
                let speed = self.replay.control.state.speed;
                self.replay.control.sync_from(false, false, speed, 0, 0);
            }
        }
        self.replay.control.set_selecting(self.replay.selecting);
        self.replay.control.set_can_resume(false);
        let action = self.replay.control.show(&ctx);
        if action != ReplayControlAction::None {
            ctx.request_repaint();
            self.perform_replay_control(action);
        }
    }

    pub(super) fn replay_perform(&mut self, action: Action) -> Option<Action> {
        match action {
            Action::TopToolbar(TopToolbarAction::ToggleReplay) => self.toggle_replay(),
            Action::Replay(action) => self.perform_replay_control(action),
            Action::ReplayStart(action) => self.apply_replay_start(action),
            action => return Some(action),
        }
        None
    }

    pub(super) fn replay_settings(&mut self, _settings: &mut UserSettings, _direction: Direction) {}

    pub(super) fn replay_modal(&self) -> bool {
        self.replay.start.is_open
    }

    /// Starts choosing a start with a chart click, or stops the session, like the reference's
    /// Replay button.
    fn toggle_replay(&mut self) {
        if self.replay.controller.is_some() && self.replay.control.is_user_dismissed() {
            self.replay.control.show_control();
        } else if self.replay.controller.is_some() || self.replay.selecting {
            self.stop_replay();
        } else {
            self.apply_replay_start(ReplayStartAction::SelectBar);
        }
    }

    fn apply_replay_start(&mut self, action: ReplayStartAction) {
        match action {
            ReplayStartAction::None | ReplayStartAction::Resume => {}
            ReplayStartAction::SelectBar => {
                self.replay.selecting = true;
                self.replay_active = true;
                // The click chooses the start instead of drawing.
                self.chart_mut().drawings_mut().set_active_tool(None);
                self.chart_mut().drain_events().for_each(drop);
                let symbol = self.chart().symbol().to_owned();
                self.replay.control.set_symbol(&symbol);
                self.replay.control.show_control();
            }
            ReplayStartAction::SelectDate => {
                self.replay
                    .start
                    .open(self.chart().bars(SeriesId::MAIN).last().map(|bar| bar.time));
            }
            ReplayStartAction::First => self.start_replay_index(0),
            ReplayStartAction::Random => {
                let bars = self.chart().bars(SeriesId::MAIN).len().max(1);
                let seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |elapsed| elapsed.subsec_nanos() as usize);
                self.start_replay_index(seed % bars);
            }
            ReplayStartAction::Date(time) => self.start_replay(Some(time)),
            _ => {}
        }
    }

    /// The time of the bar clicked while choosing a start.
    fn replay_click(&self) -> Option<DateTime<Utc>> {
        self.chart_events.iter().find_map(|(slot, event)| match event {
            ChartEvent::Click {
                position: pointer, ..
            } if *slot == self.active => pointer.time,
            _ => None,
        })
    }

    /// Keeps the chart's crosshair, which a resting pointer stops reporting.
    fn update_replay_hover(&mut self) {
        let moved = self
            .chart_events
            .iter()
            .rev()
            .find_map(|(slot, event)| match event {
                ChartEvent::CrosshairMoved(pointer) if *slot == self.active => {
                    Some(pointer.clone())
                }
                _ => None,
            });
        if let Some(pointer) = moved {
            self.replay.hover = pointer;
        }
    }

    /// Marks the cut the click would make, as the reference does: a line through the bar under
    /// the pointer and the history after it muted.
    fn paint_start(&self, ui: &egui::Ui) {
        let Some(pointer) = &self.replay.hover else {
            return;
        };
        let Some(time) = pointer.time else {
            return;
        };
        let chart = self.chart();
        let plot = chart.get_chart_mapping().rect;
        if !plot.contains(pointer.pos) {
            return;
        }
        let Some(x) = chart
            .time_to_index(time)
            .and_then(|index| chart.index_to_x(index))
        else {
            return;
        };
        let painter = ui.painter();
        // The veil matches the chart's own background, at 40% so the future stays readable.
        let shade = chart.config().background_color;
        painter.rect_filled(
            egui::Rect::from_min_max(pos2(x, plot.top()), plot.max),
            0.0,
            Color32::from_rgba_unmultiplied(shade.r(), shade.g(), shade.b(), 102),
        );
        paint_start_line(painter, plot, pos2(x, pointer.pos.y));
    }

    fn start_replay_index(&mut self, index: usize) {
        let time = self
            .chart()
            .bars(SeriesId::MAIN)
            .get(index)
            .map(|bar| bar.time);
        self.start_replay(time);
    }

    /// Starts a paused session on the bar closed at `time`, or on the last loaded bar.
    fn start_replay(&mut self, time: Option<DateTime<Utc>>) {
        let symbol = self.chart().symbol().to_owned();
        let bars = self.chart().bars(SeriesId::MAIN);
        if bars.is_empty() {
            self.toast("Replay needs loaded history");
            return;
        }
        let clock = self.chart().bar_clock();
        let mut replay =
            ReplayController::new(bars.to_vec(), Vec::new()).with_symbol(symbol.clone());
        replay.handle_action(ReplayAction::EnterReplayMode);
        replay.handle_action(ReplayAction::SetSpeed(self.replay.control.state.speed));
        if let Some(time) = time {
            replay.seek_cutoff(time + TimeDelta::nanoseconds(1), &clock);
        } else {
            replay.handle_action(ReplayAction::JumpToEnd);
        }
        self.replay.slot = self.active;
        self.replay.controller = Some(replay);
        self.replay.selecting = false;
        self.replay_active = true;
        self.replay.control.set_symbol(&symbol);
        self.replay.control.show_control();
        self.apply_replay_cutoff();
        // Replayed prices differ from the live view, so the scale follows the window.
        self.charts[self.replay.slot].reset_chart_view();
        self.request_repaint();
    }

    /// Shows only the bars the replay cursor completed.
    fn apply_replay_cutoff(&mut self) {
        let Some(replay) = &self.replay.controller else {
            return;
        };
        let chart = &mut self.charts[self.replay.slot];
        let clock = chart.bar_clock();
        chart.set_replay_time(replay.cutoff(&clock));
    }

    fn perform_replay_control(&mut self, action: ReplayControlAction) {
        // A jump may land far from the shown bars; forward steps keep the view.
        let jump = matches!(
            &action,
            ReplayControlAction::GoToStart
                | ReplayControlAction::GoToEnd
                | ReplayControlAction::StepBackward
                | ReplayControlAction::PreviousBar
        );
        match action {
            ReplayControlAction::None => return,
            ReplayControlAction::Start(start) => return self.apply_replay_start(start),
            // Without a session the bar is only there to choose a start.
            ReplayControlAction::Stop | ReplayControlAction::Close
                if self.replay.controller.is_none() =>
            {
                return self.stop_replay();
            }
            ReplayControlAction::SetSpeed(speed) if self.replay.controller.is_none() => {
                return self.replay.control.set_speed(speed);
            }
            ReplayControlAction::Close => {
                self.replay.selecting = false;
                self.replay.control.dismiss();
                return;
            }
            ReplayControlAction::Stop => return self.stop_replay(),
            action => {
                let Some(replay) = self.replay.controller.as_mut() else {
                    return;
                };
                match replay_action(action) {
                    Some(action) => replay.handle_action(action),
                    // No finer source is loaded, so the interval selector is never offered.
                    None => return,
                }
            }
        }
        if let Some(replay) = &mut self.replay.controller {
            replay.update();
            let playing = replay.state.is_playing();
            self.replay.control.set_playing(playing);
        }
        self.replay_active = self.replay.controller.is_some();
        self.apply_replay_cutoff();
        if jump {
            self.charts[self.replay.slot].reset_chart_view();
        }
        self.request_repaint();
    }

    /// Ends the session, restoring every bar of the chart.
    fn stop_replay(&mut self) {
        if self.replay.controller.take().is_some() {
            for chart in &mut self.charts {
                chart.set_replay_time(None);
            }
        }
        self.replay.selecting = false;
        self.replay.start.is_open = false;
        self.replay.hover = None;
        self.replay_active = false;
        self.replay.control.hide_control();
        self.request_repaint();
    }

    fn request_repaint(&self) {
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }
}

/// The transport action the controller understands, `None` for intents the terminal ignores.
fn replay_action(action: ReplayControlAction) -> Option<ReplayAction> {
    Some(match action {
        ReplayControlAction::Play => ReplayAction::Play,
        ReplayControlAction::Pause => ReplayAction::Pause,
        ReplayControlAction::StepForward | ReplayControlAction::NextBar => ReplayAction::StepForward,
        ReplayControlAction::StepBackward | ReplayControlAction::PreviousBar => {
            ReplayAction::StepBackward
        }
        ReplayControlAction::GoToStart => ReplayAction::JumpToStart,
        ReplayControlAction::GoToEnd => ReplayAction::JumpToEnd,
        ReplayControlAction::SetSpeed(speed) => ReplayAction::SetSpeed(speed),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{SIZE, TestFeed, click, frame};
    use super::*;
    use egui::{Event, Pos2, RawInput, Rect, Shape, Vec2};
    use std::sync::Arc;

    /// The Replay button waits for a bar, cuts the history there and reveals one bar per step.
    #[test]
    fn replay_cuts_at_the_clicked_bar_and_steps_forward() {
        let mut terminal = Terminal::new(Arc::new(TestFeed)).with_symbol("BTCUSD");
        for _ in 0..4 {
            frame(&mut terminal, SIZE, vec![]);
        }
        let all = terminal.chart().bars(SeriesId::MAIN).len();
        assert!(all > 100, "loaded history");
        terminal.run(Action::TopToolbar(TopToolbarAction::ToggleReplay));
        frame(&mut terminal, SIZE, vec![]);
        assert!(terminal.replay.selecting, "Replay waits for a bar");
        let centre = terminal.chart().get_chart_mapping().rect.center();
        click(&mut terminal, SIZE, centre);
        frame(&mut terminal, SIZE, vec![]);
        assert!(!terminal.replay.selecting, "the click starts the session");
        assert!(terminal.replay_active);
        let shown = terminal.chart().bars(SeriesId::MAIN).len();
        assert!(shown < all, "the future is hidden");
        terminal.perform_replay_control(ReplayControlAction::StepForward);
        frame(&mut terminal, SIZE, vec![]);
        assert!(
            terminal.chart().bars(SeriesId::MAIN).len() > shown,
            "a step reveals one bar"
        );
        terminal.perform_replay_control(ReplayControlAction::Stop);
        frame(&mut terminal, SIZE, vec![]);
        assert!(!terminal.replay_active);
        assert_eq!(terminal.chart().bars(SeriesId::MAIN).len(), all);
    }

    /// Choosing a start marks the cut: a line through the hovered bar with the future muted.
    #[test]
    fn choosing_a_start_draws_the_cut_and_mutes_the_future() {
        let mut terminal = Terminal::new(Arc::new(TestFeed)).with_symbol("BTCUSD");
        for _ in 0..4 {
            frame(&mut terminal, SIZE, vec![]);
        }
        terminal.run(Action::TopToolbar(TopToolbarAction::ToggleReplay));
        frame(&mut terminal, SIZE, vec![]);
        let plot = terminal.chart().get_chart_mapping().rect;
        frame(&mut terminal, SIZE, vec![Event::PointerMoved(plot.center())]);
        let shapes = shapes(&mut terminal, SIZE, vec![]);
        let cut = shapes
            .iter()
            .find_map(|shape| match shape {
                Shape::LineSegment { points, stroke }
                    if (points[0].x - points[1].x).abs() < 0.01
                        && stroke.color == terminal.theme.ui.accent =>
                {
                    Some(points[0].x)
                }
                _ => None,
            })
            .expect("the cut line follows the pointer");
        assert!(plot.left() <= cut && cut <= plot.right());
        let bg = terminal.chart().config().background_color;
        let veiled = Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), 102);
        let rect = shapes
            .iter()
            .find_map(|shape| match shape {
                Shape::Rect(rect) if rect.fill == veiled => Some(rect.rect),
                _ => None,
            })
            .expect("the future is muted");
        assert!((rect.left() - cut).abs() < 0.5 && rect.right() == plot.right());
    }

    /// One frame's painted shapes.
    fn shapes(terminal: &mut Terminal, size: Vec2, events: Vec<Event>) -> Vec<Shape> {
        let ctx = terminal.ctx.clone().unwrap();
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(ctx.input(|input| input.time) + 0.1),
            ..Default::default()
        };
        raw.events = events;
        let output = ctx.run_ui(raw, |ui| {
            terminal.show(ui);
        });
        let shapes = output
            .shapes
            .iter()
            .map(|clipped| clipped.shape.clone())
            .collect();
        output.drop_without_applying_deltas();
        shapes
    }
}
