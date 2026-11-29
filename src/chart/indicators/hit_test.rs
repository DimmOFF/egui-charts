//! Hit testing for overlay indicators and pane indicators.
//!
//! Detects clicks on indicator lines (SMA, EMA, etc.) on the main chart
//! and on indicator panes (RSI, MACD, etc.).

use super::plots::{candle_geometry, zone_rect};
use super::projection::projection_rect;
use crate::chart::coords::ChartMapping;
use crate::chart::hit_test::{HIT_TOLERANCE, point_to_segment_distance};
use crate::studies::{Indicator, PlotType};
use egui::{Pos2, Rect};

/// Describes which indicator was hit by a click, and at which bar.
#[derive(Clone, Debug)]
pub struct IndicatorHitResult {
    /// Index of the indicator in the registry that was hit
    pub indicator_idx: usize,
    /// Index of the bar where the hit occurred
    pub bar_idx: usize,
}

/// Hit test an overlay indicator
///
/// Returns the hit result if the click position is on or near the indicator line.
pub fn hit_test_indicator<F>(
    click_pos: Pos2,
    indicator: &dyn Indicator,
    indicator_idx: usize,
    visible_range: std::ops::Range<usize>,
    coords: &ChartMapping,
    price_to_y: F,
) -> Option<IndicatorHitResult>
where
    F: Fn(f64) -> f32,
{
    // Only test overlay indicators
    if !indicator.is_overlay() || !indicator.is_visible() {
        return None;
    }

    // Ensure click is within chart area
    if !coords.rect.contains(click_pos) {
        return None;
    }

    if let Some(bar_idx) = crate::chart::rendering::volume_profile::hit_profile(
        click_pos,
        indicator,
        coords,
        &price_to_y,
    ) {
        return Some(IndicatorHitResult {
            indicator_idx,
            bar_idx,
        });
    }

    // A study's own lines and labels are hit whatever its plots show: Pine hides helper plots
    // with `display=display.none` while its drawings stay on the chart.
    #[cfg(feature = "drawings")]
    if let Some(bar_idx) = hit_test_study_drawings(click_pos, indicator, coords, &price_to_y) {
        return Some(IndicatorHitResult {
            indicator_idx,
            bar_idx,
        });
    }

    let line_count = indicator.line_count();

    // Test each line of the indicator
    for line_idx in 0..line_count {
        if !indicator.plot_style(line_idx).visible {
            continue;
        }
        if let Some(bar_idx) = hit_test_indicator_line(
            click_pos,
            indicator,
            line_idx,
            &visible_range,
            coords.rect,
            coords,
            &price_to_y,
        ) {
            return Some(IndicatorHitResult {
                indicator_idx,
                bar_idx,
            });
        }
    }

    None
}

/// Test the geometry painted for one output line.
fn hit_test_indicator_line<F>(
    click_pos: Pos2,
    indicator: &dyn Indicator,
    line_idx: usize,
    visible_range: &std::ops::Range<usize>,
    rect: Rect,
    coords: &ChartMapping,
    value_to_y: F,
) -> Option<usize>
where
    F: Fn(f64) -> f32,
{
    let mut plot = indicator.plot_style(line_idx);
    let bar_spacing = coords.bar_spacing_for_width();
    if !indicator.candles().is_empty() {
        return indicator
            .candles()
            .iter()
            .filter(|candle| candle.plot == line_idx)
            .find_map(|candle| {
                let (body, wick) = candle_geometry(candle, coords, bar_spacing, &value_to_y)?;
                (body.expand(HIT_TOLERANCE).contains(click_pos)
                    || point_to_segment_distance(click_pos, wick[0], wick[1])
                        <= HIT_TOLERANCE + plot.width * 0.5)
                    .then_some(
                        coords
                            .x_to_idx(click_pos.x)
                            .clamp(candle.bars.start, candle.bars.end - 1),
                    )
            });
    }
    if let Some(zone) = indicator
        .zones()
        .iter()
        .filter(|zone| zone.plot == line_idx)
        .find(|zone| {
            zone_rect(
                zone,
                indicator.zones_cover_whole_bars(),
                coords,
                &value_to_y,
            )
            .is_some_and(|rect| rect.expand(HIT_TOLERANCE).contains(click_pos))
        })
    {
        return Some(
            coords
                .x_to_idx(click_pos.x)
                .clamp(zone.bars.start, zone.bars.end - 1),
        );
    }
    if let Some(projection) = indicator
        .projections()
        .iter()
        .filter(|projection| projection.plot == line_idx)
        .find(|projection| {
            projection_rect(projection, coords, &value_to_y)
                .is_some_and(|rect| rect.expand(HIT_TOLERANCE).contains(click_pos))
        })
    {
        return Some(projection.bars.start as usize);
    }
    if plot.plot_type == PlotType::Columns
        || (indicator.is_volume() && plot.plot_type == PlotType::Histogram)
    {
        plot.width = coords.volume_bar_width();
    }
    // Only bars within reach of the click can be hit, so a zoomed-out chart tests a few of them.
    let reach = HIT_TOLERANCE + plot.width + bar_spacing;
    let start = visible_range
        .start
        .max(coords.x_to_idx(click_pos.x - reach).saturating_sub(1));
    let end = visible_range
        .end
        .max(coords.x_to_idx(rect.right()).saturating_add(1))
        .min(coords.x_to_idx(click_pos.x + reach).saturating_add(2));
    for bar in start..end {
        let Some(value) = indicator.plot_value(line_idx, bar) else {
            continue;
        };
        let point = Pos2::new(coords.idx_to_x(bar), value_to_y(value));
        if !point.is_finite() {
            continue;
        }
        let hit = match plot.plot_type {
            PlotType::BackgroundColor => (click_pos.x - point.x).abs() <= bar_spacing * 0.5,
            PlotType::BarColor => false,
            PlotType::Histogram | PlotType::Columns => {
                let baseline = value_to_y(0.0);
                let baseline = if baseline.is_finite() {
                    baseline.clamp(rect.top(), rect.bottom())
                } else {
                    rect.bottom()
                };
                Rect::from_two_pos(
                    Pos2::new(point.x - plot.width * 0.5, baseline),
                    Pos2::new(point.x + plot.width * 0.5, point.y),
                )
                .expand(HIT_TOLERANCE)
                .contains(click_pos)
            }
            PlotType::Area => {
                let Some(next) = indicator.plot_value(line_idx, bar + 1) else {
                    continue;
                };
                let next = Pos2::new(coords.idx_to_x(bar + 1), value_to_y(next));
                if !next.is_finite() || click_pos.x < point.x || click_pos.x > next.x {
                    continue;
                }
                let t = (click_pos.x - point.x) / (next.x - point.x);
                let edge = point.y + t * (next.y - point.y);
                let baseline = value_to_y(0.0);
                let baseline = if baseline.is_finite() {
                    baseline.clamp(rect.top(), rect.bottom())
                } else {
                    rect.bottom()
                };
                (edge.min(baseline)..=edge.max(baseline)).contains(&click_pos.y)
            }
            PlotType::Circles
            | PlotType::Crosses
            | PlotType::TriangleUp
            | PlotType::TriangleDown => click_pos.distance(point) <= plot.width + HIT_TOLERANCE,
            PlotType::Line | PlotType::StepLine => {
                let next = (bar + 1 < end)
                    .then(|| indicator.plot_value(line_idx, bar + 1))
                    .flatten();
                let next = next.map(|v| Pos2::new(coords.idx_to_x(bar + 1), value_to_y(v)));
                let next = next.unwrap_or(point);
                let distance = if plot.plot_type == PlotType::StepLine {
                    let corner = Pos2::new(next.x, point.y);
                    point_to_segment_distance(click_pos, point, corner)
                        .min(point_to_segment_distance(click_pos, corner, next))
                } else {
                    point_to_segment_distance(click_pos, point, next)
                };
                distance <= HIT_TOLERANCE + plot.width * 0.5
            }
        };
        if hit {
            return Some(bar);
        }
    }
    None
}

/// Test the lines and labels a study draws itself, on the chart or in its pane.
#[cfg(feature = "drawings")]
fn hit_test_study_drawings<F>(
    click_pos: Pos2,
    indicator: &dyn Indicator,
    coords: &ChartMapping,
    value_to_y: F,
) -> Option<usize>
where
    F: Fn(f64) -> f32,
{
    if indicator.drawings().is_empty() {
        return None;
    }
    let drawings = super::plots::mapped_drawings(indicator, coords, value_to_y);
    crate::drawings::services::DrawingInteraction::new()
        .hit_test(click_pos, &drawings, "")
        .map(|_| coords.x_to_idx(click_pos.x))
}

/// Hit test a pane indicator (RSI, MACD, etc.)
///
/// Returns the hit result if the click position is on or near the indicator line
/// in a separate indicator pane.
pub fn hit_test_pane_indicator(
    click_pos: Pos2,
    indicator: &dyn Indicator,
    indicator_idx: usize,
    visible_range: std::ops::Range<usize>,
    chart_rect: Rect,
    coords: &ChartMapping,
) -> Option<IndicatorHitResult> {
    let mapped = matches!(indicator.scale(), crate::studies::StudyScale::Shared(_))
        .then(|| crate::chart::rendering::study_mapping(indicator, coords));
    let coords = mapped.as_ref().unwrap_or(coords);
    // Only test non-overlay indicators
    if indicator.is_overlay() || !indicator.is_visible() {
        return None;
    }

    // Ensure click is within chart area
    if !chart_rect.contains(click_pos) {
        return None;
    }

    if let Some(bar_idx) = crate::chart::rendering::volume_profile::hit_profile(
        click_pos,
        indicator,
        coords,
        &|price| coords.price_to_y(price),
    ) {
        return Some(IndicatorHitResult {
            indicator_idx,
            bar_idx,
        });
    }

    let line_count = indicator.line_count();

    let value_to_y = |value| coords.price_to_y(value);

    #[cfg(feature = "drawings")]
    if let Some(bar_idx) = hit_test_study_drawings(click_pos, indicator, coords, &value_to_y) {
        return Some(IndicatorHitResult {
            indicator_idx,
            bar_idx,
        });
    }

    // Test each line of the indicator
    for line_idx in 0..line_count {
        if !indicator.plot_style(line_idx).visible {
            continue;
        }
        if let Some(bar_idx) = hit_test_indicator_line(
            click_pos,
            indicator,
            line_idx,
            &visible_range,
            chart_rect,
            coords,
            value_to_y,
        ) {
            return Some(IndicatorHitResult {
                indicator_idx,
                bar_idx,
            });
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scales::{PriceMap, PriceRange, PriceTransform};
    use crate::studies::{ConfiguredStudy, CustomIndicator, IndicatorValue, PlotType};

    /// A study that hides its plots, as Pine's `display=display.none` does, still has its lines
    /// and labels hit: CISD draws them and plots nothing visible.
    #[cfg(feature = "drawings")]
    #[test]
    fn hidden_plots_keep_their_study_lines_and_labels_hit() {
        use crate::drawings::{ChartPoint, Drawing, DrawingToolType, TextAnchor};
        use crate::studies::IndicatorValues;

        struct Hidden {
            values: IndicatorValues,
            drawings: Vec<Drawing>,
        }

        impl crate::studies::Indicator for Hidden {
            fn name(&self) -> &str {
                "Hidden"
            }

            fn calculate(&mut self, _: &[crate::model::Bar]) {}

            fn values(&self) -> &IndicatorValues {
                &self.values
            }

            fn colors(&self) -> Vec<egui::Color32> {
                Vec::new()
            }

            fn set_colors(&mut self, _: Vec<egui::Color32>) {}

            fn set_visible(&mut self, _: bool) {}

            fn is_overlay(&self) -> bool {
                true
            }

            fn clone_box(&self) -> Box<dyn crate::studies::Indicator> {
                Box::new(Self {
                    values: self.values.clone(),
                    drawings: self.drawings.clone(),
                })
            }

            fn plot_style(&self, _: usize) -> crate::studies::PlotStyle {
                crate::studies::PlotStyle {
                    color: egui::Color32::WHITE,
                    width: 1.0,
                    pattern: crate::model::LineStyle::Solid,
                    plot_type: crate::studies::PlotType::Line,
                    visible: false,
                }
            }

            fn drawings(&self) -> &[Drawing] {
                &self.drawings
            }

            fn keeps_drawing_style(&self) -> bool {
                true
            }
        }

        let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 200.0));
        let price = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let coords = ChartMapping::new(rect, 50.0, 0, 11, 0.0, price);
        let value_to_y = |value: f64| 100.0 - value as f32;
        let mut line = Drawing::new(0, DrawingToolType::TrendLine);
        line.chart_points = vec![ChartPoint::new(0.0, 20.0), ChartPoint::new(10.0, 20.0)];
        line.completed = true;
        let mut label = Drawing::new(0, DrawingToolType::TextLabel);
        label.chart_points = vec![ChartPoint::new(10.0, 60.0)];
        label.completed = true;
        label.text = Some("CISD".into());
        label.font_size = 12.0;
        label.text_anchor = TextAnchor::Centered;
        let study = Hidden {
            values: IndicatorValues::new(),
            drawings: vec![line, label],
        };
        let hit = |pos: Pos2| {
            hit_test_indicator(pos, &study, 0, 0..12, &coords, value_to_y).map(|hit| hit.bar_idx)
        };
        let on_line = Pos2::new(coords.idx_to_x(5), value_to_y(20.0));
        assert_eq!(hit(on_line), Some(coords.x_to_idx(on_line.x)));
        let on_label = Pos2::new(coords.idx_to_x(10) - 10.0, value_to_y(60.0) + 4.0);
        assert!(hit(on_label).is_some(), "the label's text is not hit");
        assert!(hit(Pos2::new(rect.center().x, 5.0)).is_none());
    }

    #[test]
    fn selection_follows_plot_geometry_in_overlays_and_panes() {
        let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(200.0, 100.0));
        let price = PriceMap::new(
            PriceTransform::default(),
            PriceRange::new(0.0, 100.0),
            0.0,
            100.0,
            false,
        );
        let coords = ChartMapping::new(rect, 100.0, 0, 1, 0.0, price);
        for overlay in [true, false] {
            for (kind, point, hit) in [
                (PlotType::Histogram, Pos2::new(49.0, 60.0), true),
                (PlotType::Histogram, Pos2::new(99.0, 20.0), false),
                (PlotType::Circles, Pos2::new(99.0, 20.0), false),
                (PlotType::Circles, Pos2::new(149.0, 20.0), true),
                (PlotType::Line, Pos2::new(99.0, 20.0), true),
                (PlotType::Columns, Pos2::new(79.0, 60.0), true),
                (PlotType::StepLine, Pos2::new(99.0, 20.0), true),
                (PlotType::Area, Pos2::new(99.0, 60.0), true),
                (PlotType::Area, Pos2::new(99.0, 5.0), false),
                (PlotType::Area, Pos2::new(160.0, 60.0), false),
            ] {
                let mut study = ConfiguredStudy::new(Box::new(
                    CustomIndicator::new("Plot", |_| vec![IndicatorValue::Single(80.0); 2])
                        .with_overlay(overlay),
                ));
                study.calculate(&[]);
                let mut settings = study.settings();
                settings.plots[0].plot_type = kind;
                study.apply_settings(&[], settings).unwrap();
                let found = if overlay {
                    hit_test_indicator(point, &study, 3, 0..2, &coords, |v| 100.0 - v as f32)
                } else {
                    hit_test_pane_indicator(point, &study, 3, 0..2, rect, &coords)
                };
                assert_eq!(
                    found.is_some(),
                    hit,
                    "{kind:?}, overlay {overlay}, {point:?}"
                );
                if let Some(found) = found {
                    assert_eq!(found.indicator_idx, 3);
                }
            }
            #[cfg(feature = "studies")]
            {
                let mut study = ConfiguredStudy::new(Box::new(
                    crate::studies::HigherIntervalCandles::default(),
                ));
                study.set_timeframe(crate::model::Timeframe::Hour1);
                study.set_overlay(overlay);
                let start: chrono::DateTime<chrono::Utc> = "2024-03-11T00:00:00Z".parse().unwrap();
                study.calculate(&[
                    crate::model::Bar::new(start, 30.0, 80.0, 10.0, 50.0, 1.0),
                    crate::model::Bar::new(
                        start + chrono::TimeDelta::hours(1),
                        50.0,
                        60.0,
                        40.0,
                        50.0,
                        1.0,
                    ),
                ]);
                for visible in [true, false] {
                    let mut settings = study.settings();
                    settings.plots[0].visible = visible;
                    study.apply_settings(&[], settings).unwrap();
                    for (point, expected) in [
                        (Pos2::new(99.0, 60.0), true),
                        (Pos2::new(99.0, 20.0), true),
                        (Pos2::new(49.0, 20.0), false),
                    ] {
                        let found = if overlay {
                            hit_test_indicator(point, &study, 3, 0..2, &coords, |v| {
                                100.0 - v as f32
                            })
                        } else {
                            hit_test_pane_indicator(point, &study, 3, 0..2, rect, &coords)
                        };
                        assert_eq!(
                            found.is_some(),
                            expected && visible,
                            "candle, overlay {overlay}, {point:?}"
                        );
                    }
                }
            }
        }
    }
}
