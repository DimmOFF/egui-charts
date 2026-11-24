//! The parsed shape of a script: statements, expressions, inputs and the diagnostics the editor
//! shows for what this subset does not run.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::value::Value;

/// Identifies a call site, so a builtin keeps its state (`ta.ema`'s previous value) between bars
/// and an `input.*` keeps the value the user set.
pub type NodeId = u32;

/// A parse-time note about a construct this subset parses but does not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub message: String,
}

/// What kind of edit an `input.*` call offers.
#[derive(Clone, Debug, PartialEq)]
pub enum InputKind {
    Integer { min: Option<f64>, max: Option<f64> },
    Number { min: Option<f64>, max: Option<f64> },
    Toggle,
    Text,
    Color,
    Timeframe,
    Session,
    Symbol,
    /// A price field the chart feeds, as `input.source(hlc3)` asks.
    Source,
    Choice(Vec<String>),
}

/// One `input.*` call, in source order.
#[derive(Clone, Debug)]
pub struct InputDecl {
    pub id: NodeId,
    /// The settings key of this input. The parse-time [`id`](Self::id) moves when the script is
    /// edited, so saved settings are keyed by the title the user sees; see [`assign_input_keys`].
    pub key: String,
    pub kind: InputKind,
    pub title: String,
    pub default: Value,
    /// The `group` heading the input appears under.
    pub group: Option<String>,
    /// Inputs sharing this `inline` value sit on one row.
    pub inline: Option<String>,
    /// The `tooltip` shown beside the input.
    pub tooltip: Option<String>,
    /// The script asked for the input's value to stay out of the study's status line, as
    /// `display = display.none` does in TradingView. Settings still list the input.
    pub hidden: bool,
    /// The variable the input is assigned to, such as `showBand_1`.
    pub variable: Option<String>,
    /// The boolean input whose variable or key `active` names; the editor shows this input
    /// disabled while that one is off.
    pub active: Option<String>,
}

/// Fills [`InputDecl::key`] for the inputs of one script.
///
/// A saved instance stores its values by these keys, so a key has to survive edits above the
/// `input()` call: it is the title (and group) the user sees, with a counter for repeats.
pub(crate) fn assign_input_keys(inputs: &mut [InputDecl]) {
    for at in 0..inputs.len() {
        let base = match inputs[at].group.as_deref() {
            Some(group) if !group.is_empty() => format!("{group}/{}", inputs[at].title),
            _ => inputs[at].title.clone(),
        };
        let base = base.trim();
        let base = if base.is_empty() { "input" } else { base };
        let mut key = base.to_owned();
        let mut copy = 2;
        while inputs[..at].iter().any(|input| input.key == key) {
            key = format!("{base} ({copy})");
            copy += 1;
        }
        inputs[at].key = key;
    }
    // `active = showBand_1` names the variable, while settings key an input by its title.
    let variables: HashMap<String, String> = inputs
        .iter()
        .filter_map(|input| Some((input.variable.clone()?, input.key.clone())))
        .collect();
    for input in inputs {
        if let Some(active) = &mut input.active {
            match variables.get(active) {
                Some(key) => *active = key.clone(),
                None => input.active = None,
            }
        }
    }
}

/// A call argument, named when the script names it.
#[derive(Clone, Debug)]
pub struct Arg {
    pub name: Option<String>,
    pub value: Expr,
}

#[derive(Clone, Debug)]
pub enum Expr {
    Number(f64),
    Bool(bool),
    Str(Arc<str>),
    Color(u32),
    Na,
    Ident(String),
    Member {
        target: Box<Expr>,
        name: String,
    },
    Call {
        id: NodeId,
        /// `ta.ema` is `["ta", "ema"]`; a script's own function is `["myFunc"]`.
        callee: Vec<String>,
        /// The object or array a method is called on: `values.push(1)` keeps `values` here.
        receiver: Option<Box<Expr>>,
        args: Vec<Arg>,
        line: usize,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    Unary {
        op: &'static str,
        value: Box<Expr>,
    },
    Binary {
        op: &'static str,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then: Box<Expr>,
        otherwise: Box<Expr>,
    },
    /// Pine's `x = if cond` вЂ¦ `else` вЂ¦, which yields the last value of the taken block.
    If {
        cond: Box<Expr>,
        then: Block,
        otherwise: Option<Block>,
    },
    /// A literal list, as `input.string` options use.
    Array(Vec<Expr>),
    /// A lambda: `(x) => x > 0`, passed to `array.every` and its siblings.
    Lambda {
        params: Vec<String>,
        body: Box<Expr>,
    },
    /// Pine's `switch`: the body of the first arm whose condition matches the subject.
    Switch {
        /// The value the arms compare against; absent for a plain boolean `switch`.
        subject: Option<Box<Expr>>,
        arms: Vec<SwitchArm>,
    },
}

impl Expr {
    /// Visits this expression and every subexpression, for the analyses a run does once.
    pub fn visit(&self, f: &mut impl FnMut(&Expr)) {
        f(self);
        match self {
            Expr::Member { target, .. } => target.visit(f),
            Expr::Call { receiver, args, .. } => {
                if let Some(receiver) = receiver {
                    receiver.visit(f);
                }
                for arg in args {
                    arg.value.visit(f);
                }
            }
            Expr::Index { target, index } => {
                target.visit(f);
                index.visit(f);
            }
            Expr::Unary { value, .. } => value.visit(f),
            Expr::Binary { left, right, .. } => {
                left.visit(f);
                right.visit(f);
            }
            Expr::Ternary {
                cond,
                then,
                otherwise,
            } => {
                cond.visit(f);
                then.visit(f);
                otherwise.visit(f);
            }
            Expr::If {
                cond,
                then,
                otherwise,
            } => {
                cond.visit(f);
                visit_stmts(then, f);
                if let Some(otherwise) = otherwise {
                    visit_stmts(otherwise, f);
                }
            }
            Expr::Array(items) => {
                for item in items {
                    item.visit(f);
                }
            }
            Expr::Lambda { body, .. } => body.visit(f),
            Expr::Switch { subject, arms } => {
                if let Some(subject) = subject {
                    subject.visit(f);
                }
                for arm in arms {
                    for cond in &arm.conds {
                        cond.visit(f);
                    }
                    visit_stmts(&arm.body, f);
                }
            }
            _ => {}
        }
    }
}

/// Visits every expression a block holds, including those inside functions and types.
pub fn visit_stmts(body: &[Stmt], f: &mut impl FnMut(&Expr)) {
    for statement in body {
        match statement {
            Stmt::Assign { value, .. } | Stmt::Expr(value) | Stmt::Tuple { value, .. } => {
                value.visit(f)
            }
            Stmt::If {
                cond,
                then,
                otherwise,
            } => {
                cond.visit(f);
                visit_stmts(then, f);
                if let Some(otherwise) = otherwise {
                    visit_stmts(otherwise, f);
                }
            }
            Stmt::For {
                from,
                to,
                step,
                body,
                ..
            } => {
                from.visit(f);
                to.visit(f);
                if let Some(step) = step {
                    step.visit(f);
                }
                visit_stmts(body, f);
            }
            Stmt::ForIn { iterable, body, .. } => {
                iterable.visit(f);
                visit_stmts(body, f);
            }
            Stmt::While { cond, body, .. } => {
                cond.visit(f);
                visit_stmts(body, f);
            }
            Stmt::FieldAssign { target, value, .. } => {
                target.visit(f);
                value.visit(f);
            }
            Stmt::Function(function) => {
                for default in function.defaults.iter().flatten() {
                    default.visit(f);
                }
                visit_stmts(&function.body, f);
            }
            Stmt::Type(declaration) => {
                for field in &declaration.fields {
                    if let Some(default) = &field.default {
                        default.visit(f);
                    }
                }
            }
            _ => {}
        }
    }
}

/// One branch of a `switch`.
#[derive(Clone, Debug)]
pub struct SwitchArm {
    /// The values or conditions to compare; empty for the default `=> вЂ¦` arm.
    pub conds: Vec<Expr>,
    /// The statements whose last value the arm answers with.
    pub body: Block,
}

pub type Block = Vec<Stmt>;

#[derive(Clone, Debug)]
pub enum Stmt {
    Assign {
        name: String,
        value: Expr,
        /// `var x = вЂ¦` evaluates on the first bar only.
        sticky: bool,
        /// `x := вЂ¦` writes the variable in the scope that declared it.
        reassign: bool,
    },
    /// `[a, b] = f()`: the names take the values a call answers with.
    Tuple {
        names: Vec<String>,
        value: Expr,
        /// `var [a, b] = вЂ¦` evaluates on the first bar only.
        sticky: bool,
    },
    If {
        cond: Expr,
        then: Block,
        otherwise: Option<Block>,
    },
    /// Pine's `for i = from to to [by step]`.
    For {
        line: usize,
        var: String,
        from: Expr,
        to: Expr,
        step: Option<Expr>,
        body: Block,
    },
    /// Pine's `for value in array`, and `for [a, b] in array` for tuples.
    ForIn {
        line: usize,
        vars: Vec<String>,
        iterable: Expr,
        body: Block,
    },
    While {
        line: usize,
        cond: Expr,
        body: Block,
    },
    Break,
    Continue,
    /// `object.field := value`.
    FieldAssign {
        target: Expr,
        name: String,
        value: Expr,
    },
    Expr(Expr),
    Function(Function),
    /// A user-defined `type` or `enum`, whose instances `Type.new(вЂ¦)` builds.
    Type(TypeDecl),
    /// Parsed and reported, not run: `switch`, `strategy.*` calls and the like.
    Unsupported {
        line: usize,
        message: String,
    },
}

#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    /// The receiver type of a `method` declaration, which a call dispatches on.
    pub method_of: Option<String>,
    pub params: Vec<String>,
    /// The declared default of each parameter, by position; `None` when it has none.
    pub defaults: Vec<Option<Expr>>,
    pub body: Block,
}

/// One field of a user type, with the default its `new()` starts from.
#[derive(Clone, Debug)]
pub struct FieldDecl {
    pub name: String,
    pub default: Option<Expr>,
}

/// A `type` declaration, so `Point.new(x, y)` can build an instance.
#[derive(Clone, Debug)]
pub struct TypeDecl {
    pub name: String,
    pub fields: Vec<FieldDecl>,
}

/// A whole script.
#[derive(Clone, Debug)]
pub struct Program {
    pub title: String,
    pub overlay: bool,
    pub body: Block,
    pub inputs: Vec<InputDecl>,
    pub diagnostics: Vec<Diagnostic>,
    /// The call sites the script reads with `[n]`: found once, since every run needs them.
    pub indexed: HashSet<NodeId>,
    /// The variables a script reads with `[n]`, whose history a function's locals keep.
    pub indexed_names: HashSet<String>,
}
