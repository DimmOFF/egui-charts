//! Pure helpers behind the editor's find bar, live check, occurrence highlight and completion.
//!
//! Nothing here touches egui: the editor owns the widgets and the state, this file answers
//! questions about the source text alone.

use std::ops::Range;

use crate::builtins;

use super::syntax::{self, Token};

/// One line the live check reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub message: String,
}

/// Every occurrence of `query` in `text`, as byte ranges in source order.
pub fn find_matches(text: &str, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let count = query.chars().count();
    let mut out = Vec::new();
    for (at, _) in text.char_indices() {
        if matches_at(text, at, query, case_sensitive) {
            let end = text[at..]
                .char_indices()
                .nth(count)
                .map_or(text.len(), |(offset, _)| at + offset);
            out.push(at..end);
        }
    }
    out
}

/// Whether the query matches the text starting at `at`, one character at a time so that a
/// case-insensitive search keeps the byte offsets of the original.
fn matches_at(text: &str, at: usize, query: &str, case_sensitive: bool) -> bool {
    let mut chars = text[at..].chars();
    for expected in query.chars() {
        let Some(actual) = chars.next() else {
            return false;
        };
        let same = if case_sensitive {
            actual == expected
        } else {
            actual.eq_ignore_ascii_case(&expected)
                || actual.to_lowercase().eq(expected.to_lowercase())
        };
        if !same {
            return false;
        }
    }
    true
}

/// The identifier at the caret, or the one ending just before it, with its byte range.
pub fn word_at(text: &str, char_index: usize) -> Option<(Range<usize>, String)> {
    let caret = byte_at(text, char_index);
    let mut start = caret;
    let next = text[caret..].chars().next();
    if next.is_some_and(is_word) {
        // The caret is on the first character of a word.
    } else if let Some((at, character)) = text[..caret].char_indices().next_back() {
        if is_word(character) {
            start = at;
        } else {
            return None;
        }
    } else {
        return None;
    }
    while let Some((at, character)) = text[..start].char_indices().next_back() {
        if is_word(character) {
            start = at;
        } else {
            break;
        }
    }
    let mut end = start;
    for (offset, character) in text[start..].char_indices() {
        if is_word(character) {
            end = start + offset + character.len_utf8();
        } else {
            break;
        }
    }
    (start < end).then(|| (start..end, text[start..end].to_owned()))
}

/// Every whole-word occurrence of `word` in the code, skipping comments and strings.
pub fn occurrences(text: &str, word: &str) -> Vec<Range<usize>> {
    if word.is_empty() {
        return Vec::new();
    }
    let skip = token_ranges(text, &[Token::Comment, Token::Str]);
    text.match_indices(word)
        .filter_map(|(at, _)| {
            let end = at + word.len();
            let whole_word = !text[..at].chars().next_back().is_some_and(is_word)
                && !text[end..].chars().next().is_some_and(is_word);
            let hidden = skip
                .iter()
                .any(|range| range.start <= at && end <= range.end);
            (whole_word && !hidden).then_some(at..end)
        })
        .collect()
}

/// What the live check reports for `source`: the parser's error, or the notes about constructs
/// this engine cannot run. An empty draft is not an error.
pub fn check(source: &str) -> Vec<Problem> {
    if source.trim().is_empty() {
        return Vec::new();
    }
    match crate::Script::parse(source) {
        Ok(script) => script
            .diagnostics()
            .iter()
            .map(|note| Problem {
                line: note.line.max(1),
                message: note.message.clone(),
            })
            .collect(),
        Err(error) => vec![Problem {
            line: line_of(&error),
            message: error,
        }],
    }
}

/// The 1-based line a parser error names.
fn line_of(message: &str) -> usize {
    message
        .strip_prefix("line ")
        .and_then(|rest| rest.split(':').next())
        .and_then(|line| line.trim().parse().ok())
        .unwrap_or(1)
}

/// The completion under the caret: the byte range to replace and the typed prefix, or `None`
/// in a comment, a string, a number or on an empty word.
pub fn completion_context(text: &str, char_index: usize) -> Option<(Range<usize>, String)> {
    let caret = byte_at(text, char_index);
    if inside_comment_or_string(text, char_index) {
        return None;
    }
    let mut start = caret;
    while let Some((at, character)) = text[..start].char_indices().next_back() {
        if is_word(character) {
            start = at;
        } else {
            break;
        }
    }
    // `ta.sm`: the namespace before the dot belongs to the word the popup replaces.
    if start > 0 && text[..start].ends_with('.') {
        let mut namespace = start - 1;
        while let Some((at, character)) = text[..namespace].char_indices().next_back() {
            if is_word(character) {
                namespace = at;
            } else {
                break;
            }
        }
        start = namespace;
    }
    let prefix = &text[start..caret];
    if prefix.is_empty() || prefix.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let mut end = caret;
    while let Some(character) = text[end..].chars().next() {
        if is_word(character) {
            end += character.len_utf8();
        } else {
            break;
        }
    }
    Some((start..end, prefix.to_owned()))
}

/// The completions for the word under the caret: the range to replace and the labels to offer,
/// sorted alphabetically. `None` when nothing matches.
pub fn completions(text: &str, char_index: usize) -> Option<(Range<usize>, Vec<String>)> {
    let (range, prefix) = completion_context(text, char_index)?;
    let mut items = match prefix.rsplit_once('.') {
        Some((namespace, member)) => {
            let members = namespace_members(namespace)?;
            members
                .iter()
                .filter(|name| starts_with_ignore_case(name, member))
                .map(|name| format!("{namespace}.{name}"))
                .collect::<Vec<_>>()
        }
        None => {
            let mut names: Vec<String> = global_names().into_iter().map(str::to_owned).collect();
            names.extend(user_identifiers(text));
            names
                .into_iter()
                .filter(|name| starts_with_ignore_case(name, &prefix))
                .collect()
        }
    };
    items.sort_by_cached_key(|item| item.to_lowercase());
    items.dedup();
    // A candidate that is already typed is no choice at all.
    items.retain(|item| item != &prefix);
    if items.is_empty() {
        return None;
    }
    Some((range, items))
}

/// Whether a bare name is a function, so a completion inserts its call parentheses.
pub fn is_call(name: &str) -> bool {
    syntax::BUILTIN_FNS.contains(&name)
}

/// The hint for a `ta.*` call the caret is inside: the function and the parameter it is on.
pub struct Hint {
    pub name: String,
    pub params: &'static [&'static str],
    /// The 0-based parameter the caret's argument fills.
    pub active: usize,
}

/// The signature of the `ta.*` call around the caret, or `None` outside such a call. Only `ta.*`
/// has parameter names in the engine, so no other call gets a hint that could be wrong.
pub fn signature_hint(text: &str, char_index: usize) -> Option<Hint> {
    if inside_comment_or_string(text, char_index) {
        return None;
    }
    let caret = byte_at(text, char_index);
    let skip = token_ranges(text, &[Token::Comment, Token::Str]);
    let hidden = |at: usize| skip.iter().any(|range| range.start <= at && at < range.end);
    // The nearest `(` the caret is inside, ignoring the parentheses of nested calls.
    let mut depth = 0usize;
    let mut open = None;
    for (at, character) in text[..caret].char_indices().rev() {
        if hidden(at) {
            continue;
        }
        match character {
            ')' => depth += 1,
            '(' if depth == 0 => {
                open = Some(at);
                break;
            }
            '(' => depth -= 1,
            _ => {}
        }
    }
    let open = open?;
    // The callee just before the parenthesis, possibly with whitespace between them.
    let mut end = open;
    while let Some((at, character)) = text[..end].char_indices().next_back() {
        if character.is_whitespace() {
            end = at;
        } else {
            break;
        }
    }
    let mut start = end;
    while let Some((at, character)) = text[..start].char_indices().next_back() {
        if is_word(character) || character == '.' {
            start = at;
        } else {
            break;
        }
    }
    let name = text[start..end].strip_prefix("ta.")?;
    let params = builtins::ta_parameters(name)?;
    if params.is_empty() {
        return None;
    }
    // The argument the caret is in: commas at the call's own depth, not a nested call's or an
    // array literal's.
    let mut active = 0usize;
    let mut depth = 0usize;
    for (at, character) in text[open + 1..caret].char_indices() {
        if hidden(open + 1 + at) {
            continue;
        }
        match character {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => active += 1,
            _ => {}
        }
    }
    Some(Hint {
        name: format!("ta.{name}"),
        params,
        active: active.min(params.len() - 1),
    })
}

/// The names offered with no namespace: the language, the engine's built-ins and the script's
/// own identifiers.
fn global_names() -> Vec<&'static str> {
    let mut names = Vec::new();
    names.extend(syntax::KEYWORDS);
    names.extend(syntax::TYPES);
    names.extend(syntax::NAMESPACES);
    names.extend(syntax::BUILTIN_FNS);
    names.extend(syntax::BUILTIN_VARS);
    names.extend(["true", "false", "na"]);
    names
}

/// The identifiers the script declares or uses, so a local name completes too.
fn user_identifiers(text: &str) -> Vec<String> {
    let skip = token_ranges(text, &[Token::Comment, Token::Str]);
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let character = text[at..].chars().next().expect("at is a char boundary");
        if character.is_alphabetic() || character == '_' {
            let start = at;
            let mut end = at + character.len_utf8();
            while let Some(next) = text[end..].chars().next() {
                if is_word(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let hidden = skip
                .iter()
                .any(|range| range.start <= start && end <= range.end);
            if !hidden {
                out.push(text[start..end].to_owned());
            }
            at = end;
        } else {
            at += character.len_utf8();
        }
    }
    out
}

/// The members of a built-in namespace, or `None` for a namespace this engine does not know.
fn namespace_members(namespace: &str) -> Option<Vec<&'static str>> {
    Some(match namespace {
        "ta" => builtins::TA_NAMES.to_vec(),
        "math" => {
            let mut names = builtins::MATH_NAMES.to_vec();
            names.extend(["e", "round_to_mintick"]);
            names
        }
        "color" => {
            let mut names = builtins::COLOR_NAMES.to_vec();
            names.extend(COLOR_CONSTANTS);
            names
        }
        "str" => builtins::TEXT_NAMES.to_vec(),
        "array" => builtins::ARRAY_NAMES.to_vec(),
        "matrix" => builtins::MATRIX_NAMES.to_vec(),
        "map" => builtins::MAP_NAMES.to_vec(),
        "input" => INPUT_NAMES.to_vec(),
        "timeframe" => TIMEFRAME_NAMES.to_vec(),
        "barstate" => BARSTATE_NAMES.to_vec(),
        "syminfo" => SYMINFO_NAMES.to_vec(),
        "chart" => CHART_NAMES.to_vec(),
        "display" => DISPLAY_NAMES.to_vec(),
        "shape" => SHAPE_NAMES.to_vec(),
        "location" => LOCATION_NAMES.to_vec(),
        "size" => SIZE_NAMES.to_vec(),
        "format" => FORMAT_NAMES.to_vec(),
        "plot" => PLOT_NAMES.to_vec(),
        "hline" => HLINE_NAMES.to_vec(),
        "position" => POSITION_NAMES.to_vec(),
        "order" => ORDER_NAMES.to_vec(),
        "log" => LOG_NAMES.to_vec(),
        "runtime" => RUNTIME_NAMES.to_vec(),
        "session" => SESSION_NAMES.to_vec(),
        "request" => REQUEST_NAMES.to_vec(),
        "strategy" => STRATEGY_NAMES.to_vec(),
        "line" | "label" | "box" | "polyline" => DRAWING_NAMES.to_vec(),
        "table" => TABLE_NAMES.to_vec(),
        _ => return None,
    })
}

/// The colour constants `color.*` names besides the functions the engine calls.
const COLOR_CONSTANTS: &[&str] = &[
    "red",
    "orange",
    "yellow",
    "green",
    "blue",
    "purple",
    "gray",
    "black",
    "white",
    "navy",
    "aqua",
    "fuchsia",
    "lime",
    "maroon",
    "olive",
    "silver",
    "teal",
    "transparent",
];

const INPUT_NAMES: &[&str] = &[
    "int",
    "float",
    "bool",
    "string",
    "color",
    "source",
    "time",
    "symbol",
    "session",
    "price",
    "text_area",
    "enum",
    "timeframe",
];

const TIMEFRAME_NAMES: &[&str] = &[
    "period",
    "multiplier",
    "isseconds",
    "isminutes",
    "isdaily",
    "isweekly",
    "ismonthly",
    "isdwm",
    "isintraday",
    "in_seconds",
    "change",
];

const BARSTATE_NAMES: &[&str] = &[
    "isfirst",
    "islast",
    "isnew",
    "isconfirmed",
    "isrealtime",
    "ishistory",
    "islastconfirmedhistory",
];

const SYMINFO_NAMES: &[&str] = &[
    "ticker",
    "tickerid",
    "prefix",
    "root",
    "description",
    "type",
    "mintick",
    "pointvalue",
    "session",
    "timezone",
    "currency",
    "basecurrency",
];

const CHART_NAMES: &[&str] = &[
    "bg_color",
    "fg_color",
    "is_standard",
    "is_heikinashi",
    "is_kagi",
    "is_linebreak",
    "is_pnf",
    "is_range",
    "is_renko",
    "left_visible_bar_time",
    "right_visible_bar_time",
];

const DISPLAY_NAMES: &[&str] = &[
    "none",
    "all",
    "pane",
    "data_window",
    "status_line",
    "price_scale",
];

const SHAPE_NAMES: &[&str] = &[
    "xcross",
    "cross",
    "triangleup",
    "triangledown",
    "flag",
    "circle",
    "arrowup",
    "arrowdown",
    "label_up",
    "label_down",
    "square",
    "diamond",
];

const LOCATION_NAMES: &[&str] = &["abovebar", "belowbar", "top", "bottom", "absolute"];

const SIZE_NAMES: &[&str] = &["auto", "tiny", "small", "normal", "large", "huge"];

const FORMAT_NAMES: &[&str] = &["price", "volume", "percent", "mintick", "inherit", "time"];

const PLOT_NAMES: &[&str] = &[
    "style_line",
    "style_stepline",
    "style_histogram",
    "style_cross",
    "style_area",
    "style_columns",
    "style_circles",
    "style_stepline_diamond",
    "style_areabr",
    "style_linebr",
];

const HLINE_NAMES: &[&str] = &["style_solid", "style_dotted", "style_dashed"];

const POSITION_NAMES: &[&str] = &[
    "top_left",
    "top_center",
    "top_right",
    "middle_left",
    "middle_center",
    "middle_right",
    "bottom_left",
    "bottom_center",
    "bottom_right",
];

const ORDER_NAMES: &[&str] = &["ascending", "descending"];

const LOG_NAMES: &[&str] = &["info", "warning", "error"];

const RUNTIME_NAMES: &[&str] = &["error", "log", "warning", "tier"];

const SESSION_NAMES: &[&str] = &[
    "isfirstbar",
    "islastbar",
    "isfirstbar_regular",
    "islastbar_regular",
    "ismarket",
];

const REQUEST_NAMES: &[&str] = &[
    "security",
    "security_lower_tf",
    "financial",
    "dividends",
    "splits",
    "earnings",
    "currency_rate",
];

const STRATEGY_NAMES: &[&str] = &[
    "long",
    "short",
    "entry",
    "exit",
    "close",
    "close_all",
    "cancel",
    "cancel_all",
    "order",
    "position_size",
    "equity",
    "netprofit",
    "openprofit",
    "initial_capital",
    "commission",
];

/// The methods a drawing object and `line.*`/`label.*`/`box.*`/`polyline.*` share.
const DRAWING_NAMES: &[&str] = &[
    "new",
    "copy",
    "delete",
    "get_x",
    "get_y",
    "get_x1",
    "get_x2",
    "get_y1",
    "get_y2",
    "get_left",
    "get_right",
    "get_top",
    "get_bottom",
    "get_price",
    "get_color",
    "get_text",
    "get_textcolor",
    "get_bgcolor",
    "get_border_color",
    "get_border_width",
    "get_style",
    "get_width",
    "get_size",
    "set_x",
    "set_y",
    "set_xy",
    "set_x1",
    "set_x2",
    "set_y1",
    "set_y2",
    "set_left",
    "set_right",
    "set_top",
    "set_bottom",
    "set_xy1",
    "set_xy2",
    "set_lefttop",
    "set_rightbottom",
    "set_color",
    "set_text",
    "set_textcolor",
    "set_bgcolor",
    "set_border_color",
    "set_border_width",
    "set_width",
    "set_style",
    "set_size",
    "set_xloc",
    "set_extend",
];

const TABLE_NAMES: &[&str] = &[
    "new",
    "cell",
    "merge_cells",
    "clear",
    "delete",
    "set_position",
    "set_bgcolor",
    "set_border_color",
    "set_border_width",
    "set_frame_color",
    "set_frame_width",
    "set_text_color",
    "set_text_size",
];

/// The ranges of the tokens of the given kinds, so a search can stay out of them.
fn token_ranges(text: &str, kinds: &[Token]) -> Vec<Range<usize>> {
    syntax::tokenize(text)
        .into_iter()
        .filter(|(_, token)| kinds.contains(token))
        .map(|(range, _)| range)
        .collect()
}

fn inside_comment_or_string(text: &str, char_index: usize) -> bool {
    let at = byte_at(text, char_index);
    token_ranges(text, &[Token::Comment, Token::Str])
        .iter()
        .any(|range| range.start <= at && at < range.end)
}

fn starts_with_ignore_case(name: &str, prefix: &str) -> bool {
    name.len() >= prefix.len()
        && name.as_bytes()[..prefix.len()]
            .iter()
            .zip(prefix.as_bytes())
            .all(|(left, right)| left.eq_ignore_ascii_case(right))
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// The byte offset of character `index` in `text`, or its length past the end.
fn byte_at(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(byte, _)| byte)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_keeps_the_case_it_is_given() {
        let source = "Close = close\nplot(Close)";
        assert_eq!(find_matches(source, "close", false).len(), 3);
        assert_eq!(find_matches(source, "close", true), vec![8..13]);
        assert_eq!(
            &source[find_matches(source, "Close", true)[0].clone()],
            "Close"
        );
        assert!(find_matches(source, "", false).is_empty());
    }

    #[test]
    fn the_word_under_the_caret_is_the_one_before_it_too() {
        let source = "alpha = alpha + beta";
        let (range, word) = word_at(source, 5).expect("the caret ends `alpha`");
        assert_eq!(word, "alpha");
        assert_eq!(&source[range], "alpha");
        let (range, word) = word_at(source, 9).expect("the caret is on the second word");
        assert_eq!(word, "alpha");
        assert_eq!(&source[range], "alpha");
        assert_eq!(word_at(source, 5).map(|(range, _)| range), Some(0..5));
    }

    #[test]
    fn occurrences_skip_comments_strings_and_partial_words() {
        let source = "len = 14 // len\nlabel = \"len\"\nlen + length + len";
        let found = occurrences(source, "len");
        assert_eq!(found.len(), 3);
        assert_eq!(&source[found[0].clone()], "len");
        assert_eq!(&source[found[1].clone()], "len");
        assert_eq!(&source[found[2].clone()], "len");
    }

    #[test]
    fn check_reports_the_parser_line_and_accepts_an_empty_draft() {
        assert!(check("").is_empty());
        assert!(check("   \n").is_empty());
        let problems = check("indicator(\"T\")\nplot(close\n");
        assert_eq!(problems.len(), 1);
        assert!(problems[0].line >= 1, "{problems:?}");
        assert!(!problems[0].message.is_empty());
    }

    #[test]
    fn completion_offers_globals_members_and_the_scripts_own_names() {
        let source = "p";
        let (range, items) = completions(source, 1).expect("a global name");
        assert_eq!(&source[range], "p");
        assert!(items.iter().any(|item| item == "plot"), "{items:?}");

        let source = "x = ta.sm";
        let (range, items) = completions(source, source.len()).expect("a ta member");
        assert_eq!(&source[range], "ta.sm");
        assert!(items.iter().any(|item| item == "ta.sma"), "{items:?}");
        assert!(items.iter().all(|item| item.starts_with("ta.sm")));

        let source = "myLength = 1\nmy";
        let (_, items) = completions(source, source.len()).expect("a local name");
        assert!(items.iter().any(|item| item == "myLength"), "{items:?}");
    }

    #[test]
    fn completion_stays_out_of_comments_strings_and_numbers() {
        let source = "// ta.sm\nx = \"ta.sm\"\n123";
        assert!(completions(source, 7).is_none());
        assert!(completions(source, 18).is_none());
        assert!(completions(source, source.len()).is_none());
    }

    #[test]
    fn a_bare_function_is_a_call_but_a_variable_is_not() {
        assert!(is_call("plot"));
        assert!(!is_call("close"));
        assert!(!is_call("ta.sma"));
    }

    #[test]
    fn the_signature_hint_follows_the_argument_the_caret_is_in() {
        let source = "x = ta.sma(close, 14)";
        let hint = signature_hint(source, source.find("close").expect("an argument"))
            .expect("inside the call");
        assert_eq!(hint.name, "ta.sma");
        assert_eq!(hint.params, ["source", "length"]);
        assert_eq!(hint.active, 0);
        let hint = signature_hint(source, source.find("14").expect("an argument"))
            .expect("inside the call");
        assert_eq!(hint.active, 1);
        assert!(signature_hint(source, source.len()).is_none());
        assert!(signature_hint("plot(close", 10).is_none());
        assert!(signature_hint("ta.accdist(", 11).is_none());
        // A nested call and a string holding a comma keep the argument count right.
        let nested = "x = ta.sma(ta.sma(close, 3), 14)";
        let hint = signature_hint(nested, nested.find("14").expect("an argument"))
            .expect("inside the outer call");
        assert_eq!(hint.active, 1);
        let quoted = "x = ta.sma(\"a,b\", 14)";
        let hint = signature_hint(quoted, quoted.find("14").expect("an argument"))
            .expect("inside the call");
        assert_eq!(hint.active, 1);
    }
}
