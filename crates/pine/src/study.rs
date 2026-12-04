//! A parsed Pine script as a chart study: its plots become lines, `fill` becomes a band and
//! `plotshape` becomes text labels.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use egui::Color32;
use egui_charts::drawings::{ChartPoint, Drawing, DrawingToolType, TextAnchor};
use egui_charts::model::{Bar, Instrument, PriceSource, Timeframe};
use egui_charts::studies::{
    Indicator, IndicatorMarker, IndicatorValues, InputKind, InputValue, PlotType, StudyCandle,
    StudyData, StudyDataRequest, StudyError, StudyFill, StudyInput, StudySource, StudyTable,
};

use crate::Script;
use crate::ast::{Arg, Block, Expr, InputDecl, Program, Stmt};
use crate::runtime::{
    Context, DrawingKind, DrawingOutput, RunOutput, SecurityData, ShapeMark, pine_period,
};
use crate::value::Value;

/// A script run for one state of the bars.
#[derive(Clone)]
struct RunTask {
    /// The finished run, once its thread has put it here.
    result: Arc<Mutex<Option<(Stored, f64)>>>,
    /// The script, context and bars the run was given.
    version: Version,
    /// Set when the run's bars are gone, so it stops instead of finishing for nothing.
    cancel: Arc<AtomicBool>,
}

/// One run handed to the study's worker thread.
struct Job {
    script: Arc<Script>,
    context: Context,
    bars: Vec<Bar>,
    sources: Vec<SecurityData>,
    result: Arc<Mutex<Option<(Stored, f64)>>>,
    cancel: Arc<AtomicBool>,
    ctx: egui::Context,
}

/// Starts the thread that runs one study's scripts one after another, the newest queued run
/// first. One thread serves every run: a thread per run costs a stack each time, and some
/// injected hooks keep per-thread state that is never given back.
fn runner() -> std::sync::mpsc::Sender<Job> {
    let (sender, jobs) = std::sync::mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("pine-study".into())
        .spawn(move || {
            while let Ok(mut job) = jobs.recv() {
                // A newer run is for other bars, so the queued ones would be dropped anyway.
                while let Ok(newer) = jobs.try_recv() {
                    job = newer;
                }
                let started = std::time::Instant::now();
                let output = job.script.run(&job.bars, &job.context, &job.sources);
                let stored = stored(output, job.bars.len());
                let cost = started.elapsed().as_secs_f64();
                if !job.cancel.load(Ordering::Relaxed) {
                    *job.result.lock().unwrap_or_else(|error| error.into_inner()) =
                        Some((stored, cost));
                }
                job.ctx.request_repaint();
            }
        })
        .expect("the study worker starts");
    sender
}

/// What a run was calculated from, so a finished run is only applied to the same state.
type Version = (u64, usize, Option<i64>, Option<i64>);

/// The script with a calculation running on a thread of its own.
///
/// A run over a long history takes seconds, and the chart asks for it in the middle of a frame:
/// a pan that pages older bars in would stop the window. The chart keeps the previous picture
/// while the thread works and collects the result through
/// [`update_ready`](Indicator::update_ready) on a later frame.
#[derive(Clone)]
pub struct PineStudy {
    script: Arc<Script>,
    context: Context,
    name: String,
    overlay: bool,
    /// Whether the Style tab can change the plot and fill colours, or the script computes them.
    style_colors_editable: bool,
    values: IndicatorValues,
    colors: Vec<Color32>,
    line_names: Vec<String>,
    plot_types: Vec<PlotType>,
    patterns: Vec<egui_charts::model::LineStyle>,
    plot_visible: Vec<bool>,
    widths: Vec<f32>,
    offsets: Vec<isize>,
    per_bar_colors: Vec<Vec<Option<Color32>>>,
    candles: Vec<StudyCandle>,
    fills: Vec<StudyFill>,
    drawings: Vec<Drawing>,
    tables: Vec<StudyTable>,
    /// Histories the last run read for `request.security` on other series.
    sources: Vec<SecurityData>,
    /// Histories the script asked the chart for besides its own series, as `(symbol, interval)`.
    requests: Vec<(String, Timeframe)>,
    inputs: Vec<StudyInput>,
    visible: bool,
    /// Where the next frame is drawn: a finished run asks it to repaint so it is collected.
    ctx: Option<egui::Context>,
    task: Option<RunTask>,
    /// The thread that runs this study's scripts, started on the first run off the frame.
    runner: Option<std::sync::mpsc::Sender<Job>>,
    /// The bars the drawn values belong to, so a run for other bars clears them and a run for
    /// these keeps the picture until it lands.
    stored: Option<Version>,
    /// The last bar of that picture, whose open time tells an added bar from bars replaced by
    /// others.
    stored_tail: Option<Bar>,
    /// Counts edits of the script and of its chart context, so a run from before one is dropped.
    generation: u64,
    /// Whether the next update must finish in the calling thread, for export and snapshots.
    settle: bool,
    /// How long the run the chart last collected took, for its wait before the next one.
    last_cost: Option<f64>,
}

/// What a finished run leaves on the study, built on its worker thread so a frame only takes it.
struct Stored {
    values: IndicatorValues,
    line_names: Vec<String>,
    colors: Vec<Color32>,
    plot_types: Vec<PlotType>,
    patterns: Vec<egui_charts::model::LineStyle>,
    plot_visible: Vec<bool>,
    widths: Vec<f32>,
    offsets: Vec<isize>,
    per_bar_colors: Vec<Vec<Option<Color32>>>,
    candles: Vec<StudyCandle>,
    fills: Vec<StudyFill>,
    drawings: Vec<Drawing>,
    tables: Vec<StudyTable>,
    requests: Vec<(String, Timeframe)>,
}

/// Takes `output`, a run over `bars` bars, as the values, styles and drawings to draw.
fn stored(output: RunOutput, bars: usize) -> Stored {
    let mut values = IndicatorValues::new();
    let mut row = vec![f64::NAN; output.plots.len()];
    for bar in 0..bars {
        for (line, plot) in output.plots.iter().enumerate() {
            row[line] = plot.values.get(bar).copied().unwrap_or(f64::NAN);
        }
        values.push_lines(&row);
    }
    let mut line_names = Vec::with_capacity(output.plots.len());
    let mut colors = Vec::with_capacity(output.plots.len());
    let mut plot_types = Vec::with_capacity(output.plots.len());
    let mut patterns = Vec::with_capacity(output.plots.len());
    let mut plot_visible = Vec::with_capacity(output.plots.len());
    let mut widths = Vec::with_capacity(output.plots.len());
    let mut offsets = Vec::with_capacity(output.plots.len());
    let mut per_bar_colors = Vec::with_capacity(output.plots.len());
    for plot in output.plots {
        line_names.push(plot.title);
        colors.push(plot.color);
        plot_types.push(plot.plot_type);
        patterns.push(plot.pattern);
        plot_visible.push(plot.visible);
        widths.push(plot.width);
        offsets.push(plot.offset);
        // A bar painted with the plot's own colour is not a palette entry: dropping it lets
        // the Style tab's colour replace the script's constant `color=`.
        let own = plot.color;
        per_bar_colors.push(
            plot.colors
                .into_iter()
                .map(|bar| bar.filter(|bar| *bar != own))
                .collect(),
        );
    }
    let candles = output
        .candles
        .iter()
        .map(|candle| StudyCandle {
            bars: candle.bar..candle.bar + 1,
            bar: candle.candle.clone(),
            plot: candle.plot,
            color: candle.color,
            bar_style: candle.bar_style,
        })
        .collect();
    let mut drawings: Vec<Drawing> = output.drawings.iter().map(study_drawing).collect();
    // The chart paints no study markers, so each `plotshape` mark becomes a text label with the
    // shape's glyph or the script's `text=`.
    drawings.extend(
        output
            .shapes
            .iter()
            .filter(|shape| !shape.text.is_empty())
            .map(study_shape),
    );
    Stored {
        values,
        line_names,
        colors,
        plot_types,
        patterns,
        plot_visible,
        widths,
        offsets,
        per_bar_colors,
        candles,
        fills: output.fills,
        drawings,
        tables: output.tables,
        requests: output.security_requests,
    }
}

/// Whether the Style tab can change the script's colours. Colours computed at run time, as
/// `input.color` and `chart.fg_color` make them, are the script's own: TradingView hides every
/// colour picker then, and so does the settings dialog.
fn style_colors_editable(program: &Program) -> bool {
    let mut assigned = Vec::new();
    assignments(&program.body, &mut assigned);
    let mut constants = HashMap::new();
    // A variable may name one declared further down or below it; a few passes settle them.
    for _ in 0..assigned.len().max(1) {
        let mut changed = false;
        for (name, value) in &assigned {
            let now = is_constant(value, &constants);
            if constants.insert(name.clone(), now) != Some(now) {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut editable = true;
    crate::ast::visit_stmts(&program.body, &mut |expr| {
        let Expr::Call { callee, args, .. } = expr else {
            return;
        };
        let name = callee.last().map_or("", String::as_str);
        let colors = color_arguments(name, args);
        if colors
            .iter()
            .any(|color| !is_constant(color, &constants))
        {
            editable = false;
        }
    });
    editable
}

/// The colour arguments a plot or fill call styles itself with, named or positional.
fn color_arguments<'a>(name: &str, args: &'a [Arg]) -> Vec<&'a Expr> {
    if matches!(name, "bgcolor" | "barcolor") {
        return args
            .iter()
            .find(|arg| arg.name.as_deref() == Some("color"))
            .or_else(|| args.first())
            .map(|arg| &arg.value)
            .into_iter()
            .collect();
    }
    let mut colors: Vec<&Expr> = args
        .iter()
        .filter(|arg| {
            matches!(
                arg.name.as_deref(),
                Some("color" | "wickcolor" | "bordercolor")
            )
        })
        .map(|arg| &arg.value)
        .collect();
    let positional = match name {
        "plot" | "fill" | "hline" => 2,
        "plotcandle" | "plotbar" => 5,
        _ => return Vec::new(),
    };
    if !args.iter().any(|arg| arg.name.as_deref() == Some("color"))
        && let Some(arg) = args.get(positional).filter(|arg| arg.name.is_none())
    {
        colors.push(&arg.value);
    }
    colors
}

/// Every assignment a script makes, including the ones in branches and functions.
fn assignments(body: &Block, out: &mut Vec<(String, Expr)>) {
    for statement in body {
        match statement {
            Stmt::Assign { name, value, .. } => out.push((name.clone(), value.clone())),
            Stmt::If {
                then, otherwise, ..
            } => {
                assignments(then, out);
                if let Some(otherwise) = otherwise {
                    assignments(otherwise, out);
                }
            }
            Stmt::For { body, .. } | Stmt::ForIn { body, .. } | Stmt::While { body, .. } => {
                assignments(body, out);
            }
            Stmt::Function(function) => assignments(&function.body, out),
            _ => {}
        }
    }
}

/// Whether an expression is one of the script's fixed values, which the Style tab can offer,
/// rather than a value whose components a run computes.
fn is_constant(expr: &Expr, variables: &HashMap<String, bool>) -> bool {
    match expr {
        Expr::Number(_) | Expr::Bool(_) | Expr::Str(_) | Expr::Color(_) | Expr::Na => true,
        Expr::Ident(name) => variables.get(name).copied().unwrap_or(false),
        Expr::Member { target, name } => match target.as_ref() {
            Expr::Ident(namespace) if namespace == "color" => {
                crate::builtins::color_constant(name).is_some()
            }
            _ => false,
        },
        Expr::Call { callee, args, .. } => {
            let mut path = callee.iter().map(String::as_str);
            match (path.next(), path.next()) {
                // An input is a value the user picks at run time, not a constant of the script.
                (Some("input"), _) => false,
                (Some("color"), Some("new")) => {
                    args.first()
                        .is_some_and(|arg| is_constant(&arg.value, variables))
                        && args.get(1).is_none_or(|arg| is_constant(&arg.value, variables))
                }
                (Some("color"), Some("rgb")) => {
                    args.iter().all(|arg| is_constant(&arg.value, variables))
                }
                _ => false,
            }
        }
        Expr::Unary { value, .. } => is_constant(value, variables),
        Expr::Binary { left, right, .. } => {
            is_constant(left, variables) && is_constant(right, variables)
        }
        Expr::Ternary {
            then, otherwise, ..
        } => is_constant(then, variables) && is_constant(otherwise, variables),
        Expr::If {
            then, otherwise, ..
        } => {
            block_constant(then, variables)
                && otherwise
                    .as_ref()
                    .is_none_or(|block| block_constant(block, variables))
        }
        Expr::Switch { arms, .. } => arms.iter().all(|arm| block_constant(&arm.body, variables)),
        _ => false,
    }
}

/// The value a block answers with, as its last statement's value.
fn block_constant(body: &Block, variables: &HashMap<String, bool>) -> bool {
    match body.last() {
        Some(Stmt::Expr(value)) => is_constant(value, variables),
        _ => false,
    }
}

impl PineStudy {
    /// Parses `source` as a study, or describes the syntax it cannot read.
    pub fn new(source: &str) -> Result<Self, String> {
        let script = Script::parse(source)?;
        let name = script.program().title.clone();
        let overlay = script.program().overlay;
        let style_colors_editable = style_colors_editable(script.program());
        let inputs = script.inputs().iter().map(study_input).collect();
        Ok(Self {
            script: Arc::new(script),
            context: Context::default(),
            name,
            overlay,
            style_colors_editable,
            values: IndicatorValues::new(),
            colors: Vec::new(),
            line_names: Vec::new(),
            plot_types: Vec::new(),
            patterns: Vec::new(),
            plot_visible: Vec::new(),
            widths: Vec::new(),
            offsets: Vec::new(),
            per_bar_colors: Vec::new(),
            candles: Vec::new(),
            fills: Vec::new(),
            drawings: Vec::new(),
            tables: Vec::new(),
            sources: Vec::new(),
            requests: Vec::new(),
            inputs,
            visible: true,
            ctx: None,
            task: None,
            runner: None,
            stored: None,
            stored_tail: None,
            generation: 0,
            settle: false,
            last_cost: None,
        })
    }

    /// Draws the finished runs and asks for frames on `ctx`; without it every run is finished
    /// in the calling thread, as before.
    pub fn set_context(&mut self, ctx: Option<egui::Context>) {
        self.ctx = ctx;
    }

    /// Re-parses `source` after the editor saved the script, keeping the values of the inputs the
    /// script still declares. The chart's next update recomputes the study.
    pub fn set_source(&mut self, source: &str) -> Result<(), String> {
        let script = Script::parse(source)?;
        let inputs: Vec<StudyInput> = script.inputs().iter().map(study_input).collect();
        let previous: Vec<(String, InputValue)> = self
            .inputs
            .iter()
            .map(|input| (input.id.clone(), input.value.clone()))
            .collect();
        self.name = script.program().title.clone();
        self.overlay = script.program().overlay;
        self.style_colors_editable = style_colors_editable(script.program());
        self.script = Arc::new(script);
        self.inputs = inputs;
        for (id, value) in previous {
            // A value the new input no longer accepts falls back to the script's default.
            let _ = self.set_input(&id, value);
        }
        if let Some(task) = self.task.take() {
            task.cancel.store(true, Ordering::Relaxed);
        }
        self.clear_output();
        self.generation += 1;
        Ok(())
    }

    /// Takes the chart's own colours, which `chart.bg_color` and `chart.fg_color` read, and
    /// returns whether they changed, so the chart recomputes the study.
    pub fn set_chart_colors(&mut self, background: Color32, foreground: Color32) -> bool {
        if self.context.background == background && self.context.foreground == foreground {
            return false;
        }
        self.context.background = background;
        self.context.foreground = foreground;
        self.generation += 1;
        true
    }

    /// Takes the values, styles and drawings of a finished run.
    fn store(&mut self, stored: Stored) {
        let Stored {
            values,
            line_names,
            colors,
            plot_types,
            patterns,
            plot_visible,
            widths,
            offsets,
            per_bar_colors,
            candles,
            fills,
            drawings,
            tables,
            requests,
        } = stored;
        self.values = values;
        self.line_names = line_names;
        self.colors = colors;
        self.plot_types = plot_types;
        self.patterns = patterns;
        self.plot_visible = plot_visible;
        self.widths = widths;
        self.offsets = offsets;
        self.per_bar_colors = per_bar_colors;
        self.candles = candles;
        self.fills = fills;
        self.drawings = drawings;
        self.tables = tables;
        self.requests = requests;
    }

    /// Drops the outputs that belong to bars this run does not have, keeping the styles.
    fn clear_output(&mut self) {
        self.stored = None;
        self.stored_tail = None;
        self.values.clear();
        self.per_bar_colors.clear();
        self.candles.clear();
        self.fills.clear();
        self.drawings.clear();
        self.tables.clear();
    }

    /// Whether the drawn picture still belongs to `data`: the same script and first bar, with
    /// no bars lost, and either the same count or a bar still opening at the drawn tail's time.
    /// A new bar, a closing bar or a tick then keeps the picture until its run lands instead of
    /// blanking the chart.
    fn keeps_picture(&self, version: Version, data: &[Bar]) -> bool {
        let (Some(stored), Some(tail)) = (self.stored, self.stored_tail.as_ref()) else {
            return false;
        };
        if stored.0 != version.0 || stored.2 != version.2 || stored.1 > version.1 {
            return false;
        }
        // A tick updates the last drawn bar in place; an added bar leaves it at its index. Only
        // its open time decides that: the closing bar takes its final values after the picture
        // was drawn, and those move its prices, not the bars' positions.
        stored.1 == version.1
            || data
                .get(stored.1.saturating_sub(1))
                .is_some_and(|bar| bar.time == tail.time)
    }

    /// What the last run could not do, with source lines, for the editor.
    pub fn diagnostics(&self) -> &[crate::ast::Diagnostic] {
        self.script.diagnostics()
    }
}

impl Indicator for PineStudy {
    fn name(&self) -> &str {
        &self.name
    }

    fn script_editable(&self) -> bool {
        true
    }

    fn style_colors_editable(&self) -> bool {
        self.style_colors_editable
    }

    fn set_script_source(&mut self, source: &str) -> Result<(), String> {
        self.set_source(source)
    }

    fn set_chart_colors(&mut self, background: Color32, foreground: Color32) -> bool {
        self.set_chart_colors(background, foreground)
    }

    fn calculate(&mut self, data: &[Bar]) {
        let output = self.script.run(data, &self.context, &self.sources);
        self.store(stored(output, data.len()));
        self.stored = Some(state_of(self.generation, data));
        self.stored_tail = data.last().cloned();
    }

    fn values(&self) -> &IndicatorValues {
        &self.values
    }

    fn data_requests(&self) -> Vec<StudyDataRequest> {
        self.requests
            .iter()
            .map(|(symbol, timeframe)| StudyDataRequest {
                symbol: symbol.clone(),
                timeframe: Some(*timeframe),
                metric: None,
            })
            .collect()
    }

    fn update_data(&mut self, data: &[Bar], _from: usize, sources: &[StudyData<'_>]) {
        if data.is_empty() {
            // The chart drops the values of bars it no longer has. The styles and drawings stay
            // until the next finished run replaces them, and so do values for bars it still has.
            if !self.update_ready() {
                self.values.clear();
            }
            return;
        }
        let version = state_of(self.generation, data);
        if self.settle {
            // Export, a snapshot or an undo step reads the values at once.
            self.settle = false;
            if let Some(task) = self.task.take() {
                task.cancel.store(true, Ordering::Relaxed);
            }
            self.sources = security_sources(sources);
            self.calculate(data);
            return;
        }
        if let Some(task) = self.task.take() {
            let output = take_result(&task.result);
            match output {
                Some((output, cost)) if task.version == version => {
                    self.store(output);
                    self.stored = Some(version);
                    self.stored_tail = data.last().cloned();
                    self.last_cost = Some(cost);
                    return;
                }
                // A run for other bars is stale; the newer bars below start another, and what it
                // took still tells how long the next one needs.
                Some((_, cost)) => self.last_cost = Some(cost),
                // The same bars: the running run is the one wanted, and the picture stays
                // until it lands.
                None if task.version == version => {
                    self.task = Some(task);
                    if !self.keeps_picture(version, data) {
                        self.clear_output();
                    }
                    return;
                }
                // The bars moved on, as when a drag pages older ones in: stop this run and
                // start the one these bars need instead of waiting for a result to discard.
                None => task.cancel.store(true, Ordering::Relaxed),
            }
        }
        let Some(ctx) = self.ctx.clone() else {
            self.sources = security_sources(sources);
            self.calculate(data);
            return;
        };
        // Values of other bars must not stay on these: a prepend moves every one of them. Values
        // for these bars are the picture the run replaces, so they stay while it runs.
        if !self.keeps_picture(version, data) {
            self.clear_output();
        }
        let sources = security_sources(sources);
        let cancel = Arc::new(AtomicBool::new(false));
        let mut context = self.context.clone();
        context.cancel = Some(Arc::clone(&cancel));
        let result: Arc<Mutex<Option<(Stored, f64)>>> = Arc::new(Mutex::new(None));
        let job = Job {
            script: Arc::clone(&self.script),
            context,
            bars: data.to_vec(),
            sources,
            result: Arc::clone(&result),
            cancel: Arc::clone(&cancel),
            ctx,
        };
        if self.runner.is_none() {
            self.runner = Some(runner());
        }
        if let Some(worker) = &self.runner {
            if let Err(error) = worker.send(job) {
                // The worker is gone; a fresh one takes this run.
                self.runner = Some(runner());
                if let Some(worker) = &self.runner {
                    let _ = worker.send(error.0);
                }
            }
        }
        self.task = Some(RunTask {
            result,
            version,
            cancel,
        });
    }

    fn update_ready(&mut self) -> bool {
        self.task.as_ref().is_some_and(|task| {
            task.result
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .is_some()
        })
    }

    fn run_cost(&mut self) -> Option<f64> {
        self.last_cost.take()
    }

    fn settle(&mut self) {
        self.settle = true;
    }

    fn update(&mut self, data: &[Bar], from: usize) {
        if data.is_empty() {
            // The chart blanks a study whose values belong to other bars. A finished run already
            // holds the values for these bars, so the lines keep their picture until it lands.
            if !self.update_ready() {
                self.values.clear();
            }
            return;
        }
        self.update_data(data, from, &[]);
    }

    fn inputs(&self) -> Vec<StudyInput> {
        self.inputs.clone()
    }

    fn set_input(&mut self, id: &str, value: InputValue) -> Result<(), StudyError> {
        let Some(index) = self.inputs.iter().position(|input| input.id == id) else {
            return Err(StudyError::UnknownInput(id.into()));
        };
        if !self.inputs[index].accepts(&value) {
            return Err(StudyError::InvalidInput {
                id: id.to_owned(),
                reason: "is outside its accepted values".into(),
            });
        }
        // The settings dialog sends the study's own inputs back; setting one again would clear
        // the values the last run drew until a new run lands.
        if self.inputs[index].value == value {
            return Ok(());
        }
        let Some(decl) = self
            .script
            .inputs()
            .iter()
            .find(|decl| decl.key == id)
            .cloned()
        else {
            return Err(StudyError::UnknownInput(id.into()));
        };
        Arc::make_mut(&mut self.script).set_input(decl.id, pine_value(&decl, &value));
        self.inputs[index].value = value;
        self.values.clear();
        self.generation += 1;
        Ok(())
    }

    fn colors(&self) -> Vec<Color32> {
        self.colors.clone()
    }

    fn set_colors(&mut self, colors: Vec<Color32>) {
        if !colors.is_empty() {
            self.colors = colors;
        }
    }

    fn plot_style(&self, line: usize) -> egui_charts::studies::PlotStyle {
        egui_charts::studies::PlotStyle {
            color: self.colors.get(line).copied().unwrap_or(Color32::WHITE),
            width: self.widths.get(line).copied().unwrap_or(1.0),
            pattern: self.patterns.get(line).copied().unwrap_or_default(),
            plot_type: self.plot_types.get(line).copied().unwrap_or_default(),
            visible: self.plot_visible.get(line).copied().unwrap_or(true),
        }
    }

    fn plot_offset(&self, line: usize) -> isize {
        self.offsets.get(line).copied().unwrap_or(0)
    }

    fn plot_color(&self, line: usize, bar: usize) -> Option<Color32> {
        self.per_bar_colors
            .get(line)
            .and_then(|colors| colors.get(bar))
            .copied()
            .flatten()
    }

    fn fills(&self) -> Vec<StudyFill> {
        self.fills.clone()
    }

    fn candles(&self) -> &[StudyCandle] {
        &self.candles
    }

    fn table(&self) -> Option<&StudyTable> {
        self.tables.first()
    }

    fn tables(&self) -> Vec<&StudyTable> {
        self.tables.iter().collect()
    }

    fn markers(&self) -> &[IndicatorMarker] {
        // `plotshape` marks are drawn as the glyph labels in `drawings`; the chart's own marker
        // triangles would draw a second, differently sized and coloured set.
        &[]
    }

    fn drawings(&self) -> &[Drawing] {
        &self.drawings
    }

    fn keeps_drawing_style(&self) -> bool {
        true
    }

    fn line_names(&self) -> Vec<String> {
        self.line_names.clone()
    }

    fn line_count(&self) -> usize {
        self.line_names.len()
    }

    fn is_overlay(&self) -> bool {
        self.overlay
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    fn set_timeframe(&mut self, timeframe: Timeframe) {
        if self.context.timeframe != timeframe {
            self.generation += 1;
        }
        self.context.timeframe = timeframe;
    }

    fn set_instrument(&mut self, instrument: Option<&Instrument>) -> bool {
        let symbol = instrument
            .map(|instrument| instrument.symbol.clone())
            .unwrap_or_default();
        let mintick = instrument
            .and_then(|instrument| instrument.tick_size)
            .filter(|tick| *tick > 0.0)
            .unwrap_or(0.01);
        let exchange = instrument
            .and_then(|instrument| instrument.exchange.clone())
            .unwrap_or_default();
        let root = instrument
            .and_then(|instrument| instrument.root.clone())
            .unwrap_or_else(|| symbol.clone());
        let symbol_type = instrument
            .and_then(|instrument| instrument.symbol_type)
            .map(|kind| kind.to_string())
            .unwrap_or_default();
        let changed = symbol != self.context.symbol
            || mintick != self.context.mintick
            || exchange != self.context.exchange
            || root != self.context.root
            || symbol_type != self.context.symbol_type;
        self.context.symbol = symbol;
        self.context.mintick = mintick;
        self.context.exchange = exchange;
        self.context.root = root;
        self.context.symbol_type = symbol_type;
        if changed {
            self.generation += 1;
        }
        changed
    }

    fn clone_box(&self) -> Box<dyn Indicator> {
        Box::new(self.clone())
    }
}

/// The histories a run reads besides its own bars.
fn security_sources(sources: &[StudyData<'_>]) -> Vec<SecurityData> {
    sources
        .iter()
        .map(|source| SecurityData {
            symbol: source.request.symbol.clone(),
            timeframe: source.timeframe,
            bars: source.bars.to_vec(),
        })
        .collect()
}

/// What a run was calculated from: the script and context generation and the ends of the bars.
fn state_of(generation: u64, bars: &[Bar]) -> Version {
    (
        generation,
        bars.len(),
        bars.first().map(|bar| bar.time.timestamp_millis()),
        bars.last().map(|bar| bar.time.timestamp_millis()),
    )
}

/// The finished output of `result`, if its thread has put one there, with what it took to build.
fn take_result(result: &Arc<Mutex<Option<(Stored, f64)>>>) -> Option<(Stored, f64)> {
    result
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
}

/// One Pine drawing as a chart drawing: a trend line, a text label or a rectangle.
fn study_drawing(output: &DrawingOutput) -> Drawing {
    let (tool, points) = match output.kind {
        DrawingKind::Line => (
            DrawingToolType::TrendLine,
            vec![output.first, output.second],
        ),
        DrawingKind::Label => (DrawingToolType::TextLabel, vec![output.first]),
        DrawingKind::Box => (DrawingToolType::Rect, vec![output.first, output.second]),
        // A `linefill` is the polygon through both lines' ends.
        DrawingKind::Fill => {
            let mut points = vec![output.first, output.second];
            points.extend(output.quad.into_iter().flatten());
            (DrawingToolType::Polyline, points)
        }
    };
    let mut drawing = Drawing::new(0, tool);
    drawing.chart_points = points
        .into_iter()
        .map(|(bar, price)| ChartPoint::new(bar, price))
        .collect();
    drawing.completed = true;
    drawing.closed = output.kind == DrawingKind::Fill;
    drawing.extend_left = output.extend_left;
    drawing.extend_right = output.extend_right;
    drawing.color = output.color.to_srgba_unmultiplied();
    drawing.stroke_width = output.width;
    drawing.line_style = output.style;
    drawing.font_size = output.font_size;
    drawing.fill_color = output.fill_color.map(|color| color.to_srgba_unmultiplied());
    drawing.text_color = output.text_color.map(|color| color.to_srgba_unmultiplied());
    drawing.text_anchor = output.text_anchor;
    if !output.text.is_empty() {
        drawing.text = Some(output.text.clone());
    }
    drawing
}

/// A `plotshape` mark as a text label at its bar and price.
fn study_shape(mark: &ShapeMark) -> Drawing {
    let mut drawing = Drawing::new(0, DrawingToolType::TextLabel);
    drawing.chart_points = vec![ChartPoint::new(mark.bar as f32, mark.value)];
    drawing.completed = true;
    if mark.pinned {
        // The chart pins this label to the pane edge `above` names instead of to its price.
        drawing.screen_anchor = Some([0.5, if mark.above { 0.0 } else { 1.0 }]);
    }
    // The glyph sits just outside the point: above the high an `abovebar` mark names, or below
    // its low. A mark pinned to the pane edge keeps its text inside the pane instead.
    drawing.text_anchor = match (mark.pinned, mark.above) {
        (true, true) => TextAnchor::Below,
        (true, false) => TextAnchor::Above,
        (false, true) => TextAnchor::Above,
        (false, false) => TextAnchor::Below,
    };
    if mark.auto_size {
        // `size.auto`: the mark is as wide as a bar, so its point size tracks the bar spacing.
        drawing.text_follows_zoom = true;
        drawing.text_zoom_spacing = Some(mark.font_size);
    }
    drawing.color = mark.color.to_srgba_unmultiplied();
    drawing.font_size = mark.font_size;
    drawing.text_color = Some(
        mark.text_color
            .unwrap_or(mark.color)
            .to_srgba_unmultiplied(),
    );
    drawing.text = Some(mark.text.clone());
    drawing
}

/// The timeframe an `input.timeframe` default names: Pine's `5`, `60`, `240`, `D` or `1D`, or a
/// bare minute count the presets leave out, such as `10`.
fn pine_timeframe(text: &str) -> Option<Timeframe> {
    Timeframe::from_resolution(text)
        .or_else(|| text.parse().ok())
        .or_else(|| {
            let minutes = text.parse::<u64>().ok().filter(|minutes| *minutes > 0)?;
            std::num::NonZeroU64::new(minutes * 60).map(Timeframe::Custom)
        })
}

/// The library schema of one `input.*` call.
fn study_input(decl: &InputDecl) -> StudyInput {
    let id = decl.key.clone();
    let (value, kind) = match (&decl.kind, &decl.default) {
        (crate::ast::InputKind::Integer { min, max }, default) => {
            let value = default.number().unwrap_or(0.0) as i32;
            let min = min.map(|min| min as i32).unwrap_or(i32::MIN);
            let max = max.map(|max| max as i32).unwrap_or(i32::MAX);
            (InputValue::Integer(value), InputKind::Integer(min, max))
        }
        (crate::ast::InputKind::Number { min, max }, default) => {
            let value = default.number().unwrap_or(0.0);
            let min = min.unwrap_or(-1e300);
            let max = max.unwrap_or(1e300);
            (InputValue::Number(value), InputKind::Number(min, max))
        }
        (crate::ast::InputKind::Toggle, default) => (
            InputValue::Toggle(default.flag().unwrap_or(false)),
            InputKind::Toggle,
        ),
        (crate::ast::InputKind::Color, default) => (
            InputValue::Color(default.color().unwrap_or(Color32::WHITE)),
            InputKind::Color,
        ),
        (crate::ast::InputKind::Timeframe, default) => (
            InputValue::Timeframe(default.text().and_then(pine_timeframe)),
            InputKind::Timeframe,
        ),
        // A symbol input keeps the id its script declares, as TradingView hands it back.
        (crate::ast::InputKind::Symbol, default) => (
            InputValue::Symbol(default.text().unwrap_or_default().to_owned()),
            InputKind::Symbol,
        ),
        // A source input is the price field its default names, fed by the chart's bars.
        (crate::ast::InputKind::Source, default) => (
            InputValue::Source(StudySource::Price(
                default
                    .text()
                    .and_then(price_source)
                    .unwrap_or(PriceSource::Close),
            )),
            InputKind::Source,
        ),
        // An `input.session` is edited as its start and end times, and the study reads the text
        // Pine expects, `HHMM-HHMM`.
        (crate::ast::InputKind::Session, default) => (
            InputValue::Text(default.text().unwrap_or_default().to_owned()),
            InputKind::Session,
        ),
        (crate::ast::InputKind::Choice(choices), default) => {
            let index = default
                .text()
                .and_then(|text| choices.iter().position(|choice| choice == text))
                .unwrap_or(0);
            (
                InputValue::Choice(index),
                InputKind::Choice(choices.clone()),
            )
        }
        (crate::ast::InputKind::Text, default) => (
            InputValue::Text(default.text().unwrap_or_default().to_owned()),
            InputKind::Text,
        ),
    };
    let mut input = StudyInput::new(id, decl.title.clone(), value, kind);
    input.group = decl.group.clone();
    input.inline = decl.inline.clone();
    input.tooltip = decl.tooltip.clone();
    input.hidden_in_status = decl.hidden;
    input.active = decl.active.clone();
    input
}

/// The chart price field a Pine source name reads.
fn price_source(name: &str) -> Option<PriceSource> {
    Some(match name {
        "open" => PriceSource::Open,
        "high" => PriceSource::High,
        "low" => PriceSource::Low,
        "close" => PriceSource::Close,
        "hl2" => PriceSource::HL2,
        "hlc3" => PriceSource::HLC3,
        "ohlc4" => PriceSource::OHLC4,
        _ => return None,
    })
}

/// The Pine name of a chart price field.
fn price_source_name(source: PriceSource) -> &'static str {
    match source {
        PriceSource::Open => "open",
        PriceSource::High => "high",
        PriceSource::Low => "low",
        PriceSource::Close => "close",
        PriceSource::HL2 => "hl2",
        PriceSource::HLC3 => "hlc3",
        PriceSource::OHLC4 => "ohlc4",
    }
}

/// The Pine value an edited input holds.
fn pine_value(decl: &InputDecl, value: &InputValue) -> Value {
    match value {
        InputValue::Length(length) => Value::Num(*length as f64),
        InputValue::Integer(integer) => Value::Num(f64::from(*integer)),
        InputValue::Number(number) => Value::Num(*number),
        InputValue::Toggle(flag) => Value::Bool(*flag),
        InputValue::Color(color) => Value::Color(*color),
        InputValue::Choice(index) => match &decl.kind {
            crate::ast::InputKind::Choice(choices) => choices
                .get(*index)
                .map(|choice| Value::Str(choice.clone().into()))
                .unwrap_or(Value::Na),
            _ => Value::Num(*index as f64),
        },
        InputValue::Source(StudySource::Price(source)) => {
            Value::Str(price_source_name(*source).into())
        }
        InputValue::Source(_) => Value::Na,
        // The script reads Pine's own spelling, `60` and not the chart's `1h`.
        InputValue::Timeframe(timeframe) => timeframe
            .map(|timeframe| Value::Str(pine_period(timeframe).into()))
            .unwrap_or(Value::Na),
        InputValue::Symbol(symbol) => Value::Str(symbol.clone().into()),
        InputValue::Text(text) => Value::Str(text.clone().into()),
        _ => Value::Na,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;
    use egui_charts::studies::StudyCell;

    fn bars(closes: &[f64]) -> Vec<Bar> {
        closes
            .iter()
            .enumerate()
            .map(|(at, close)| {
                Bar::new(
                    DateTime::UNIX_EPOCH + chrono::Duration::minutes(at as i64),
                    *close,
                    close + 1.0,
                    close - 1.0,
                    *close,
                    1.0,
                )
            })
            .collect()
    }

    /// Waits for the run in flight to put its result where the next update takes it.
    fn wait_for_run(study: &mut PineStudy) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !study.update_ready() {
            assert!(std::time::Instant::now() < deadline, "the run finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    const TRIPLE_EMA: &str = "//@version=6\nindicator(\"Tripple EMA\", overlay=true)\nfast = input.int(3, \"Fast\")\nslow = input.int(5, \"Slow\")\na = ta.ema(close, fast)\nb = ta.ema(close, slow)\np1 = plot(a, \"Fast\", color=color.new(color.red, 40))\np2 = plot(b, \"Slow\", color=color.blue)\nfill(p1, p2, color=color.new(color.green, 90))\n";

    #[test]
    fn three_ema_plots_lines_a_fill_and_editable_inputs() {
        let mut study = PineStudy::new(TRIPLE_EMA).unwrap();
        assert!(study.is_overlay());
        assert_eq!(study.name(), "Tripple EMA");
        let data = bars(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        study.calculate(&data);
        assert_eq!(study.line_count(), 2);
        assert_eq!(study.line_names(), ["Fast", "Slow"]);
        assert!(study.values().value(0, 0).is_none());
        assert!(study.values().value(1, 4).is_some());
        assert_eq!(study.fills().len(), 1);
        assert_eq!(study.inputs().len(), 2);
        let fast = study.inputs()[0].id.clone();
        study
            .set_input(&fast, InputValue::Integer(4))
            .expect("the input accepts a length");
        study.calculate(&data);
        assert!(study.values().value(0, 3).is_some());
        assert_eq!(study.inputs()[0].default, InputValue::Integer(3));
    }

    /// The settings dialog sends the script's inputs back; an unchanged one keeps the run's
    /// values instead of clearing them until a new run lands.
    #[test]
    fn an_unchanged_input_keeps_the_run() {
        let mut study = PineStudy::new(TRIPLE_EMA).unwrap();
        let data = bars(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        study.calculate(&data);
        assert_eq!(study.values().len(), data.len());
        let generation = study.generation;
        let (id, value) = {
            let input = &study.inputs()[0];
            (input.id.clone(), input.value.clone())
        };
        study.set_input(&id, value).unwrap();
        assert_eq!(study.values().len(), data.len(), "the run's values stay");
        assert_eq!(study.generation, generation);
    }

    /// The Style tab's colour replaces a script's constant `color=`, while a per-bar palette
    /// the script paints itself stays.
    #[test]
    fn the_style_tabs_colour_replaces_a_scripts_constant_plot_colour() {
        use egui_charts::studies::{ConfiguredStudy, Indicator};

        let mut study = ConfiguredStudy::new(Box::new(
            PineStudy::new("indicator(\"T\")\nplot(close, color=color.red)\n").unwrap(),
        ));
        assert!(study.style_colors_editable());
        study.calculate(&bars(&[1.0, 2.0, 3.0]));
        assert_eq!(study.plot_style(0).color, Color32::RED);
        assert_eq!(
            study.plot_color(0, 1),
            None,
            "a constant colour is the plot's own, not a per-bar palette"
        );

        let mut settings = study.settings();
        settings.plots[0].color = Color32::BLUE;
        study.apply_settings(&[], settings).unwrap();

        assert_eq!(study.plot_style(0).color, Color32::BLUE);
        assert_eq!(
            study.plot_color(0, 1),
            None,
            "the script's red no longer wins over the Style tab"
        );
    }

    /// A script that colours its plots from inputs draws those colours itself, so the Style tab
    /// hides its pickers and a changed input reaches the chart.
    #[test]
    fn input_colours_hide_the_style_pickers_and_follow_the_input() {
        use egui_charts::studies::{ConfiguredStudy, Indicator};

        let source = "indicator(\"T\", overlay=true)\ncol = input.color(color.red, \"Colour\")\np1 = plot(close, color=col)\np2 = plot(open, color=col)\nfill(p1, p2, color=color.new(col, 90))\n";
        let mut study = ConfiguredStudy::new(Box::new(PineStudy::new(source).unwrap()));
        assert!(!study.style_colors_editable());
        let data = bars(&[1.0, 2.0, 3.0]);
        study.calculate(&data);
        assert_eq!(study.plot_style(0).color, Color32::RED);

        let id = study
            .inputs()
            .into_iter()
            .find(|input| input.label == "Colour")
            .expect("the colour input")
            .id;
        let settings = study.settings();
        study
            .apply_settings(&[(id, InputValue::Color(Color32::BLUE))], settings)
            .unwrap();
        assert_eq!(
            study
                .inputs()
                .into_iter()
                .find(|input| input.label == "Colour")
                .unwrap()
                .value,
            InputValue::Color(Color32::BLUE)
        );
        study.calculate(&data);

        assert_eq!(study.plot_style(0).color, Color32::BLUE);
        assert_eq!(study.plot_style(1).color, Color32::BLUE);
        assert_eq!(study.settings().plots[0].color, Color32::BLUE);
        let fill = study.fills()[0].color;
        let [red, green, blue, _] = fill.to_srgba_unmultiplied();
        assert_eq!((red, green, blue), (0, 0, 255));
    }

    /// Fixed colours stay editable, including one chosen by a condition or an input switch.
    #[test]
    fn fixed_colours_keep_the_style_pickers() {
        let study = PineStudy::new(
            "indicator(\"T\")\nalpha = 40\nshow = input.bool(true, \"Show\")\nplot(close, color=show ? color.red : color.green)\nplot(open, color=color.new(color.blue, alpha))\n",
        )
        .unwrap();
        assert!(study.style_colors_editable());
    }

    /// Positional `color` arguments count as much as named ones.
    #[test]
    fn positional_colours_are_checked_too() {
        let dynamic = PineStudy::new(
            "indicator(\"T\")\ncol = input.color(color.red, \"c\")\nplot(close, \"c\", col)\n",
        )
        .unwrap();
        assert!(!dynamic.style_colors_editable());
        let fixed = PineStudy::new("indicator(\"T\")\nplot(close, \"c\", color.red)\n").unwrap();
        assert!(fixed.style_colors_editable());
    }

    /// A script's band is one style row, and its switch takes the fill off the chart.
    #[test]
    fn a_script_band_is_a_style_row_that_turns_off() {
        use egui_charts::studies::{ConfiguredStudy, Indicator};

        let study = PineStudy::new(
            "indicator(\"V\", overlay=true)\nshow = input(true, \"Show\")\n[v, u, l] = ta.vwap(hlc3, bar_index == 0, 1)\nshown = show ? display.all : display.none\nupper = plot(u)\nlower = plot(l, display = shown)\nplot(v)\nfill(upper, lower, display = shown)\n",
        )
        .unwrap();
        // A script is wrapped before it runs, so its style list must grow with the plots it
        // declares afterwards.
        let mut study = ConfiguredStudy::new(Box::new(study));
        study.calculate(&bars(&[1.0, 2.0, 3.0]));
        let settings = study.settings();
        assert_eq!(settings.plots.len(), 3);
        assert_eq!(settings.fills.len(), 1);
        assert!(!study.fills().is_empty());
        let mut off = settings;
        off.fills[0].visible = false;
        study.apply_settings(&[], off).unwrap();
        assert!(study.fills().is_empty());
    }

    /// Styles saved from a script's run restore before the rebuilt study runs, and a run with
    /// fewer plots takes the styles of the plots it no longer draws away.
    #[test]
    fn a_scripts_saved_plot_styles_survive_the_rebuild() {
        use egui_charts::studies::{ConfiguredStudy, Indicator, StudyTemplate};

        let mut study = ConfiguredStudy::new(Box::new(
            PineStudy::new("indicator(\"T\")\nplot(close)\nplot(open)\nplot(high)\n").unwrap(),
        ));
        study.calculate(&bars(&[1.0, 2.0, 3.0]));
        let saved = StudyTemplate::from_study(&study).settings;
        assert_eq!(saved.plots.len(), 3);

        // A layout rebuilds the study before it has run, so it draws no plots yet.
        let mut rebuilt = ConfiguredStudy::new(Box::new(
            PineStudy::new("indicator(\"T\")\nplot(close)\nplot(open)\nplot(high)\n").unwrap(),
        ));
        rebuilt
            .apply_settings(&[], saved.clone())
            .expect("styles of plots a script declares after its run restore");
        assert_eq!(rebuilt.line_count(), 0);
        assert_eq!(rebuilt.settings().plots.len(), 3);

        let mut stale = saved.clone();
        let extra = stale.plots[2];
        stale.plots.push(extra);
        let mut one = ConfiguredStudy::new(Box::new(
            PineStudy::new("indicator(\"T\")\nplot(close)\n").unwrap(),
        ));
        one.calculate(&bars(&[1.0, 2.0]));
        one.apply_settings(&[], stale).unwrap();
        assert_eq!(one.settings().plots.len(), 1);

        let mut nothing = ConfiguredStudy::new(Box::new(
            PineStudy::new("indicator(\"T\")\nclose\n").unwrap(),
        ));
        nothing.apply_settings(&[], saved).unwrap();
        assert_eq!(nothing.settings().plots.len(), 3, "kept before the run");
        nothing.calculate(&bars(&[1.0, 2.0]));
        assert!(
            nothing.settings().plots.is_empty(),
            "a run without plots drops their styles"
        );
    }

    #[test]
    fn a_wrong_input_type_is_rejected() {
        let mut study = PineStudy::new(TRIPLE_EMA).unwrap();
        let fast = study.inputs()[0].id.clone();
        assert!(
            study
                .set_input(&fast, InputValue::Text("x".into()))
                .is_err()
        );
    }

    /// Saving an edited source re-parses it in place: the study keeps the inputs the script still
    /// declares and draws the new code, so the chart needs no remove and add.
    #[test]
    fn a_reloaded_script_keeps_its_inputs_and_takes_the_new_code() {
        let data = bars(&[1.0, 2.0]);
        let mut study = PineStudy::new(
            "indicator(\"T\")\nlen = input.int(2, \"Length\")\nplot(len)\n",
        )
        .unwrap();
        study
            .set_input("Length", InputValue::Integer(21))
            .expect("the input accepts a length");
        study
            .set_source("indicator(\"T\")\nlen = input.int(2, \"Length\")\nplot(len * 2)\n")
            .unwrap();
        assert_eq!(study.name(), "T");
        assert_eq!(study.inputs()[0].value, InputValue::Integer(21));
        study.calculate(&data);
        assert_eq!(study.values().line(0), &[42.0, 42.0]);
        // A source that does not parse is refused and leaves the study as it was.
        assert!(study.set_source("indicator(").is_err());
        assert_eq!(study.inputs()[0].value, InputValue::Integer(21));
    }

    /// The chart hands the study its palette, so `chart.fg_color` is the colour the chart draws
    /// its text with and a theme change recomputes the study.
    #[test]
    fn chart_colours_reach_the_script_and_are_reported_once() {
        let mut study =
            PineStudy::new("indicator(\"T\")\nplot(color.r(chart.fg_color))\n").unwrap();
        study.calculate(&bars(&[1.0]));
        assert_eq!(study.values().line(0), &[209.0]);
        let (background, foreground) = (Color32::WHITE, Color32::from_rgb(16, 32, 48));
        assert!(study.set_chart_colors(background, foreground));
        assert!(!study.set_chart_colors(background, foreground));
        study.calculate(&bars(&[1.0]));
        assert_eq!(study.values().line(0), &[16.0]);
    }

    /// A timeframe input shows the default its script declares, and an edit reaches the script as
    /// the period Pine spells, not the chart's `1h`.
    #[test]
    fn a_timeframe_input_keeps_its_default_and_hands_the_script_a_pine_period() {
        let mut study = PineStudy::new(
            "indicator(\"T\")\ntf = input.timeframe(\"10\", \"TF\")\nplot(str.tonumber(tf))\n",
        )
        .unwrap();
        let custom = Timeframe::Custom(600.try_into().unwrap());
        assert_eq!(study.inputs()[0].value, InputValue::Timeframe(Some(custom)));
        study.calculate(&bars(&[1.0]));
        assert_eq!(study.values().line(0), &[10.0]);
        study
            .set_input("TF", InputValue::Timeframe(Some(Timeframe::Hour4)))
            .unwrap();
        study.calculate(&bars(&[1.0]));
        assert_eq!(study.values().line(0), &[240.0]);

        let named = |default: &str| {
            PineStudy::new(&format!(
                "indicator(\"T\")\ntf = input.timeframe(\"{default}\", \"TF\")\nplot(1)\n"
            ))
            .unwrap()
            .inputs()[0]
                .value
                .clone()
        };
        assert_eq!(named("60"), InputValue::Timeframe(Some(Timeframe::Hour1)));
        assert_eq!(named("D"), InputValue::Timeframe(Some(Timeframe::Day1)));
        assert_eq!(named(""), InputValue::Timeframe(None));
    }

    /// A symbol input shows and reads the id its script declares.
    #[test]
    fn a_symbol_input_keeps_its_default() {
        let mut study = PineStudy::new(
            "indicator(\"T\")\nsym = input.symbol(\"MT5:SPX500\", \"Symbol\")\nplot(str.length(sym))\n",
        )
        .unwrap();
        assert_eq!(
            study.inputs()[0].value,
            InputValue::Symbol("MT5:SPX500".into())
        );
        study.calculate(&bars(&[1.0]));
        assert_eq!(study.values().line(0), &[10.0]);
    }

    /// A session input is edited as two times and still holds the text the script reads.
    #[test]
    fn a_session_input_is_edited_as_times_and_keeps_its_text() {
        let mut study = PineStudy::new(
            "indicator(\"T\")\ns = input.session(\"0112-0212\", \"Session\")\nplot(1)\n",
        )
        .unwrap();
        assert!(matches!(study.inputs()[0].kind, InputKind::Session));
        assert_eq!(
            study.inputs()[0].value,
            InputValue::Text("0112-0212".into())
        );
        study
            .set_input("Session", InputValue::Text("0930-1600".into()))
            .unwrap();
        assert_eq!(
            study.inputs()[0].value,
            InputValue::Text("0930-1600".into())
        );
    }

    /// Saved instance settings key the inputs by these, so an edit above the call must not move
    /// them; a repeated title gets a number.
    #[test]
    fn input_keys_are_the_titles_not_the_positions() {
        let study = PineStudy::new(
            "indicator(\"T\")\na = input.int(3, \"Length\")\nb = input.int(2, \"Same\")\nc = input.int(1, \"Same\")\nplot(close)",
        )
        .unwrap();
        let inputs = study.inputs();
        let ids: Vec<&str> = inputs.iter().map(|input| input.id.as_str()).collect();
        assert_eq!(ids, ["Length", "Same", "Same (2)"]);
        let edited = PineStudy::new(
            "indicator(\"T\")\n// an edit above the call\nx = close\na = input.int(3, \"Length\")\nb = input.int(2, \"Same\")\nc = input.int(1, \"Same\")\nplot(x)",
        )
        .unwrap();
        assert_eq!(edited.inputs()[0].id, "Length");
    }

    /// The chart's legend offers the edit button only for a study the host can edit as a script.
    #[test]
    fn a_script_opens_in_the_editor() {
        let study = PineStudy::new("indicator(\"T\")\nplot(close)").unwrap();
        assert!(study.script_editable());
    }

    #[test]
    fn display_none_reaches_the_plot_style() {
        let mut study =
            PineStudy::new("indicator(\"T\")\nplot(close, display=display.none)\n").unwrap();
        study.calculate(&bars(&[1.0]));
        assert!(!study.plot_style(0).visible);
    }

    #[test]
    fn plotcandle_reaches_the_chart_candles() {
        let mut study = PineStudy::new(
            "indicator(\"T\", overlay=true)\nplotcandle(open, high, low, close, color=color.green)\n",
        )
        .unwrap();
        let chart = bars(&[1.0, 2.0]);
        study.calculate(&chart);
        let candles = study.candles();
        assert_eq!(candles.len(), 2);
        assert_eq!(candles[1].bars, 1..2);
        assert_eq!(candles[1].bar.high, 3.0);
        assert_eq!(candles[1].color, Some(Color32::GREEN));
        assert_eq!(candles[1].plot, 0);
        assert!(study.plot_style(0).visible);
    }

    #[test]
    fn another_symbol_becomes_a_study_data_request() {
        let mut study =
            PineStudy::new("indicator(\"T\")\nplot(request.security(\"BTCUSDT\", \"5\", close))\n")
                .unwrap();
        assert!(study.data_requests().is_empty());
        study.calculate(&bars(&[1.0, 2.0]));
        let requests = study.data_requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].symbol, "BTCUSDT");
        assert_eq!(requests[0].timeframe, Some(Timeframe::Min5));
    }

    #[test]
    fn another_symbol_history_reaches_the_plot() {
        let mut study =
            PineStudy::new("indicator(\"T\")\nplot(request.security(\"OTHER\", \"2\", close))\n")
                .unwrap();
        let chart = bars(&[1.0, 2.0, 3.0, 4.0, 5.0]);
        study.calculate(&chart);
        let request = study.data_requests().pop().expect("another symbol");
        assert_eq!(
            request.timeframe,
            Some(Timeframe::Custom(120.try_into().unwrap()))
        );
        let source: Vec<Bar> = [100.0, 200.0, 300.0, 400.0, 500.0]
            .iter()
            .enumerate()
            .map(|(at, close)| {
                Bar::new(
                    DateTime::UNIX_EPOCH + chrono::Duration::minutes(at as i64 * 2),
                    *close,
                    *close,
                    *close,
                    *close,
                    1.0,
                )
            })
            .collect();
        let timeframe = Timeframe::Custom(120.try_into().unwrap());
        let data = StudyData {
            request,
            bars: &source,
            clock: egui_charts::model::BarClock::new(timeframe),
            instrument: None,
            timeframe,
        };
        study.update_data(&chart, 0, &[data]);
        assert!(study.values().value(0, 0).is_none());
        assert!(study.values().value(0, 1).is_none());
        assert_eq!(study.values().value(0, 2), Some(100.0));
        assert_eq!(study.values().value(0, 3), Some(100.0));
        assert_eq!(study.values().value(0, 4), Some(200.0));
    }

    /// The CISD table's shape: a `request.security` row that reads `Loading` until the feed's
    /// finer history reaches the last chart bar, then the finer trend.
    #[test]
    fn a_lower_timeframe_row_leaves_loading_once_its_history_arrives() {
        let mut study = PineStudy::new(
            "//@version=6\nindicator(\"MTF\", overlay=true)\ntrend = close > open ? 1 : -1\nhtf = request.security(syminfo.tickerid, \"1\", trend)\nvar table t = table.new(position.top_right, 2, 2)\nif barstate.islast\n    table.cell(t, 0, 0, \"HTF\")\n    table.cell(t, 1, 0, htf == 1 ? \"UP\" : htf == -1 ? \"DOWN\" : \"Loading\")\n",
        )
        .unwrap();
        study.set_timeframe(Timeframe::Hour4);
        let chart: Vec<Bar> = [0, 4]
            .iter()
            .map(|hour| {
                Bar::new(
                    DateTime::UNIX_EPOCH + chrono::Duration::hours(*hour),
                    11.0,
                    12.0,
                    8.0,
                    9.0,
                    1.0,
                )
            })
            .collect();
        let trend_cell = |study: &PineStudy| study.tables()[0].rows[0][1].clone();

        study.calculate(&chart);
        let request = study.data_requests().pop().expect("the finer timeframe");
        assert_eq!(request.timeframe, Some(Timeframe::Min1));
        assert_eq!(trend_cell(&study), StudyCell::Text("Loading".into()));

        let source: Vec<Bar> = (0..480)
            .map(|minute| {
                Bar::new(
                    DateTime::UNIX_EPOCH + chrono::Duration::minutes(minute),
                    10.0,
                    11.0,
                    9.0,
                    10.5,
                    1.0,
                )
            })
            .collect();
        let data = StudyData {
            request,
            bars: &source,
            clock: egui_charts::model::BarClock::new(Timeframe::Min1),
            instrument: None,
            timeframe: Timeframe::Min1,
        };
        study.update_data(&chart, 0, &[data]);
        assert_eq!(trend_cell(&study), StudyCell::Text("UP".into()));
    }

    #[test]
    fn plotchar_text_is_drawn_as_a_label() {
        let mut study = PineStudy::new(
            "indicator(\"T\", overlay=true)\nplotchar(close > 0, text=\"Mon\", location=location.abovebar)\n",
        )
        .unwrap();
        study.calculate(&bars(&[10.0]));
        let drawings = study.drawings();
        assert_eq!(drawings.len(), 1);
        assert_eq!(drawings[0].text.as_deref(), Some("Mon"));
        assert_eq!(drawings[0].chart_points[0].price, 11.0);
    }

    #[test]
    fn syminfo_reads_the_instrument() {
        let mut study = PineStudy::new(
            "indicator(\"T\")\nplot(syminfo.type == \"crypto\" ? 1 : 0)\nplot(str.length(syminfo.prefix))\nplot(str.length(syminfo.root))\n",
        )
        .unwrap();
        let mut instrument = Instrument::new("BTCUSDT");
        instrument.exchange = Some("BINANCE".into());
        instrument.root = Some("BTC".into());
        instrument.symbol_type = Some(egui_charts::model::SymbolType::Crypto);
        assert!(study.set_instrument(Some(&instrument)));
        study.calculate(&bars(&[1.0]));
        assert_eq!(study.values().value(0, 0), Some(1.0));
        assert_eq!(study.values().value(1, 0), Some(7.0));
        assert_eq!(study.values().value(2, 0), Some(3.0));
    }

    #[test]
    fn a_pine_line_becomes_a_chart_drawing() {
        let mut study = PineStudy::new(
            "//@version=6\nindicator(\"L\", overlay=true)\nif barstate.islast\n    line.new(0, low, bar_index, high, color=color.red, width=2)\n",
        )
        .unwrap();
        let data = bars(&[1.0, 2.0, 3.0]);
        study.calculate(&data);
        let drawings = study.drawings();
        assert_eq!(drawings.len(), 1);
        assert_eq!(drawings[0].chart_points.len(), 2);
        assert_eq!(drawings[0].chart_points[0].bar_idx, 0.0);
        assert_eq!(drawings[0].chart_points[1].bar_idx, 2.0);
        assert!(study.keeps_drawing_style());
    }

    #[test]
    fn a_pine_box_extends_to_the_sides_its_extend_names() {
        let mut study = PineStudy::new(
            "//@version=6\nindicator(\"B\", overlay=true)\nif barstate.islast\n    box.new(0, high, 2, low, extend=extend.both)\n",
        )
        .unwrap();
        study.calculate(&bars(&[1.0, 2.0, 3.0]));
        let drawings = study.drawings();
        assert_eq!(drawings.len(), 1);
        assert_eq!(drawings[0].tool_type, DrawingToolType::Rect);
        assert!(drawings[0].extend_left && drawings[0].extend_right);
    }

    #[test]
    fn a_plotshape_mark_is_one_label_and_no_chart_marker() {
        let mut study = PineStudy::new(
            "//@version=4\nstudy(\"Fractals\", overlay=true)\nn = input(title=\"Periods\", defval=2, type=input.integer)\ndn = high[2] > high[1] and high[2] > high[0]\nplotshape(dn, location=location.abovebar, color=color.white)\n",
        )
        .unwrap();
        let data = bars(&[1.0, 2.0, 5.0, 2.0, 1.0]);
        study.calculate(&data);
        let drawings = study.drawings();
        assert_eq!(drawings.len(), 1, "{drawings:?}");
        // The glyph sits above the high, and the chart draws no second, red or green, triangle.
        assert_eq!(drawings[0].text_anchor, TextAnchor::Above);
        assert!(study.markers().is_empty());
    }

    /// A prepend over a long history runs on its own thread and lands on a later update.
    #[test]
    fn a_background_run_lands_after_the_bars_it_ran_on() {
        let mut study =
            PineStudy::new("//@version=6\nindicator(\"T\")\nplot(ta.ema(close, 3))").unwrap();
        study.set_context(Some(egui::Context::default()));
        let tail = bars(&[1.0, 2.0, 3.0, 4.0]);
        study.calculate(&tail);
        let mut longer = bars(&[0.5; 1200]);
        // Older bars page in before the held ones, so every drawn value moves to another index.
        longer
            .iter_mut()
            .for_each(|bar| bar.time -= chrono::Duration::minutes(1200));
        longer.extend(tail.iter().cloned());
        study.update_data(&longer, 0, &[]);
        assert!(
            study.values().is_empty(),
            "the values of the old bars are gone until the run lands"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !study.update_ready() {
            assert!(std::time::Instant::now() < deadline, "the run finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        study.update_data(&longer, 0, &[]);
        assert_eq!(study.values().len(), longer.len());
        assert!(study.values().value(0, longer.len() - 1).is_some());
    }

    /// A new bar keeps the drawn picture until the run for it lands, so the chart does not blink.
    #[test]
    fn a_new_bar_keeps_the_picture_until_its_run_lands() {
        let mut study = PineStudy::new(
            "//@version=6\nindicator(\"L\", overlay=true)\nplot(close)\nif barstate.islast\n    line.new(0, low, bar_index, high)\n",
        )
        .unwrap();
        study.set_context(Some(egui::Context::default()));
        let data = bars(&[1.0; 8]);
        study.calculate(&data);
        assert_eq!(study.values().len(), 8);
        assert_eq!(study.drawings().len(), 1);
        // A bar on the end leaves every drawn bar at its index.
        let longer = bars(&[1.0; 9]);
        study.update_data(&longer, 8, &[]);
        assert_eq!(
            study.values().len(),
            8,
            "the picture stays while the new run is in flight"
        );
        assert_eq!(study.drawings().len(), 1);
        wait_for_run(&mut study);
        study.update_data(&longer, 8, &[]);
        assert_eq!(study.values().len(), 9);
        assert_eq!(study.drawings()[0].chart_points[1].bar_idx, 8.0);
        // A tick rewrites the last drawn bar in place, and the picture still lines up.
        let mut ticked = longer.clone();
        ticked[8].close = 1.5;
        study.update_data(&ticked, 8, &[]);
        assert_eq!(study.values().len(), 9, "a tick must not blank the chart");
        assert_eq!(study.drawings().len(), 1);
    }

    /// The bar that just closed takes its final values after the picture was drawn, and then a
    /// new bar arrives. Its open time is unchanged, so the values still line up: the picture
    /// stays until the run for the new bar lands instead of blinking.
    #[test]
    fn a_closed_bar_moving_to_its_final_values_keeps_the_picture() {
        let mut study =
            PineStudy::new("//@version=6\nindicator(\"L\", overlay=true)\nplot(close)\n").unwrap();
        study.set_context(Some(egui::Context::default()));
        let drawn = bars(&[1.0; 8]);
        study.calculate(&drawn);
        assert_eq!(study.values().len(), 8);
        let mut closed = bars(&[1.0; 9]);
        closed[7].close = 1.5;
        study.update_data(&closed, 8, &[]);
        assert_eq!(study.values().len(), 8, "the lines blinked");
        wait_for_run(&mut study);
        study.update_data(&closed, 8, &[]);
        assert_eq!(study.values().len(), 9);
    }

    /// Export and undo settle a running script, so their values belong to the bars they hold.
    #[test]
    fn settling_calculates_without_waiting_for_a_frame() {
        let mut study =
            PineStudy::new("//@version=6\nindicator(\"T\")\nplot(ta.ema(close, 3))").unwrap();
        study.set_context(Some(egui::Context::default()));
        let tail = bars(&[1.0, 2.0, 3.0, 4.0]);
        study.calculate(&tail);
        let mut longer = bars(&[0.5; 1200]);
        longer.extend(tail.iter().cloned());
        study.update_data(&longer, 0, &[]);
        study.settle();
        study.update_data(&longer, 0, &[]);
        assert_eq!(study.values().len(), longer.len());
        assert!(!study.update_ready());
    }

    /// Adding a study starts its first run on a thread, not in the frame that adds it. The
    /// chart's blanking call drops the values of the old bars and keeps the styles.
    #[test]
    fn the_first_run_leaves_the_calling_thread() {
        let mut study = PineStudy::new("//@version=6\nindicator(\"T\")\nplot(close)").unwrap();
        study.set_context(Some(egui::Context::default()));
        let data = bars(&[1.0; 1200]);
        study.update_data(&data, 0, &[]);
        assert!(study.values().is_empty(), "the run is still on its thread");
        wait_for_run(&mut study);
        study.update_data(&data, 0, &[]);
        assert_eq!(study.values().len(), data.len());
        let names = study.line_names.len();
        study.update(&[], 0);
        assert!(study.values().is_empty());
        assert_eq!(study.line_names.len(), names, "the styles stay");
    }

    /// The chart blanks a study whose turn has not come while a finished run waits to be drawn:
    /// the lines keep their picture until that run lands, or they blink once per run.
    #[test]
    fn a_finished_run_keeps_the_lines_until_they_are_drawn() {
        let mut study = PineStudy::new("//@version=6\nindicator(\"T\")\nplot(close)").unwrap();
        study.set_context(Some(egui::Context::default()));
        let data = bars(&[1.0; 1200]);
        study.update_data(&data, 0, &[]);
        wait_for_run(&mut study);
        study.update_data(&data, 0, &[]);
        assert_eq!(study.values().len(), data.len());
        // A tick starts the next run; the blanking call comes before that run is drawn.
        study.update_data(&data, data.len() - 1, &[]);
        assert_eq!(study.values().len(), data.len(), "the lines blinked");
        wait_for_run(&mut study);
        study.update(&[], 0);
        assert_eq!(study.values().len(), data.len(), "the lines blinked");
        study.update_data(&data, 0, &[]);
        assert_eq!(study.values().len(), data.len());
    }

    /// A history page as a feed sends it: `count` bars of `timeframe` ending on the Monday
    /// session of 2026-11-30, with the weekend the venue closes for left out.
    fn live_bars(timeframe: Timeframe, count: usize) -> Vec<Bar> {
        use chrono::{Datelike, TimeZone, Timelike, Utc};

        let end = Utc.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap();
        let step = chrono::Duration::milliseconds(timeframe.duration_ms());
        let mut bars = Vec::new();
        let mut at = end;
        let mut price = 1000.0;
        while bars.len() < count {
            let weekend = at.weekday() == chrono::Weekday::Sat
                || (at.weekday() == chrono::Weekday::Fri && at.hour() >= 22)
                || (at.weekday() == chrono::Weekday::Sun && at.hour() < 22);
            if !weekend {
                bars.push(Bar::new(at, price, price + 1.0, price - 1.0, price, 1.0));
                price -= 0.5;
            }
            at -= step;
        }
        bars.reverse();
        bars
    }

    /// The chart's own scheduling, not only the study's, collects a background run after a
    /// switch: the picture must come back on the new bars.
    #[test]
    fn a_chart_switch_draws_the_picture_again() {
        use egui_charts::widget::SeriesId;
        use egui_charts::ChartBuilder;

        let Ok(source) = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../temp/pine/Trading Toolkit X Sessions.pine"
        )) else {
            return;
        };
        let ctx = egui::Context::default();
        let mut chart = ChartBuilder::new().build();
        chart.set_data(SeriesId::MAIN, live_bars(Timeframe::Min15, 1000));
        let mut study = PineStudy::new(&source).unwrap();
        study.set_context(Some(ctx.clone()));
        let id = chart.add_indicator(Box::new(study));
        let mut time = 0.0;
        let mut pump = |chart: &mut egui_charts::Chart| {
            time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1200.0, 800.0),
                )),
                time: Some(time),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    chart.show(ui);
                });
            });
            output.drop_without_applying_deltas();
        };
        for timeframe in [
            Timeframe::Min15,
            Timeframe::Hour1,
            Timeframe::Day1,
            Timeframe::Week1,
            Timeframe::Min15,
            Timeframe::Hour1,
        ] {
            chart.set_timeframe(timeframe);
            chart.set_data(SeriesId::MAIN, live_bars(timeframe, 1000));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            let mut drawn = false;
            while std::time::Instant::now() < deadline {
                pump(&mut chart);
                drawn = chart
                    .indicators()
                    .find(|(study, _)| *study == id)
                    .is_some_and(|(_, study)| !study.drawings().is_empty());
                if drawn {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(drawn, "{timeframe:?} never drew after a switch");
        }
    }

    /// The live path: a switch empties the bars, the feed answers with the latest page and then
    /// with older ones, and a tick keeps the forming bar moving. The picture must come back.
    #[test]
    fn a_reload_draws_the_picture_after_a_switch() {
        use egui_charts::widget::SeriesId;
        use egui_charts::ChartBuilder;

        let Ok(source) = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../temp/pine/Trading Toolkit X Sessions.pine"
        )) else {
            return;
        };
        let ctx = egui::Context::default();
        let mut chart = ChartBuilder::new().build();
        chart.set_data(SeriesId::MAIN, live_bars(Timeframe::Min15, 1000));
        let mut study = PineStudy::new(&source).unwrap();
        study.set_context(Some(ctx.clone()));
        let id = chart.add_indicator(Box::new(study));
        let mut time = 0.0;
        let mut pump = |chart: &mut egui_charts::Chart| {
            time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1200.0, 800.0),
                )),
                time: Some(time),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    chart.show(ui);
                });
            });
            output.drop_without_applying_deltas();
        };
        let drawn = |chart: &egui_charts::Chart| {
            chart
                .indicators()
                .find(|(study, _)| *study == id)
                .is_some_and(|(_, study)| !study.drawings().is_empty())
        };
        for _ in 0..100 {
            pump(&mut chart);
            if drawn(&chart) {
                break;
            }
        }
        for timeframe in [
            Timeframe::Hour1,
            Timeframe::Day1,
            Timeframe::Min5,
            Timeframe::Min15,
        ] {
            let bars = live_bars(timeframe, 1000);
            chart.set_timeframe(timeframe);
            chart.set_data(SeriesId::MAIN, Vec::new());
            // The instrument resolves and the history worker answers over later frames.
            for _ in 0..10 {
                pump(&mut chart);
            }
            chart.set_data(SeriesId::MAIN, bars[500..].to_vec());
            for _ in 0..3 {
                pump(&mut chart);
            }
            chart.set_data(SeriesId::MAIN, bars.clone());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            let mut drew = false;
            while std::time::Instant::now() < deadline {
                let mut tick = bars.last().unwrap().clone();
                tick.close += 0.1;
                tick.high = tick.high.max(tick.close);
                chart.update(SeriesId::MAIN, tick);
                pump(&mut chart);
                if drawn(&chart) {
                    drew = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(drew, "{timeframe:?} never drew after a reload");
        }
    }

    /// The chart asks for a full recompute whenever a history the script reads changes. The bars
    /// are the same then, so the picture drawn stays until the new run lands instead of blinking.
    #[test]
    fn a_full_recompute_keeps_the_picture_of_the_same_bars() {
        let mut study = PineStudy::new("//@version=6\nindicator(\"T\")\nplot(close)").unwrap();
        study.set_context(Some(egui::Context::default()));
        let data = bars(&[1.0; 1200]);
        study.update_data(&data, 0, &[]);
        wait_for_run(&mut study);
        study.update_data(&data, 0, &[]);
        assert_eq!(study.values().len(), data.len());
        study.update_data(&data, 0, &[]);
        assert_eq!(study.values().len(), data.len(), "the lines blinked");
        wait_for_run(&mut study);
        study.update_data(&data, 0, &[]);
        assert_eq!(study.values().len(), data.len());
        // A picture of other bars still goes: a prepend moves every value.
        let mut longer = bars(&[0.5; 100]);
        longer.extend(data);
        study.update_data(&longer, 0, &[]);
        assert!(
            study.values().is_empty(),
            "values of other bars stay on these"
        );
    }
}
