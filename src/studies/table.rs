//! Labelled study tables, independent of bar-indexed plots.

/// A cell in a study table.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum StudyCell {
    /// A row label or other text.
    Text(String),
    /// A percentage, coloured by sign; `None` displays an unavailable value.
    Percent(Option<f64>),
}

/// A labelled table drawn in a corner, an edge or the middle of the study's pane.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct StudyTable {
    /// Caption above the column headings.
    pub title: String,
    /// One heading per column.
    pub columns: Vec<String>,
    /// Cells in each row, in column order.
    pub rows: Vec<Vec<StudyCell>>,
    /// Optional background colour per cell, aligned with `rows`; empty or `None` uses the theme.
    pub cell_bg: Vec<Vec<Option<egui::Color32>>>,
    /// Optional text colour per cell, aligned with `rows`; empty or `None` uses the theme.
    pub cell_text: Vec<Vec<Option<egui::Color32>>>,
    /// How each cell places its text, aligned with `rows`; missing cells read as left centred.
    pub cell_align: Vec<Vec<egui::Align2>>,
    /// Ranges drawn as one cell, as `(start column, start row, end column, end row)` over
    /// `rows`: the start cell's text and colours fill the range, the covered cells are left out,
    /// as a Pine `table.merge_cells` draws them.
    pub merges: Vec<(usize, usize, usize, usize)>,
    /// The lines between cells, from a Pine table's `border_color`; `None` draws no grid.
    pub border_color: Option<egui::Color32>,
    /// The table's own fill, from a Pine table's `bgcolor`; `None` uses the theme.
    pub bg: Option<egui::Color32>,
    /// Background of every cell of each row, in row order. Rows past its end, and every row
    /// when it is empty, keep the default cell background.
    pub cell_colors: Vec<egui::Color32>,
    /// Background of the column headings, which also frames the table in white, or `None` for
    /// the default.
    pub header_color: Option<egui::Color32>,
    /// Text of the column headings and of rows with a background, or `None` for the default.
    /// Text over a background it does not contrast with turns towards black.
    pub text_color: Option<egui::Color32>,
    /// Where the table sits in the pane.
    pub position: TablePosition,
    /// Size of the table's text.
    pub text_size: TableTextSize,
}

/// Where a study table sits in its pane. The `Debug` names are the choices study inputs list. The
/// set is closed: the nine places of a three by three grid.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum TablePosition {
    /// Upper left corner.
    TopLeft,
    /// Middle of the upper edge.
    TopCenter,
    /// Upper right corner.
    TopRight,
    /// Middle of the left edge.
    MiddleLeft,
    /// Centre of the pane.
    MiddleCenter,
    /// Middle of the right edge.
    MiddleRight,
    /// Lower left corner.
    BottomLeft,
    /// Middle of the lower edge.
    BottomCenter,
    /// Lower right corner.
    #[default]
    BottomRight,
}

impl TablePosition {
    /// Every position, top row first, each row from left to right.
    pub const ALL: [Self; 9] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::MiddleLeft,
        Self::MiddleCenter,
        Self::MiddleRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];
}

impl std::fmt::Debug for TablePosition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TopLeft => "Top left",
            Self::TopCenter => "Top center",
            Self::TopRight => "Top right",
            Self::MiddleLeft => "Middle left",
            Self::MiddleCenter => "Middle center",
            Self::MiddleRight => "Middle right",
            Self::BottomLeft => "Bottom left",
            Self::BottomCenter => "Bottom center",
            Self::BottomRight => "Bottom right",
        })
    }
}

/// The text size of a study table. The `Debug` names are the choices study inputs list.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TableTextSize {
    /// 8 points.
    Tiny,
    /// 10 points.
    Small,
    /// 11 points.
    #[default]
    Normal,
    /// 14 points.
    Large,
    /// 18 points.
    Huge,
}

impl TableTextSize {
    /// Every size, smallest first.
    pub const ALL: [Self; 5] = [
        Self::Tiny,
        Self::Small,
        Self::Normal,
        Self::Large,
        Self::Huge,
    ];

    /// The font size in points.
    pub fn points(self) -> f32 {
        match self {
            Self::Tiny => 8.0,
            Self::Small => 10.0,
            Self::Normal => 11.0,
            Self::Large => 14.0,
            Self::Huge => 18.0,
        }
    }
}

impl std::fmt::Debug for TableTextSize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Tiny => "Tiny",
            Self::Small => "Small",
            Self::Normal => "Normal",
            Self::Large => "Large",
            Self::Huge => "Huge",
        })
    }
}

#[cfg(feature = "widget")]
pub(crate) fn paint(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    table: &StudyTable,
    id: egui::Id,
) -> egui::Rect {
    use crate::theme::ThemeExt;
    use egui::{Align2, FontId, Rect, Stroke, StrokeKind, pos2, vec2};

    let styled = table.header_color.is_some();
    let painter = ui.painter().clone();
    let theme = ui.active_theme();
    let font = FontId::proportional(table.text_size.points());
    // Rows are twice the font size high: 22 points at the normal size.
    let row_height = 2.0 * table.text_size.points();
    let text = |cell: &StudyCell| match cell {
        StudyCell::Text(text) => text.clone(),
        StudyCell::Percent(Some(value)) if value.is_finite() => format!("{value:+.2}%"),
        StudyCell::Percent(_) => "N/A".into(),
    };
    let mut widths = vec![
        0.0;
        table
            .columns
            .len()
            .max(table.rows.iter().map(Vec::len).max().unwrap_or(0))
    ];
    for (width, column) in widths.iter_mut().zip(&table.columns) {
        *width = painter
            .layout_no_wrap(column.clone(), font.clone(), theme.ui.text)
            .size()
            .x
            + 16.0;
    }
    for row in &table.rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = width.max(
                painter
                    .layout_no_wrap(text(cell), font.clone(), theme.ui.text)
                    .size()
                    .x
                    + 16.0,
            );
        }
    }
    let width = widths.iter().sum::<f32>();
    // A Pine table has no caption, while a built-in one is titled and keeps to half the pane
    // so it leaves the chart readable. A Pine table is sized by its script, so it may fill the
    // room the legend leaves.
    let caption = if table.title.is_empty() {
        0.0
    } else {
        row_height
    };
    // A Pine table declares no heading row; a built-in one names its columns instead.
    let headings = usize::from(!table.columns.is_empty());
    let height = row_height * (table.rows.len() + headings) as f32 + caption;
    let mut available = rect.shrink(8.0);
    available.min.y += 24.0;
    if !available.is_positive() || rect.height() < 44.0 {
        return Rect::from_min_size(rect.min, egui::Vec2::ZERO);
    }
    let title_width = if caption == 0.0 {
        0.0
    } else {
        painter
            .layout_no_wrap(table.title.clone(), font.clone(), theme.ui.text)
            .size()
            .x
            + 16.0
    };
    let limit = if caption == 0.0 {
        available.height()
    } else {
        rect.height() * 0.5
    };
    let size = vec2(
        width.max(title_width).min(available.width()),
        height.min(available.height()).min(limit),
    );
    let (align_x, align_y) = match table.position {
        TablePosition::TopLeft => (0.0, 0.0),
        TablePosition::TopCenter => (0.5, 0.0),
        TablePosition::TopRight => (1.0, 0.0),
        TablePosition::MiddleLeft => (0.0, 0.5),
        TablePosition::MiddleCenter => (0.5, 0.5),
        TablePosition::MiddleRight => (1.0, 0.5),
        TablePosition::BottomLeft => (0.0, 1.0),
        TablePosition::BottomCenter => (0.5, 1.0),
        TablePosition::BottomRight => (1.0, 1.0),
    };
    let bounds = Rect::from_min_size(
        available.min
            + vec2(
                (available.width() - size.x) * align_x,
                (available.height() - size.y) * align_y,
            ),
        size,
    );
    let painter = painter.with_clip_rect(bounds.intersect(ui.clip_rect()));
    // A Pine table without `bgcolor` is transparent, as TradingView draws it; a built-in table
    // always gets a panel behind it.
    if let Some(bg) = table.bg {
        painter.rect_filled(bounds, 3.0, bg);
    } else if !table.columns.is_empty() {
        painter.rect_filled(bounds, 3.0, theme.ui.panel_bg_floating);
    }
    // A table with a header colour frames itself in white, as its rows are coloured; a bordered
    // Pine table keeps its own colour, and a titled table the theme's border.
    let frame = table.border_color.or_else(|| {
        (styled || !table.title.is_empty()).then_some(if styled {
            egui::Color32::WHITE
        } else {
            theme.ui.border
        })
    });
    if let Some(color) = frame {
        painter.rect_stroke(
            bounds,
            3.0,
            Stroke::new(if styled { 2.0 } else { 1.0 }, color),
            StrokeKind::Inside,
        );
    }
    if caption > 0.0 {
        painter.text(
            bounds.min + vec2(8.0, caption / 2.0),
            Align2::LEFT_CENTER,
            &table.title,
            font.clone(),
            theme.ui.text,
        );
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(Rect::from_min_max(bounds.min + vec2(0.0, caption), bounds.max)),
    );
    child.set_clip_rect(painter.clip_rect());
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            let (content, _) =
                ui.allocate_exact_size(vec2(width, height - caption), egui::Sense::hover());
            let painter = ui.painter();
            let mut y = content.top();
            let heading: Vec<StudyCell> = table
                .columns
                .iter()
                .cloned()
                .map(StudyCell::Text)
                .collect();
            let heading = (!heading.is_empty()).then_some(heading);
            // A merged range is drawn once, from its start cell, over the cells it covers.
            let merged = |column: usize, row: usize| {
                table.merges.iter().find(|&&(start_column, start_row, end_column, end_row)| {
                    (start_column..=end_column).contains(&column)
                        && (start_row..=end_row).contains(&row)
                })
            };
            let mut cell_rects = Vec::new();
            for (row_index, row) in heading.iter().chain(table.rows.iter()).enumerate() {
                let mut x = content.left();
                // The heading row is synthesised above `rows`, so data colours shift by one.
                let data_row = row_index.checked_sub(headings);
                for (column, (cell, width)) in row.iter().zip(&widths).enumerate() {
                    let rect = Rect::from_min_size(pos2(x, y), vec2(*width, row_height));
                    x += width;
                    let range = data_row.and_then(|row| merged(column, row).copied());
                    if let (Some(row), Some((start_column, start_row, ..))) = (data_row, range)
                        && (column, row) != (start_column, start_row)
                    {
                        continue;
                    }
                    let cell_rect = match range {
                        Some((start_column, start_row, end_column, end_row)) => {
                            let end_column = end_column.min(widths.len().saturating_sub(1));
                            let end_row = end_row.min(table.rows.len().saturating_sub(1));
                            Rect::from_min_size(
                                rect.min,
                                vec2(
                                    widths[start_column..=end_column].iter().sum(),
                                    row_height * (end_row.saturating_sub(start_row) + 1) as f32,
                                ),
                            )
                        }
                        None => rect,
                    };
                    cell_rects.push(cell_rect);
                    let own = |colors: &Vec<Vec<Option<egui::Color32>>>| {
                        data_row
                            .and_then(|row| colors.get(row))
                            .and_then(|cells| cells.get(column))
                            .copied()
                            .flatten()
                    };
                    let bg = own(&table.cell_bg);
                    let ink = own(&table.cell_text);
                    let fill = match row_index {
                        0 => table.header_color,
                        row => table.cell_colors.get(row - 1).copied(),
                    };
                    let mut color = if let Some(fill) = fill {
                        painter.rect_filled(cell_rect, 0.0, fill);
                        if row_index > 0 {
                            painter.rect_stroke(
                                cell_rect,
                                0.0,
                                Stroke::new(1.0, egui::Color32::WHITE),
                                StrokeKind::Inside,
                            );
                        }
                        let text = table.text_color.unwrap_or(egui::Color32::WHITE);
                        crate::theme::readable_color(text, egui::Color32::BLACK, &[fill], 4.5)
                    } else {
                        match cell {
                            StudyCell::Percent(Some(value)) if value.is_finite() => {
                                let color = if *value >= 0.0 {
                                    egui::Color32::from_rgb(8, 153, 129)
                                } else {
                                    egui::Color32::from_rgb(242, 55, 69)
                                };
                                let tint = color.gamma_multiply(
                                    0.1 + if table.title == "Seasonality" {
                                        0.4
                                    } else {
                                        0.2
                                    } * (value.abs() / 10.0).min(1.0) as f32,
                                );
                                painter.rect_filled(cell_rect, 0.0, tint);
                                crate::theme::readable_color(
                                    color,
                                    theme.ui.text,
                                    &[theme.ui.panel_bg_floating.blend(tint)],
                                    4.5,
                                )
                            }
                            _ if matches!(table.title.as_str(), "Performance" | "Seasonality") => {
                                let alpha = if matches!(cell, StudyCell::Percent(None)) {
                                    if table.title == "Seasonality" {
                                        128
                                    } else {
                                        26
                                    }
                                } else {
                                    51
                                };
                                painter.rect_filled(
                                    cell_rect,
                                    0.0,
                                    egui::Color32::from_rgba_unmultiplied(120, 123, 134, alpha),
                                );
                                theme.ui.text
                            }
                            _ => theme.ui.text,
                        }
                    };
                    if let Some(bg) = bg {
                        painter.rect_filled(cell_rect, 0.0, bg);
                        color = theme.ui.text;
                    }
                    if let Some(ink) = ink {
                        color = ink;
                    }
                    let align = data_row
                        .and_then(|row| table.cell_align.get(row))
                        .and_then(|cells| cells.get(column))
                        .copied()
                        .unwrap_or(Align2::LEFT_CENTER);
                    painter.text(
                        align.pos_in_rect(&cell_rect.shrink2(vec2(8.0, 0.0))),
                        align,
                        text(cell),
                        font.clone(),
                        color,
                    );
                }
                y += row_height;
            }
            // shortcut: every grid line is one pixel, until a script asks for a wider border.
            if let Some(color) = table.border_color {
                let stroke = Stroke::new(1.0, color);
                if table.merges.is_empty() {
                    let mut x = content.left();
                    for width in widths.iter().take(widths.len().saturating_sub(1)) {
                        x += width;
                        painter.vline(x, content.y_range(), stroke);
                    }
                    for row in 1..(table.rows.len() + headings) {
                        painter.hline(
                            content.x_range(),
                            content.top() + row_height * row as f32,
                            stroke,
                        );
                    }
                } else {
                    // A merged range has no lines inside it, so each cell edges itself instead.
                    // A middle stroke keeps the shared edges one pixel wide, as the grid is.
                    for rect in cell_rects {
                        painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Middle);
                    }
                }
            }
        });
    if matches!(
        table.position,
        TablePosition::BottomLeft | TablePosition::BottomCenter | TablePosition::BottomRight
    ) {
        bounds
    } else {
        // shortcut: only tables at the bottom stack upwards, so two tables at the top or in the
        // middle of one pane overlap; give them their own stacks when a pane needs several.
        Rect::from_min_size(pos2(rect.min.x, rect.max.y + 8.0), egui::Vec2::ZERO)
    }
}

/// Paints the tables of one or more studies into a pane: each table sits in the corner it asks
/// for, and tables asking for the same corner stack above one another. A table asking for another
/// corner gets the whole rect again, so a checklist in one corner does not push a watermark in
/// another up the pane.
#[cfg(feature = "widget")]
#[derive(Default)]
pub(crate) struct TableStack {
    corners: Vec<(TablePosition, egui::Rect)>,
}

#[cfg(feature = "widget")]
impl TableStack {
    pub(crate) fn paint(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        tables: &[&StudyTable],
        salt: impl std::hash::Hash + std::fmt::Debug,
    ) -> Vec<egui::Rect> {
        tables
            .iter()
            .enumerate()
            .map(|(index, table)| {
                let slot = self
                    .corners
                    .iter()
                    .position(|(corner, _)| *corner == table.position)
                    .unwrap_or_else(|| {
                        self.corners.push((table.position, rect));
                        self.corners.len() - 1
                    });
                let cursor = &mut self.corners[slot].1;
                let bounds = paint(ui, *cursor, table, ui.scope_id().with((&salt, index)));
                // The next table in this corner goes above this one.
                cursor.max.y = bounds.top() - 8.0;
                bounds
            })
            .collect()
    }
}

#[cfg(all(test, feature = "widget"))]
mod tests {
    use super::*;

    /// A merged range is drawn as one cell: the start cell's text spans it and the covered
    /// cell's text is left out.
    #[test]
    fn a_merged_range_paints_its_start_cell_once() {
        use egui::{Align2, RawInput, Rect, Shape, pos2, vec2};

        let table = StudyTable {
            rows: vec![
                vec![
                    StudyCell::Text("wide".into()),
                    StudyCell::Text("covered".into()),
                ],
                vec![
                    StudyCell::Text("left".into()),
                    StudyCell::Text("right".into()),
                ],
            ],
            cell_align: vec![
                vec![Align2::RIGHT_CENTER; 2],
                vec![Align2::LEFT_CENTER; 2],
            ],
            merges: vec![(0, 0, 1, 0)],
            position: TablePosition::TopLeft,
            ..StudyTable::default()
        };
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        let ctx = egui::Context::default();
        let output = ctx.run_ui(
            RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                paint(ui, rect, &table, ui.scope_id().with("merge"));
            },
        );
        let text = |wanted: &str| {
            output.shapes.iter().find_map(|clipped| match &clipped.shape {
                Shape::Text(text) if text.galley.text() == wanted => Some(text),
                _ => None,
            })
        };
        let wide = text("wide").expect("the start cell paints");
        let right = text("right").expect("the cell beside the range paints");
        assert!(text("covered").is_none(), "a covered cell is not painted");
        assert!(
            wide.pos.x + wide.galley.size().x > right.pos.x,
            "the text spans the merged range"
        );
        output.drop_without_applying_deltas();
    }

    /// A bottom-centre table sits at the bottom of the pane even when a taller table in another
    /// corner is painted first, while two tables in one corner still stack.
    #[test]
    fn tables_in_different_corners_do_not_stack() {
        use egui::{RawInput, Rect, Shape, pos2, vec2};

        let table = |text: &str, rows: usize, position| StudyTable {
            columns: vec![String::new()],
            rows: (0..rows)
                .map(|row| vec![StudyCell::Text(format!("{text} {row}"))])
                .collect(),
            position,
            ..StudyTable::default()
        };
        let checklist = table("checklist", 8, TablePosition::BottomRight);
        let watermark = table("watermark", 2, TablePosition::BottomCenter);
        let stacked = table("stacked", 2, TablePosition::BottomRight);
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        let ctx = egui::Context::default();
        let output = ctx.run_ui(
            RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                TableStack::default().paint(
                    ui,
                    rect,
                    &[&checklist, &watermark, &stacked],
                    "tables",
                );
            },
        );
        let bottom = |text: &str| {
            output
                .shapes
                .iter()
                .flat_map(|clipped| match &clipped.shape {
                    Shape::Text(shape) if shape.galley.text() == text => Some(shape.pos.y),
                    _ => None,
                })
                .fold(f32::MIN, f32::max)
        };
        let watermark = bottom("watermark 1");
        assert!(
            watermark > rect.bottom() - 40.0,
            "the watermark must stay at the pane bottom: {watermark}"
        );
        assert!(
            bottom("stacked 1") < bottom("checklist 4"),
            "tables in one corner must stack: {} vs {}",
            bottom("stacked 1"),
            bottom("checklist 4")
        );
        output.drop_without_applying_deltas();
    }

    /// A narrow or short pane keeps overflowing columns and years within a scrollable table, at
    /// the table's position and text size. Only a table at the bottom takes the space below the
    /// next table.
    #[test]
    fn overflowing_tables_fit_the_pane() {
        use egui::{Event, MouseWheelUnit, RawInput, Rect, Shape, TouchPhase, vec2};

        let lower_right = StudyTable {
            title: "Seasonality".into(),
            columns: (0..13).map(|i| format!("Column {i}")).collect(),
            rows: (0..40)
                .map(|i| {
                    let mut row = vec![StudyCell::Percent(Some(12.34)); 13];
                    row[12] = StudyCell::Text(format!("Last {i}"));
                    row
                })
                .collect(),
            ..StudyTable::default()
        };
        let upper_left = StudyTable {
            position: TablePosition::TopLeft,
            text_size: TableTextSize::Large,
            ..lower_right.clone()
        };
        for ((_, theme), table) in crate::theme::presets()
            .into_iter()
            .flat_map(|theme| [(theme.clone(), &lower_right), (theme, &upper_left)])
        {
            let top = table.position == TablePosition::TopLeft;
            for width in [240.0, 800.0] {
                let ctx = egui::Context::default();
                crate::theme::apply_to_egui(&ctx, &theme);
                let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 300.0));
                for frame in 0..20 {
                    // The wheel scrolls the table under the pointer.
                    let pointer = if top {
                        rect.left_top() + vec2(100.0, 100.0)
                    } else {
                        rect.right_bottom() - vec2(100.0, 50.0)
                    };
                    let mut events = vec![Event::PointerMoved(pointer)];
                    if frame == 1 {
                        events.push(Event::MouseWheel {
                            unit: MouseWheelUnit::Point,
                            delta: vec2(-2000.0, -2000.0),
                            phase: TouchPhase::Move,
                            source: egui::MouseWheelSource::Unknown,
                            modifiers: Default::default(),
                        });
                    }
                    let output = ctx.run_ui(
                        RawInput {
                            screen_rect: Some(rect),
                            time: Some(frame as f64 / 60.0),
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            let bounds = paint(ui, rect, table, ui.scope_id().with("table"));
                            if top {
                                assert_eq!(bounds.top() - 8.0, rect.max.y);
                            } else {
                                assert!(rect.contains_rect(bounds), "{bounds:?} outside {rect:?}");
                            }
                        },
                    );
                    let title = output
                        .shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            Shape::Text(text) if text.galley.text() == "Seasonality" => Some(text),
                            _ => None,
                        });
                    let title = title.expect("title painted");
                    assert_eq!(
                        title.galley.job.sections[0].format.font_id.size,
                        table.text_size.points()
                    );
                    // Below the pane's 8-point margin and its 24-point legend row at the top.
                    assert_eq!(title.galley.rect.top() + title.pos.y < 50.0, top);
                    if frame == 19 {
                        assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape,
                            Shape::Text(text) if text.galley.text() == "Last 39"
                                && clipped.clip_rect.contains_rect(Rect::from_min_size(text.pos, text.galley.size()))
                        )), "the last column of the last year must be reachable at width {width}");
                    }
                    output.drop_without_applying_deltas();
                }
            }
        }
    }

    /// A Pine table has no caption row, and one that fits its pane shows every row at once
    /// rather than clipping the last one behind a scroll bar.
    #[test]
    fn an_uncaptioned_table_shows_every_row_it_declares() {
        use egui::{RawInput, Rect, Shape, pos2, vec2};

        let table = StudyTable {
            columns: ["Timeframe".into(), "Trend".into()].into(),
            rows: (0..10)
                .map(|row| vec![StudyCell::Text(format!("{row}m")), StudyCell::Text("UP".into())])
                .collect(),
            ..StudyTable::default()
        };
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        let output = ctx.run_ui(
            RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                paint(ui, rect, &table, ui.scope_id().with("table"));
            },
        );
        let last = output.shapes.iter().find_map(|clipped| match &clipped.shape {
            Shape::Text(text) if text.galley.text() == "9m" => Some((clipped, text)),
            _ => None,
        });
        let Some((clipped, text)) = last else {
            panic!("the last row must be painted");
        };
        assert!(
            clipped
                .clip_rect
                .contains_rect(Rect::from_min_size(text.pos, text.galley.size())),
            "the last row must not be clipped: {:?}",
            clipped.clip_rect
        );
        output.drop_without_applying_deltas();
    }
}
