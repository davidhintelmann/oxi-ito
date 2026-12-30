// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Expected values come from QuantLib through
// fixtures/volatility_surfaces.json, and from D. Reiswich and U. Wystup, "FX
// volatility smile construction" (2009).

//! Volatility by strike and by delta, currency pairs and options on them.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use std::sync::Arc;

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    ArbitrageKind, Butterfly, Currency, CustomVolatility, Date, DayCount, DeltaConvention,
    DeltaSmile, DiscountCurve, Error, EuropeanOption, FxPair, Market, OptionKind, OvernightIndex,
    Underlying, Volatility, black_price,
};
use proptest::prelude::*;
use serde_json::Value;

const CONVENTIONS: [DeltaConvention; 4] = [
    DeltaConvention::Spot,
    DeltaConvention::Forward,
    DeltaConvention::SpotPremiumAdjusted,
    DeltaConvention::ForwardPremiumAdjusted,
];

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn list(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap()
}

fn date(v: &Value) -> Date {
    d(v.as_str().unwrap())
}

fn close(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} is not {b}");
}

fn data() -> Value {
    let text = include_str!("../../../fixtures/volatility_surfaces.json");
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    file["data"].clone()
}

fn flat(date: Date, rate: f64) -> DiscountCurve {
    DiscountCurve::flat(date, rate, DayCount::Actual365Fixed).unwrap()
}

#[test]
fn deltas_and_strikes_match_quantlib() {
    let data = data();
    let today = date(&data["as_of"]);
    let expiry = today.add_days(365).unwrap();
    let curve = |discount: f64| {
        let nodes = [(today, 1.0), (expiry, discount)];
        DiscountCurve::from_nodes(&nodes, DayCount::Actual365Fixed).unwrap()
    };
    let cases = list(&data["deltas"]);
    assert_eq!(cases.len(), 48);
    for case in cases {
        let convention: DeltaConvention = case["convention"].as_str().unwrap().parse().unwrap();
        assert_eq!(convention.to_string(), case["convention"].as_str().unwrap());
        let underlying = Underlying::new(1.25, "Q").unwrap();
        let market = Market::new(today)
            .with_curve("B", curve(num(&case["base_discount"])))
            .with_curve("Q", curve(num(&case["quote_discount"])))
            .with_underlying("X", underlying.with_dividend_curve("B"))
            .with_volatility("X", Volatility::flat(num(&case["deviation"])).unwrap())
            .unwrap();
        for row in list(&case["strikes"]) {
            let kind: OptionKind = row[0].as_str().unwrap().parse().unwrap();
            let strike = market.strike_for_delta("X", kind, num(&row[1]), expiry, convention);
            // QuantLib's inverse of the normal distribution is good to nine digits.
            close(strike.unwrap() / num(&row[2]), 1.0, 5e-9);
        }
        for row in list(&case["deltas"]) {
            let kind: OptionKind = row[0].as_str().unwrap().parse().unwrap();
            let option = EuropeanOption::new("X", kind, num(&row[1]), expiry).unwrap();
            let delta = option.quoted_delta(&market, convention).unwrap();
            close(delta, num(&row[2]), 1e-13);
        }
        // At the money, quoted for the option with this standard deviation.
        let money = DeltaSmile::new(
            expiry,
            convention,
            num(&case["deviation"]),
            &[(0.1, 0.0, 0.0)],
        );
        let smile = Volatility::by_delta(&[money]).unwrap();
        let market = market.with_volatility("X", smile).unwrap();
        let strike = num(&case["delta_neutral"]);
        let delta = |kind| {
            let option = EuropeanOption::new("X", kind, strike, expiry).unwrap();
            option.quoted_delta(&market, convention).unwrap()
        };
        close(delta(Call), -delta(Put), 1e-13);
    }
}

#[test]
fn surfaces_by_strike_match_quantlib() {
    let data = data();
    let today = date(&data["as_of"]);
    let surface = &data["by_strike"];
    let strikes: Vec<f64> = list(&surface["strikes"]).iter().map(num).collect();
    let smiles: Vec<(Date, Vec<(f64, f64)>)> = list(&surface["expiries"])
        .iter()
        .zip(list(&surface["volatilities"]))
        .map(|(e, row)| {
            let row = strikes.iter().copied().zip(list(row).iter().map(num));
            (date(e), row.collect())
        })
        .collect();
    let linear = Volatility::by_strike(&smiles).unwrap();
    let cubic = linear.clone().with_cubic_strikes().unwrap();
    for (name, volatility) in [("linear", linear), ("cubic", cubic)] {
        let market = Market::new(today).with_volatility("X", volatility).unwrap();
        let rows = list(&surface[name]);
        assert!(rows.len() >= 32);
        // Beyond the quotes QuantLib's volatility stays the same.
        for row in rows.iter().filter(|r| (70.0..=140.0).contains(&num(&r[1]))) {
            let found = market.volatility("X", date(&row[0]), Some(num(&row[1])));
            close(found.unwrap(), num(&row[2]), 1e-13);
        }
    }
}

/// A market with the fixture's quotes. `pair` settles options as currencies do.
fn delta_market(adjusted: bool, butterfly: Butterfly, pair: bool) -> Market {
    use DeltaConvention::*;
    let data = data();
    let today = date(&data["as_of"]);
    let quoted = &data["by_delta"];
    let (short, long) = if adjusted {
        (SpotPremiumAdjusted, ForwardPremiumAdjusted)
    } else {
        (Spot, Forward)
    };
    let smiles: Vec<DeltaSmile> = list(&quoted["expiries"])
        .iter()
        .zip(list(&quoted["quotes"]))
        .map(|(expiry, row)| {
            let expiry = date(expiry);
            let q: Vec<f64> = list(row).iter().map(num).collect();
            let convention = if expiry <= d("2027-03-16") {
                short
            } else {
                long
            };
            let wings = [(0.25, q[1], q[2]), (0.10, q[3], q[4])];
            DeltaSmile::new(expiry, convention, q[0], &wings)
        })
        .collect();
    let volatility = Volatility::by_delta(&smiles).unwrap();
    let volatility = volatility.with_butterfly(butterfly).unwrap();
    let spot = num(&quoted["spot"]);
    let underlying = if pair {
        Underlying::fx("EURUSD".parse().unwrap(), spot, "EUR", "USD")
    } else {
        Underlying::new(spot, "USD").map(|u| u.with_dividend_curve("EUR"))
    };
    Market::new(today)
        .with_curve("EUR", flat(today, num(&quoted["base_rate"])))
        .with_curve("USD", flat(today, num(&quoted["quote_rate"])))
        .with_underlying("EURUSD", underlying.unwrap())
        .with_volatility("EURUSD", volatility)
        .unwrap()
}

#[test]
fn surfaces_by_delta_match_quantlib() {
    let data = data();
    for (name, adjusted) in [("regular", false), ("adjusted", true)] {
        let market = delta_market(adjusted, Butterfly::Smile, false);
        let rows = list(&data["by_delta"]["smiles"][name]);
        assert_eq!(rows.len(), 56);
        let mut inside = 0;
        for row in rows {
            let (expiry, strike) = (date(&row[0]), num(&row[1]));
            let late = usize::from(expiry > d("2027-03-16"));
            let convention = CONVENTIONS[late + 2 * usize::from(adjusted)];
            let end = |kind| market.strike_for_delta("EURUSD", kind, 0.1, expiry, convention);
            // Beyond the last deltas QuantLib's volatility stays the same.
            if strike < end(Put).unwrap() || strike > end(Call).unwrap() {
                continue;
            }
            inside += 1;
            let found = market.volatility("EURUSD", date(&row[0]), Some(num(&row[1])));
            // Strikes differ in the ninth digit, as above.
            close(found.unwrap(), num(&row[2]), 1e-9);
        }
        assert!(inside >= 30, "{inside}");
    }
}

/// Every smile must return the quotes it was made from.
#[test]
fn smiles_reproduce_their_quotes() {
    for (adjusted, pair) in [(false, false), (true, false), (false, true), (true, true)] {
        for butterfly in [Butterfly::Broker, Butterfly::Smile] {
            let market = delta_market(adjusted, butterfly, pair);
            let volatility = |expiry, strike| market.volatility("EURUSD", expiry, Some(strike));
            for row in 0..4 {
                let quotes = market.volatility_surface("EURUSD").unwrap().quotes();
                let quotes = &quotes[5 * row..5 * row + 5];
                let expiry = d(&quotes[0].0[..10]);
                let convention = CONVENTIONS[usize::from(row == 3) + 2 * usize::from(adjusted)];
                let strike = |market: &Market, kind, delta| {
                    let strike = market.strike_for_delta("EURUSD", kind, delta, expiry, convention);
                    strike.unwrap()
                };
                for (level, delta) in [(1, 0.25), (3, 0.1)] {
                    let (reversal, fly) = (quotes[level].1, quotes[level + 1].1);
                    let call = volatility(expiry, strike(&market, Call, delta)).unwrap();
                    let put = volatility(expiry, strike(&market, Put, delta)).unwrap();
                    close(call - put, reversal, 1e-12);
                    if butterfly == Butterfly::Smile {
                        close((call + put) / 2.0 - quotes[0].1, fly, 1e-12);
                        continue;
                    }
                    // One volatility gives the strikes and the price of the strangle.
                    let single = Volatility::flat(quotes[0].1 + fly).unwrap();
                    let single = market.with_volatility("EURUSD", single).unwrap();
                    let strangle = |market: &Market| -> f64 {
                        let one = |kind| {
                            let strike = strike(&single, kind, delta);
                            let option = EuropeanOption::new("EURUSD", kind, strike, expiry);
                            option.unwrap().price(market).unwrap().npv
                        };
                        one(Call) + one(Put)
                    };
                    close(strangle(&market), strangle(&single), 1e-12);
                }
            }
        }
    }
}

/// Tables 4 to 8 of Reiswich and Wystup. Their curve between strikes is another
/// one, so volatilities on it agree only roughly. For USDJPY the paper prints 90.86
/// at the money, which its own table 3 gives for deltas that are not adjusted;
/// adjusted deltas give 90.52, used here.
#[test]
fn published_strangles() {
    use DeltaConvention::*;
    struct Case {
        spot: f64,
        rates: [f64; 2],
        quotes: [f64; 3],
        convention: DeltaConvention,
        money: f64,
        strangle: [f64; 3],
        wings: [f64; 2],
    }
    let cases = [
        Case {
            spot: 1.3088,
            rates: [0.003525, 0.020113],
            quotes: [0.216215, -0.005, 0.007375],
            convention: Spot,
            money: 1.3096,
            strangle: [1.3685, 1.2535, 0.0254782],
            wings: [0.221092, 0.226092],
        },
        Case {
            spot: 90.68,
            rates: [0.0042875, 0.003525],
            quotes: [0.21, -0.053, 0.00184],
            convention: SpotPremiumAdjusted,
            money: 90.52,
            strangle: [94.55, 87.00, 1.67072],
            wings: [0.187693, 0.240693],
        },
    ];
    let (today, expiry) = (d("2009-01-20"), d("2009-02-20"));
    for case in cases {
        let [atm, reversal, fly] = case.quotes;
        let underlying = Underlying::new(case.spot, "Q").unwrap();
        let smile = DeltaSmile::new(expiry, case.convention, atm, &[(0.25, reversal, fly)]);
        let base = Market::new(today)
            .with_curve("Q", flat(today, case.rates[0]))
            .with_curve("B", flat(today, case.rates[1]))
            .with_underlying("X", underlying.with_dividend_curve("B"));
        let smile = base
            .with_volatility("X", Volatility::by_delta(&[smile]).unwrap())
            .unwrap();
        let single = base
            .with_volatility("X", Volatility::flat(atm + fly).unwrap())
            .unwrap();
        let strike = |m: &Market, kind| {
            let found = m.strike_for_delta("X", kind, 0.25, expiry, case.convention);
            found.unwrap()
        };
        let printed = 0.005 * case.spot / 90.0;
        let mut total = [0.0; 2];
        for (kind, expected, wing) in [
            (Call, case.strangle[0], case.wings[0]),
            (Put, case.strangle[1], case.wings[1]),
        ] {
            let own = strike(&single, kind);
            close(own, expected, printed.max(1e-4));
            let option = EuropeanOption::new("X", kind, own, expiry).unwrap();
            total[0] += option.price(&single).unwrap().npv;
            total[1] += option.price(&smile).unwrap().npv;
            let at = Some(strike(&smile, kind));
            close(smile.volatility("X", expiry, at).unwrap(), wing, 1e-3);
        }
        close(total[0], case.strangle[2], 2e-3 * case.strangle[2]);
        close(total[0], total[1], 1e-12 * case.spot);
        close(
            smile.volatility("X", expiry, Some(case.money)).unwrap(),
            atm,
            1e-4,
        );
    }
}

fn pair(text: &str) -> FxPair {
    text.parse().unwrap()
}

#[test]
fn pairs() {
    let premiums = [
        ("EURUSD", Currency::Usd),
        ("GBPUSD", Currency::Usd),
        ("USDJPY", Currency::Usd),
        ("USDCHF", Currency::Usd),
        ("USDCAD", Currency::Usd),
        ("EURJPY", Currency::Eur),
        ("EURCHF", Currency::Eur),
        ("EURGBP", Currency::Eur),
        ("GBPJPY", Currency::Gbp),
        ("CADJPY", Currency::Cad),
    ];
    let today = d("2026-03-16");
    for (name, currency) in premiums {
        let pair = pair(name);
        assert_eq!(
            (pair.to_string().as_str(), pair.premium_currency()),
            (name, currency)
        );
        let adjusted = currency == pair.base();
        let at = |expiry| pair.delta_convention(today, d(expiry)).unwrap();
        let i = 2 * usize::from(adjusted);
        assert_eq!(
            [at("2027-03-16"), at("2027-06-16")],
            [CONVENTIONS[i], CONVENTIONS[i + 1]]
        );
    }
    for text in ["USDEUR", "EUREUR", "EUR", "EURUSDX", "EUR/USD", "éurusd"] {
        assert!(text.parse::<FxPair>().is_err(), "{text}");
    }
    assert_eq!(
        "JPYUSD".parse::<FxPair>().unwrap_err().to_string(),
        "the market quotes USDJPY, not JPYUSD"
    );
}

#[test]
fn spot_dates() {
    let cases = [
        // Monday to Wednesday, and over a weekend.
        ("EURUSD", "2026-03-16", "2026-03-18"),
        ("EURUSD", "2026-03-19", "2026-03-23"),
        ("USDCAD", "2026-03-16", "2026-03-17"),
        ("USDCAD", "2026-03-20", "2026-03-23"),
        // Thanksgiving, 26 November: on the day in between, and on the spot date.
        ("EURUSD", "2026-11-25", "2026-11-27"),
        ("EURUSD", "2026-11-24", "2026-11-27"),
        ("EURJPY", "2026-11-24", "2026-11-27"),
        ("USDCAD", "2026-11-25", "2026-11-27"),
        // 1 May closes TARGET, which delays the euro but not the pound.
        ("EURUSD", "2026-04-30", "2026-05-05"),
        ("GBPUSD", "2026-04-29", "2026-05-01"),
        // Japan's holidays from 3 to 6 May 2026, which the dollar does not have.
        ("USDJPY", "2026-05-01", "2026-05-08"),
    ];
    for (name, trade, spot) in cases {
        assert_eq!(
            pair(name).spot_date(d(trade)),
            Ok(d(spot)),
            "{name} {trade}"
        );
    }
}

#[test]
fn expiry_dates() {
    let cases = [
        ("EURUSD", "2026-03-16", "1D", "2026-03-17"),
        ("EURUSD", "2026-03-20", "1D", "2026-03-23"),
        ("EURUSD", "2026-03-16", "1W", "2026-03-23"),
        // Options expire on Christmas Day but not on New Year's Day.
        ("EURUSD", "2026-12-18", "1W", "2026-12-25"),
        ("EURUSD", "2026-12-25", "1W", "2027-01-04"),
        ("EURUSD", "2026-03-16", "1M", "2026-04-16"),
        // Spot is the last business day of February, so delivery is that of March.
        ("EURUSD", "2026-02-25", "1M", "2026-03-27"),
        ("USDCAD", "2026-03-16", "1M", "2026-04-16"),
        ("EURUSD", "2026-03-16", "1Y", "2027-03-16"),
    ];
    for (name, trade, tenor, expiry) in cases {
        let found = pair(name).expiry_date(d(trade), tenor.parse().unwrap());
        assert_eq!(found, Ok(d(expiry)), "{name} {trade} {tenor}");
    }
    let past = pair("EURUSD").expiry_date(d("2026-03-16"), "-1M".parse().unwrap());
    assert!(past.is_err());
}

proptest! {
    #[test]
    fn dates_are_consistent(
        day in 14_000i32..25_000,
        months in 1i32..25,
        name in prop::sample::select(vec![
            "EURUSD", "GBPUSD", "USDJPY", "USDCHF", "USDCAD", "EURJPY", "GBPCHF", "CADJPY",
        ]),
    ) {
        let pair = pair(name);
        let trade = Date::from_unix_days(day.into()).unwrap();
        let spot = pair.spot_date(trade).unwrap();
        let next = pair.spot_date(trade.add_days(1).unwrap()).unwrap();
        prop_assert!(trade < spot && spot <= next);
        prop_assert!(pair.settlement_calendar().is_business_day(spot));
        let expiry = pair.expiry_date(trade, format!("{months}M").parse().unwrap()).unwrap();
        prop_assert!(expiry.weekday() < 5 && expiry > trade);
        // Delivery is in the target month, close to the day of the spot date.
        let delivery = pair.spot_date(expiry).unwrap();
        let target = spot.add_tenor(format!("{months}M").parse().unwrap()).unwrap();
        prop_assert!((delivery.unix_days() - target.unix_days()).abs() <= 10);
    }

    /// Strikes and deltas are inverses, whatever the smile.
    #[test]
    fn strikes_return_their_delta(
        delta in 0.02f64..0.45,
        volatility in 0.02f64..0.5,
        days in 1i32..1500,
        convention in prop::sample::select(CONVENTIONS.to_vec()),
        call: bool,
    ) {
        let today = d("2026-03-16");
        let expiry = today.add_days(days).unwrap();
        let kind = if call { Call } else { Put };
        let market = Market::new(today)
            .with_curve("EUR", flat(today, 0.02))
            .with_curve("USD", flat(today, 0.04))
            .with_underlying("P", Underlying::fx(pair("EURUSD"), 1.1, "EUR", "USD").unwrap())
            .with_volatility("P", Volatility::flat(volatility).unwrap())
            .unwrap();
        // An adjusted call may have no such delta.
        if let Ok(strike) = market.strike_for_delta("P", kind, delta, expiry, convention) {
            let option = EuropeanOption::new("P", kind, strike, expiry).unwrap();
            let found = option.quoted_delta(&market, convention).unwrap();
            prop_assert!((found.abs() - delta).abs() < 1e-12, "{found} for {delta}");
        } else {
            prop_assert!(call && convention.to_string().ends_with("adjusted"));
        }
    }
}

#[test]
fn currency_options_settle_on_their_delivery_date() {
    let market = delta_market(false, Butterfly::Broker, true);
    let today = market.as_of();
    let expiry = d("2026-11-24");
    // Thanksgiving moves delivery to Friday.
    let (spot_date, delivery) = (d("2026-03-18"), d("2026-11-27"));
    let time = |a: Date, b: Date| f64::from(b.unix_days() - a.unix_days()) / 365.0;
    let forward = 1.17 * ((0.036 - 0.021) * time(spot_date, delivery)).exp();
    close(market.forward("EURUSD", delivery).unwrap(), forward, 1e-14);
    let volatility = market.volatility("EURUSD", expiry, Some(1.2)).unwrap();
    let discount = (-0.036 * time(today, delivery)).exp();
    let years = time(today, expiry);
    let expected = black_price(Call, forward, 1.2, volatility, years, discount).unwrap();
    let option = EuropeanOption::new("EURUSD", Call, 1.2, expiry).unwrap();
    let value = option.price(&market).unwrap();
    close(value.npv, expected, 1e-14);
    close(
        option.implied_volatility(&market, value.npv).unwrap(),
        volatility,
        1e-12,
    );

    // Greeks hold the volatility at the strike.
    let fixed = market
        .with_volatility("EURUSD", Volatility::flat(volatility).unwrap())
        .unwrap();
    let moved = |spot: f64, usd: f64, eur: f64| {
        let m = fixed
            .with_spot("EURUSD", 1.17 + spot)
            .unwrap()
            .with_curve("USD", flat(today, 0.036 + usd))
            .with_curve("EUR", flat(today, 0.021 + eur));
        option.price(&m).unwrap().npv
    };
    let h = 1e-5;
    close(
        value.delta,
        (moved(h, 0.0, 0.0) - moved(-h, 0.0, 0.0)) / (2.0 * h),
        1e-8,
    );
    close(
        value.rho,
        (moved(0.0, h, 0.0) - moved(0.0, -h, 0.0)) / (2.0 * h),
        1e-8,
    );
    close(
        value.dividend_rho,
        (moved(0.0, 0.0, h) - moved(0.0, 0.0, -h)) / (2.0 * h),
        1e-8,
    );
    // With flat rates, theta is the derivative of the closed form in time.
    let aged = |h: f64| {
        let f = 1.17 * ((0.036 - 0.021) * (time(spot_date, delivery) - h)).exp();
        let discount = (-0.036 * (time(today, delivery) - h)).exp();
        black_price(Call, f, 1.2, volatility, years - h, discount).unwrap()
    };
    close(value.theta, (aged(h) - aged(-h)) / (2.0 * h), 1e-8);

    // On the expiry date the option is worth what exercise brings.
    let last = Market::new(expiry)
        .with_curve("EUR", flat(expiry, 0.021))
        .with_curve("USD", flat(expiry, 0.036))
        .with_underlying(
            "EURUSD",
            Underlying::fx(pair("EURUSD"), 1.25, "EUR", "USD").unwrap(),
        )
        .with_volatility("EURUSD", Volatility::flat(0.1).unwrap())
        .unwrap();
    let paid = 0.05 * (-0.036 * time(expiry, delivery)).exp();
    let value = option.price(&last).unwrap();
    close(value.npv, paid, 1e-14);
    assert_eq!(value.theta, 0.0);
}

/// Exact derivatives against bumped markets, including how strikes move.
#[test]
fn sensitivities_match_differences() {
    let h = 1e-5;
    for (adjusted, butterfly) in [
        (false, Butterfly::Broker),
        (true, Butterfly::Broker),
        (true, Butterfly::Smile),
    ] {
        let market = delta_market(adjusted, butterfly, true)
            .with_ois_curve(
                OvernightIndex::Estr,
                &[("1M", 0.02), ("1Y", 0.021), ("3Y", 0.023)],
            )
            .unwrap()
            .with_ois_curve(
                OvernightIndex::Sofr,
                &[("1M", 0.037), ("1Y", 0.036), ("3Y", 0.035)],
            )
            .unwrap();
        let fx = Underlying::fx(pair("EURUSD"), 1.17, "ESTR", "SOFR").unwrap();
        let market = market.with_underlying("EURUSD", fx);
        for (expiry, strike) in [
            ("2026-03-30", 1.16),
            ("2026-06-16", 1.21),
            ("2026-12-18", 1.12),
            ("2027-09-17", 1.3),
        ] {
            let option = EuropeanOption::new("EURUSD", Put, strike, d(expiry)).unwrap();
            let npv = |m: &Market| option.price(m).unwrap().npv;
            for curve in ["ESTR", "SOFR"] {
                let exact = option.quote_sensitivities(&market, curve).unwrap();
                for ((label, quote), exact) in market.quotes(curve).unwrap().iter().zip(exact) {
                    let bump = |h| npv(&market.with_quote(curve, label, quote + h).unwrap());
                    close(exact, (bump(h) - bump(-h)) / (2.0 * h), 3e-7);
                }
            }
            let exact = option.volatility_sensitivities(&market).unwrap();
            let quotes = market.volatility_surface("EURUSD").unwrap().quotes();
            assert_eq!(exact.len(), 20);
            for ((label, quote), exact) in quotes.iter().zip(exact) {
                let bump = |h| {
                    let m = market.with_volatility_quote("EURUSD", label, quote + h);
                    npv(&m.unwrap())
                };
                close(exact, (bump(h) - bump(-h)) / (2.0 * h), 3e-7);
            }
        }
    }
}

#[test]
fn sensitivities_by_strike_and_expiry() {
    let today = d("2026-03-16");
    let (near, far) = (d("2026-06-19"), d("2026-12-18"));
    let smile = |v: f64| vec![(90.0, v + 0.04), (100.0, v), (115.0, v - 0.01)];
    let by_strike = Volatility::by_strike(&[(near, smile(0.25)), (far, smile(0.24))]).unwrap();
    let by_expiry = Volatility::by_expiry(&[(near, 0.25), (far, 0.24)]).unwrap();
    let labels: Vec<String> = by_strike.quotes().into_iter().map(|q| q.0).collect();
    assert_eq!(labels[..2], ["2026-06-19 90", "2026-06-19 100"]);
    for volatility in [
        by_strike.clone(),
        by_strike.with_cubic_strikes().unwrap(),
        by_expiry,
        Volatility::flat(0.2).unwrap(),
    ] {
        let market = Market::new(today)
            .with_curve("USD", flat(today, 0.04))
            .with_underlying("X", Underlying::new(100.0, "USD").unwrap())
            .with_volatility("X", volatility)
            .unwrap();
        let option = EuropeanOption::new("X", Call, 104.0, d("2026-09-18")).unwrap();
        let exact = option.volatility_sensitivities(&market).unwrap();
        let quotes = market.volatility_surface("X").unwrap().quotes();
        for ((label, quote), exact) in quotes.iter().zip(&exact) {
            let bump = |h| {
                let m = market.with_volatility_quote("X", label, quote + h).unwrap();
                option.price(&m).unwrap().npv
            };
            close(*exact, (bump(1e-5) - bump(-1e-5)) / 2e-5, 1e-6);
        }
    }
}

/// A smile that was solved must not outlive the curve it was solved on.
#[test]
fn smiles_follow_their_curves() {
    let market = delta_market(false, Butterfly::Broker, true);
    let at = |m: &Market| m.volatility("EURUSD", d("2027-03-16"), Some(1.1)).unwrap();
    let before = at(&market);
    let changed = market.with_curve("EUR", flat(market.as_of(), 0.08));
    let fresh =
        delta_market(false, Butterfly::Broker, true).with_curve("EUR", flat(market.as_of(), 0.08));
    assert_eq!(at(&changed), at(&fresh));
    assert_ne!(at(&changed), before);
    assert_eq!(at(&market), before);
}

#[derive(Debug)]
struct Sloped;

impl CustomVolatility for Sloped {
    fn volatility(&self, years: f64, strike: f64) -> oxi_ito::Result<f64> {
        Ok(0.2 + 0.01 * years - 0.1 * (strike / 100.0).ln())
    }
}

#[test]
fn custom_surfaces() {
    let today = d("2026-03-16");
    let expiry = today.add_days(365).unwrap();
    let market = Market::new(today)
        .with_curve("USD", flat(today, 0.0))
        .with_underlying("X", Underlying::new(100.0, "USD").unwrap())
        .with_volatility("X", Volatility::custom(Arc::new(Sloped)))
        .unwrap();
    close(market.volatility("X", expiry, None).unwrap(), 0.21, 1e-15);
    let expected = 0.21 - 0.1 * 1.2f64.ln();
    close(
        market.volatility("X", expiry, Some(120.0)).unwrap(),
        expected,
        1e-15,
    );
    let option = EuropeanOption::new("X", Call, 120.0, expiry).unwrap();
    let npv = option.price(&market).unwrap().npv;
    close(
        npv,
        black_price(Call, 100.0, 120.0, expected, 1.0, 1.0).unwrap(),
        1e-13,
    );
    let unsupported = |e: Error| matches!(e, Error::Unsupported(_));
    assert!(unsupported(
        option.volatility_sensitivities(&market).unwrap_err()
    ));
    assert!(unsupported(market.volatility_arbitrage("X").unwrap_err()));
    // A strike so high that the volatility is negative.
    assert!(market.volatility("X", expiry, Some(1e4)).is_err());
}

#[test]
fn arbitrage() {
    let today = d("2026-03-16");
    let (near, far) = (d("2026-06-19"), d("2026-12-18"));
    let check = |smiles: &[(Date, Vec<(f64, f64)>)]| {
        let market = Market::new(today)
            .with_curve("USD", flat(today, 0.04))
            .with_underlying("X", Underlying::new(100.0, "USD").unwrap())
            .with_volatility("X", Volatility::by_strike(smiles).unwrap())
            .unwrap();
        let found = market.volatility_arbitrage("X").unwrap();
        found
            .iter()
            .map(|a| (a.kind, a.expiry, a.strike))
            .collect::<Vec<_>>()
    };
    let good = vec![(90.0, 0.27), (100.0, 0.25), (110.0, 0.24)];
    assert_eq!(check(&[(near, good.clone()), (far, good.clone())]), []);
    let bump = vec![(90.0, 0.25), (100.0, 0.40), (110.0, 0.25)];
    assert_eq!(
        check(&[(near, bump)]),
        [(ArbitrageKind::Butterfly, near, 100.0)]
    );
    // The last call costs more than the one before.
    let steep = vec![(100.0, 0.10), (110.0, 0.60)];
    assert_eq!(
        check(&[(near, steep)]),
        [(ArbitrageKind::Butterfly, near, 110.0)]
    );
    let low = good.iter().map(|&(k, v)| (k, v * 0.4)).collect();
    let found = check(&[(near, good), (far, low)]);
    assert!(found.len() >= 3);
    assert!(
        found
            .iter()
            .all(|f| f.0 == ArbitrageKind::Calendar && f.1 == far)
    );

    // The quoted market of the fixture is free of it, for both kinds of delta.
    for adjusted in [false, true] {
        let market = delta_market(adjusted, Butterfly::Broker, true);
        assert_eq!(market.volatility_arbitrage("EURUSD"), Ok(vec![]));
    }
}

#[test]
fn bad_input_is_explained() {
    let (near, far) = (d("2026-06-19"), d("2026-12-18"));
    let text = |r: oxi_ito::Result<Volatility>| r.unwrap_err().to_string();
    let by_strike = |rows: &[(Date, Vec<(f64, f64)>)]| Volatility::by_strike(rows);
    assert!(text(by_strike(&[])).contains("at least one expiry"));
    assert!(text(by_strike(&[(near, vec![])])).contains("strikes must"));
    assert!(text(by_strike(&[(near, vec![(2.0, 0.1), (1.0, 0.1)])])).contains("strikes must"));
    assert!(text(by_strike(&[(near, vec![(1.0, -0.1)])])).contains("zero or more"));
    let row = vec![(1.0, 0.1)];
    assert!(text(by_strike(&[(far, row.clone()), (near, row)])).contains("must increase"));

    let smile = |expiry, wings: &[(f64, f64, f64)]| {
        DeltaSmile::new(expiry, DeltaConvention::Spot, 0.1, wings)
    };
    let wing = [(0.25, 0.0, 0.001)];
    assert!(text(Volatility::by_delta(&[])).contains("at least one expiry"));
    for wings in [
        &[][..],
        &[(25.0, 0.0, 0.0)],
        &[(0.1, 0.0, 0.0), (0.25, 0.0, 0.0)],
    ] {
        assert!(text(Volatility::by_delta(&[smile(near, wings)])).contains("deltas must"));
    }
    let mixed = [smile(near, &wing), smile(far, &[(0.1, 0.0, 0.0)])];
    assert!(text(Volatility::by_delta(&mixed)).contains("same deltas"));
    assert!(
        text(Volatility::by_delta(&[smile(
            near,
            &[(0.25, f64::NAN, 0.0)]
        )]))
        .contains("finite")
    );
    assert!(Volatility::flat(0.1).unwrap().with_cubic_strikes().is_err());
    assert!(
        Volatility::flat(0.1)
            .unwrap()
            .with_butterfly(Butterfly::Smile)
            .is_err()
    );

    let market = delta_market(false, Butterfly::Broker, true);
    let missing = market.with_volatility_quote("EURUSD", "2026-04-16 15RR", 0.0);
    assert_eq!(
        missing.unwrap_err().to_string(),
        "\"EURUSD\" has no \"2026-04-16 15RR\" quote"
    );
    assert!(market.with_volatility_quotes("EURUSD", &[0.1]).is_err());
    assert!(market.volatility("EURUSD", near, Some(0.0)).is_err());
    assert!(matches!(
        market.volatility("EURUSD", d("2030-01-02"), None),
        Err(Error::OutOfRange(_))
    ));
    // Quotes that no smile can match are reported when the smile is needed.
    let wild = market.with_volatility_quote("EURUSD", "2026-04-16 25RR", 0.5);
    assert!(wild.unwrap().volatility("EURUSD", near, None).is_err());
    let fx = Underlying::fx(pair("EURUSD"), 1.1, "EUR", "USD").unwrap();
    assert!(fx.with_dividend_yield(0.01).is_err());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(150))]

    /// However wrong the quotes, a repair finds some that are consistent.
    #[test]
    fn repairs_end_without_arbitrage(
        noise in prop::collection::vec(-0.06f64..0.06, 21), cubic in any::<bool>(),
        dividend in 0.0f64..4.0,
    ) {
        let today = d("2026-03-16");
        let strikes = [75.0, 85.0, 95.0, 100.0, 105.0, 115.0, 130.0];
        let smiles: Vec<_> = ["2026-06-19", "2026-12-18", "2027-12-17"]
            .iter()
            .enumerate()
            .map(|(i, date)| {
                let volatility = |k: f64| 0.24 + 0.2 * (k / 100.0 - 1.1).powi(2) - 0.1 * (k / 100.0).ln();
                let quotes = strikes.iter().zip(&noise[7 * i..]);
                (d(date), quotes.map(|(&k, x)| (k, volatility(k) + x)).collect())
            })
            .collect();
        let mut surface = Volatility::by_strike(&smiles).unwrap();
        if cubic {
            surface = surface.with_cubic_strikes().unwrap();
        }
        let share = Underlying::new(100.0, "USD").unwrap();
        let paid = [(d("2026-08-13"), dividend), (d("2027-08-12"), dividend)];
        let market = Market::new(today)
            .with_curve("USD", flat(today, 0.04))
            .with_underlying("X", share.with_cash_dividends(&paid).unwrap())
            .with_volatility("X", surface)
            .unwrap();
        // Curves through quotes this wild can fall below zero, which is an error.
        if let Err(e) = market.volatility_arbitrage("X") {
            prop_assert!(e.to_string().contains("below zero"), "{e}");
            return Ok(());
        }
        let repaired = market.with_arbitrage_removed("X");
        prop_assert!(repaired.is_ok(), "{:?}", repaired.err());
        prop_assert_eq!(repaired.unwrap().volatility_arbitrage("X"), Ok(vec![]));
    }
}

#[test]
fn smiles_by_delta_can_be_repaired() {
    for butterfly in [Butterfly::Broker, Butterfly::Smile] {
        let market = delta_market(false, butterfly, true);
        let bad = market
            .with_volatility_quote("EURUSD", "2027-03-16 ATM", 0.036)
            .unwrap();
        assert!(!bad.volatility_arbitrage("EURUSD").unwrap().is_empty());
        let repaired = bad.with_arbitrage_removed("EURUSD").unwrap();
        assert_eq!(repaired.volatility_arbitrage("EURUSD"), Ok(vec![]));
        let quote = |m: &Market, i: usize| m.volatility_surface("EURUSD").unwrap().quotes()[i].1;
        assert!(quote(&repaired, 10) > quote(&bad, 10) + 0.005);
    }
}

/// Beyond the quotes the slope goes on and fades, so no price allows arbitrage there.
#[test]
fn smiles_level_off_beyond_their_quotes() {
    let today = d("2026-03-16");
    let expiry = d("2026-12-18");
    let smile = vec![(80.0, 0.33), (100.0, 0.28), (120.0, 0.25)];
    let years = f64::from(expiry.unix_days() - today.unix_days()) / 365.0;
    for cubic in [false, true] {
        let mut surface = Volatility::by_strike(&[(expiry, smile.clone())]).unwrap();
        if cubic {
            surface = surface.with_cubic_strikes().unwrap();
        }
        let market = Market::new(today)
            .with_curve("USD", flat(today, 0.04))
            .with_underlying("X", Underlying::new(100.0, "USD").unwrap())
            .with_volatility("X", surface)
            .unwrap();
        let volatility = |k: f64| market.volatility("X", expiry, Some(k)).unwrap();
        assert!(volatility(60.0) > volatility(70.0) && volatility(70.0) > 0.34);
        assert!(volatility(1.0) < 0.42 && volatility(1000.0) > 0.2);
        let forward = market.forward("X", expiry).unwrap();
        let put = |k: f64| black_price(Put, forward, k, volatility(k), years, 1.0).unwrap();
        for k in (30..=80).chain(120..220).map(f64::from) {
            let bend = put(k + 0.1) + put(k - 0.1) - 2.0 * put(k);
            assert!(bend > -1e-12, "{k} {bend}");
        }
    }
}
