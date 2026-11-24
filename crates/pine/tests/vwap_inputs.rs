//! The input overloads the Volume Weighted Average Price script uses, as its settings read them.

use egui_charts_pine::Script;
use egui_charts_pine::ast::InputKind;
use egui_charts_pine::value::Value;

const VWAP_INPUTS: &str = r#"//@version=6
indicator(title="Volume Weighted Average Price", overlay=true)
hideonDWM = input(false, title="Hide VWAP on 1D or Above", group="VWAP Settings", display = display.none)
var anchor = input.string(defval = "Session", title="Anchor Period",
 options=["Session", "Week", "Month", "Quarter", "Year", "Decade", "Century", "Earnings", "Dividends", "Splits"], group="VWAP Settings")
src = input(title = "Source", defval = hlc3, group="VWAP Settings", display = display.none)
offset = input.int(0, title="Offset", group="VWAP Settings", display = display.none)
BANDS_GROUP = "Bands Settings"
CALC_MODE_TOOLTIP = "Determines the units used to calculate the distance of the bands."
showBand_1 = input(true, title = "", group = BANDS_GROUP, inline = "band_1", display = display.none)
bandMult_1 = input.float(1.0, title = "Bands Multiplier #1", group = BANDS_GROUP, inline = "band_1", step = 0.5, minval=0, display = display.none, active = showBand_1)
showBand_2 = input(false, title = "", group = BANDS_GROUP, inline = "band_2", display = display.none)
bandMult_2 = input.float(2.0, title = "Bands Multiplier #2", group = BANDS_GROUP, inline = "band_2", step = 0.5, minval=0, display = display.none, active = showBand_2)
calcModeInput = input.string("Standard Deviation", "Bands Calculation Mode", options = ["Standard Deviation", "Percentage"], group = BANDS_GROUP, tooltip = CALC_MODE_TOOLTIP, display = display.none)
plot(src)
"#;

#[test]
fn every_vwap_input_takes_its_kind_and_default_from_the_call() {
    let script = Script::parse(VWAP_INPUTS).unwrap();
    let inputs = script.inputs();
    assert_eq!(inputs.len(), 9, "{inputs:#?}");

    // A bare `input()` reads its type off the default: a flag, a price field or text.
    assert_eq!(inputs[0].title, "Hide VWAP on 1D or Above");
    assert_eq!(inputs[0].kind, InputKind::Toggle);
    assert_eq!(inputs[0].default, Value::Bool(false));
    assert_eq!(inputs[0].group.as_deref(), Some("VWAP Settings"));
    // `display = display.none` keeps the value out of the status line, not out of settings.
    assert!(inputs[0].hidden);

    assert_eq!(
        inputs[1].kind,
        InputKind::Choice(
            [
                "Session",
                "Week",
                "Month",
                "Quarter",
                "Year",
                "Decade",
                "Century",
                "Earnings",
                "Dividends",
                "Splits"
            ]
            .map(str::to_owned)
            .to_vec()
        )
    );
    assert_eq!(inputs[1].default, Value::Str("Session".into()));

    assert_eq!(inputs[2].title, "Source");
    assert_eq!(inputs[2].kind, InputKind::Source);
    assert_eq!(inputs[2].default, Value::Str("hlc3".into()));

    assert_eq!(inputs[3].title, "Offset");
    assert_eq!(inputs[3].kind, InputKind::Integer { min: None, max: None });
    assert_eq!(inputs[3].default, Value::Num(0.0));

    // The named and positional titles read alike, with the tooltip the script names.
    assert_eq!(inputs[8].title, "Bands Calculation Mode");
    assert_eq!(inputs[8].default, Value::Str("Standard Deviation".into()));
    assert_eq!(inputs[8].group.as_deref(), Some("Bands Settings"));
    assert!(inputs[8].tooltip.is_some());

    // The band's switch and multiplier share a row, and the multiplier follows the switch.
    assert_eq!(inputs[4].kind, InputKind::Toggle);
    assert_eq!(inputs[4].default, Value::Bool(true));
    assert_eq!(inputs[4].inline.as_deref(), Some("band_1"));
    assert_eq!(inputs[5].kind, InputKind::Number { min: Some(0.0), max: None });
    assert_eq!(inputs[5].default, Value::Num(1.0));
    assert_eq!(inputs[5].inline.as_deref(), Some("band_1"));
    assert_eq!(inputs[5].active, Some(inputs[4].key.clone()));
    assert_eq!(inputs[7].active, Some(inputs[6].key.clone()));
    assert_eq!(inputs[6].default, Value::Bool(false));
}

#[test]
fn a_bare_source_input_feeds_the_script_the_price_field() {
    let script = Script::parse(
        "indicator(\"T\")\nsrc = input(title = \"Source\", defval = hlc3, display = display.none)\nplot(src)\n",
    )
    .unwrap();
    let bar =
        egui_charts::model::Bar::new(chrono::DateTime::UNIX_EPOCH, 1.0, 4.0, 1.0, 2.0, 1.0);
    let output = script.run(
        &[bar],
        &egui_charts_pine::runtime::Context::default(),
        &[],
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let values: Vec<f64> = output.plots.iter().map(|plot| plot.values[0]).collect();
    assert!((values[0] - 7.0 / 3.0).abs() < 1e-9, "{values:?}");
}
