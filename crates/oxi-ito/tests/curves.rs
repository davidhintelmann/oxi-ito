// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Expected values come from fixtures/curves.json.

//! Curve inputs, interpolations and markets with several curves.
#![allow(clippy::unwrap_used)]

use oxi_ito::{
    CurveInput, CurveSpec, Date, DayCount, DiscountCurve, Error, Interpolation, Market, OisCurve,
    OvernightIndex, OvernightSwap, RateIndex, Side, TermCurve, TermIndex, TermSwap,
};
use proptest::prelude::*;
use serde_json::Value;

fn data() -> Value {
    let file: Value = serde_json::from_str(include_str!("../../../fixtures/curves.json")).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    file["data"].clone()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn date(v: &Value) -> Date {
    text(v).parse().unwrap()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn list(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap()
}

fn split(quotes: &Value) -> (Vec<CurveInput>, Vec<f64>) {
    let pairs = list(quotes).iter();
    pairs
        .map(|q| (text(&q[0]).parse::<CurveInput>().unwrap(), num(&q[1])))
        .unzip()
}

/// A curve description with the interpolation and convexities of a fixture.
fn spec(m: &Value, inputs: Vec<CurveInput>) -> CurveSpec {
    let interpolation: Interpolation = text(&m["interpolation"]).parse().unwrap();
    let convexity = m["convexity"].as_object().unwrap();
    let convexity = convexity.iter().map(|(k, v)| (k.parse().unwrap(), num(v)));
    match text(&m["index"]).parse().unwrap() {
        RateIndex::Overnight(index) => {
            let mut spec = OisCurve::new(index, inputs).unwrap();
            for (input, adjustment) in convexity {
                spec = spec.with_convexity(input, adjustment).unwrap();
            }
            spec.with_interpolation(interpolation).into()
        }
        RateIndex::Term(index) => {
            let mut spec = TermCurve::new(index, inputs).unwrap();
            for (input, adjustment) in convexity {
                spec = spec.with_convexity(input, adjustment).unwrap();
            }
            if let Some(name) = m["discount_curve"].as_str() {
                spec = spec.with_discount_curve(name);
            }
            spec.with_interpolation(interpolation).into()
        }
        _ => unreachable!(),
    }
}

fn market(data: &Value, m: &Value) -> Market {
    let mut market = Market::new(date(&data["as_of"]));
    for (index, rates) in data["fixings"].as_object().unwrap() {
        let index: RateIndex = index.parse().unwrap();
        let rates: Vec<_> = list(rates)
            .iter()
            .map(|r| (date(&r[0]), num(&r[1])))
            .collect();
        market = market.with_fixings(index, &rates).unwrap();
    }
    if m["discount_curve"].is_string() {
        let (inputs, quotes) = split(&data["estr"]);
        let kind = text(&m["interpolation"]).parse().unwrap();
        let estr = OisCurve::new(OvernightIndex::Estr, inputs).unwrap();
        market = market
            .with_quoted_curve("ESTR", estr.with_interpolation(kind), quotes)
            .unwrap();
    }
    let (inputs, quotes) = split(&m["quotes"]);
    market
        .with_quoted_curve(text(&m["index"]), spec(m, inputs), quotes)
        .unwrap()
}

fn swap(m: &Value, case: &Value) -> TermSwap {
    let index = text(&m["index"]).parse().unwrap();
    let tenor = text(&case["tenor"]).parse().unwrap();
    let side = if case["receive_fixed"].as_bool().unwrap() {
        Side::ReceiveFixed
    } else {
        Side::PayFixed
    };
    let swap = TermSwap::starting(index, date(&case["start"]), tenor)
        .unwrap()
        .with_side(side)
        .with_notional(1e6)
        .unwrap()
        .with_fixed_rate(num(&case["fixed_rate"]))
        .unwrap()
        .with_spread(num(&case["spread"]))
        .unwrap();
    match m["discount_curve"].as_str() {
        Some(name) => swap.with_discount_curve(name),
        None => swap,
    }
}

fn near(ours: f64, theirs: f64, tolerance: f64, what: &str) {
    assert!(
        (ours - theirs).abs() <= tolerance,
        "{what}: {ours} against {theirs}, off by {:e}",
        ours - theirs
    );
}

#[test]
fn curves_and_swaps_match_quantlib() {
    let data = data();
    for m in list(&data["markets"]) {
        let name = text(&m["index"]);
        let what = format!("{name} {} {}", m["interpolation"], m["discount_curve"]);
        let market = market(&data, m);
        let curve = market.curve(name).unwrap();
        for point in list(&m["nodes"]).iter().chain(list(&m["discounts"])) {
            let ours = curve.discount(date(&point[0])).unwrap();
            near(ours, num(&point[1]), 1e-11, &format!("{what} {}", point[0]));
        }
        for case in list(&m["swaps"]) {
            let what = format!("{what} {}", case["start"]);
            let value = swap(m, case).price(&market).unwrap();
            let expected = &case["result"];
            let check = |ours, field: &str, tolerance| {
                near(
                    ours,
                    num(&expected[field]),
                    tolerance,
                    &format!("{what} {field}"),
                );
            };
            check(value.npv, "npv", 1e-4);
            check(value.fair_rate.unwrap(), "fair_rate", 1e-10);
            check(value.fair_spread.unwrap(), "fair_spread", 1e-10);
            check(value.fixed_leg_npv, "fixed_leg_npv", 1e-4);
            check(value.floating_leg_npv, "floating_leg_npv", 1e-4);
            check(value.fixed_leg_bps, "fixed_leg_bps", 1e-7);
            check(value.floating_leg_bps, "floating_leg_bps", 1e-7);
        }
    }
}

/// The largest entry sets the scale, as rounding in the differences does not
/// shrink with the entry.
fn compare(exact: &[f64], bumped: &[f64], tolerance: f64, what: &str) {
    assert_eq!(exact.len(), bumped.len());
    let scale = exact.iter().fold(0.0f64, |a, x| a.max(x.abs()));
    for (i, (a, b)) in exact.iter().zip(bumped).enumerate() {
        near(*a, *b, tolerance * scale, &format!("{what} quote {i}"));
    }
}

fn bump(market: &Market, curve: &str, value: impl Fn(&Market) -> f64) -> Vec<f64> {
    let quotes = market.quotes(curve).unwrap();
    let one = |(label, quote): (String, f64)| {
        // Futures are quoted as prices, a hundred times larger than rates.
        let step = if quote > 1.0 { 1e-3 } else { 1e-5 };
        let at = |q| value(&market.with_quote(curve, &label, q).unwrap());
        (at(quote + step) - at(quote - step)) / (2.0 * step)
    };
    quotes.into_iter().map(one).collect()
}

#[test]
fn sensitivities_match_differences_on_every_curve() {
    let data = data();
    let markets = list(&data["markets"]);
    // Four threads, because this solves thousands of curves.
    std::thread::scope(|scope| {
        for part in 0..4 {
            let data = &data;
            scope.spawn(move || check_sensitivities(data, markets.iter().skip(part).step_by(4)));
        }
    });
}

fn check_sensitivities<'a>(data: &Value, markets: impl Iterator<Item = &'a Value>) {
    for m in markets {
        let name = text(&m["index"]);
        let market = market(data, m);
        let what = format!("{name} {} {}", m["interpolation"], m["discount_curve"]);
        for case in list(&m["swaps"]) {
            let swap = swap(m, case);
            for curve in [Some(name), m["discount_curve"].as_str()]
                .into_iter()
                .flatten()
            {
                let exact = swap.quote_sensitivities(&market, curve).unwrap();
                let bumped = bump(&market, curve, |m| swap.price(m).unwrap().npv);
                let what = format!("{what} {} to {curve}", case["start"]);
                compare(&exact, &bumped, 1e-6, &what);
                if let Some(theirs) = case["bumped"].get(curve) {
                    let theirs: Vec<f64> = list(theirs).iter().map(num).collect();
                    // Rounding in QuantLib's solver, divided by the small bump,
                    // is larger than our own.
                    compare(&exact, &theirs, 1e-5, &format!("{what}, QuantLib"));
                }
            }
        }
        if let RateIndex::Overnight(index) = name.parse().unwrap() {
            let swap = OvernightSwap::new(index, market.as_of(), "4Y".parse().unwrap()).unwrap();
            let exact = swap.quote_sensitivities(&market, name).unwrap();
            let bumped = bump(&market, name, |m| swap.price(m).unwrap().npv);
            compare(&exact, &bumped, 1e-6, &what);
        }
    }
}

fn today() -> Date {
    "2026-03-16".parse().unwrap()
}

fn two_curves() -> Market {
    Market::new(today())
        .with_ois_curve(OvernightIndex::Estr, &[("1Y", 0.0201), ("10Y", 0.0256)])
        .unwrap()
        .with_term_curve(
            TermIndex::Euribor6M,
            "ESTR",
            &[("DEP-6M", 0.0213), ("5Y", 0.0245), ("10Y", 0.0271)],
        )
        .unwrap()
}

fn ten_years() -> TermSwap {
    TermSwap::new(TermIndex::Euribor6M, today(), "10Y".parse().unwrap())
        .unwrap()
        .with_discount_curve("ESTR")
}

#[test]
fn a_change_reaches_dependent_curves_and_only_them() {
    let base = two_curves();
    let date: Date = "2033-05-04".parse().unwrap();
    let df = |m: &Market, name: &str| m.curve(name).unwrap().discount(date).unwrap();
    let before = df(&base, "EURIBOR-6M");
    let moved = base.with_quote("ESTR", "10Y", 0.0356).unwrap();
    assert_ne!(df(&moved, "EURIBOR-6M"), before);
    assert_eq!(df(&base, "EURIBOR-6M"), before);
    // The quoted swap is still worth zero at its quote.
    let fair = ten_years().price(&moved).unwrap().fair_rate.unwrap();
    near(fair, 0.0271, 1e-12, "fair rate");
    let back = moved.with_quote("ESTR", "10Y", 0.0256).unwrap();
    assert_eq!(df(&back, "EURIBOR-6M"), before);

    let other = base.with_quote("EURIBOR-6M", "10Y", 0.03).unwrap();
    assert_eq!(df(&other, "ESTR"), df(&base, "ESTR"));

    // A ready-made curve can take the place of a quoted one, even one that
    // starts on another day and measures time differently.
    let spot = "2026-03-18".parse().unwrap();
    let flat = DiscountCurve::flat(spot, 0.02, DayCount::Actual360).unwrap();
    let replaced = base.with_curve("ESTR", flat.clone());
    let fresh = Market::new(today())
        .with_term_curve(
            TermIndex::Euribor6M,
            "ESTR",
            &[("DEP-6M", 0.0213), ("5Y", 0.0245), ("10Y", 0.0271)],
        )
        .unwrap();
    assert_eq!(
        fresh.curve("EURIBOR-6M").err(),
        Some(Error::MissingCurve("ESTR".into()))
    );
    let fresh = fresh.with_curve("ESTR", flat);
    assert_eq!(df(&replaced, "EURIBOR-6M"), df(&fresh, "EURIBOR-6M"));
}

#[test]
fn sensitivities_pass_through_a_chain_of_curves() {
    // EURIBOR-3M discounts on SARON's curve, which discounts on ESTR.
    let inputs = |labels: &[&str]| labels.iter().map(|l| l.parse().unwrap()).collect();
    let middle = OisCurve::new(OvernightIndex::Saron, inputs(&["1Y", "10Y"]))
        .unwrap()
        .with_discount_curve("ESTR")
        .with_interpolation(Interpolation::MonotoneCubic);
    let last = TermCurve::new(TermIndex::Euribor3M, inputs(&["2Y", "10Y"]))
        .unwrap()
        .with_discount_curve("SARON");
    let market = two_curves()
        .with_quoted_curve("SARON", middle, vec![0.001, 0.035])
        .unwrap()
        .with_quoted_curve("EURIBOR-3M", last, vec![0.02, 0.05])
        .unwrap();
    let swap = TermSwap::new(TermIndex::Euribor3M, today(), "8Y".parse().unwrap()).unwrap();
    for curve in ["ESTR", "SARON", "EURIBOR-3M"] {
        let exact = swap.quote_sensitivities(&market, curve).unwrap();
        assert!(exact.iter().any(|x| x.abs() > 1e-6), "{curve}");
        let bumped = bump(&market, curve, |m| swap.price(m).unwrap().npv);
        for (a, b) in exact.iter().zip(bumped) {
            near(*a, b, 1e-8, curve);
        }
    }
    let unrelated = swap.quote_sensitivities(&market, "EURIBOR-6M").unwrap();
    assert_eq!(unrelated, [0.0; 3]);
}

#[test]
fn curves_cannot_go_in_circles() {
    let spec = |discount: &str| {
        OisCurve::new(OvernightIndex::Estr, vec!["1Y".parse().unwrap()])
            .unwrap()
            .with_discount_curve(discount)
    };
    let market = Market::new(today())
        .with_quoted_curve("A", spec("B"), vec![0.02])
        .unwrap()
        .with_quoted_curve("B", spec("C"), vec![0.02])
        .unwrap();
    let circle = market.with_quoted_curve("C", spec("A"), vec![0.02]);
    assert!(matches!(circle, Err(Error::InvalidInput(_))));
    // Naming itself means a single curve.
    let own = market
        .with_quoted_curve("C", spec("C"), vec![0.02])
        .unwrap();
    assert!(own.curve("A").is_ok());
}

#[test]
fn fixings_of_today_reach_the_curves_that_need_them() {
    let base = two_curves();
    let fixed = base
        .with_fixings(TermIndex::Euribor6M, &[(today(), 0.05)])
        .unwrap();
    let date = "2030-01-02".parse().unwrap();
    let df = |m: &Market| m.curve("EURIBOR-6M").unwrap().discount(date).unwrap();
    assert_ne!(df(&base), df(&fixed));
    near(
        ten_years().price(&fixed).unwrap().fair_rate.unwrap(),
        0.0271,
        1e-12,
        "fair rate",
    );
}

#[test]
fn futures_may_end_on_a_holiday() {
    // 19 June 2030, the third Wednesday, is a holiday in the United States.
    let as_of = "2030-01-15".parse().unwrap();
    let market = Market::new(as_of)
        .with_ois_curve(
            OvernightIndex::Sofr,
            &[("FUT-2030-03", 96.5), ("FUT-2030-06", 96.6), ("2Y", 0.034)],
        )
        .unwrap();
    let curve = market.curve("SOFR").unwrap();
    assert!(curve.discount("2030-09-18".parse().unwrap()).unwrap() < 1.0);
}

#[test]
fn bad_input_gives_errors() {
    for bad in [
        "FRA-1",
        "FRA-1X",
        "FRA-AX4",
        "FUT-2026",
        "FUT-JUN26",
        "DEP-",
        "10",
        "",
    ] {
        assert!(bad.parse::<CurveInput>().is_err(), "{bad}");
    }
    for good in ["ON", "TN", "DEP-3M", "FRA-1X4", "FUT-2026-06", "10Y"] {
        let input: CurveInput = good.to_lowercase().parse().unwrap();
        assert_eq!(input.to_string(), good);
    }
    let term = |index, label: &str| TermCurve::new(index, vec![label.parse().unwrap()]);
    let ois = |label: &str| OisCurve::new(OvernightIndex::Sofr, vec![label.parse().unwrap()]);
    let (three, six) = (TermIndex::Euribor3M, TermIndex::Euribor6M);
    for (index, label) in [
        (three, "FRA-1X7"),
        (six, "FRA-7X1"),
        (six, "FUT-2026-06"),
        (three, "FUT-2026-13"),
        (six, "9M"),
        (six, "3D"),
        (six, "DEP-0M"),
    ] {
        assert!(term(index, label).is_err(), "{index} {label}");
    }
    assert!(matches!(ois("FRA-1X4"), Err(Error::Unsupported(_))));
    assert!(
        ois("1Y")
            .unwrap()
            .with_convexity("1Y".parse().unwrap(), 0.1)
            .is_err()
    );

    // Expired contracts, and two inputs that end together
    let solve = |spec: CurveSpec, quotes: Vec<f64>| {
        let market = Market::new(today()).with_quoted_curve("X", spec, quotes);
        market.unwrap().curve("X").map(|_| ())
    };
    assert!(solve(term(three, "FUT-2025-12").unwrap().into(), vec![98.0]).is_err());
    assert!(solve(ois("FUT-2025-09").unwrap().into(), vec![98.0]).is_err());
    let started = solve(ois("FUT-2025-12").unwrap().into(), vec![98.0]);
    assert!(matches!(started, Err(Error::MissingFixing { .. })));
    let twice = vec!["DEP-6M".parse().unwrap(), "FRA-0X6".parse().unwrap()];
    let twice = TermCurve::new(six, twice).unwrap();
    assert!(solve(twice.into(), vec![0.02, 0.02]).is_err());

    let flat = DiscountCurve::flat(today(), 0.02, DayCount::Actual360).unwrap();
    assert!(
        flat.clone()
            .with_interpolation(Interpolation::LinearZero)
            .is_err()
    );
    let given = two_curves().with_curve("ESTR", flat);
    assert!(matches!(
        ten_years().quote_sensitivities(&given, "ESTR"),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn given_nodes_can_be_interpolated_in_each_way() {
    let date = |t: &str| t.parse::<Date>().unwrap();
    let nodes = [
        (today(), 1.0),
        (date("2028-03-16"), 0.95),
        (date("2031-03-16"), 0.88),
    ];
    let curve = DiscountCurve::from_nodes(&nodes, DayCount::Actual365Fixed).unwrap();
    let linear = curve.clone().with_interpolation(Interpolation::LinearZero);
    let linear = linear.unwrap();
    let zero = |d: &str| linear.zero_rate(date(d)).unwrap();
    near(
        zero("2027-01-04"),
        zero("2028-03-16"),
        1e-15,
        "first zero rate",
    );
    for kind in [Interpolation::LinearZero, Interpolation::MonotoneCubic] {
        let other = curve.clone().with_interpolation(kind).unwrap();
        near(other.discount(nodes[1].0).unwrap(), 0.95, 1e-15, "node");
        assert!(other.discount(date("2032-01-01")).is_err());
        let longer = other.with_extrapolation();
        assert!(longer.discount(date("2032-01-01")).unwrap() < 0.88);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Every quote is met, whatever the shape of the curves.
    #[test]
    fn curves_reprice_their_inputs(
        rates in proptest::collection::vec(-0.01f64..0.08, 7),
        kind in prop::sample::select(vec![
            Interpolation::FlatForward,
            Interpolation::LinearZero,
            Interpolation::MonotoneCubic,
        ]),
    ) {
        // Neighbouring quotes stay close enough for forward rates to exist.
        let level = rates[0];
        let near = |i: usize| level + 0.1 * (rates[i] - level);
        let labels = ["2Y", "3Y", "5Y", "10Y", "30Y"];
        let inputs = labels.iter().map(|l| l.parse().unwrap()).collect();
        let spec = TermCurve::new(TermIndex::Euribor6M, inputs)
            .unwrap()
            .with_interpolation(kind)
            .with_discount_curve("ESTR");
        let market = Market::new(today())
            .with_ois_curve(OvernightIndex::Estr, &[("1Y", near(1)), ("30Y", near(1))])
            .unwrap()
            .with_quoted_curve("EURIBOR-6M", spec, (2..7).map(near).collect())
            .unwrap();
        for (i, label) in labels.iter().enumerate() {
            let swap = TermSwap::new(TermIndex::Euribor6M, today(), label.parse().unwrap())
                .unwrap()
                .with_discount_curve("ESTR");
            let fair = swap.price(&market).unwrap().fair_rate.unwrap();
            prop_assert!((fair - near(i + 2)).abs() < 1e-11, "{label}");
        }
    }
}
