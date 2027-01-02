# SPDX-License-Identifier: BSD-3-Clause
"""Tests of the Python surface, including comparison with QuantLib."""

import json
import math
import pathlib
import re
import subprocess
import sys
from datetime import date, timedelta

import numpy as np
import pytest

import oxi_ito as oi

ROOT = pathlib.Path(__file__).resolve().parents[3]
TODAY = date(2009, 2, 5)
QUOTES = {"1Y": 0.01153, "2Y": 0.0151, "5Y": 0.02523, "10Y": 0.0338, "30Y": 0.03369}


@pytest.fixture
def market():
    return oi.Market(TODAY).with_ois_curve("ESTR", QUOTES)


@pytest.fixture
def swap():
    return oi.OvernightSwap.from_tenor("10Y", trade_date=TODAY, fixed_rate=0.03, notional=1e6)


def test_matches_quantlib():
    data = json.loads((ROOT / "fixtures/bootstrap.json").read_text())["data"]
    quotes = dict(zip(["ON", "TN"], [d[2] for d in data["deposits"]])) | dict(data["swaps"])
    fixings = {date.fromisoformat(d): r for d, r in data["fixings"]}
    market = (
        oi.Market(date.fromisoformat(data["as_of"]))
        .with_ois_curve("ESTR", quotes, payment_lag=data["payment_lag"])
        .with_fixings("ESTR", fixings)
    )
    keys = ("fixed_rate", "spread", "payment_lag", "receive_fixed", "notional")
    for case in data["priced"]:
        swap = oi.OvernightSwap.from_tenor(
            case["tenor"], start=date.fromisoformat(case["start"]), **{k: case[k] for k in keys}
        )
        value = swap.price(market)
        assert value.npv == pytest.approx(case["result"]["npv"], abs=1e-4, rel=0)
        assert value.fair_rate == pytest.approx(case["result"]["fair_rate"], abs=1e-10, rel=0)
    dates = [d for d, _ in data["nodes"]]
    assert market.discounts("ESTR", dates) == pytest.approx([v for _, v in data["nodes"]], abs=1e-11)


def fixture(name):
    return json.loads((ROOT / f"fixtures/{name}.json").read_text())["data"]


def test_calendars():
    for name, years in fixture("calendars").items():
        calendar = oi.Calendar(name.lower())
        assert calendar.name == name
        closed = calendar.holidays(date(2024, 1, 1), date(2024, 12, 31))
        if name in {"DE", "EUWAX", "FR", "FRANKFURT", "PARIS", "XETRA"}:
            continue  # corrected: see test_official_calendars
        assert " ".join(f"{d:%m%d}" for d in closed) == years["2024"]
    uk = oi.Calendar("UK")
    assert uk == oi.Calendar("uk") != oi.Calendar("US")
    assert len({uk, oi.Calendar("UK")}) == 1
    assert not uk.is_business_day(date(2024, 12, 25))
    assert uk.adjust(date(2024, 8, 31), "modified_following") == date(2024, 8, 30)
    assert uk.advance(date(2024, 12, 24), "1D") == date(2024, 12, 27)
    assert uk.business_days(date(2024, 12, 24), date(2024, 12, 28)) == [
        date(2024, 12, 24), date(2024, 12, 27)]
    with pytest.raises(oi.InvalidInputError, match="calendar"):
        oi.Calendar("MARS")


def test_official_calendars():
    for entry in fixture("official_calendars"):
        start, end = date.fromisoformat(entry["from"]), date.fromisoformat(entry["to"])
        closed = oi.Calendar(entry["calendar"]).holidays(start, end)
        ours = [f"{d:%Y%m%d}" for d in closed if d.isoformat() not in entry["exceptions"]]
        assert ours == [y + d for y, days in entry["closed"].items() for d in days.split()]


def test_indexes():
    data = fixture("indexes")
    as_of = date.fromisoformat(data["as_of"])
    for name, expected in data["indexes"].items():
        index = oi.Index(name)
        assert (index.name, index.currency) == (name, expected["currency"])
        assert index.day_count == expected["day_count"]
        assert index.tenor == (name.partition("-")[2] or "1D")
        market = oi.Market(as_of).with_flat_curve(name, data["curve_rate"])
        for *days, rate in expected["dates"][:10]:
            fixing, start, end = map(date.fromisoformat, days)
            assert index.calendar.is_business_day(fixing)
            assert index.value_date(fixing) == start
            assert index.fixing_date(start) == fixing
            assert index.maturity_date(start) == end
            assert market.rate(name, fixing) == pytest.approx(rate, abs=1e-12)
    assert market.with_fixings(name, {as_of: 0.01}).rate(name, as_of) == 0.01


def test_overnight_options_match_quantlib():
    data = fixture("overnight")
    for m in data["markets"]:
        name, terms = m["index"], {"payment_lag": m["payment_lag"], "step": m["step"]}
        market = (
            oi.Market(date.fromisoformat(data["as_of"]))
            .with_ois_curve(name, dict(m["quotes"]), **terms, **m["accrual"])
            .with_fixings(name, {date.fromisoformat(d): r for d, r in m["fixings"]})
        )
        for case in m["swaps"]:
            swap = oi.OvernightSwap.from_tenor(
                case["tenor"], index=name, start=date.fromisoformat(case["start"]),
                fixed_rate=m["fixed_rate"], spread=m["spread"], notional=data["notional"],
                **terms, **case["accrual"],
            )
            value = swap.price(market)
            assert value.npv == pytest.approx(case["result"]["npv"], abs=1e-4, rel=0)
            assert value.fair_rate == pytest.approx(case["result"]["fair_rate"], abs=1e-10, rel=0)


def test_schedules():
    for case in fixture("general_schedules")[:100]:
        arguments = {k: case[k] for k in ("calendar", "convention", "end_convention", "end_of_month")}
        for key in ("first", "next_to_last"):
            arguments[f"{key}_date"] = case[key] and date.fromisoformat(case[key])
        start, end = date.fromisoformat(case["start"]), date.fromisoformat(case["end"])
        expected = [date.fromisoformat(d) for d in case["dates"].split()]
        if sorted(set(expected)) != expected:
            continue  # out of order in QuantLib, an error here
        made = oi.Schedule(start, end, case["step"], forward=case["direction"] == "forward", **arguments)
        assert made.dates == expected
        assert made.regular == [r == "y" for r in case["regular"]]


def test_year_fractions():
    data = fixture("day_counts")
    for start, end, values in data["plain"]:
        for name, expected in values.items():
            years = oi.year_fraction(date.fromisoformat(start), date.fromisoformat(end), name)
            assert years == pytest.approx(expected, abs=1e-14)
    for *days, expected in data["referenced"]:
        start, end, *period = map(date.fromisoformat, days)
        if expected is None and start < period[0] and end > period[1]:
            # QuantLib refuses dates on both sides of the period; here they add up.
            parts = [oi.year_fraction(a, b, "ACT/ACT ISMA", period=tuple(period))
                     for a, b in ((start, period[0]), (period[0], end))]
            years = oi.year_fraction(start, end, "ACT/ACT ISMA", period=tuple(period))
            assert years == sum(parts)
        elif expected is None:
            with pytest.raises(oi.InvalidInputError):
                oi.year_fraction(start, end, "ACT/ACT ISMA", period=tuple(period))
        else:
            years = oi.year_fraction(start, end, "ACT/ACT ISMA", period=tuple(period))
            assert years == pytest.approx(expected, abs=1e-14)


def test_markets_do_not_change(market, swap):
    before = swap.price(market).npv
    moved = market.with_quote("ESTR", "10Y", 0.034)
    assert swap.price(moved).npv > before
    assert swap.price(market).npv == before
    assert market.quotes("ESTR") == QUOTES
    assert list(market.quotes("ESTR")) == list(QUOTES)
    with pytest.raises(AttributeError):
        market.as_of = TODAY


def test_sensitivities(market, swap):
    slopes = swap.quote_sensitivities(market, "ESTR")
    assert list(slopes) == list(QUOTES)
    up = swap.price(market.with_quote("ESTR", "10Y", 0.0338 + 1e-6)).npv
    down = swap.price(market.with_quote("ESTR", "10Y", 0.0338 - 1e-6)).npv
    assert slopes["10Y"] == pytest.approx((up - down) / 2e-6, rel=1e-6)


def test_arrays(market, swap):
    book = [swap, oi.OvernightSwap.from_tenor("5Y", trade_date=TODAY)]
    values = oi.price_many(book, market)
    assert values.dtype == np.float64
    assert values.tolist() == [s.price(market).npv for s in book]
    assert oi.price_many([], market).shape == (0,)

    base = np.array(list(QUOTES.values()))
    quotes = np.vstack([base, base + 1e-3])
    expected = [swap.price(market.with_quotes("ESTR", row)).npv for row in quotes]
    assert oi.scenarios(swap, market, "ESTR", quotes).tolist() == expected
    assert oi.scenarios(swap, market, "ESTR", np.asfortranarray(quotes)).tolist() == expected
    with pytest.raises(oi.InvalidInputError, match="5 columns"):
        oi.scenarios(swap, market, "ESTR", quotes[:, :4])


def test_mixed_books_and_joint_scenarios():
    today = date(2026, 3, 16)
    estr = {"1Y": 0.0201, "5Y": 0.0229, "10Y": 0.0256}
    euribor = {"DEP-6M": 0.0213, "5Y": 0.0245, "10Y": 0.0271}
    market = (
        oi.Market(today)
        .with_ois_curve("ESTR", estr)
        .with_term_curve("EURIBOR-6M", euribor, discount_curve="ESTR")
    )
    choices = {"trade_date": today, "fixed_rate": 0.02}
    schedule = oi.Schedule(date(2026, 4, 15), date(2030, 4, 15), "6M")
    swap = oi.TermSwap.from_tenor("7Y", index="EURIBOR-6M", discount_curve="ESTR", **choices)
    book = [
        swap,
        oi.OvernightSwap.from_tenor("5Y", **choices),
        oi.Bond.fixed_rate(0.03, schedule, discount_curve="ESTR"),
        oi.FloatingRateBond("EURIBOR-6M", schedule, discount_curve="ESTR"),
        oi.Deposit.from_tenor("3M", index="ESTR", **choices),
        oi.Fra("EURIBOR-6M", months=3, **choices),
        oi.RateFuture("ESTR", "2026-06"),
    ]
    assert oi.price_many(book, market).tolist() == [i.price(market).npv for i in book]
    with pytest.raises(TypeError):
        oi.price_many([swap, "bond"], market)

    shifts = np.array([[0.0], [1e-3], [-2e-3]])
    moves = {
        "ESTR": np.array(list(estr.values())) + shifts,
        "EURIBOR-6M": np.array(list(euribor.values())) + shifts / 2,
    }
    for item in book:
        expected = [
            item.price(market.with_quotes("ESTR", a).with_quotes("EURIBOR-6M", b)).npv
            for a, b in zip(*moves.values())
        ]
        assert oi.scenarios(item, market, moves).tolist() == expected
    for bad in (
        lambda: oi.scenarios(swap, market, moves | {"ESTR": moves["ESTR"][:2]}),
        lambda: oi.scenarios(swap, market, moves | {"ESTR": moves["ESTR"][:, :2]}),
        lambda: oi.scenarios(swap, market, moves, moves["ESTR"]),
        lambda: oi.scenarios(swap, market, "ESTR"),
        lambda: oi.scenarios(swap, market, {}),
    ):
        with pytest.raises(oi.InvalidInputError):
            bad()


def test_curves_match_quantlib():
    data = fixture("curves")
    as_of = date.fromisoformat(data["as_of"])
    base = oi.Market(as_of)
    for index, rates in data["fixings"].items():
        base = base.with_fixings(index, {date.fromisoformat(d): r for d, r in rates})
    for m in data["markets"]:
        name, kind, discount = m["index"], m["interpolation"], m["discount_curve"]
        choices = {"interpolation": kind, "convexity": m["convexity"], "discount_curve": discount}
        market = base
        if discount:
            market = market.with_ois_curve("ESTR", dict(data["estr"]), interpolation=kind)
        term = name.startswith("EURIBOR")
        add = market.with_term_curve if term else market.with_ois_curve
        market = add(name, dict(m["quotes"]), **choices)
        days, expected = zip(*m["discounts"])
        assert market.discounts(name, days) == pytest.approx(expected, abs=1e-11)
        for case in m["swaps"]:
            swap = oi.TermSwap.from_tenor(
                case["tenor"], index=name, start=date.fromisoformat(case["start"]),
                discount_curve=discount, notional=data["notional"],
                **{k: case[k] for k in ("fixed_rate", "spread", "receive_fixed")},
            )
            value = swap.price(market)
            for key, number in case["result"].items():
                assert getattr(value, key) == pytest.approx(number, rel=1e-9, abs=1e-4), key
            for curve, slopes in case["bumped"].items():
                ours = swap.quote_sensitivities(market, curve)
                assert list(ours) == list(market.quotes(curve))
                scale = max(map(abs, slopes))
                assert list(ours.values()) == pytest.approx(slopes, abs=1e-5 * scale)


def test_term_swap_details():
    swap = oi.TermSwap.from_tenor(
        "2Y", index="EURIBOR-6M", trade_date=date(2026, 3, 16), receive_fixed=True,
        fixed_rate=0.02, notional=5.0, fixed_step="6M", fixed_day_count="ACT/360",
    )
    assert swap.fixed_dates == swap.floating_dates
    assert (swap.fixed_rate, swap.notional) == (0.02, 5.0)
    assert repr(swap) == (
        "TermSwap(EURIBOR-6M 2026-03-18 to 2028-03-20, receive fixed, fixed_rate=0.02, notional=5)"
    )


COMPOUNDINGS = {
    "simple", "compounded", "continuous", "simple_then_compounded", "compounded_then_simple"
}


def day(text):
    return date.fromisoformat(text)


def fixture_bond(b, **choices):
    terms = b["terms"]
    choices |= {
        "face": 1e6, "redemption": terms.get("redemption", 100.0), "calendar": b["calendar"],
        "convention": "modified_following", "settlement_days": b["settlement_days"],
        "issue_date": day(terms["issue_date"]) if "issue_date" in terms else None,
    }
    if b["start"] is None:
        return oi.Bond.zero_coupon(day(b["maturity"]), yield_day_count=b["day_count"], **choices)
    last = terms.get("next_to_last_date")
    schedule = oi.Schedule(
        day(b["start"]), day(b["maturity"]), b["step"],
        end_of_month=terms.get("end_of_month", False),
        next_to_last_date=day(last) if last else None,
    )
    return oi.Bond.fixed_rate(
        b["coupons"], schedule, day_count=b["day_count"], ex_coupon_days=b["ex_coupon_days"],
        **choices,
    )


def test_bond_yields_match_quantlib():
    seen = set()
    for b in fixture("bonds")["bonds"]:
        for y in b["yields"]:
            kind, settlement = y["compounding"], day(y["settlement"])
            # The US Treasury's rule differs here from QuantLib's; see DIVERGENCES.md.
            if kind == "simple_then_compounded" and b["name"] in ("long last coupon", "zero"):
                continue
            seen.add(kind)
            bond = fixture_bond(
                b, compounding=kind, yield_to_payment_dates=y["to_payment_dates"]
            )
            what = (b["name"], y)
            price = bond.clean_price_at(y["yield"], settlement)
            assert price == pytest.approx(y["clean_price"], abs=1e-10), what
            assert bond.accrued(settlement) == pytest.approx(y["accrued"], abs=1e-11), what
            risk = bond.risk_at(y["yield"], settlement)
            for key in ("modified_duration", "convexity", "basis_point_value"):
                assert getattr(risk, key) == pytest.approx(y[key], abs=1e-8), (key, what)
            assert bond.yield_at(price, settlement) == pytest.approx(y["yield"], abs=1e-8), what
    assert seen == COMPOUNDINGS


def test_bonds_on_a_curve():
    today = date(2026, 3, 16)
    market = (
        oi.Market(today)
        .with_ois_curve("SOFR", {"1Y": 0.036, "5Y": 0.034, "10Y": 0.037})
        .with_fixings("SOFR", {date(2026, 3, d): 0.036 for d in (2, 3, 4, 5, 6, 9, 10, 11, 12, 13)})
    )
    terms = {"calendar": "US-GOVT", "face": 1e6}
    zero = oi.Bond.zero_coupon(date(2030, 5, 15), discount_curve="SOFR", **terms)
    value = zero.price(market)
    assert value.settlement == zero.settlement_date(today) == date(2026, 3, 17)
    paid, settled = market.discounts("SOFR", [date(2030, 5, 15), value.settlement])
    assert value.npv == pytest.approx(1e6 * paid, rel=1e-13)
    assert value.clean_price == pytest.approx(100 * paid / settled, rel=1e-13)

    schedule = oi.Schedule(date(2024, 5, 15), date(2034, 5, 15), "6M")
    fixed = oi.Bond.fixed_rate(0.04, schedule, discount_curve="SOFR", **terms)
    quarters = oi.Schedule(date(2026, 3, 2), date(2028, 3, 2), "3M", calendar="US-GOVT")
    floater = oi.FloatingRateBond("SOFR", quarters, spread=0.004, **terms)
    assert (fixed.face, floater.face, fixed.maturity) == (1e6, 1e6, date(2034, 5, 15))
    for bond in (zero, fixed, floater):
        value = bond.price(market)
        assert value.dirty_price == pytest.approx(value.clean_price + value.accrued)
        for frequency in (None, 2):
            spread = bond.z_spread(market, value.clean_price - 2, frequency=frequency)
            assert spread > 0
            moved = bond.with_z_spread(spread, frequency=frequency).price(market)
            assert moved.clean_price == pytest.approx(value.clean_price - 2, abs=1e-9)
        slopes = bond.quote_sensitivities(market, "SOFR")
        up, down = (bond.price(market.with_quote("SOFR", "5Y", 0.034 + h)).npv
                    for h in (1e-6, -1e-6))
        scale = max(map(abs, slopes.values()))
        assert slopes["5Y"] == pytest.approx((up - down) / 2e-6, abs=1e-6 * scale)


def test_bond_details():
    regular = oi.Schedule(date(2025, 6, 7), date(2035, 12, 7), "6M")
    given = oi.Schedule.from_dates(regular.dates, step="6M")
    gilts = [
        oi.Bond.fixed_rate(0.0475, s, calendar="UK", ex_coupon_days=6) for s in (regular, given)
    ]
    settlement = date(2026, 5, 29)
    assert gilts[0].accrued(settlement) < 0  # the seller keeps the coupon
    assert gilts[0].accrued(date(2026, 5, 28)) > 0
    prices = [gilt.clean_price_at(0.045, settlement) for gilt in gilts]
    assert prices[0] == prices[1]
    assert repr(gilts[0]) == "Bond(2035-12-07 coupon=0.0475, face=100)"

    # Without a step, only yields need more information.
    loose = oi.Bond.fixed_rate(
        [0.02, 0.03], oi.Schedule.from_dates([date(2025, 1, 10), date(2026, 1, 10),
                                              date(2027, 1, 10)]), day_count="30/360",
    )
    assert loose.accrued(date(2026, 7, 10)) == pytest.approx(1.5)
    assert repr(loose) == "Bond(2027-01-10 coupon=[0.02, 0.03], face=100)"
    with pytest.raises(oi.InvalidInputError):
        loose.clean_price_at(0.03, date(2026, 7, 10))


def test_deposits_and_fras():
    today = date(2026, 3, 16)
    market = (
        oi.Market(today)
        .with_flat_curve("ESTR", 0.02)
        .with_flat_curve("EURIBOR-6M", 0.024)
    )
    deposit = oi.Deposit.from_tenor(
        "3M", index="ESTR", trade_date=today, fixed_rate=0.03, notional=1e6
    )
    assert (deposit.start, deposit.end) == (date(2026, 3, 18), date(2026, 6, 18))
    value = deposit.price(market)
    years = 92 / 360
    start, end = market.discounts("ESTR", [deposit.start, deposit.end])
    assert value.npv == pytest.approx(1e6 * (end * (1 + 0.03 * years) - start), abs=1e-6)
    assert value.fair_rate == pytest.approx((start / end - 1) / years, abs=1e-13)
    borrowed = oi.Deposit.from_tenor(
        "3M", index="ESTR", start=deposit.start, fixed_rate=0.03, notional=1e6,
        receive_fixed=False,
    )
    assert borrowed.price(market).npv == -value.npv

    fra = oi.Fra("EURIBOR-6M", trade_date=today, months=3, fixed_rate=0.02, notional=1e6,
                 discount_curve="ESTR")
    assert fra.start == date(2026, 6, 18)
    value = fra.price(market)
    forward = market.rate("EURIBOR-6M", date(2026, 6, 16))
    assert value.fair_rate == pytest.approx(forward, abs=1e-13)
    years = (fra.end - fra.start).days / 360
    paid = 1e6 * (forward - 0.02) * years / (1 + forward * years)
    assert value.settlement_amount == pytest.approx(paid, abs=1e-6)
    assert value.npv == pytest.approx(paid * market.discount("ESTR", fra.start), abs=1e-6)
    received = oi.Fra("EURIBOR-6M", start=fra.start, fixed_rate=0.02, notional=1e6,
                      receive_fixed=True, discount_curve="ESTR")
    assert received.price(market).npv == -value.npv


def test_futures():
    today = date(2026, 3, 16)
    market = oi.Market(today).with_ois_curve("SOFR", {"1Y": 0.036, "2Y": 0.034})
    # Ten contracts sold, of 1,000,000 each.
    future = oi.RateFuture("SOFR", "2026-06", notional=-10e6, traded_price=96.0, convexity=1e-4)
    assert (future.start, future.end) == (date(2026, 6, 17), date(2026, 9, 16))
    value = future.price(market)
    assert value.price == pytest.approx(100 * (1 - value.forward_rate - 1e-4), abs=1e-10)
    assert value.npv == pytest.approx(-10 * 2500 * (value.price - 96.0), abs=1e-6)
    slopes = future.quote_sensitivities(market, "SOFR")
    up, down = (future.price(market.with_quote("SOFR", "1Y", 0.036 + h)).npv
                for h in (1e-6, -1e-6))
    assert slopes["1Y"] == pytest.approx((up - down) / 2e-6, rel=1e-6)
    assert repr(future) == "RateFuture(SOFR 2026-06, traded_price=96, notional=-10000000)"


def test_instrument_errors():
    schedule = oi.Schedule(date(2025, 1, 15), date(2030, 1, 15), "6M")
    market = oi.Market(date(2026, 3, 16))
    bond = oi.Bond.fixed_rate(0.03, schedule)
    calls = [
        (oi.InvalidInputError, lambda: bond.price(market)),  # no discount curve
        (oi.MissingDataError,
         lambda: oi.Bond.fixed_rate(0.03, schedule, discount_curve="ESTR").price(market)),
        (oi.InvalidInputError, lambda: oi.Bond.fixed_rate([], schedule)),
        (oi.InvalidInputError, lambda: oi.Bond.fixed_rate(0.03, schedule, compounding="daily")),
        (oi.InvalidInputError, lambda: oi.Bond.fixed_rate(0.03, schedule, frequency=0)),
        (oi.OutOfRangeError, lambda: bond.clean_price_at(0.03, date(2031, 1, 15))),
        (oi.InvalidInputError, lambda: oi.Deposit.from_tenor("3M", index="ESTR")),
        (oi.InvalidInputError, lambda: oi.Fra("EURIBOR-6M", months=3)),
        (oi.InvalidInputError, lambda: oi.RateFuture("SOFR", "June 2026")),
        (oi.InvalidInputError, lambda: oi.Schedule.from_dates(schedule.dates, regular=[True])),
        (oi.InvalidInputError,
         lambda: oi.FloatingRateBond("EURIBOR-6M", schedule, lookback=5)),
    ]
    for number, (error, call) in enumerate(calls):
        with pytest.raises(error):
            call()
            pytest.fail(f"case {number} did not fail")


def test_date_arrays(market):
    days = [date(2010, 2, 5), date(2015, 6, 30)]
    expected = [market.discount("ESTR", d) for d in days]
    for form in (days, np.array(days, "datetime64[D]"), np.array(days, "datetime64[ns]")):
        assert market.discounts("ESTR", form).tolist() == expected
    with pytest.raises(oi.OxiItoError):
        market.discounts("ESTR", np.array(["NaT"], "datetime64[D]"))


@pytest.mark.parametrize(
    ("error", "builtin", "call"),
    [
        (oi.MissingDataError, LookupError, lambda m, s: s.price(oi.Market(TODAY))),
        (oi.MissingDataError, LookupError, lambda m, s: m.with_quote("ESTR", "7Y", 0.01)),
        (oi.OutOfRangeError, ValueError, lambda m, s: m.discount("ESTR", date(2090, 1, 1))),
        (oi.InvalidInputError, ValueError, lambda m, s: m.with_quote("ESTR", "1Y", float("nan"))),
        (oi.InvalidInputError, ValueError, lambda m, s: oi.Market(date(1800, 1, 1))),
        (oi.InvalidInputError, ValueError, lambda m, s: oi.OvernightSwap.from_tenor("1Y")),
        (oi.InvalidInputError, ValueError,
         lambda m, s: m.with_flat_curve("X", 0.01, day_count="ACT/ACT ISMA")),
        (oi.InvalidInputError, ValueError, lambda m, s: oi.Schedule(TODAY, TODAY, "1Y")),
        (oi.UnsupportedError, NotImplementedError, lambda m, s: m.with_ois_curve("LIBOR", QUOTES)),
        (oi.UnsupportedError, NotImplementedError, lambda m, s: oi.Index("EURIBOR-2M")),
        (oi.InvalidInputError, ValueError,
         lambda m, s: m.with_ois_curve("ESTR", QUOTES, averaging="geometric")),
        (oi.InvalidInputError, ValueError,
         lambda m, s: oi.OvernightSwap.from_tenor("1Y", trade_date=TODAY, lookback=-1)),
        (oi.InvalidInputError, ValueError,
         lambda m, s: m.with_ois_curve("ESTR", QUOTES, interpolation="cubic")),
        (oi.InvalidInputError, ValueError,
         lambda m, s: m.with_term_curve("EURIBOR-6M", {"FRA-1X4": 0.02})),
        (oi.InvalidInputError, ValueError,
         lambda m, s: oi.TermSwap.from_tenor("1Y", index="EURIBOR-6M")),
        (oi.UnsupportedError, NotImplementedError,
         lambda m, s: m.with_term_curve("SOFR", QUOTES)),
        (oi.ConvergenceError, ArithmeticError,
         lambda m, s: s.price(m.with_quote("ESTR", "1Y", 1e6))),
    ],
)
def test_errors(market, swap, error, builtin, call):
    with pytest.raises(error) as caught:
        call(market, swap)
    assert isinstance(caught.value, (oi.OxiItoError, builtin))
    assert issubclass(error, builtin)


def test_wrong_types(market):
    with pytest.raises(TypeError):
        oi.Market("2009-02-05")
    with pytest.raises(TypeError):
        market.with_quote("ESTR", "1Y", "high")


def test_everything_is_documented():
    public = [getattr(oi, n) for n in oi.__all__ if n != "__version__"]
    for item in public:
        assert item.__doc__, item
        for name in dir(item) if item.__module__ == "oxi_ito" else ():
            if not name.startswith("_"):
                assert getattr(item, name).__doc__, f"{item.__name__}.{name}"


@pytest.mark.parametrize("page", ["crates/oxi-ito-py/README.md", "docs/python/tutorial.md"])
def test_documented_examples_run(page):
    code = "\n".join(re.findall(r"```python\n(.*?)```", (ROOT / page).read_text(), re.S))
    assert code
    subprocess.run([sys.executable, "-c", code], check=True, capture_output=True, text=True)


def options_market():
    return (
        oi.Market(date(2026, 3, 16))
        .with_ois_curve("SOFR", {"1Y": 0.0359, "5Y": 0.0358})
        .with_ois_curve("ESTR", {"1Y": 0.0201, "5Y": 0.0229})
        .with_underlying("ACME", 100.0, discount_curve="SOFR", dividend_yield=0.01, volatility=0.25)
        .with_underlying("EURUSD", 1.17, discount_curve="SOFR", dividend_curve="ESTR")
        .with_volatility("EURUSD", {date(2026, 9, 18): 0.075, date(2028, 3, 17): 0.08})
    )


def test_european_options_match_quantlib():
    data = fixture("european_options")
    today = date.fromisoformat(data["as_of"])
    base = oi.Market(today)
    for case in data["cases"]:
        if case["rate"] is None:
            continue
        market = base.with_flat_curve("USD", case["rate"], day_count="ACT/360").with_underlying(
            "X", case["spot"], discount_curve="USD", dividend_yield=case["dividend_yield"],
            volatility=case["volatility"])
        for kind in ("call", "put"):
            option = oi.EuropeanOption(
                "X", kind, strike=case["strike"], expiry=date.fromisoformat(case["expiry"]))
            value = option.price(market)
            for name, expected in case[kind].items():
                assert getattr(value, name) == pytest.approx(expected, abs=1e-9, rel=1e-11), name


def test_american_options_match_quantlib():
    data = fixture("american_options")
    base = oi.Market(date.fromisoformat(data["as_of"]))
    for case in data["cases"][::3]:
        market = base.with_flat_curve("USD", case["rate"]).with_underlying(
            "X", data["spot"], discount_curve="USD", dividend_yield=case["dividend_yield"],
            volatility=case["volatility"])
        for kind in ("call", "put"):
            option = oi.AmericanOption(
                "X", kind, strike=case["strike"], expiry=date.fromisoformat(case["expiry"]))
            assert option.price(market).npv == pytest.approx(case[kind], abs=1e-4)
            assert option.price(market, precise=True).npv == pytest.approx(case[kind], abs=1e-6)


def test_digital_and_barrier_options_match_quantlib():
    data = fixture("digital_and_barrier_options")
    markets = [
        oi.Market(date.fromisoformat(data["as_of"])).with_flat_curve("USD", m["rate"])
        .with_underlying("X", data["spot"], discount_curve="USD",
                         dividend_yield=m["dividend_yield"], volatility=m["volatility"])
        for m in data["markets"]]

    def check(option, case, name):
        npv = option.price(markets[case["market"]]).npv
        if case[name] is not None:
            assert npv == pytest.approx(case[name], abs=1e-8), (option, case)

    for case in data["digitals"]:
        check(oi.DigitalOption("X", case["kind"], strike=case["strike"], payout=case["payout"],
                               expiry=date.fromisoformat(case["expiry"])), case, "npv")
    for case in data["touches"]:
        terms = {"expiry": date.fromisoformat(case["expiry"]), "payout": case["payout"],
                 "lower": case["lower"], "upper": case["upper"]}
        check(oi.TouchOption("X", "one_touch", **terms), case, "one_touch")
        check(oi.TouchOption("X", "one_touch", paid="expiry", **terms), case, "one_touch_at_expiry")
        check(oi.TouchOption("X", "no_touch", **terms), case, "no_touch")
    for case in data["barriers"]:
        check(oi.BarrierOption("X", case["kind"], case["knock"], strike=case["strike"],
                               expiry=date.fromisoformat(case["expiry"]), rebate=case["rebate"],
                               lower=case["lower"], upper=case["upper"]), case, "npv")


def test_american_digital_and_barrier_options():
    def with_smile(middle):
        return options_market().with_volatility(
            "ACME", {date(2027, 6, 18): {80: 0.32, 100: middle, 125: 0.21}})

    market = with_smile(0.25)
    expiry = date(2026, 12, 18)
    put = oi.AmericanOption("ACME", "put", strike=110, expiry=expiry, quantity=5)
    value = put.price(market)
    european = oi.EuropeanOption("ACME", "put", strike=110, expiry=expiry, quantity=5)
    assert value.npv > european.price(market).npv
    found = put.implied_volatility(market, value.npv / 5)
    assert found == pytest.approx(market.volatility("ACME", expiry, 110), abs=1e-9)
    with pytest.raises(oi.InvalidInputError, match="without any volatility"):
        put.implied_volatility(market, 9.0)

    digital = oi.DigitalOption("ACME", "call", strike=100, expiry=expiry, payout=50)
    asset = oi.DigitalOption("ACME", "call", strike=100, expiry=expiry, payout="asset")
    assert (digital.payout, asset.payout) == (50.0, "asset")
    call = oi.EuropeanOption("ACME", "call", strike=100, expiry=expiry)
    parts = asset.price(market).npv - 2 * digital.price(market).npv
    assert parts == pytest.approx(call.price(market).npv, abs=1e-12)

    knock = oi.BarrierOption("ACME", "call", "OUT", strike=100, expiry=expiry, lower=85,
                             upper=130, rebate=2, rebate_paid="expiry", watched="daily")
    assert (knock.kind, knock.knock, knock.strike, knock.lower, knock.upper) == (
        "call", "out", 100.0, 85.0, 130.0)
    assert (knock.rebate, knock.rebate_paid, knock.watched) == (2.0, "expiry", "daily")
    touch = oi.TouchOption("EURUSD", "no_touch", expiry=expiry, lower=1.1, upper=1.25,
                           payout=1e6, quantity=-1)
    assert (touch.pays_on, touch.paid, touch.watched, touch.lower, touch.upper) == (
        "no_touch", "expiry", "continuously", 1.1, 1.25)
    assert touch.payout == 1e6 and touch.price(market).npv < 0

    book = [put, digital, asset, knock]
    npvs = oi.price_many([*book, touch], market)
    assert list(npvs) == [option.price(market).npv for option in [*book, touch]]
    for option in book:
        assert option.underlying == "ACME" and option.expiry == expiry
        assert "ACME" in repr(option)
        slopes = option.volatility_sensitivities(market)
        assert list(slopes) == list(market.volatility_quotes("ACME"))
        up, down = (option.price(with_smile(0.25 + by)).npv for by in (1e-5, -1e-5))
        assert list(slopes.values())[1] == pytest.approx((up - down) / 2e-5, rel=1e-4)
        for label, slope in option.quote_sensitivities(market, "SOFR").items():
            quote = market.quotes("SOFR")[label]
            up, down = (option.price(market.with_quote("SOFR", label, quote + by)).npv
                        for by in (1e-5, -1e-5))
            assert slope == pytest.approx((up - down) / 2e-5, abs=2e-2)
    rows = np.array([list(market.quotes("SOFR").values())] * 3) + [[0.0], [1e-3], [2e-3]]
    assert np.all(np.diff(oi.scenarios(put, market, "SOFR", rows)) < 0)


@pytest.mark.parametrize("make, message", [
    (lambda t: oi.BarrierOption("X", "call", "out", strike=1, **t), "lower or an upper"),
    (lambda t: oi.BarrierOption("X", "call", "up", strike=1, lower=1, **t), "knocks"),
    (lambda t: oi.BarrierOption("X", "call", "in", strike=1, lower=2, upper=1, **t), "must be below"),
    (lambda t: oi.BarrierOption("X", "call", "in", strike=1, lower=1, rebate_paid="now", **t),
     "rebate_paid"),
    (lambda t: oi.TouchOption("X", "no_touch", lower=1, paid="touch", **t), "at expiry"),
    (lambda t: oi.TouchOption("X", "touch", lower=1, **t), "one_touch"),
    (lambda t: oi.TouchOption("X", "one_touch", lower=1, watched="hourly", **t), "watched"),
    (lambda t: oi.DigitalOption("X", "put", strike=1, payout="gold", **t), "payout"),
    (lambda t: oi.AmericanOption("X", "put", strike=0, **t), "strike"),
])
def test_bad_option_terms(make, message):
    with pytest.raises(oi.InvalidInputError, match=message):
        make({"expiry": date(2027, 1, 4)})


def test_american_options_with_two_boundaries():
    market = oi.Market(date(2026, 3, 16)).with_flat_curve("CHF", -0.01).with_underlying(
        "X", 100, discount_curve="CHF", dividend_yield=-0.03, volatility=0.2)
    option = oi.AmericanOption("X", "put", strike=100, expiry=date(2027, 3, 16))
    european = oi.EuropeanOption("X", "put", strike=100, expiry=date(2027, 3, 16))
    assert option.price(market).npv > european.price(market).npv + 0.01
    with pytest.raises(oi.UnsupportedError, match="both rates are negative"):
        option.price(market, precise=True)


def test_finite_differences():
    market = options_market().with_volatility(
        "ACME", {date(2027, 6, 18): {80: 0.32, 100: 0.25, 125: 0.21}}, strikes="cubic")
    grid = oi.FiniteDifferences(prices=300, steps=250)
    local = oi.FiniteDifferences(local_volatility=True)
    assert (grid.prices, grid.steps, grid.local_volatility) == (300, 250, False)
    assert "local_volatility=True" in repr(local)
    terms = {"expiry": date(2026, 12, 18)}
    makers = [
        lambda **x: oi.EuropeanOption("ACME", "call", strike=105, **terms, **x),
        lambda **x: oi.AmericanOption("ACME", "put", strike=105, **terms, **x),
        lambda **x: oi.BarrierOption("ACME", "call", "out", strike=100, lower=85, **terms, **x),
        lambda **x: oi.TouchOption("ACME", "one_touch", lower=85, **terms, **x),
    ]
    for make in makers:
        exact, ours = make().price(market), make(finite_differences=grid).price(market)
        assert ours.npv == pytest.approx(exact.npv, abs=2e-3)
        assert ours.delta == pytest.approx(exact.delta, abs=1e-3)
        assert make(finite_differences=local).volatility_sensitivities(market)
    european = makers[0]
    assert european(finite_differences=local).price(market).npv == pytest.approx(
        european().price(market).npv, abs=2e-3)
    # A barrier depends on the smile between it and the strike.
    barrier = makers[2]
    gap = barrier(finite_differences=local).price(market).npv - barrier().price(market).npv
    assert abs(gap) > 0.02
    with pytest.raises(oi.InvalidInputError, match="precise"):
        makers[1](finite_differences=grid).price(market, precise=True)
    with pytest.raises(oi.InvalidInputError):
        oi.FiniteDifferences(prices=2)


def test_finite_differences_match_quantlib():
    data = fixture("finite_differences")
    as_of = date.fromisoformat(data["as_of"])

    def by_date(pairs):
        return {date.fromisoformat(d): x for d, x in pairs}

    dates = [date.fromisoformat(d) for d in data["exercise_dates"]]
    grid = oi.FiniteDifferences(prices=400, steps=400)
    for case in data["cases"]:
        terms = data["markets"][case["market"]]
        if terms["rate"] is None:
            continue
        market = oi.Market(as_of).with_flat_curve("r", terms["rate"]).with_underlying(
            "X", data["spot"], discount_curve="r", dividend_yield=terms["dividend_yield"],
            cash_dividends=by_date(terms["dividends"]), volatility=terms["volatility"])
        expiry = date.fromisoformat(case["expiry"])
        same = {"strike": case["strike"], "finite_differences": grid}
        european = oi.EuropeanOption("X", case["kind"], expiry=expiry, **same)
        american = oi.AmericanOption("X", case["kind"], expiry=expiry, **same)
        assert european.price(market).npv == pytest.approx(case["european"], abs=1e-3)
        assert american.price(market).npv == pytest.approx(case["american"], abs=3e-3)
        until = [d for d in dates if d < expiry] + [expiry]
        bermudan = oi.BermudanOption("X", case["kind"], exercise_dates=until, **same)
        assert bermudan.price(market).npv == pytest.approx(case["bermudan"], abs=2e-3)


def test_cash_dividends_and_bermudan_options():
    ex = date(2026, 8, 13)
    plain = options_market()

    def paying(amount):
        return plain.with_underlying("ACME", 100, discount_curve="SOFR", volatility=0.25,
                                     cash_dividends={ex: amount})

    market, expiry = paying(4.0), date(2026, 12, 18)
    drop = paying(0.0).forward("ACME", expiry) - market.forward("ACME", expiry)
    assert drop == pytest.approx(
        4 * market.discount("SOFR", ex) / market.discount("SOFR", expiry), abs=1e-12)
    terms = {"strike": 90, "finite_differences": oi.FiniteDifferences()}
    european = oi.EuropeanOption("ACME", "call", expiry=expiry, **terms).price(market).npv
    american = oi.AmericanOption("ACME", "call", expiry=expiry, strike=90).price(market).npv
    day_before = oi.BermudanOption(
        "ACME", "call", exercise_dates=[expiry, ex - timedelta(days=1)], quantity=2, **terms)
    assert european + 0.3 < american
    # Just before a dividend is the best time to exercise a call. A whole day before it
    # costs about a day's interest on the strike.
    assert 0 < american - day_before.price(market).npv / 2 < 0.015
    assert day_before.exercise_dates == [ex - timedelta(days=1), expiry]
    assert (day_before.kind, day_before.strike, day_before.expiry) == ("call", 90.0, expiry)
    assert "2 exercise dates" in repr(day_before)
    assert day_before.implied_volatility(market, day_before.price(market).npv / 2) == (
        pytest.approx(0.25, abs=1e-8))
    with pytest.raises(oi.UnsupportedError):
        oi.AmericanOption("ACME", "call", expiry=expiry, strike=90).price(market, precise=True)
    with pytest.raises(oi.InvalidInputError):
        paying(-1.0)
    with pytest.raises(oi.InvalidInputError, match="at least one"):
        oi.BermudanOption("ACME", "call", strike=90, exercise_dates=[])


def test_local_volatility_with_cash_dividends():
    dates = [date(2026, 6, 19), date(2027, 6, 18)]
    smiles = {d: {80: 0.32, 100: 0.25, 125: 0.21} for d in dates}
    market = options_market().with_underlying(
        "ACME", 100, discount_curve="SOFR",
        cash_dividends={date(2026, 5, 14): 2, date(2026, 11, 12): 2, date(2027, 5, 13): 2},
    ).with_volatility("ACME", smiles, strikes="cubic")
    grid = oi.FiniteDifferences(local_volatility=True)
    for expiry in dates:
        years = oi.year_fraction(market.as_of, expiry, "ACT/365F")
        for strike, volatility in smiles[expiry].items():
            quoted = oi.black_price("put", market.forward("ACME", expiry), strike, volatility,
                                    years, market.discount("SOFR", expiry))
            for engine in (None, grid):
                put = oi.EuropeanOption("ACME", "put", strike=strike, expiry=expiry,
                                        finite_differences=engine)
                assert put.price(market).npv == pytest.approx(quoted, abs=2e-3)
    payoff = oi.PayoffOption("ACME", lambda s: np.maximum(100 - s, 0), expiry=dates[1], bends=[100])
    put = oi.EuropeanOption("ACME", "put", strike=100, expiry=dates[1])
    assert payoff.price(market).npv == pytest.approx(put.price(market).npv, abs=3e-3)


def test_payoffs_written_in_python():
    market, expiry = options_market(), date(2026, 12, 18)
    calls = []

    def put(prices):
        calls.append(prices.shape)
        return np.maximum(105 - prices, 0)

    grid = oi.FiniteDifferences()
    terms = {"expiry": expiry, "finite_differences": grid}
    twins = [
        ("european", oi.EuropeanOption("ACME", "put", strike=105, **terms)),
        ("american", oi.AmericanOption("ACME", "put", strike=105, **terms)),
        ([date(2026, 6, 19), date(2026, 9, 18)], oi.BermudanOption(
            "ACME", "put", strike=105, finite_differences=grid,
            exercise_dates=[date(2026, 6, 19), date(2026, 9, 18), expiry])),
    ]
    for exercise, twin in twins:
        own = oi.PayoffOption("ACME", put, exercise=exercise, bends=[105], **terms)
        calls.clear()
        value, other = own.price(market), twin.price(market)
        assert 0 < len(calls) <= 8
        assert value.npv == pytest.approx(other.npv, rel=1e-13)
        assert value.delta == pytest.approx(other.delta, rel=1e-11)
        assert value.vega == pytest.approx(other.vega, rel=1e-6)
        assert own.bends == [105.0] and "ACME" in repr(own)
        assert oi.price_many([own, twin], market)[0] == own.price(market).npv
        assert own.quote_sensitivities(market, "SOFR").keys() == market.quotes("SOFR").keys()

    # Also with a dividend, which moves the bend, and for a payoff that jumps.
    paying = market.with_underlying(
        "ACME", 100.0, discount_curve="SOFR", volatility=0.25,
        cash_dividends={date(2026, 8, 13): 2.0, expiry: 1.5},
    )
    own = oi.PayoffOption("ACME", put, exercise="american", bends=[105], **terms)
    twin = oi.AmericanOption("ACME", "put", strike=105, **terms)
    assert own.price(paying).npv == pytest.approx(twin.price(paying).npv, rel=1e-13)
    cash = oi.PayoffOption("ACME", lambda s: np.where(s > 103, 10.0, 0.0), bends=[103], **terms)
    digital = oi.DigitalOption("ACME", "call", strike=103, payout=10, **terms)
    assert cash.price(market).npv == pytest.approx(digital.price(market).npv, rel=1e-13)

    def option(payoff, **more):
        return oi.PayoffOption("ACME", payoff, expiry=expiry, **more)

    with pytest.raises(oi.InvalidInputError, match="ZeroDivisionError"):
        option(lambda prices: 1 / 0).price(market)
    with pytest.raises(oi.InvalidInputError, match="shape"):
        option(lambda prices: 1.0).price(market)
    with pytest.raises(oi.InvalidInputError, match="finite"):
        option(lambda prices: prices * np.nan).price(market)
    with pytest.raises(oi.InvalidInputError, match="exercise"):
        option(put, exercise="asian")
    with pytest.raises(oi.InvalidInputError, match="after the expiry"):
        option(put, exercise=[date(2027, 1, 4)])
    with pytest.raises(oi.InvalidInputError, match="function"):
        option(3.0)


def test_options():
    market = options_market()
    assert market.underlying_names == ["ACME", "EURUSD"]
    assert "ACME" in repr(market)
    assert market.spot("ACME") == 100.0
    expiry = date(2027, 6, 18)
    assert 0.075 < market.volatility("EURUSD", expiry) < 0.08
    growth = market.discount("ESTR", expiry) / market.discount("SOFR", expiry)
    assert market.forward("EURUSD", expiry) == pytest.approx(1.17 * growth, rel=1e-15)

    call = oi.EuropeanOption("EURUSD", "call", strike=1.2, expiry=expiry, quantity=1e6)
    assert (call.underlying, call.kind, call.strike, call.expiry, call.quantity) == (
        "EURUSD", "call", 1.2, expiry, 1e6)
    value = call.price(market)
    found = call.implied_volatility(market, value.npv / 1e6)
    assert found == pytest.approx(market.volatility("EURUSD", expiry), abs=1e-12)
    # One basis point on every quote of the dividend curve is close to dividend rho.
    total = sum(call.quote_sensitivities(market, "ESTR").values())
    assert total == pytest.approx(value.dividend_rho, rel=0.03)

    moved = market.with_spot("EURUSD", 1.1701)
    change = call.price(moved).npv - value.npv
    assert change == pytest.approx(1e-4 * value.delta, rel=1e-3)
    assert market.spot("EURUSD") == 1.17
    put = oi.EuropeanOption("ACME", "PUT", strike=90, expiry=expiry, discount_curve="ESTR")
    npvs = oi.price_many([call, put], market)
    assert list(npvs) == [value.npv, put.price(market).npv]
    assert repr(put) == "EuropeanOption(ACME put, strike=90, expiry=2027-06-18, quantity=1)"

    with pytest.raises(oi.MissingDataError, match="no volatility"):
        call.price(oi.Market(market.as_of).with_flat_curve("SOFR", 0.03).with_underlying(
            "EURUSD", 1.0, discount_curve="SOFR"))
    with pytest.raises(oi.MissingDataError, match="underlying"):
        market.with_spot("OTHER", 1.0)
    with pytest.raises(oi.InvalidInputError, match="not both"):
        market.with_underlying(
            "X", 1.0, discount_curve="SOFR", dividend_yield=0.0, dividend_curve="ESTR")
    with pytest.raises(oi.InvalidInputError, match="call"):
        oi.EuropeanOption("ACME", "straddle", strike=90, expiry=expiry)
    with pytest.raises(oi.InvalidInputError, match="intrinsic"):
        put.implied_volatility(market.with_spot("ACME", 50.0), 1.0)
    with pytest.raises(oi.InvalidInputError, match="arbitrage"):
        market.with_volatility("ACME", {date(2026, 6, 19): 0.5, date(2026, 7, 17): 0.3})
    with pytest.raises(oi.OutOfRangeError):
        market.volatility("EURUSD", date(2030, 1, 1))
    further = market.with_volatility(
        "EURUSD", {expiry: 0.08}, day_count="ACT/ACT ISDA", extrapolate=True)
    assert further.volatility("EURUSD", date(2030, 1, 1)) == 0.08


def fx_market(butterfly="broker"):
    return (
        oi.Market(date(2026, 3, 16))
        .with_ois_curve("SOFR", {"1Y": 0.0359, "5Y": 0.0358})
        .with_ois_curve("ESTR", {"1Y": 0.0201, "5Y": 0.0229})
        .with_fx("EURUSD", 1.17, base_curve="ESTR", quote_curve="SOFR")
        .with_fx_smile("EURUSD", {
            "1M": {"ATM": 0.0725, "25RR": -0.0045, "25BF": 0.0017, "10RR": -0.0082, "10BF": 0.0055},
            "1Y": {"10RR": -0.0130, "10BF": 0.0082, "25RR": -0.0070, "25BF": 0.0023, "ATM": 0.0765},
            date(2028, 3, 16): {
                "atm": 0.0785, "25rr": -0.0072, "25bf": 0.0024, "10rr": -0.0135, "10bf": 0.0088},
        }, butterfly=butterfly)
    )


def test_currency_pairs():
    pair = oi.FxPair("EURUSD")
    assert (pair.base, pair.quote, pair.premium_currency) == ("EUR", "USD", "USD")
    assert (str(pair), repr(pair)) == ("EURUSD", "FxPair('EURUSD')".replace("'", '"'))
    today = date(2026, 3, 16)
    assert pair.spot_date(today) == date(2026, 3, 18)
    expiry = pair.expiry_date(today, "1M")
    assert expiry == date(2026, 4, 16)
    assert pair.delta_convention(today, expiry) == "spot"
    later = date(2028, 3, 16)
    assert oi.FxPair("USDJPY").delta_convention(today, later) == "forward_premium_adjusted"
    with pytest.raises(oi.InvalidInputError, match="quotes EURUSD"):
        oi.FxPair("USDEUR")


def test_currency_smiles():
    market = fx_market()
    quotes = market.volatility_quotes("EURUSD")
    assert list(quotes)[:3] == ["2026-04-16 ATM", "2026-04-16 25RR", "2026-04-16 25BF"]
    assert len(quotes) == 15
    assert market.volatility_arbitrage("EURUSD") == []
    expiry = date(2027, 3, 16)
    strikes = [market.strike_for_delta("EURUSD", k, 0.25, expiry) for k in ("call", "put")]
    call, put = (market.volatility("EURUSD", expiry, k) for k in strikes)
    assert call - put == pytest.approx(-0.0070, abs=1e-12)
    # The average of a smile matches brokers' butterflies only roughly.
    assert (call + put) / 2 - 0.0765 == pytest.approx(0.0023, abs=2e-4)
    assert (call + put) / 2 - 0.0765 != pytest.approx(0.0023, abs=1e-7)
    simple = fx_market("smile")
    strikes = [simple.strike_for_delta("EURUSD", k, 0.25, expiry) for k in ("call", "put")]
    call, put = (simple.volatility("EURUSD", expiry, k) for k in strikes)
    assert (call + put) / 2 - 0.0765 == pytest.approx(0.0023, abs=1e-12)

    option = oi.EuropeanOption("EURUSD", "put", strike=1.12, expiry=date(2026, 12, 18))
    value = option.price(market).npv
    slopes = option.volatility_sensitivities(market)
    assert list(slopes) == list(quotes)
    label = "2027-03-16 25RR"
    moved = option.price(market.with_volatility_quote("EURUSD", label, -0.0069)).npv - value
    assert moved == pytest.approx(slopes[label] * 1e-4, rel=1e-2)
    moved = market.with_volatility_quotes("EURUSD", [v + 1e-4 for v in quotes.values()])
    assert option.price(moved).npv > value
    assert option.quoted_delta(market) == pytest.approx(option.quoted_delta(market, "spot"))
    assert -0.5 < option.quoted_delta(market) < 0

    # Forwards start on the spot date.
    assert market.forward("EURUSD", oi.FxPair("EURUSD").spot_date(market.as_of)) == 1.17


@pytest.mark.parametrize(("smile", "options", "message"), [
    ({"ATM": 0.1, "25RR": 0.0}, {}, "both"),
    ({"25RR": 0.0, "25BF": 0.0}, {}, "ATM"),
    ({"ATM": 0.1, "RR25": 0.0}, {}, "named like"),
    ({"ATM": 0.1, "25RR": 0.0, "25BF": 0.0}, {"butterfly": "market"}, "butterfly"),
    ({"ATM": 0.1, "25RR": 0.0, "25BF": 0.0}, {"at_the_money": "spot"}, "at_the_money"),
    ({"ATM": 0.1, "25RR": 0.0, "25BF": 0.0}, {"delta_convention": "paid"}, "convention"),
])
def test_bad_smiles(smile, options, message):
    with pytest.raises(oi.InvalidInputError, match=message):
        fx_market().with_fx_smile("EURUSD", {"1M": smile}, **options)


def test_volatility_by_strike():
    market = options_market()
    near, far = date(2026, 6, 19), date(2026, 12, 18)
    smiles = {near: {90: 0.29, 100: 0.25, 110: 0.23}, far: {80: 0.31, 100: 0.26, 120: 0.23}}
    linear = market.with_volatility("ACME", smiles)
    cubic = market.with_volatility("ACME", smiles, strikes="cubic")
    assert list(linear.volatility_quotes("ACME"))[0] == "2026-06-19 90"
    for surface in (linear, cubic):
        assert surface.volatility("ACME", far, 80) == 0.31
        assert 0.32 < surface.volatility("ACME", far, 60) < 0.35
        assert surface.volatility_arbitrage("ACME") == []
    assert linear.volatility("ACME", far, 90) != cubic.volatility("ACME", far, 90)
    bad = linear.with_volatility_quote("ACME", "2026-06-19 100", 0.45)
    found = bad.volatility_arbitrage("ACME")
    assert (found[0].kind, found[0].expiry, found[0].strike) == ("butterfly", near, 100)
    assert repr(found[0]) == "Arbitrage(butterfly, 2026-06-19, strike=100)"

    # Local volatility refuses such quotes, and the smallest repair moves the wrong one most.
    call = oi.EuropeanOption("ACME", "call", strike=100, expiry=far,
                             finite_differences=oi.FiniteDifferences(local_volatility=True))
    with pytest.raises(oi.InvalidInputError, match="2026-06-19 at a strike of 100"):
        call.price(bad)
    repaired = bad.with_arbitrage_removed("ACME")
    assert repaired.volatility_arbitrage("ACME") == [] and call.price(repaired).npv > 0
    before, after = (x.volatility_quotes("ACME") for x in (bad, repaired))
    changes = {label: abs(after[label] - before[label]) for label in before}
    assert max(changes, key=changes.get) == "2026-06-19 100"
    assert linear.with_arbitrage_removed("ACME").volatility_quotes("ACME") == (
        linear.volatility_quotes("ACME"))
    with pytest.raises(oi.InvalidInputError, match="strikes"):
        market.with_volatility("ACME", smiles, strikes="quintic")
    with pytest.raises(oi.InvalidInputError, match="cubic"):
        market.with_volatility("ACME", 0.2, strikes="cubic")
    with pytest.raises(oi.MissingDataError, match="105"):
        linear.with_volatility_quote("ACME", "2026-06-19 105", 0.2)
    with pytest.raises(oi.InvalidInputError, match="not a currency pair"):
        linear.strike_for_delta("ACME", "call", 0.25, far)
    assert linear.strike_for_delta("ACME", "call", 0.25, far, convention="spot") > 100


def test_volatility_from_a_function():
    market = options_market().with_volatility(
        "ACME", lambda years, strike: 0.2 + 0.01 * years - 0.1 * np.log(strike / 100))
    expiry = date(2027, 3, 16)
    expected = 0.21 - 0.1 * np.log(1.2)
    assert market.volatility("ACME", expiry, 120.0) == pytest.approx(expected, rel=1e-15)
    calls = [oi.EuropeanOption("ACME", "call", strike=k, expiry=expiry) for k in range(80, 121)]
    npvs = oi.price_many(calls, market)
    assert list(npvs) == [c.price(market).npv for c in calls]
    assert market.volatility_quotes("ACME") == {}
    with pytest.raises(oi.UnsupportedError):
        calls[0].volatility_sensitivities(market)

    def broken(years, strike):
        raise RuntimeError("no data for this strike")

    with pytest.raises(oi.InvalidInputError, match="no data for this strike"):
        calls[0].price(market.with_volatility("ACME", broken))
    with pytest.raises(oi.InvalidInputError, match="a function"):
        market.with_volatility("ACME", "high")


def test_black_on_arrays():
    strikes = np.linspace(60.0, 160.0, 11)
    years = np.array([[0.1], [1.0], [5.0]])
    prices = oi.black_price("call", 100.0, strikes, 0.2, years, 0.97)
    assert prices.shape == (3, 11)
    # Arrays and single values run the same code.
    for i, t in enumerate(years[:, 0]):
        for j, k in enumerate(strikes):
            single = oi.black_price("call", 100.0, k, 0.2, t, 0.97)
            assert isinstance(single, float)
            assert prices[i, j] == single
    kinds = np.where(strikes < 100.0, "put", "call")
    prices = oi.black_price(kinds, 100.0, strikes, 0.2, years)
    found = oi.black_volatility(kinds, prices, 100.0, strikes, years)
    assert found == pytest.approx(np.full((3, 11), 0.2), abs=1e-13)
    assert oi.black_price(["call", "put"], 100, 100, 0.2, 1).shape == (2,)
    # Arrays that are not contiguous, and empty ones.
    assert (oi.black_price("call", 100, strikes[::-2], 0.2, 1.0)
            == oi.black_price("call", 100, strikes, 0.2, 1.0)[::-2]).all()
    assert oi.black_price("call", 100.0, [], 0.2, 1.0).shape == (0,)

    odd = oi.black_volatility("call", [9.0, 10.0, 100.0, np.nan, 12.0], 100.0, 90.0, 1.0)
    assert np.isnan(odd[[0, 2, 3]]).all()
    assert odd[1] == 0.0 and odd[4] > 0.1
    with pytest.raises(oi.InvalidInputError, match="forward"):
        oi.black_price("call", [100.0, -1.0], 100.0, 0.2, 1.0)
    with pytest.raises(oi.InvalidInputError, match="call"):
        oi.black_price(["call", "other"], 100.0, 100.0, 0.2, 1.0)
    with pytest.raises(ValueError, match="broadcast"):
        oi.black_price("call", [1.0, 2.0], [1.0, 2.0, 3.0], 0.2, 1.0)


def test_asian_options():
    market = options_market()
    expiry = date(2026, 12, 18)
    dates = oi.Calendar("NYSE").business_days(date(2026, 11, 2), expiry)
    terms = {"strike": 100, "expiry": expiry, "dates": dates}
    asian = oi.AsianOption("ACME", "call", **terms)
    value = asian.price(market)
    ordinary = oi.EuropeanOption("ACME", "call", strike=100, expiry=expiry).price(market)
    assert 0.8 * ordinary.npv < value.npv < ordinary.npv
    quick = oi.AsianOption("ACME", "call", method="turnbull-wakeman", **terms).price(market)
    assert quick.npv == pytest.approx(value.npv, abs=0.01)
    geometric = oi.AsianOption("ACME", "call", average="geometric", **terms)
    assert geometric.price(market).npv < value.npv
    assert (asian.kind, asian.strike, asian.dates, asian.average) == (
        "call", 100, dates, "arithmetic")
    assert repr(asian) == ("AsianOption(ACME call, strike=100, expiry=2026-12-18, "
                           "arithmetic average of 34 dates, quantity=1)")
    assert sum(asian.volatility_sensitivities(market).values()) == pytest.approx(value.vega)
    assert set(asian.quote_sensitivities(market, "SOFR")) == {"1Y", "5Y"}
    assert oi.price_many([asian], market)[0] == value.npv

    later = oi.AsianOption("ACME", "call", strike=100, expiry=date(2026, 4, 17),
                           dates=[date(2026, 3, 6), date(2026, 4, 17)])
    with pytest.raises(oi.MissingDataError, match="ACME.*2026-03-06"):
        later.price(market)
    grid = oi.AsianOption("ACME", "call", finite_differences=oi.FiniteDifferences(), **terms)
    assert grid.price(market).npv == pytest.approx(value.npv, abs=2e-3)
    known = market.with_past_prices("ACME", {date(2026, 3, 6): 140.0})
    assert later.price(known).npv > 15
    with pytest.raises(oi.InvalidInputError, match="after the market date"):
        market.with_past_prices("ACME", {date(2026, 3, 17): 100.0})
    for bad in ({"average": "harmonic"}, {"method": "levy"}, {"dates": []}):
        with pytest.raises(oi.InvalidInputError):
            oi.AsianOption("ACME", "call", **(terms | bad))


def test_lookback_options():
    market, expiry = options_market(), date(2026, 12, 18)
    new = oi.LookbackOption("ACME", "call", expiry=expiry)
    old = oi.LookbackOption("ACME", "call", expiry=expiry, extreme=90)
    daily = oi.LookbackOption("ACME", "call", expiry=expiry, watched="daily")
    assert daily.price(market).npv < new.price(market).npv < old.price(market).npv
    fixed = oi.LookbackOption("ACME", "put", strike=95, expiry=expiry, quantity=2)
    put = oi.EuropeanOption("ACME", "put", strike=95, expiry=expiry, quantity=2)
    assert fixed.price(market).npv > put.price(market).npv
    assert (new.strike, old.extreme, daily.watched, fixed.kind) == (None, 90, "daily", "put")
    assert repr(old) == ("LookbackOption(ACME call, strike=None, extreme=90, "
                         "expiry=2026-12-18, quantity=1)")
    grid = oi.LookbackOption("ACME", "call", expiry=expiry,
                             finite_differences=oi.FiniteDifferences())
    assert grid.price(market).npv == pytest.approx(new.price(market).npv, abs=1e-3)
    with pytest.raises(oi.InvalidInputError, match="watched"):
        oi.LookbackOption("ACME", "call", expiry=expiry, watched="weekly")


def test_variance_swaps():
    market, expiry = options_market(), date(2026, 6, 18)
    dates = oi.Calendar("NYSE").business_days(date(2026, 3, 2), expiry)
    swap = oi.VarianceSwap("ACME", strike=0.22, dates=dates, vega_notional=10_000)
    assert swap.quantity == pytest.approx(10_000 * 50 / 0.22)
    with pytest.raises(oi.MissingDataError):
        swap.price(market)
    past = {d: 100 * 1.01 ** (i % 2) for i, d in enumerate(dates) if d < market.as_of}
    running = market.with_past_prices("ACME", past)
    assert swap.realised_volatility(running) == pytest.approx(np.log(1.01) * 252 ** 0.5)
    fair = swap.fair_strike(running)
    value = swap.price(running)
    discount = running.discount("SOFR", expiry)
    assert value.npv == pytest.approx(swap.quantity * discount * (fair**2 - 0.22**2))
    level = oi.VarianceSwap("ACME", strike=fair, dates=dates)
    assert level.price(running).npv == pytest.approx(0, abs=1e-14)
    ahead = oi.VarianceSwap("ACME", strike=0.2, dates=[market.as_of, expiry])
    assert ahead.realised_volatility(market) is None
    assert repr(ahead) == (
        "VarianceSwap(ACME, strike=0.2, expiry=2026-06-18, 2 dates, quantity=1)")
    with pytest.raises(oi.InvalidInputError, match="not both"):
        oi.VarianceSwap("ACME", strike=0.2, dates=dates, quantity=1, vega_notional=1)

    def fair_with(**terms):
        swap = oi.VarianceSwap("ACME", strike=0.2, dates=[market.as_of, expiry], **terms)
        return swap.fair_strike(market)

    plain = fair_with()
    assert fair_with(jumps=(-0.2, 0.5)) > plain
    assert fair_with(cap=plain, volatility_of_variance=1.0) < plain
    assert fair_with(quoted_volatility=0.3) == pytest.approx(0.3)
    capped = oi.VarianceSwap("ACME", strike=0.2, dates=dates, cap=0.5, volatility_of_variance=1)
    assert (capped.cap, ahead.cap) == (0.5, None)
    for bad in ({"cap": 0.5}, {"dividends": "ignored"}, {"jumps": (-1, 1)}):
        with pytest.raises(oi.InvalidInputError):
            fair_with(**bad)


def test_path_dependent_options_with_cash_dividends():
    market, expiry = options_market(), date(2026, 12, 18)
    paying = market.with_underlying(
        "ACME", 100.0, discount_curve="SOFR", volatility=0.25,
        cash_dividends={date(2026, 5, 14): 1.5, date(2026, 11, 12): 1.5},
    )
    free = market.with_underlying("ACME", 100.0, discount_curve="SOFR", volatility=0.25)
    dates = [date(2026, 6, 18), date(2026, 9, 18), expiry]
    for option in (
        oi.AsianOption("ACME", "call", strike=100, expiry=expiry, dates=dates),
        oi.LookbackOption("ACME", "call", strike=100, expiry=expiry),
    ):
        assert 0 < option.price(paying).npv < option.price(free).npv
    swap = {"strike": 0.25, "dates": [market.as_of, expiry], "annual_days": 1.0}
    removed = oi.VarianceSwap("ACME", **swap).fair_strike(paying)
    included = oi.VarianceSwap("ACME", dividends="included", **swap).fair_strike(paying)
    assert included**2 - removed**2 == pytest.approx(2 * 0.015**2, rel=0.2)


def several_market():
    """Three shares, correlated."""
    today = date(2026, 3, 16)
    market = oi.Market(today).with_flat_curve("USD", 0.04)
    for name, spot, volatility in (("A", 100.0, 0.25), ("B", 95.0, 0.35), ("C", 50.0, 0.2)):
        market = market.with_underlying(name, spot, discount_curve="USD", volatility=volatility)
    return market.with_correlations({("A", "B"): 0.6, ("C", "A"): 0.5, ("B", "C"): 0.4})


def test_correlations():
    market = several_market()
    assert market.correlation("A", "C") == market.correlation("C", "A") == 0.5
    assert market.correlations == {("A", "B"): 0.6, ("A", "C"): 0.5, ("B", "C"): 0.4}
    assert list(market.correlations) == sorted(market.correlations)
    assert market.with_correlation("A", "B", 0.1).correlation("A", "B") == 0.1
    assert market.correlation("A", "B") == 0.6
    with pytest.raises(oi.InvalidInputError, match="no prices"):
        market.with_correlations({("A", "B"): 0.95, ("A", "C"): 0.95, ("B", "C"): -0.5})
    with pytest.raises(oi.InvalidInputError, match="twice"):
        market.with_correlations({("A", "B"): 0.1, ("B", "A"): 0.2})
    with pytest.raises(oi.MissingDataError, match="correlation"):
        market.correlation("A", "D")


def test_options_on_several_underlyings():
    market, expiry = several_market(), date(2027, 3, 16)
    best = oi.RainbowOption("A", "B", "call", pick="best", strike=100.0, expiry=expiry)
    worst = oi.RainbowOption("A", "B", "call", pick="worst", strike=100.0, expiry=expiry)
    single = [oi.EuropeanOption(n, "call", strike=100.0, expiry=expiry) for n in "AB"]
    both = sum(o.price(market).npv for o in single)
    assert best.price(market).npv + worst.price(market).npv == pytest.approx(both, abs=1e-12)
    assert (best.pick, worst.pick, best.kind, best.strike) == ("best", "worst", "call", 100.0)

    spread = oi.SpreadOption("A", "B", "put", strike=-2.0, expiry=expiry)
    values = [oi.SpreadOption("A", "B", "put", strike=-2.0, expiry=expiry, method=m).price(market).npv
              for m in ("choi", "bjerksund-stensland", "kirk")]
    assert values[0] == spread.price(market).npv
    assert values == pytest.approx([values[0]] * 3, abs=0.02)

    weights = {"C": 0.5, "A": 0.3, "B": 0.4}
    basket = oi.BasketOption(weights, "call", strike=90.0, expiry=expiry, quantity=10.0)
    assert (basket.underlyings, basket.weights) == (["C", "A", "B"], weights)
    value = basket.price(market)
    assert list(value.delta) == list(value.gamma) == list(value.vega) == ["C", "A", "B"]
    assert list(value.correlation) == list(value.cross_gamma) == [("C", "A"), ("C", "B"), ("A", "B")]
    for name, spot in (("A", 100.0), ("C", 50.0)):
        up, down = (basket.price(market.with_spot(name, spot + h)).npv for h in (0.01, -0.01))
        assert value.delta[name] == pytest.approx((up - down) / 0.02, abs=1e-3)
    up, down = (basket.price(market.with_correlation("A", "B", 0.6 + h)).npv for h in (1e-3, -1e-3))
    assert value.correlation["A", "B"] == pytest.approx((up - down) / 2e-3, abs=1e-2)
    slope = basket.volatility_sensitivities(market, "B")
    assert sum(slope.values()) == pytest.approx(value.vega["B"])
    assert value.theta < 0 < value.rho

    book = [best, worst, spread, basket]
    assert oi.price_many(book, market).tolist() == [o.price(market).npv for o in book]


def test_volatility_strikes_of_a_basket():
    expiry = date(2027, 3, 16)
    market = several_market().with_volatility("A", {expiry: {80.0: 0.3, 120.0: 0.2}})
    make = lambda k: oi.SpreadOption("A", "B", "call", strike=5.0, expiry=expiry,
                                  volatility_strikes={"B": 95.0, "A": k}).price(market).npv
    assert make(80.0) > make(120.0)
    with pytest.raises(oi.InvalidInputError, match="none for"):
        oi.SpreadOption("A", "B", "call", strike=5.0, expiry=expiry, volatility_strikes={"A": 80.0})
    with pytest.raises(oi.InvalidInputError, match="does not depend"):
        oi.BasketOption({"A": 1.0}, "call", strike=5.0, expiry=expiry, volatility_strikes={"X": 80.0})
    with pytest.raises(oi.InvalidInputError, match="method"):
        oi.SpreadOption("A", "B", "call", strike=5.0, expiry=expiry, method="margrabe")
    with pytest.raises(oi.InvalidInputError, match="pick"):
        oi.RainbowOption("A", "B", "call", pick="second", strike=5.0, expiry=expiry)


def test_options_on_several_underlyings_match_quantlib():
    data = fixture("several_underlyings")
    today = date.fromisoformat(data["as_of"])

    def market(rate, spots, yields, volatilities, correlations):
        result = oi.Market(today).with_flat_curve("r", rate)
        names = "ABCD"[:len(spots)]
        for name, spot, dividend, vol in zip(names, spots, yields, volatilities):
            result = result.with_underlying(
                name, spot, discount_curve="r", dividend_yield=dividend, volatility=vol)
        return result.with_correlations(correlations)

    for case in data["pairs"]:
        m = market(case["rate"], case["spots"], case["dividend_yields"], case["volatilities"],
                   {("A", "B"): case["correlation"]})
        terms = {"expiry": date.fromisoformat(case["expiry"])}
        for name, make in (
                ("best", lambda **k: oi.RainbowOption("A", "B", case["kind"], pick="best", **k)),
                ("worst", lambda **k: oi.RainbowOption("A", "B", case["kind"], pick="worst", **k)),
                ("kirk", lambda **k: oi.SpreadOption("A", "B", case["kind"], method="kirk", **k)),
                ("bjerksund_stensland", lambda **k: oi.SpreadOption(
                    "A", "B", case["kind"], method="bjerksund-stensland", **k))):
            for strike, npv in case[name]:
                found = make(strike=strike, **terms).price(m).npv
                assert found == pytest.approx(npv, abs=1e-11, rel=1e-12)
    basket = data["basket"]
    rho = basket["correlations"]
    m = market(basket["rate"], basket["spots"], basket["dividend_yields"], basket["volatilities"],
               {("ABCD"[i], "ABCD"[j]): rho[i][j] for i in range(4) for j in range(i)})
    for case in basket["cases"]:
        option = oi.BasketOption(dict(zip("ABCD", case["weights"])), case["kind"],
                              strike=case["strike"], expiry=date.fromisoformat(basket["expiry"]))
        assert option.price(m).npv == pytest.approx(case["npv"], abs=1e-4)


def test_quanto_options():
    today, expiry = date(2026, 3, 16), date(2027, 3, 16)
    market = (
        oi.Market(today)
        .with_flat_curve("USD", 0.036)
        .with_flat_curve("EUR", 0.021)
        .with_underlying("SPX", 6700.0, discount_curve="USD", dividend_yield=0.012, volatility=0.17)
        .with_fx("EURUSD", 1.17, base_curve="EUR", quote_curve="USD", volatility=0.075)
        .with_correlation("SPX", "EURUSD", 0.2)
    )
    paid = {"paid_in": "EUR", "fx": "EURUSD", "expiry": expiry, "strike": 6800.0}
    call = oi.EuropeanOption("SPX", "call", **paid)
    assert call.paid_in == ("EUR", "EURUSD", 1.0)
    assert oi.EuropeanOption("SPX", "call", strike=1.0, expiry=expiry).paid_in is None
    value, risk = call.price(market), call.quanto_risk(market)
    double = oi.EuropeanOption("SPX", "call", fx_rate=2.0, **paid)
    assert double.price(market).npv == pytest.approx(2 * value.npv)
    # The dollar tends to fall against the euro when the index rises. A fixed rate spares the
    # holder that loss.
    up, down = (call.price(market.with_correlation("SPX", "EURUSD", 0.2 + h)).npv
                for h in (1e-3, -1e-3))
    assert risk.correlation == pytest.approx((up - down) / 2e-3, rel=1e-5)
    assert risk.correlation > 0 and risk.fx_vega > 0
    american = oi.AmericanOption("SPX", "call", **paid).price(market).npv
    assert american >= value.npv * (1 - 1e-12)
    out = oi.BarrierOption("SPX", "call", "out", lower=5000.0, **paid)
    inside = oi.BarrierOption("SPX", "call", "in", lower=5000.0, **paid)
    both = out.price(market).npv + inside.price(market).npv
    assert both == pytest.approx(value.npv, rel=1e-12)
    grid = oi.EuropeanOption("SPX", "call", finite_differences=oi.FiniteDifferences(), **paid)
    assert grid.price(market).npv == pytest.approx(value.npv, rel=1e-5)
    with pytest.raises(oi.InvalidInputError, match="together"):
        oi.EuropeanOption("SPX", "call", strike=1.0, expiry=expiry, paid_in="EUR")
    with pytest.raises(oi.UnsupportedError):
        call.implied_volatility(market, 100.0)


def shares():
    """Two shares and an exchange rate."""
    today = date(2026, 3, 16)
    return (
        oi.Market(today)
        .with_ois_curve("SOFR", {"1Y": 0.036, "5Y": 0.035})
        .with_ois_curve("ESTR", {"1Y": 0.0201, "5Y": 0.0229})
        .with_underlying("ACME", 100.0, discount_curve="SOFR")
        .with_volatility("ACME", {date(2027, 6, 18): {80: 0.31, 100: 0.27, 120: 0.25}})
        .with_underlying("BOLT", 50.0, discount_curve="SOFR", volatility=0.3)
        .with_fx("EURUSD", 1.17, base_curve="ESTR", quote_curve="SOFR", volatility=0.075)
        .with_correlations({("ACME", "BOLT"): 0.5, ("ACME", "EURUSD"): 0.1})
    )


def test_scenarios_move_spots_volatilities_and_correlations():
    market = shares()
    spread = oi.SpreadOption("ACME", "BOLT", "call", strike=45, expiry=date(2026, 12, 18))
    spots = np.array([100.0, 90.0, 115.0])
    shifts, rhos = np.array([0.0, 0.04, -0.01]), [0.5, 0.8, 0.1]
    rates = np.array(list(market.quotes("SOFR").values())) + shifts[:, None] / 10
    rows = np.array(list(market.volatility_quotes("ACME").values())) * np.array([[1], [1.1], [1]])
    moves = {
        "spots": {"ACME": spots, "BOLT": [50, 45, 52]},
        "volatility_shifts": {"BOLT": shifts, "ACME": shifts},
        "volatility_quotes": {"ACME": rows},
        "correlations": {("BOLT", "ACME"): rhos},
    }
    expected = [
        spread.price(
            market.with_quotes("SOFR", rates[i])
            .with_spot("ACME", spots[i])
            .with_spot("BOLT", moves["spots"]["BOLT"][i])
            .with_volatility_quotes("ACME", rows[i])
            .with_volatility_shift("ACME", shifts[i])
            .with_volatility_shift("BOLT", shifts[i])
            .with_correlation("ACME", "BOLT", rhos[i])
        ).npv
        for i in range(3)
    ]
    assert oi.scenarios(spread, market, "SOFR", rates, **moves).tolist() == expected
    assert oi.scenarios(spread, market, {"SOFR": rates}, **moves).tolist() == expected
    still = oi.scenarios(spread, market, spots={"ACME": spots})
    assert still[0] == spread.price(market).npv
    for bad in (
        lambda: oi.scenarios(spread, market),
        lambda: oi.scenarios(spread, market, quotes=rates),
        lambda: oi.scenarios(spread, market, spots={"ACME": [1.0], "BOLT": [1.0, 2.0]}),
        lambda: oi.scenarios(spread, market, volatility_quotes={"ACME": rows[:, :2]}),
        lambda: oi.scenarios(spread, market, correlations={("ACME", "BOLT"): [1.5]}),
    ):
        with pytest.raises(oi.InvalidInputError):
            bad()
    with pytest.raises(oi.MissingDataError):
        oi.scenarios(spread, market, spots={"CORE": [1.0]})


def test_ladders():
    market, expiry = shares(), date(2026, 12, 18)
    spots, shifts = np.linspace(80, 120, 5), np.array([-0.02, 0.0, 0.03])
    items = [
        oi.EuropeanOption("ACME", "call", strike=100, expiry=expiry),
        oi.AmericanOption("ACME", "put", strike=100, expiry=expiry),
        oi.EuropeanOption("ACME", "call", strike=100, expiry=expiry, paid_in="EUR", fx="EURUSD"),
        oi.SpreadOption("ACME", "BOLT", "call", strike=45, expiry=expiry),
        oi.VarianceSwap("ACME", strike=0.27, dates=[market.as_of, expiry]),
    ]
    for item in items:
        for measure in ("npv", "delta", "gamma", "vega", "theta"):
            grid = oi.ladder(item, market, "ACME", spots, shifts, measure=measure)
            assert grid.shape == (5, 3)
            for i, spot in enumerate(spots):
                for j, shift in enumerate(shifts):
                    moved = market.with_spot("ACME", spot).with_volatility_shift("ACME", shift)
                    one = getattr(item.price(moved), measure)
                    assert grid[i, j] == (one["ACME"] if isinstance(one, dict) else one)
        line = oi.ladder(item, market, "ACME", spots)
        assert line.shape == (5,)
        assert line.tolist() == oi.ladder(item, market, "ACME", spots, [0.0])[:, 0].tolist()
    deposit = oi.Deposit.from_tenor("3M", index="ESTR", trade_date=market.as_of, fixed_rate=0.02)
    assert np.ptp(oi.ladder(deposit, market, "ACME", spots)) == 0
    with pytest.raises(oi.UnsupportedError):
        oi.ladder(deposit, market, "ACME", spots, measure="delta")
    with pytest.raises(oi.InvalidInputError, match="measure"):
        oi.ladder(items[0], market, "ACME", spots, measure="rho")

    # A function written in Python is called from several threads.
    skewed = market.with_volatility("ACME", lambda years, strike: 0.2 + 5 / strike)
    grid = oi.ladder(items[0], skewed, "ACME", spots, shifts)
    assert grid[2, 1] == items[0].price(skewed.with_spot("ACME", 100.0)).npv
    assert np.all(np.diff(grid, axis=0) > 0) and np.all(np.diff(grid, axis=1) > 0)


def simulated_market():
    """A market with a smile and cash dividends."""
    strikes = (80, 100, 120)
    smiles = {date(2026, 9, 18): (0.31, 0.27, 0.245), date(2027, 3, 19): (0.305, 0.27, 0.25)}
    market = oi.Market(date(2026, 3, 16)).with_ois_curve("SOFR", {"1Y": 0.036, "5Y": 0.0355})
    return market.with_underlying(
        "ACME", 100.0, discount_curve="SOFR", cash_dividends={date(2026, 8, 13): 1.5},
    ).with_volatility("ACME", {d: dict(zip(strikes, v)) for d, v in smiles.items()},
                      strikes="cubic")


def test_simulation():
    market = simulated_market()
    terms = {"strike": 105, "expiry": date(2027, 3, 19)}
    option = oi.EuropeanOption("ACME", "call", **terms)
    exact = option.price(market).npv
    engine = oi.MonteCarlo()
    assert (engine.paths, engine.seed, engine.method) == (65536, 42, "sobol")
    assert (engine.standard_error, engine.local_volatility) == (None, False)
    assert engine.steps_per_year == 50
    value = engine.price(option, market)
    assert value.paths == 65536
    assert 0 < value.standard_error < 0.003
    assert abs(value.npv - exact) < 4 * value.standard_error
    assert repr(value).startswith("SimulatedValue(npv=")
    assert eval(repr(engine), {"MonteCarlo": oi.MonteCarlo}).price(option, market).npv == value.npv
    assert oi.MonteCarlo(seed=1).price(option, market).npv != value.npv

    random = oi.MonteCarlo(method="random", paths=5000).price(option, market)
    assert random.paths == 5120
    assert abs(random.npv - exact) < 4 * random.standard_error

    local = oi.MonteCarlo(local_volatility=True).price(option, market)
    assert abs(local.npv - exact) < 3 * local.standard_error + 0.01

    close = oi.MonteCarlo(standard_error=0.01, paths=2**20).price(option, market)
    assert close.standard_error <= 0.01
    with pytest.raises(oi.ConvergenceError):
        oi.MonteCarlo(standard_error=1e-9, paths=4096).price(option, market)

    digital = oi.DigitalOption("ACME", "call", payout=10, **terms)
    with pytest.raises(oi.InvalidInputError):
        oi.MonteCarlo(method="best")
    assert oi.MonteCarlo().price(digital, market).npv > 0


def test_simulation_of_own_payoffs():
    market = simulated_market()
    expiry = date(2027, 3, 19)

    def call(prices):
        return np.maximum(prices - 105, 0)

    own = oi.PayoffOption("ACME", call, expiry=expiry, bends=[105])
    option = oi.EuropeanOption("ACME", "call", strike=105, expiry=expiry)
    engine = oi.MonteCarlo(local_volatility=True, paths=8192)
    assert engine.price(own, market).npv == pytest.approx(
        engine.price(option, market).npv, rel=1e-4)

    def fails(prices):
        raise ValueError("no")

    with pytest.raises(oi.InvalidInputError, match="no"):
        engine.price(oi.PayoffOption("ACME", fails, expiry=expiry), market)


def test_simulated_values_are_the_same_everywhere():
    option = oi.EuropeanOption("ACME", "call", strike=105, expiry=date(2027, 3, 19))
    found = [
        oi.MonteCarlo(paths=4096, **more).price(option, simulated_market()).npv.hex()
        for more in ({}, {"method": "random"}, {"local_volatility": True})
    ]
    assert found == ["0x1.25e87d9e2c610p+3", "0x1.1acf19f362710p+3", "0x1.2658903f58995p+3"]


DATES = [date(2026, 5, 15), date(2026, 8, 14), date(2026, 11, 16), date(2027, 3, 19)]


def test_simulated_averages():
    market = simulated_market()
    terms = {"expiry": date(2027, 3, 19), "dates": DATES}
    fixed = oi.AsianOption("ACME", "call", strike=100, **terms)
    grid = oi.AsianOption("ACME", "call", strike=100, **terms,
                          finite_differences=oi.FiniteDifferences(local_volatility=True))
    value = oi.MonteCarlo(local_volatility=True).price(fixed, market)
    assert abs(value.npv - grid.price(market).npv) < 4 * value.standard_error + 0.01

    floating = oi.AsianOption("ACME", "put", **terms)
    assert (fixed.strike, floating.strike) == (100, None)
    assert "strike=None" in repr(floating)
    assert oi.MonteCarlo().price(floating, market).npv > 0
    with pytest.raises(oi.UnsupportedError):
        floating.price(market)


def test_watched_dates():
    market = simulated_market()
    terms = {"expiry": date(2027, 3, 19), "watched": DATES[::-1]}
    options = [
        oi.BarrierOption("ACME", "call", "out", strike=100, lower=90, **terms),
        oi.TouchOption("ACME", "one_touch", upper=115, payout=10, **terms),
        oi.LookbackOption("ACME", "call", strike=100, **terms),
    ]
    grid = {"finite_differences": oi.FiniteDifferences(local_volatility=True)}
    exact = [
        oi.BarrierOption("ACME", "call", "out", strike=100, lower=90, **terms, **grid),
        oi.TouchOption("ACME", "one_touch", upper=115, payout=10, **terms, **grid),
        oi.LookbackOption("ACME", "call", strike=100, **terms, **grid),
    ]
    engine = oi.MonteCarlo(local_volatility=True)
    for option, other in zip(options, exact):
        assert option.watched == DATES
        value = engine.price(option, market)
        assert abs(value.npv - other.price(market).npv) < 4 * value.standard_error + 0.03
    daily = oi.TouchOption("ACME", "one_touch", expiry=DATES[-1], upper=115, watched="daily")
    always = oi.TouchOption("ACME", "one_touch", expiry=DATES[-1], upper=115)
    assert (daily.watched, always.watched) == ("daily", "continuously")
    assert 0 < oi.MonteCarlo(paths=4096).price(daily, market).npv < 1
    with pytest.raises(oi.UnsupportedError):
        oi.MonteCarlo().price(always, market)
    for wrong in ("weekly", [], [DATES[0], DATES[0]], [date(2028, 1, 3)]):
        with pytest.raises(oi.InvalidInputError):
            oi.LookbackOption("ACME", "call", expiry=DATES[-1], watched=wrong)


def three_shares():
    """A market with three shares."""
    market = simulated_market()
    for name, spot, volatility in (("BETA", 50.0, 0.3), ("CORE", 200.0, 0.2)):
        market = market.with_underlying(name, spot, discount_curve="SOFR", volatility=volatility)
    names = ("ACME", "BETA", "CORE")
    pairs = {(a, b): 0.5 for i, a in enumerate(names) for b in names[i + 1:]}
    return market.with_correlations(pairs)


def test_simulated_baskets():
    market = three_shares()
    expiry = date(2027, 3, 19)
    weights = {"ACME": 0.5, "BETA": 1.0, "CORE": 0.25}
    options = [
        oi.BasketOption(weights, "call", strike=150, expiry=expiry),
        oi.SpreadOption("ACME", "BETA", "put", strike=50, expiry=expiry),
        oi.RainbowOption("ACME", "BETA", "call", pick="best", strike=100, expiry=expiry),
    ]
    for option in options:
        value = oi.MonteCarlo().price(option, market)
        assert abs(value.npv - option.price(market).npv) < 4 * value.standard_error + 1e-3
    terms = {"pick": "worst", "strike": 45, "expiry": expiry}
    two = oi.RainbowOption.of_many(["ACME", "BETA"], "call", **terms)
    assert two.price(market).npv == oi.RainbowOption(
        "ACME", "BETA", "call", **terms).price(market).npv
    three = oi.RainbowOption.of_many(["ACME", "BETA", "CORE"], "call", **terms)
    assert three.underlyings == ["ACME", "BETA", "CORE"]
    assert 0 < oi.MonteCarlo().price(three, market).npv <= two.price(market).npv
    with pytest.raises(oi.UnsupportedError):
        three.price(market)
    with pytest.raises(oi.InvalidInputError):
        oi.RainbowOption.of_many(["ACME"], "call", **terms)


def test_payoffs_on_paths():
    market = simulated_market()
    expiry = DATES[-1]
    engine = oi.MonteCarlo(local_volatility=True, paths=16384)
    shapes = set()

    def average(prices):
        shapes.add(prices.shape[1:])
        return np.maximum(prices.mean(axis=1) - 100, 0)

    own = oi.PathOption("ACME", average, dates=DATES, expiry=expiry, quantity=2)
    assert (own.underlyings, own.dates, own.expiry, own.quantity) == (["ACME"], DATES, expiry, 2)
    same = oi.AsianOption("ACME", "call", strike=100, expiry=expiry, dates=DATES, quantity=2)
    value = engine.price(own, market)
    assert value.npv == pytest.approx(engine.price(same, market).npv, rel=1e-12)
    assert shapes == {(4,)}
    assert engine.price(own, market).npv == value.npv

    past = date(2026, 2, 16)
    begun = oi.PathOption("ACME", average, dates=[past, *DATES], expiry=expiry)
    with pytest.raises(oi.MissingDataError):
        engine.price(begun, market)
    known = market.with_past_prices("ACME", {past: 99.0})
    assert engine.price(begun, known).npv > 0

    def spread(prices):
        shapes.add(prices.shape[1:])
        return np.maximum(prices[:, -1, 0] - prices[:, -1, 1] - 50, 0)

    market = three_shares()
    two = oi.PathOption(["ACME", "BETA"], spread, dates=DATES, expiry=expiry)
    exact = oi.SpreadOption("ACME", "BETA", "call", strike=50, expiry=expiry)
    engine = oi.MonteCarlo(local_volatility=True)
    assert abs(engine.price(two, market).npv - engine.price(exact, market).npv) < 0.02
    assert (4, 2) in shapes

    def fails(prices):
        raise ValueError("no")

    for wrong in (fails, lambda p: p, lambda p: p[1:, 0], lambda p: np.nan * p[:, 0]):
        with pytest.raises(oi.InvalidInputError):
            engine.price(oi.PathOption("ACME", wrong, dates=DATES, expiry=expiry), market)
    with pytest.raises(oi.InvalidInputError):
        oi.PathOption("ACME", 1, dates=DATES, expiry=expiry)
    with pytest.raises(oi.InvalidInputError):
        oi.PathOption([], average, dates=DATES, expiry=expiry)


def test_simulated_greeks():
    market = three_shares()
    option = oi.BasketOption({"ACME": 1.0, "BETA": 1.0}, "call", strike=150,
                             expiry=DATES[-1], quantity=-10)
    engine = oi.MonteCarlo(greeks=True)
    assert engine.greeks and not oi.MonteCarlo().greeks
    value, exact = engine.price(option, market), option.price(market)
    greeks, errors = value.greeks, value.greek_errors
    assert abs(greeks.rho - exact.rho) < 4 * errors.rho + 5e-3 * abs(exact.rho)
    for name in ("delta", "gamma", "vega", "dividend_rho"):
        found, error, expected = (getattr(x, name) for x in (greeks, errors, exact))
        assert list(found) == ["ACME", "BETA"]
        for key, x in found.items():
            assert abs(x - expected[key]) < 4 * error[key] + 5e-3 * abs(expected[key]), name
    assert repr(greeks).startswith("SimulatedGreeks(rho=")
    plain = oi.MonteCarlo().price(option, market)
    assert (plain.npv, plain.greeks, plain.greek_errors) == (value.npv, None, None)


def test_simulated_early_exercise():
    market = simulated_market()
    expiry = DATES[-1]
    engine = oi.MonteCarlo(upper_bound=True)
    assert (engine.upper_bound, engine.exercise_paths) == (True, 32768)
    assert "exercise_paths=32768, upper_bound=True" in repr(engine)
    option = oi.BermudanOption("ACME", "put", strike=105, exercise_dates=DATES)
    value, exact = engine.price(option, market), option.price(market).npv
    assert abs(value.npv - exact) < 4 * value.standard_error + 0.02
    assert exact < value.upper_bound + 3 * value.upper_bound_error + 2e-3
    assert value.upper_bound < exact + 0.2
    plain = oi.MonteCarlo().price(option, market)
    assert (plain.npv, plain.upper_bound, plain.upper_bound_error) == (value.npv, None, None)

    american = oi.AmericanOption("ACME", "put", strike=105, expiry=expiry)
    value = oi.MonteCarlo().price(american, market)
    assert abs(value.npv - american.price(market).npv) < 0.06

    def put(prices):
        return np.maximum(105 - prices, 0)

    own = oi.PayoffOption("ACME", put, expiry=expiry, exercise="american")
    # Without a strike of its own, it follows the whole smile. Paths differ by a little, which
    # changes the day of exercise of a few.
    local = oi.MonteCarlo(local_volatility=True)
    same, value = local.price(own, market), local.price(american, market)
    assert abs(same.npv - value.npv) < 3 * value.standard_error
    with pytest.raises(oi.InvalidInputError):
        oi.MonteCarlo(exercise_paths=0)


def test_baskets_with_early_exercise():
    market = three_shares()
    expiry = DATES[-1]

    def options(**exercise):
        terms = {"strike": 150, "expiry": expiry, **exercise}
        rainbow = {**terms, "pick": "best"}
        return [
            oi.BasketOption({"ACME": 1.0, "BETA": 1.0}, "put", **terms),
            oi.SpreadOption("ACME", "BETA", "put", **terms),
            oi.RainbowOption("ACME", "BETA", "put", **rainbow),
            oi.RainbowOption.of_many(["ACME", "BETA", "CORE"], "put", **rainbow),
        ]

    engine = oi.MonteCarlo(paths=16384)
    choices = zip(options(), options(exercise=DATES[:2]), options(exercise="american"))
    for european, some, any_time in choices:
        assert (european.exercise, some.exercise) == ("european", DATES[:2])
        assert any_time.exercise == "american" and "exercise=american" in repr(any_time)
        assert "exercise=2 dates" in repr(some)
        values = [engine.price(o, market).npv for o in (european, some, any_time)]
        assert values[0] < values[1] + 0.05 and values[1] < values[2] + 0.05
        with pytest.raises(oi.UnsupportedError):
            some.price(market)
    for wrong in ("bermudan", [], [date(2030, 1, 1)]):
        with pytest.raises(oi.InvalidInputError):
            options(exercise=wrong)


def heston_market(jumps=None):
    model = oi.Heston(
        initial_variance=0.04,
        mean_reversion=4.0,
        long_term_variance=0.25,
        volatility_of_variance=1.0,
        correlation=-0.5,
        jumps=jumps,
    )
    return (
        oi.Market(date(2002, 7, 5))
        .with_flat_curve("USD", 0.01)
        .with_underlying("ACME", spot=100.0, discount_curve="USD", dividend_yield=0.02)
        .with_volatility("ACME", model)
    ), model


def test_heston():
    market, model = heston_market()
    expiry = date(2003, 7, 5)
    # Reference prices published by Alan Lewis.
    option = oi.EuropeanOption("ACME", "call", strike=100, expiry=expiry)
    value = option.price(market)
    assert value.npv == pytest.approx(16.070154917028834, rel=1e-12)
    assert market.heston("ACME") == model
    assert market.with_volatility("ACME", 0.2).heston("ACME") is None
    volatility = market.volatility("ACME", expiry, 100)
    flat = market.with_volatility("ACME", volatility)
    assert option.price(flat).npv == pytest.approx(value.npv, rel=1e-11)

    quotes = market.volatility_quotes("ACME")
    assert quotes["MEAN REVERSION"] == 4.0
    slopes = option.volatility_sensitivities(market)
    assert slopes.keys() == quotes.keys()
    up = market.with_volatility_quote("ACME", "CORRELATION", -0.5 + 1e-5)
    down = market.with_volatility_quote("ACME", "CORRELATION", -0.5 - 1e-5)
    change = (option.price(up).npv - option.price(down).npv) / 2e-5
    assert slopes["CORRELATION"] == pytest.approx(change, rel=1e-5)

    # Digital options are the slope of ordinary ones.
    digital = oi.DigitalOption("ACME", "call", strike=100, expiry=expiry, payout=1.0)
    around = [
        oi.EuropeanOption("ACME", "call", strike=k, expiry=expiry).price(market).npv
        for k in (99.999, 100.001)
    ]
    assert digital.price(market).npv == pytest.approx((around[0] - around[1]) / 0.002, abs=1e-7)

def test_heston_on_paths():
    market, _ = heston_market()
    expiry = date(2003, 7, 5)
    european = oi.EuropeanOption("ACME", "call", strike=100, expiry=expiry)
    exact = european.price(market)
    simulated = oi.MonteCarlo(greeks=True).price(european, market)
    assert abs(simulated.npv - exact.npv) < 4.5 * simulated.standard_error
    near = abs(simulated.greeks.delta["ACME"] - exact.delta)
    assert near < 4.5 * simulated.greek_errors.delta["ACME"]

    put = oi.EuropeanOption("ACME", "put", strike=100, expiry=expiry).price(market).npv
    american = oi.AmericanOption("ACME", "put", strike=100, expiry=expiry)
    value = american.price(market)
    assert put < value.npv < put + 1
    simulated = oi.MonteCarlo(paths=16_384).price(american, market)
    assert simulated.npv == pytest.approx(value.npv, abs=0.1)
    slopes = american.volatility_sensitivities(market)
    assert slopes.keys() == market.volatility_quotes("ACME").keys()

    def barrier(knock):
        option = oi.BarrierOption("ACME", "call", knock, strike=100, expiry=expiry, lower=85)
        return option.price(market).npv

    assert barrier("in") + barrier("out") == pytest.approx(exact.npv, abs=0.01)
    dates = [date(2002, 10, 4), date(2003, 1, 3), expiry]
    average = oi.AsianOption("ACME", "call", strike=100, expiry=expiry, dates=dates)
    assert 0 < oi.MonteCarlo(paths=16_384).price(average, market).npv < exact.npv
    with pytest.raises(oi.UnsupportedError, match="MonteCarlo"):
        average.price(market)

    jumpy, _ = heston_market(oi.Jumps(per_year=0.5, mean=-0.1, deviation=0.15))
    for attempt in (american.price, lambda m: oi.MonteCarlo().price(european, m)):
        with pytest.raises(oi.UnsupportedError, match="jumps"):
            attempt(jumpy)


def test_heston_with_cash_dividends():
    today = date(2026, 3, 16)
    model = heston_market()[1]
    rates = oi.Market(today).with_flat_curve("USD", 0.0)
    paying = rates.with_underlying(
        "ACME", 100.0, discount_curve="USD", cash_dividends={date(2026, 6, 1): 3.0}
    ).with_volatility("ACME", model)
    lower = rates.with_underlying("ACME", 97.0, discount_curve="USD").with_volatility("ACME", model)
    option = oi.EuropeanOption("ACME", "call", strike=100, expiry=date(2026, 12, 18))
    assert option.price(paying).npv == pytest.approx(option.price(lower).npv, rel=1e-12)


def test_jumps():
    jumps = oi.Jumps(per_year=0.5, mean=-0.1, deviation=0.15)
    market, model = heston_market(jumps)
    assert (jumps.per_year, jumps.mean, jumps.deviation) == (0.5, -0.1, 0.15)
    assert model.jumps == jumps and heston_market()[1].jumps is None
    assert repr(model) == (
        "Heston(initial_variance=0.04, mean_reversion=4, long_term_variance=0.25, "
        "volatility_of_variance=1, correlation=-0.5, "
        "jumps=Jumps(per_year=0.5, mean=-0.1, deviation=0.15))"
    )
    assert "JUMPS PER YEAR" in market.volatility_quotes("ACME")
    dates = oi.Calendar("NYSE").business_days(date(2002, 7, 5), date(2003, 7, 3))
    swap = oi.VarianceSwap("ACME", strike=0.4, dates=dates)
    years = (dates[-1] - dates[0]).days / 365
    expected = 0.25 * years - 0.21 * (1 - np.exp(-4 * years)) / 4 + 0.5 * years * 0.0325
    assert swap.fair_strike(market) ** 2 == pytest.approx(expected * 252 / (len(dates) - 1))
    with pytest.raises(oi.InvalidInputError, match="twice"):
        oi.VarianceSwap("ACME", strike=0.4, dates=dates, jumps=(-0.2, 0.1)).price(market)
    with pytest.raises(oi.InvalidInputError, match="jump deviation"):
        oi.Jumps(per_year=0.5, mean=-0.1, deviation=-0.15)
    with pytest.raises(oi.InvalidInputError, match="correlation"):
        market.with_volatility_quote("ACME", "CORRELATION", 1.5)


def test_fit_heston():
    today = date(2026, 3, 16)
    model = oi.Heston(
        initial_variance=0.05,
        mean_reversion=1.7,
        long_term_variance=0.07,
        volatility_of_variance=0.6,
        correlation=-0.65,
    )
    shares = (
        oi.Market(today)
        .with_flat_curve("USD", 0.04)
        .with_underlying("ACME", 100.0, discount_curve="USD")
        .with_volatility("ACME", model)
    )
    strikes = {
        date(2026, 6, 19): [80.0, 90.0, 100.0, 110.0],
        date(2027, 3, 19): [70.0, 90.0, 110.0, 130.0],
        date(2028, 3, 17): [60.0, 100.0, 140.0],
    }
    quoted = shares.with_volatility(
        "ACME",
        {day: {k: shares.volatility("ACME", day, k) for k in row} for day, row in strikes.items()},
    )
    fit = quoted.fit_heston("ACME")
    assert fit.converged and fit.error < 1e-9 and fit.largest_error < 1e-8
    assert fit.model.mean_reversion == pytest.approx(1.7, abs=1e-5)
    assert fit.market.heston("ACME") == fit.model
    assert repr(fit).startswith("HestonFit(model=Heston(initial_variance=0.0")
    first = fit.quotes[0]
    assert (first.expiry, first.strike, first.weight) == (date(2026, 6, 19), 80.0, 1.0)
    assert first.fitted == pytest.approx(first.quoted, abs=1e-8)
    assert "FittedQuote(2026-06-19, strike=80" in repr(first)
    assert shares.fit_heston("ACME", strikes=strikes, start=model).evaluations < 5

    spread = fit.uncertainty(0.001)
    assert spread.keys() == shares.volatility_quotes("ACME").keys()
    assert spread["MEAN REVERSION"] > 10 * spread["LONG-TERM VARIANCE"]
    assert fit.uncertainty()["CORRELATION"] < 1e-5
    assert len(fit.correlations) == 10
    assert fit.correlations["MEAN REVERSION", "VOLATILITY OF VARIANCE"] > 0.5

    fixed = quoted.fit_heston(
        "ACME", weights="vega", limits={"mean_reversion": 3, "correlation": (-0.4, 0.0)}
    )
    assert (fixed.model.mean_reversion, fixed.model.correlation) == (3.0, -0.4)
    assert fixed.at_limits == ["CORRELATION"] and fixed.error > 1e-4
    near = quoted.fit_heston("ACME", weights=lambda day, k: float(abs(k - 100) < 25))
    assert [q.strike for q in near.quotes if q.weight == 0] == [70.0, 130.0, 60.0, 140.0]
    assert quoted.fit_heston("ACME", jumps=True, start=model).model.jumps is not None

    with pytest.raises(oi.InvalidInputError, match="no strikes"):
        shares.fit_heston("ACME")
    with pytest.raises(oi.InvalidInputError, match="no parameter"):
        quoted.fit_heston("ACME", limits={"kappa": 1.0})
    with pytest.raises(TypeError, match="pair of numbers"):
        quoted.fit_heston("ACME", limits={"correlation": "low"})
    with pytest.raises(oi.InvalidInputError, match="weights"):
        quoted.fit_heston("ACME", weights="gamma")
    with pytest.raises(ZeroDivisionError):
        quoted.fit_heston("ACME", weights=lambda day, k: 1 / 0)


def test_random_variance_on_a_surface():
    today = date(2026, 3, 16)
    smile = {80.0: 0.27, 100.0: 0.23, 120.0: 0.20}
    quoted = (
        oi.Market(today)
        .with_flat_curve("USD", 0.04)
        .with_underlying("ACME", 100.0, discount_curve="USD")
        .with_volatility("ACME", {date(2026, 9, 18): smile, date(2027, 3, 19): smile}, strikes="cubic")
    )
    model = oi.Heston(
        initial_variance=0.05,
        mean_reversion=1.5,
        long_term_variance=0.06,
        volatility_of_variance=0.6,
        correlation=-0.6,
    )
    mixed = quoted.with_random_variance("ACME", model, mixing=0.6)
    found = mixed.random_variance("ACME")
    assert found is not None
    assert (found[0].correlation, found[1]) == (-0.6, 0.6)
    assert quoted.random_variance("ACME") is None and mixed.heston("ACME") is None

    expiry = date(2027, 3, 19)
    call = oi.EuropeanOption("ACME", "call", strike=100, expiry=expiry)
    exact = call.price(quoted).npv
    assert call.price(mixed).npv == exact
    simulated = oi.MonteCarlo().price(call, mixed)
    assert simulated.npv == pytest.approx(exact, abs=0.02)

    def knocked(mixing):
        option = oi.BarrierOption("ACME", "call", "out", strike=100, expiry=expiry, upper=125)
        return option.price(quoted.with_random_variance("ACME", model, mixing=mixing)).npv

    assert knocked(0.0) < knocked(0.5) < knocked(1.0) < exact
    american = oi.AmericanOption("ACME", "put", strike=100, expiry=expiry).price(mixed)
    assert american.npv > oi.EuropeanOption("ACME", "put", strike=100, expiry=expiry).price(mixed).npv
    with pytest.raises(oi.InvalidInputError, match="mixing"):
        quoted.with_random_variance("ACME", model, mixing=2)
    with pytest.raises(oi.InvalidInputError, match="already"):
        quoted.with_volatility("ACME", model).with_random_variance("ACME", model)


def test_simulated_scenarios_and_ladders():
    market, expiry = shares(), date(2026, 12, 18)
    dates = [date(2026, 9, 18), expiry]
    spots, shifts = np.array([100.0, 90.0, 110.0]), np.array([0.0, 0.03])
    engine = oi.MonteCarlo(paths=4096)
    items = [
        oi.AsianOption("ACME", "call", strike=100, expiry=expiry, dates=dates),
        oi.SpreadOption("ACME", "BOLT", "call", strike=45, expiry=expiry),
        oi.PathOption("ACME", lambda paths: np.maximum(paths[:, 1] - 100, 0), dates=dates, expiry=expiry),
    ]
    for item in items[:2]:
        moved = [market.with_spot("ACME", spot) for spot in spots]
        expected = [engine.price(item, m).npv for m in moved]
        found = oi.scenarios(item, market, spots={"ACME": spots}, simulation=engine)
        assert found.tolist() == expected
        for measure in ("npv", "delta", "vega"):
            found = oi.ladder(
                item, market, "ACME", spots, shifts, measure=measure, simulation=engine
            )
            point = moved[1].with_volatility_shift("ACME", 0.03)
            value = oi.MonteCarlo(paths=4096, greeks=True).price(item, point)
            one = value.npv if measure == "npv" else getattr(value.greeks, measure)["ACME"]
            assert found.shape == (3, 2) and found[1, 1] == one
    with pytest.raises(oi.UnsupportedError, match="theta"):
        oi.ladder(items[0], market, "ACME", spots, measure="theta", simulation=engine)
    with pytest.raises(oi.UnsupportedError, match="simulation"):
        oi.ladder(items[2], market, "ACME", spots)
    deposit = oi.Deposit.from_tenor("3M", index="ESTR", trade_date=market.as_of, fixed_rate=0.02)
    with pytest.raises(oi.UnsupportedError, match="on prices only"):
        oi.scenarios(deposit, market, spots={"ACME": spots}, simulation=engine)
    # A payoff written in Python.
    found = oi.scenarios(items[2], market, spots={"ACME": spots}, simulation=engine)
    assert found.tolist() == [engine.price(items[2], m).npv for m in moved]


def test_caps_and_floors():
    data = json.loads((ROOT / "fixtures/caps_and_floors.json").read_text())["data"]
    today = date.fromisoformat(data["as_of"])
    base = oi.Market(today)
    for name, rate in data["curves"].items():
        base = base.with_flat_curve(name, rate)
        fixings = {date.fromisoformat(d): r for d, r in data["fixings"][name]}
        base = base.with_fixings(name, fixings)
    dates = [date.fromisoformat(d) for d in data["dates"]]
    for case in data["term"]:
        surface = data["surfaces"][case["kind"]]
        kind = "normal" if case["kind"] == "normal" else "lognormal"
        market = base.with_caplet_volatility(
            case["index"], surface["flat"], kind=kind, shift=surface["shift"]
        )
        option = oi.CapFloor.from_tenor(
            case["tenor"], index=case["index"], start=date.fromisoformat(case["start"]),
            cap=case.get("cap"), floor=case.get("floor"), notional=1e6, discount_curve="ESTR",
        )
        value = option.price(market)
        assert value.npv == pytest.approx(case["flat"]["npv"], abs=1e-6)
        assert value.vega == pytest.approx(case["flat"]["vega"], abs=1e-6)
        assert value.fair_rate == pytest.approx(case["fair_rate"], abs=1e-14)
        assert sum(c.npv for c in value.caplets) == pytest.approx(value.npv)
        if "cap" not in case or "floor" not in case:
            found = option.implied_volatility(market, value.npv, kind=kind, shift=surface["shift"])
            assert found == pytest.approx(surface["flat"], rel=1e-9)

    # Smiles, their quotes, and risks.
    surface = data["surfaces"]["normal"]
    smiles = {d: dict(zip(surface["strikes"], r)) for d, r in zip(dates, surface["rows"])}
    market = base.with_caplet_volatility("SOFR", smiles, extrapolate=True)
    assert market.caplet_volatility("SOFR", dates[1], 0.02) == smiles[dates[1]][0.02]
    quotes = market.caplet_volatility_quotes("SOFR")
    assert quotes["2026-09-16 0.02"] == smiles[dates[0]][0.02]
    floor = oi.CapFloor.from_tenor(
        "2Y", index="SOFR", trade_date=today, floor=0.035, notional=1e6, payment_lag=2,
        step="6M", lookback=2,
    )
    assert len(floor.periods) == 4 and floor.notional == 1e6
    assert repr(floor).startswith("CapFloor(SOFR 2026-03-18 to 2028-03-")
    value = floor.price(market)
    slopes = floor.volatility_sensitivities(market)
    assert list(slopes) == list(quotes)
    assert sum(slopes.values()) == pytest.approx(value.vega)
    moved = market.with_caplet_volatility_shift("SOFR", 1e-6)
    assert floor.price(moved).npv - value.npv == pytest.approx(value.vega * 1e-6, rel=1e-3)
    same = moved.with_caplet_volatility_quotes("SOFR", list(quotes.values()))
    assert floor.price(same).npv == value.npv
    whole = base.with_caplet_volatility("SOFR", smiles, whole_periods=True)
    assert floor.price(whole).npv > value.npv
    single = base.with_caplet_volatility("SOFR", 0.008)
    price = floor.price(single).npv
    assert floor.implied_volatility(single, price, whole_periods=False) == pytest.approx(0.008)
    assert floor.implied_volatility(single, price) < 0.0079
    first = value.caplets[0]
    assert first.start < first.last_fixing < first.end < first.payment
    assert oi.price_many([floor], market)[0] == pytest.approx(value.npv, abs=1e-9)
    curve = base.with_ois_curve("SOFR", {"1Y": 0.036, "3Y": 0.034})
    curve = curve.with_caplet_volatility("SOFR", 0.008)
    assert set(floor.quote_sensitivities(curve, "SOFR")) == {"1Y", "3Y"}


def test_quotes_for_whole_caps():
    data = json.loads((ROOT / "fixtures/cap_quotes.json").read_text())["data"]
    for case in data["cases"][:4]:  # those with the same rate everywhere
        today = date.fromisoformat(case["as_of"])
        market = oi.Market(today)
        for name, nodes in case["curves"].items():
            last = date.fromisoformat(nodes[-1][0])
            market = market.with_flat_curve(name, -math.log(nodes[-1][1]) / (last - today).days * 365)
        smiles = {t: dict(zip(case["strikes"], r)) for t, r in zip(case["tenors"], case["quotes"])}
        kind = "normal" if case["kind"] == "normal" else "lognormal"
        market = market.with_cap_quotes(
            "EURIBOR-6M", smiles, kind=kind, shift=case["shift"], discount_curve="DISCOUNT"
        )
        for tenor, prices in zip(case["tenors"], case["prices"]):
            caps = [
                oi.CapFloor.from_tenor(tenor, index="EURIBOR-6M", trade_date=today, cap=strike,
                                       discount_curve="DISCOUNT")
                for strike in case["strikes"]
            ]
            assert oi.price_many(caps, market) == pytest.approx(prices, abs=1e-13)

    # On overnight rates, with quotes at the money.
    today = date(2026, 3, 16)
    base = oi.Market(today).with_ois_curve("SOFR", {"1Y": 0.037, "6Y": 0.036})
    given = {"1Y": 0.0070, "2Y": {"atm": 0.0080, 0.03: 0.0084}, "5Y": 0.0086}
    market = base.with_cap_quotes("SOFR", given, payment_lag=2)
    quotes = market.caplet_volatility_quotes("SOFR")
    assert quotes == {"1Y ATM": 0.0070, "2Y ATM": 0.0080, "2Y 0.03": 0.0084, "5Y ATM": 0.0086}
    assert market.unusual_cap_quotes("SOFR") == []
    solved = market.caplet_volatilities("SOFR")
    assert list(solved)[0].startswith("2026-03-1") and len(solved) == 8

    def cap(strike):
        return oi.CapFloor.from_tenor(
            "5Y", index="SOFR", trade_date=today, cap=strike, notional=1e6, payment_lag=2
        )

    option = cap(cap(0.03).price(market).fair_rate)
    value = option.price(market)
    assert option.implied_volatility(market, value.npv) == pytest.approx(0.0086, abs=1e-12)
    slopes = option.volatility_sensitivities(market)
    assert list(slopes) == list(quotes)
    assert abs(slopes["1Y ATM"]) < 1e-6 * slopes["5Y ATM"]  # other caps hardly matter to it
    moved = market.with_caplet_volatility_shift("SOFR", 1e-4)
    assert option.implied_volatility(moved, option.price(moved).npv) == pytest.approx(0.0087)
    falling = base.with_cap_quotes("SOFR", given, payment_lag=2, falling_quotes=True)
    assert option.price(falling).npv < value.npv

    doubtful = base.with_cap_quotes("SOFR", {"1Y": 0.008, "2Y": 0.005, "3Y": 0.008})
    found = doubtful.unusual_cap_quotes("SOFR")
    assert ("2Y ATM", "falling variance") in found and ("2Y ATM", "jump") in found
    impossible = base.with_cap_quotes("SOFR", {"1Y": 0.02, "2Y": 0.001})
    with pytest.raises(oi.InvalidInputError, match="SOFR 2Y ATM quote is too low"):
        option.price(impossible)
    with pytest.raises(oi.InvalidInputError, match="must be a number or"):
        base.with_cap_quotes("SOFR", {"1Y": {"3%": 0.008}})
    with pytest.raises(oi.InvalidInputError, match="lengths must increase"):
        base.with_cap_quotes("SOFR", {"2Y": 0.008, "1Y": 0.008})


def test_strikes_by_period():
    data = json.loads((ROOT / "fixtures/cap_quotes.json").read_text())["data"]["changing"]
    market = oi.Market(date.fromisoformat(data["as_of"]))
    market = market.with_flat_curve("EURIBOR-6M", data["rate"])
    market = market.with_caplet_volatility("EURIBOR-6M", data["volatility"])

    def option(**strikes):
        return oi.CapFloor.from_tenor(
            data["tenor"], index="EURIBOR-6M", start=date.fromisoformat(data["start"]),
            notional=data["notional"], **strikes,
        )

    caps, floors = data["caps"], data["floors"]
    for name, strikes in (
        ("cap", {"cap": caps}),
        ("floor", {"floor": floors}),
        ("collar", {"cap": caps, "floor": floors}),
    ):
        assert option(**strikes).price(market).npv == pytest.approx(data[name], abs=1e-7)
    assert "strikes by period" in repr(option(cap=caps))
    mixed = option(cap=caps, floor=0.01).price(market).npv
    same = option(cap=caps).price(market).npv - option(floor=0.01).price(market).npv
    assert mixed == pytest.approx(same)
    with pytest.raises(oi.InvalidInputError, match="strikes for 6 periods, got 5"):
        option(cap=caps[1:])
    with pytest.raises(oi.InvalidInputError, match="6 strikes for the cap and 5"):
        option(cap=caps, floor=floors[1:])
    with pytest.raises(oi.InvalidInputError, match="no strikes"):
        option(cap=[])


def test_caps_report_mistakes():
    market = oi.Market(TODAY).with_flat_curve("EURIBOR-6M", 0.02)

    def cap(**changes):
        return oi.CapFloor.from_tenor(
            "2Y", **({"index": "EURIBOR-6M", "trade_date": TODAY, "cap": 0.02} | changes)
        )

    with pytest.raises(oi.MissingDataError, match="volatility"):
        cap().price(market)
    for changes, message in (
        ({"cap": None}, "cap, floor or both"),
        ({"start": TODAY}, "either"),
        ({"payment_lag": 1}, "overnight"),
        ({"step": "3M"}, "overnight"),
        ({"averaging": "simple"}, "overnight"),
    ):
        with pytest.raises(oi.InvalidInputError, match=message):
            cap(**changes)
    with pytest.raises(oi.InvalidInputError, match="no shift"):
        market.with_caplet_volatility("EURIBOR-6M", 0.01, shift=0.01)
    with pytest.raises(oi.InvalidInputError, match="kind"):
        market.with_caplet_volatility("EURIBOR-6M", 0.01, kind="black")
    with pytest.raises(oi.OxiItoError, match="intrinsic|without"):
        cap(first_period=True).implied_volatility(market, -1.0)


def test_bachelier_formula():
    strikes = np.array([-0.01, 0.0, 0.02])
    prices = oi.bachelier_price("put", 0.001, strikes, 0.008, 2.0, 0.99)
    assert prices.shape == (3,) and (np.diff(prices) > 0).all()
    found = oi.bachelier_volatility("put", prices, 0.001, strikes, 2.0, 0.99)
    assert found == pytest.approx(0.008, rel=1e-12)
    assert np.isnan(oi.bachelier_volatility("put", 0.01, 0.001, 0.02, 2.0))


def test_swaptions():
    data = json.loads((ROOT / "fixtures/swaptions.json").read_text())["data"]
    today = date.fromisoformat(data["as_of"])
    base = oi.Market(today)
    for name, rate in data["curves"].items():
        base = base.with_flat_curve(name, rate)
    markets = {}
    for kind, surface in data["surfaces"].items():
        table = {e: dict(zip(data["lengths"], r)) for e, r in zip(data["expiries"], surface["rows"])}
        smiles = {
            e: {
                length: {f"ATM{k * 1e4:+g}": v for k, v in zip(data["offsets"], row) if k}
                for length, row in zip(data["smile_lengths"], rows)
            }
            for e, rows in zip(data["smile_expiries"], surface["spreads"])
        }
        given = {"kind": kind if kind == "normal" else "lognormal", "shift": surface["shift"]}
        for index in ("EURIBOR-6M", "EURIBOR-3M", "ESTR", "SOFR"):
            for smile in (False, True):
                markets[index, kind, smile] = base.with_swaption_volatility(
                    index, table if smile else surface["flat"], smiles=smiles if smile else None, **given
                )
    for case in data["cases"]:
        terms = {
            "index": case["index"], "start": date.fromisoformat(case["start"]),
            "fixed_rate": case["rate"], "spread": case["spread"], "notional": 1e6,
            "receive_fixed": case["receive"],
        }
        if case["index"].startswith("EURIBOR"):
            swap = oi.TermSwap.from_tenor(case["tenor"], discount_curve="ESTR", **terms)
        else:
            swap = oi.OvernightSwap.from_tenor(case["tenor"], payment_lag=case["payment_lag"], **terms)
        for expected in case["values"]:
            option = oi.Swaption(
                swap, expiry=date.fromisoformat(case["expiry"]),
                settlement=expected["settlement"],
            )
            value = option.price(markets[case["index"], expected["kind"], expected["smile"]])
            assert value.npv == pytest.approx(expected["npv"], abs=1e-6)
            assert value.vega == pytest.approx(expected["vega"], abs=1e-4)
            assert value.annuity == pytest.approx(expected["annuity"], abs=1e-6)

    # From its tenors, with curves from quotes.
    market = (
        oi.Market(today)
        .with_ois_curve("SOFR", {"1Y": 0.037, "20Y": 0.036})
        .with_swaption_volatility("SOFR", {
            "1Y": {"5Y": 0.0095, "10Y": 0.0091},
            date(2031, 3, 17): {"5Y": 0.0088, "10Y": {"ATM": 0.0085}},
        })
    )
    quotes = market.swaption_volatility_quotes("SOFR")
    assert list(quotes) == ["1Y 5Y ATM", "1Y 10Y ATM", "2031-03-17 5Y ATM", "2031-03-17 10Y ATM"]
    option = oi.Swaption.from_tenors(
        "5Y", "10Y", index="SOFR", trade_date=today, payment_lag=2, notional=1e6
    ).at_the_money(market)
    dates = oi.Swaption.dates("5Y", index="SOFR", trade_date=today)
    assert (option.expiry, option.start) == dates == (date(2031, 3, 17), date(2031, 3, 19))
    value = option.price(market)
    assert option.fixed_rate == pytest.approx(value.forward, abs=1e-15)
    assert value.volatility == 0.0085
    later = market.discount("SOFR", option.start)
    assert value.forward_premium * later == pytest.approx(value.npv, rel=1e-14)
    assert option.implied_volatility(market, value.npv) == pytest.approx(0.0085, abs=1e-14)
    assert oi.price_many([option], market)[0] == pytest.approx(value.npv, abs=1e-9)
    assert set(option.quote_sensitivities(market, "SOFR")) == {"1Y", "20Y"}
    slopes = option.volatility_sensitivities(market)
    assert slopes["2031-03-17 10Y ATM"] == pytest.approx(value.vega)
    assert list(slopes) == list(quotes) and slopes["1Y 5Y ATM"] == 0
    shifted = market.with_swaption_volatility_shift("SOFR", 1e-4)
    change = option.price(shifted).npv - value.npv
    assert change == pytest.approx(value.vega * 1e-4, rel=1e-6)
    doubled = market.with_swaption_volatility_quotes("SOFR", [2 * v for v in quotes.values()])
    assert option.price(doubled).npv == pytest.approx(2 * value.npv)
    assert doubled.swaption_volatility("SOFR", option.expiry, "10Y", 0.03, 0.036) == 0.017
    sold = oi.Swaption.from_tenors("5Y", "10Y", index="SOFR", trade_date=today, notional=-1e6,
                                   receive_fixed=True, fixed_rate=0.03, settlement="par_yield")
    assert sold.price(market).npv < 0
    assert repr(sold).startswith("Swaption(expiry 2031-03-17, receive 0.03 on SOFR 2031-03-19")

    with pytest.raises(oi.InvalidInputError, match="settlement"):
        oi.Swaption.from_tenors("5Y", "10Y", index="SOFR", trade_date=today, settlement="swap")
    with pytest.raises(oi.InvalidInputError, match="payment lag"):
        oi.Swaption.from_tenors("5Y", "10Y", index="EURIBOR-6M", trade_date=today, payment_lag=2)
    with pytest.raises(oi.InvalidInputError, match="cannot read strike"):
        base.with_swaption_volatility("SOFR", 0.008, smiles={"1Y": {"5Y": {"50": 0.001}}})
    with pytest.raises(oi.OutOfRangeError, match="longer than 10Y"):
        oi.Swaption.from_tenors("5Y", "12Y", index="SOFR", trade_date=today).price(market)
    with pytest.raises(oi.MissingDataError, match="swaps on EURIBOR-6M"):
        base.swaption_volatility_quotes("EURIBOR-6M")


def test_bermudan_swaptions():
    as_of = date(2026, 3, 16)
    estr = {"1Y": 0.0201, "5Y": 0.0232, "30Y": 0.0270}
    market = (
        oi.Market(as_of).with_ois_curve("ESTR", estr).with_swaption_volatility("ESTR", 0.0078)
    )
    swap = oi.OvernightSwap.from_tenor(
        "9Y", index="ESTR", start=date(2027, 3, 18), fixed_rate=0.025, notional=1e6
    )
    bermudan = oi.BermudanSwaption.before_each_period(swap, days=2)
    assert len(bermudan.exercise_dates) == 9 and bermudan.exercise_dates[0] == date(2027, 3, 16)
    assert bermudan.fixed_rate == 0.025 and bermudan.notional == 1e6
    assert "9 dates from 2027-03-16, pay 0.025 on ESTR until 2036-03-18" in repr(bermudan)
    fit = oi.fit_hull_white(bermudan.europeans, market, reversion=0.03, volatility="by_expiry")
    assert fit.largest_error < 1e-9
    value = fit.model.price(bermudan, market)
    europeans = [option.price(market).npv for option in bermudan.europeans]
    assert max(europeans) < value.npv < sum(europeans)
    slopes = fit.model.quote_sensitivities(bermudan, market, "ESTR")
    up, down = (
        fit.model.price(bermudan, market.with_quote("ESTR", "5Y", 0.0232 + move)).npv
        for move in (1e-5, -1e-5)
    )
    assert slopes["5Y"] == pytest.approx((up - down) / 2e-5, rel=1e-5)
    parts = fit.model.volatility_sensitivities(bermudan, market)
    assert len(parts) == 9 and sum(parts) == pytest.approx(value.vega)

    once = oi.BermudanSwaption(swap, exercise_dates=bermudan.exercise_dates[:1])
    first = fit.model.price(bermudan.europeans[0], market).npv
    assert fit.model.price(once, market).npv == pytest.approx(first, abs=1e-6)
    with pytest.raises(oi.InvalidInputError, match="no period"):
        oi.BermudanSwaption(swap, exercise_dates=[date(2040, 1, 2)])
    with pytest.raises(TypeError):
        oi.fit_hull_white([bermudan], market)


def test_scenarios_and_ladders_of_rates():
    as_of = date(2026, 3, 16)
    estr = {"1Y": 0.0201, "5Y": 0.0232, "30Y": 0.0270}
    market = (
        oi.Market(as_of)
        .with_ois_curve("ESTR", estr)
        .with_swaption_volatility("ESTR", {"1Y": {"5Y": 0.0078}, "5Y": {"5Y": 0.0074}})
        .with_cap_quotes("ESTR", {"2Y": 0.0070, "5Y": 0.0075})
    )
    terms = {"index": "ESTR", "trade_date": as_of, "notional": 1e6}
    payer = oi.Swaption.from_tenors("2Y", "5Y", fixed_rate=0.025, **terms)
    cap = oi.CapFloor.from_tenor("4Y", cap=0.024, **terms)
    rates, rises = np.array([0.0, 0.01, -0.005]), np.array([0.0, 0.001, -0.0005])

    def moved(rate, rise=0.0):
        found = market.with_curve_shift("ESTR", rate)
        found = found.with_caplet_volatility_shift("ESTR", rise)
        return found.with_swaption_volatility_shift("ESTR", rise)

    for option, name in ((payer, "swaption"), (cap, "caplet")):
        expected = [option.price(moved(*m)).npv for m in zip(rates, rises, strict=True)]
        moves = {"curve_shifts": {"ESTR": rates}, f"{name}_volatility_shifts": {"ESTR": rises}}
        assert oi.scenarios(option, market, **moves) == pytest.approx(expected, rel=1e-14)
        old = np.array(list(getattr(market, f"{name}_volatility_quotes")("ESTR").values()))
        moves = {
            "curve_shifts": {"ESTR": rates},
            f"{name}_volatility_quotes": {"ESTR": old + rises[:, None]},
        }
        assert oi.scenarios(option, market, **moves) == pytest.approx(expected, rel=1e-12)
        for measure in ("npv", "delta", "gamma", "vega"):
            grid = oi.rate_ladder(option, market, rates, rises, measure=measure)
            assert grid.shape == (3, 3)
            assert grid[1, 2] == getattr(option.price(moved(0.01, -0.0005)), measure)

    # Under a model that stays the same, or is fitted in every scenario.
    swap = oi.OvernightSwap.from_tenor(
        "5Y", index="ESTR", start=date(2027, 3, 18), fixed_rate=0.025, notional=1e6
    )
    bermudan = oi.BermudanSwaption.before_each_period(swap, days=2)
    model = oi.HullWhite(reversion=0.03, volatility=0.009)

    def fit(m):
        return oi.fit_hull_white(bermudan.europeans, m, reversion=0.03, volatility="by_expiry")

    fixed = oi.rate_ladder(bermudan, market, rates, model=model, curves=["ESTR"])
    assert fixed.tolist() == [model.price(bermudan, moved(rate)).npv for rate in rates]
    shown = oi.rate_ladder(bermudan, market, rates, model=model, measure="vega")
    assert shown[0] == model.price(bermudan, market).vega
    both = {"curve_shifts": {"ESTR": rates}, "swaption_volatility_shifts": {"ESTR": rises}}
    found = oi.scenarios(bermudan, market, **both, model=fit)
    assert found[1] == fit(moved(0.01, 0.001)).model.price(bermudan, moved(0.01, 0.001)).npv
    grid = oi.rate_ladder(bermudan, market, rates, rises, model=lambda m: fit(m).model)
    assert np.diagonal(grid) == pytest.approx(found, rel=1e-12)
    same = oi.scenarios(payer, market, curve_shifts={"ESTR": rates}, model=model)
    assert same[2] == model.price(payer, moved(-0.005)).npv

    schedule = oi.Schedule(date(2025, 9, 15), date(2033, 9, 15), step="1Y")
    bond = oi.Bond.fixed_rate(0.03, schedule, discount_curve="ESTR")
    bond = oi.CallableBond(bond, calls={date(2029, 9, 15): 100.0})
    prices = oi.rate_ladder(bond, market, rates, model=model)
    assert prices[1] < prices[0] < prices[2]
    fitted = oi.rate_ladder(bond, market, rates, rises, index="ESTR", model=fit)
    assert fitted.shape == (3, 3) and fitted[0, 1] < fitted[0, 0]
    assert oi.rate_ladder(swap, market, rates)[0] == swap.price(market).npv

    for bad, message in (
        (lambda: oi.scenarios(bermudan, market, curve_shifts={"ESTR": rates}), "needs a model"),
        (lambda: oi.scenarios(bermudan, market, **both, model=model), "give a function"),
        (lambda: oi.scenarios(payer, market, **both, model=0.03), "must be a HullWhite"),
        (lambda: oi.scenarios(payer, market, **both, model=fit, simulation=oi.MonteCarlo()), "not both"),
        (lambda: oi.rate_ladder(bermudan, market, rates, rises, model=model), "give a function"),
        (lambda: oi.rate_ladder(bermudan, market, rates, model=lambda m: 3), "function for the model"),
        (lambda: oi.rate_ladder(bond, market, rates, rises, model=fit), "give the index"),
        (lambda: oi.rate_ladder(swap, market, rates, measure="delta"), "npv"),
        (lambda: oi.rate_ladder(swap, market, rates, model=model), "a HullWhite model values"),
        (lambda: oi.rate_ladder(payer, market, rates, measure="theta"), "theta"),
        (lambda: oi.rate_ladder(payer, market, rates, curves=["SOFR"]), "SOFR"),
    ):
        with pytest.raises(oi.OxiItoError, match=message):
            bad()

    futures = oi.Market(as_of).with_ois_curve("SOFR", {"FUT-2026-06": 96.4, "2Y": 0.0352})
    quotes = futures.with_curve_shift("SOFR", 0.001).quotes("SOFR")
    assert quotes == pytest.approx({"FUT-2026-06": 96.3, "2Y": 0.0362})


def test_callable_bonds():
    as_of = date(2026, 3, 16)
    sofr = {"1Y": 0.036, "10Y": 0.038}
    market = oi.Market(as_of).with_ois_curve("SOFR", sofr)
    schedule = oi.Schedule(date(2025, 9, 15), date(2033, 9, 15), step="6M")
    bond = oi.Bond.fixed_rate(0.05, schedule, discount_curve="SOFR", face=1e6)
    calls = {date(year, 9, 15): 100.0 for year in range(2028, 2033)}
    model = oi.HullWhite(reversion=0.03, volatility=0.01)
    plain = bond.price(market)
    callable_ = oi.CallableBond(bond, calls=calls, notice_days=30)
    value = model.price(callable_, market)
    assert isinstance(value, oi.CallableBondValue)
    assert value.clean_price < value.plain_clean_price == pytest.approx(plain.clean_price)
    assert value.accrued == plain.accrued and value.settlement == plain.settlement
    assert value.dirty_price == pytest.approx(value.clean_price + value.accrued)
    assert value.vega < 0 and value.convexity < 0 < value.duration
    assert value.duration == pytest.approx(-value.delta / value.npv)
    assert value.gamma < 0 and value.by_reversion > 0
    puttable = oi.CallableBond(bond, puts=dict.fromkeys(calls, 105.0))
    assert model.price(puttable, market).clean_price > plain.clean_price
    assert "CallableBond(2033-09-15, 5 calls, 0 puts)" == repr(callable_)
    assert "clean_price=" in repr(value) and callable_.bond.face == 1e6

    spread = model.option_adjusted_spread(callable_, market, 101.0, frequency=2)
    moved = bond.with_z_spread(spread, frequency=2)
    moved = oi.CallableBond(moved, calls=calls, notice_days=30)
    assert model.price(moved, market).clean_price == pytest.approx(101.0, abs=1e-9)
    slopes = model.quote_sensitivities(callable_, market, "SOFR")
    up, down = (
        model.price(callable_, market.with_quote("SOFR", "10Y", 0.038 + move)).npv
        for move in (1e-5, -1e-5)
    )
    assert slopes["10Y"] == pytest.approx((up - down) / 2e-5, rel=1e-5)
    with pytest.raises(oi.InvalidInputError, match="cannot end early"):
        oi.CallableBond(bond, calls={date(2034, 1, 2): 100.0})


def test_hull_white():
    data = json.loads((ROOT / "fixtures/hull_white.json").read_text())["data"]
    as_of = date.fromisoformat(data["as_of"])
    estr = {"1Y": 0.0201, "5Y": 0.0232, "30Y": 0.0270}
    market = oi.Market(as_of).with_ois_curve("ESTR", estr)
    model = oi.HullWhite(reversion=0.03, volatility=0.009)
    terms = {"index": "ESTR", "trade_date": as_of, "fixed_rate": 0.025, "notional": 1e6}
    payer = oi.Swaption.from_tenors("5Y", "10Y", **terms)
    receiver = oi.Swaption.from_tenors("5Y", "10Y", receive_fixed=True, **terms)
    value = model.price(payer, market)
    swap = oi.OvernightSwap.from_tenor(
        "10Y", index="ESTR", start=payer.start, fixed_rate=0.025, notional=1e6
    )
    assert value.npv - model.price(receiver, market).npv == pytest.approx(
        swap.price(market).npv, abs=1e-6
    )
    assert value.vega > 0 and value.gamma > 0
    slopes = model.quote_sensitivities(payer, market, "ESTR")
    assert list(slopes) == list(estr)
    bumped = oi.Market(as_of).with_ois_curve("ESTR", {**estr, "5Y": 0.0232 + 1e-6})
    change = (model.price(payer, bumped).npv - value.npv) / 1e-6
    assert slopes["5Y"] == pytest.approx(change, rel=1e-4)
    assert model.volatility_sensitivities(payer, market) == pytest.approx([value.vega])

    # Volatilities that change over time.
    steps = {date(2028, 3, 16): 0.011, date(2040, 3, 16): 0.008}
    stepped = oi.HullWhite(reversion=0.03, volatility=steps)
    assert stepped.volatilities == [0.011, 0.008] and stepped.changes == [date(2028, 3, 16)]
    parts = stepped.volatility_sensitivities(payer, market)
    assert sum(parts) == pytest.approx(stepped.price(payer, market).vega)
    assert "0.011 until 2028-03-16, 0.008 then" in repr(stepped)
    assert repr(model) == "HullWhite(reversion=0.03, volatility=0.009)"
    assert model == oi.HullWhite(reversion=0.03, volatility=0.009) != stepped

    # Options on bonds: a call less a put is worth the bond less the strike.
    dates = {"expiry": date(2028, 3, 16), "maturity": date(2033, 3, 16)}
    call, put = (
        model.bond_option(market, curve="ESTR", kind=kind, strike=0.87, **dates)
        for kind in ("call", "put")
    )
    discount = [market.discount("ESTR", d) for d in dates.values()]
    assert call - put == pytest.approx(discount[1] - 0.87 * discount[0], abs=1e-15)
    days = {"date": dates["expiry"], "maturity": dates["maturity"]}
    later = model.future_discount(market, curve="ESTR", **days)
    assert later == pytest.approx(discount[1] / discount[0], rel=0.01)
    assert model.rate_deviation(as_of, date(2027, 3, 16)) == pytest.approx(0.00887, abs=1e-5)
    future = oi.RateFuture("ESTR", "2029-03")
    assert 0 < model.futures_convexity(future, market) < 0.001

    # Fits.
    market = market.with_swaption_volatility("ESTR", 0.0078)
    swaptions = [
        oi.Swaption.from_tenors(expiry, length, index="ESTR", trade_date=as_of).at_the_money(market)
        for expiry, length in [("1Y", "9Y"), ("3Y", "7Y"), ("5Y", "5Y")]
    ]
    fit = oi.fit_hull_white(swaptions, market, reversion=0.03, volatility="by_expiry")
    assert fit.converged and fit.largest_error < 1e-9 and fit.at_limits == []
    assert fit.model.reversion == 0.03 and len(fit.model.volatilities) == 3
    for swaption in swaptions:
        found = fit.model.price(swaption, market).npv
        assert found == pytest.approx(swaption.price(market).npv, rel=1e-8)
    assert [q.expiry for q in fit.quotes] == [s.expiry for s in swaptions]
    assert fit.quotes[0].quoted == pytest.approx(0.0078)
    assert "HullWhiteFit(model=HullWhite(" in repr(fit) and "FittedOption(" in repr(fit.quotes[0])

    market = market.with_caplet_volatility("ESTR", 0.0085)
    cap = oi.CapFloor.from_tenor("3Y", index="ESTR", trade_date=as_of, cap=0.024)
    fit = oi.fit_hull_white([cap, *swaptions], market, weights="vega", reversion=(0.0, 0.5))
    assert list(fit.uncertainty(1e-4)) == ["Reversion", "Volatility"]
    assert fit.largest_error < 1e-3 and 0 <= fit.model.reversion <= 0.5
    dated = oi.fit_hull_white([cap, *swaptions], market, volatility=[date(2028, 3, 16)])
    assert dated.error <= fit.error * 2 and len(dated.model.volatilities) == 2
    with pytest.raises(oi.InvalidInputError, match="cannot determine"):
        oi.fit_hull_white(swaptions, market, volatility="by_expiry")
    with pytest.raises(oi.InvalidInputError, match="by_expiry"):
        oi.fit_hull_white(swaptions, market, volatility="often")
    par_yield = oi.Swaption.from_tenors("5Y", "10Y", settlement="par_yield", **terms)
    with pytest.raises(oi.UnsupportedError):
        model.price(par_yield, market)


def test_sabr():
    data = json.loads((ROOT / "fixtures/sabr.json").read_text())["data"]
    names = ("alpha", "beta", "nu", "rho", "shift")
    for case in data["formulas"][::5]:
        model = oi.Sabr(**{name: case[name] for name in names})
        for kind in ("normal", "lognormal"):
            if min(case[kind]) > 0:
                found = model.smile(case["forward"], np.array(case["strikes"]), case["years"], kind=kind)
                assert found == pytest.approx(case[kind], rel=1e-8)
    for case in data["grid"]:
        model = oi.Sabr(**{name: case[name] for name in names[:4]}, grid=True)
        f, strike, years = case["forward"], case["strikes"][4], case["years"]
        volatility = model.volatility(f, strike, years)
        price = oi.bachelier_price("call", f, strike, volatility, years)
        assert price == pytest.approx(case["values"][4], rel=2e-4)

    # One smile.
    model = oi.Sabr.from_at_the_money(
        0.0080, forward=0.025, years=5, beta=0.5, nu=0.4, rho=-0.2, shift=0.03
    )
    assert model.volatility(0.025, 0.025, 5) == pytest.approx(0.0080, rel=1e-14)
    assert (model.beta, model.nu, model.rho, model.shift, model.grid) == (0.5, 0.4, -0.2, 0.03, False)
    strikes = [0.0, 0.01, 0.02, 0.025, 0.03, 0.05]
    smile = dict(zip(strikes, model.smile(0.025, strikes, 5)))
    for given in ({}, {"weights": "vega"}, {"exact_at_the_money": True}, {"weights": [1, 1, 0, 1, 2, 1]}):
        fit = oi.fit_sabr(smile, forward=0.025, years=5, beta=0.5, shift=0.03, **given)
        assert fit.converged and fit.error < 1e-10 and fit.largest_error < 1e-9
        assert fit.model.alpha == pytest.approx(model.alpha, rel=1e-7)
        assert fit.model.rho == pytest.approx(-0.2, abs=1e-6)
    assert (fit.forward, fit.years, fit.at_limits) == (0.025, 5, [])
    ((low, high, probability),) = fit.negative_probabilities  # close to the lowest rate
    assert -0.03 < low < high < -0.02 and -0.02 < probability < 0
    assert fit.quotes[2].weight == 0
    assert fit.quotes[1].fitted == pytest.approx(fit.quotes[1].quoted)
    assert set(fit.uncertainty(1e-5)) == {"ALPHA", "BETA", "NU", "RHO"}
    lognormal = dict(zip(strikes, model.smile(0.025, strikes, 5, kind="lognormal")))
    fit = oi.fit_sabr(lognormal, forward=0.025, years=5, shift=0.03, kind="lognormal")
    assert fit.model.nu == pytest.approx(0.4, abs=1e-6)
    bad = oi.Sabr(alpha=0.35, beta=0.25, nu=1, rho=-0.1)
    ((low, high, probability),) = bad.negative_probabilities(1.0, 1.0)
    assert low < high < 0.2 and probability < -0.01
    assert repr(bad) == "Sabr(alpha=0.35, beta=0.25, nu=1, rho=-0.1, shift=0, grid=False)"
    assert bad == oi.Sabr(alpha=0.35, beta=0.25, nu=1, rho=-0.1)

    # Markets with models, and models fitted to markets.
    today = date(2026, 3, 16)
    rates = oi.Market(today).with_ois_curve("SOFR", {"1Y": 0.037, "30Y": 0.036})
    caps = rates.with_caplet_volatility("SOFR", {date(2027, 3, 16): model, date(2030, 3, 18): model})
    labels = ["2027-03-16 ALPHA", "2027-03-16 NU", "2027-03-16 RHO"]
    assert list(caps.caplet_volatility_quotes("SOFR"))[:3] == labels
    found = caps.caplet_volatility("SOFR", date(2028, 3, 16), 0.04, 0.036)
    assert found == pytest.approx(model.volatility(0.036, 0.04, 731 / 365), rel=1e-13)
    with pytest.raises(oi.InvalidInputError, match="forward rate"):
        caps.caplet_volatility("SOFR", date(2028, 3, 16), 0.04)
    cap = oi.CapFloor.from_tenor("3Y", index="SOFR", trade_date=today, cap=0.04, notional=1e6)
    slopes = cap.volatility_sensitivities(caps)
    assert slopes["SHIFT"] == pytest.approx(cap.price(caps).vega)
    # Quoted at the strike of the cap, where a straight line between others would be too high.
    near = {k: model.volatility(0.036, k, 3) for k in (0.0, 0.01, 0.02, 0.03, 0.04, 0.05)}
    quoted = rates.with_caplet_volatility(
        "SOFR", {d: near for d in (date(2027, 3, 16), date(2030, 3, 18))}
    )
    fit = quoted.fit_sabr_caps("SOFR", shift=0.03, period="3M")
    assert list(fit.smiles) == ["2027-03-16", "2030-03-18"] and fit.largest_error < 1e-5
    assert cap.price(fit.market).npv == pytest.approx(cap.price(quoted).npv, rel=0.005)

    table = {"1Y": {"5Y": 0.0095, "10Y": 0.0091}, "5Y": {"5Y": 0.0088, "10Y": 0.0085}}
    bend = {"ATM-100": 0.0008, "ATM-50": 0.0003, "ATM+50": 0.0002, "ATM+100": 0.0006}
    swaps = rates.with_swaption_volatility(
        "SOFR", table, smiles={"1Y": {"10Y": bend}, "5Y": {"10Y": bend}}
    )
    fit = swaps.fit_sabr_swaptions("SOFR", shift=0.03)
    assert list(fit.smiles) == ["1Y 10Y", "5Y 10Y"] and fit.largest_error < 2e-4
    option = oi.Swaption.from_tenors("5Y", "5Y", index="SOFR", trade_date=today).at_the_money(rates)
    assert option.price(fit.market).volatility == pytest.approx(0.0088, rel=1e-12)
    given = rates.with_swaption_volatility(
        "SOFR", {"1Y": {"5Y": model}, date(2031, 3, 17): {"5Y": model}}, kind="lognormal"
    )
    assert list(given.swaption_volatility_quotes("SOFR"))[3] == "2031-03-17 5Y ALPHA"
    found = given.swaption_volatility("SOFR", option.expiry, "5Y", 0.03, 0.036)
    years = (option.expiry - today).days / 365
    assert found == pytest.approx(model.volatility(0.036, 0.03, years, kind="lognormal"), rel=1e-13)

    with pytest.raises(oi.InvalidInputError, match="same beta"):
        rates.with_swaption_volatility("SOFR", {"1Y": {"5Y": model, "10Y": bad}})
    with pytest.raises(oi.InvalidInputError, match="weights"):
        oi.fit_sabr(smile, forward=0.025, years=5, shift=0.03, weights="all")
    with pytest.raises(oi.InvalidInputError, match="at least 3"):
        oi.fit_sabr({0.02: 0.008, 0.03: 0.008}, forward=0.025, years=5)
