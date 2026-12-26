# SPDX-License-Identifier: BSD-3-Clause
"""Generate the JSON fixtures from QuantLib-Python.

Usage: python tools/generate_fixtures.py [--check]

With --check, compare against the committed files instead of writing them.
Numbers may differ by 1e-12 relative, which allows for platform libm changes.
"""

import json
import math
import pathlib
import sys

import QuantLib as ql

PINNED = "1.44.1"
OUT = pathlib.Path(__file__).resolve().parent.parent / "fixtures"

# Quotes from QuantLib's test-suite/overnightindexedswap.cpp, in percent.
DEPOSITS = [(0, "1D", 1.10), (1, "1D", 1.10)]
SWAPS = [
    ("1W", 1.245), ("2W", 1.269), ("3W", 1.277), ("1M", 1.281), ("2M", 1.18),
    ("3M", 1.143), ("4M", 1.125), ("5M", 1.116), ("6M", 1.111), ("7M", 1.109),
    ("8M", 1.111), ("9M", 1.117), ("10M", 1.129), ("11M", 1.141), ("12M", 1.153),
    ("15M", 1.218), ("18M", 1.308), ("21M", 1.407), ("2Y", 1.510), ("3Y", 1.916),
    ("4Y", 2.254), ("5Y", 2.523), ("6Y", 2.746), ("7Y", 2.934), ("8Y", 3.092),
    ("9Y", 3.231), ("10Y", 3.380), ("11Y", 3.457), ("12Y", 3.544), ("15Y", 3.702),
    ("20Y", 3.703), ("25Y", 3.541), ("30Y", 3.369),
]
TODAY = ql.Date(5, 2, 2009)
TARGET = ql.TARGET()


def calendar():
    """TARGET weekday holidays, and business-day adjustment samples."""
    first, last = ql.Date(1, 1, 1990), ql.Date(31, 12, 2100)
    return {
        "from": first.ISO(),
        "to": last.ISO(),
        "weekday_holidays": [d.ISO() for d in TARGET.holidayList(first, last)],
    }


def schedules():
    """Backward schedules, including end-of-month and short first periods."""
    cases = []
    starts = [(9, 2, 2009), (27, 2, 2009), (31, 1, 2012), (29, 2, 2024), (30, 6, 2026), (15, 8, 2025)]
    for start in starts:
        start = TARGET.adjust(ql.Date(*start))
        for length in ("1W", "5M", "1Y", "18M", "10Y", "30Y"):
            for step in ("1Y", "6M", "3M"):
                eom = TARGET.isEndOfMonth(start)
                end = start + ql.Period(length)
                if eom and ql.Period(length).units() != ql.Weeks:
                    end = TARGET.endOfMonth(end)
                mf = ql.ModifiedFollowing
                dates = ql.Schedule(start, end, ql.Period(step), TARGET, mf, mf,
                                    ql.DateGeneration.Backward, eom)
                cases.append({"start": start.ISO(), "end": end.ISO(), "step": step,
                              "end_of_month": eom, "dates": [d.ISO() for d in dates]})
    return cases


def helpers(quotes, lag):
    """Curve inputs matching QuantLib's own bootstrap test."""
    result = []
    e3m = ql.Euribor3M()
    for (days, tenor, _), q in zip(DEPOSITS, quotes):
        result.append(ql.DepositRateHelper(
            ql.QuoteHandle(q), ql.Period(tenor), days, e3m.fixingCalendar(),
            e3m.businessDayConvention(), e3m.endOfMonth(), e3m.dayCounter()))
    for (tenor, _), q in zip(SWAPS, quotes[len(DEPOSITS):]):
        result.append(ql.OISRateHelper(2, ql.Period(tenor), ql.QuoteHandle(q), ql.Estr(),
                                       telescopicValueDates=False, paymentLag=lag))
    return result


def swap_result(swap):
    """The outputs oxi-ito reproduces."""
    return {
        "npv": swap.NPV(), "fair_rate": swap.fairRate(), "fair_spread": swap.fairSpread(),
        "fixed_leg_npv": swap.fixedLegNPV(), "overnight_leg_npv": swap.overnightLegNPV(),
        "fixed_leg_bps": swap.fixedLegBPS(), "overnight_leg_bps": swap.overnightLegBPS(),
    }


def make(handle, index, start, tenor, rate, spread=0.0, lag=0, receive=False, nominal=1e6):
    """Build a standard annual swap."""
    return ql.MakeOIS(ql.Period(tenor), index, rate, ql.Period(0, ql.Days), effectiveDate=start,
                      nominal=nominal, overnightLegSpread=spread, paymentLag=lag,
                      receiveFixed=receive, discountingTermStructure=handle)


def flat():
    """The cached-value case from QuantLib's test suite."""
    ql.Settings.instance().evaluationDate = TODAY
    spot = TARGET.advance(TODAY, 2, ql.Days)
    handle = ql.YieldTermStructureHandle(ql.FlatForward(spot, 0.05, ql.Actual360()))
    rate = math.exp(0.05) - 1
    swap = make(handle, ql.Estr(handle), spot, "1Y", rate, nominal=100.0)
    return {"as_of": TODAY.ISO(), "reference": spot.ISO(), "curve_rate": 0.05, "fixed_rate": rate,
            "notional": 100.0, "tenor": "1Y", "result": swap_result(swap)}


def bootstrap():
    """Curve nodes, swap values and bumped sensitivities on the 35-input curve."""
    ql.Settings.instance().evaluationDate = TODAY
    lag = 2
    rates = [r / 100 for _, _, r in DEPOSITS] + [r / 100 for _, r in SWAPS]
    quotes = [ql.SimpleQuote(r) for r in rates]
    curve = ql.PiecewiseLogLinearDiscount(
        TODAY, helpers(quotes, lag), ql.Actual365Fixed(),
        ql.IterativeBootstrap(1.0e-14))
    handle = ql.YieldTermStructureHandle(curve)
    index = ql.Estr(handle)
    index.clearFixings()
    spot = TARGET.advance(TODAY, 2, ql.Days)
    swaps = []

    # Seasoned swaps need a fixing for every past business day.
    fixing_dates = TARGET.businessDayList(ql.Date(1, 7, 2008), TODAY - 1)
    fixings = [(d.ISO(), 0.02 + 1e-5 * i) for i, d in enumerate(fixing_dates)]
    index.addFixings(list(fixing_dates), [v for _, v in fixings])

    cases = [
        (spot, "10Y", 0.03, 0.0, 0, False), (spot, "10Y", 0.03, 0.001, 2, True),
        (spot, "18M", 0.012, 0.0, 1, False), (spot, "30Y", 0.034, -0.002, 2, False),
        (ql.Date(15, 8, 2008), "5Y", 0.025, 0.0, 2, False),
        (ql.Date(29, 8, 2008), "2Y", 0.02, 0.0005, 0, True),
        (TODAY, "1Y", 0.011, 0.0, 0, False),
    ]
    for start, tenor, rate, spread, lag_, receive in cases:
        swap = make(handle, index, start, tenor, rate, spread, lag_, receive)
        swaps.append({
            "start": start.ISO(), "tenor": tenor, "fixed_rate": rate, "spread": spread,
            "payment_lag": lag_, "receive_fixed": receive, "notional": 1e6,
            "result": swap_result(swap),
        })
    nodes = [(d.ISO(), v) for d, v in curve.nodes()]
    return {
        "as_of": TODAY.ISO(), "payment_lag": lag,
        "deposits": [list(d[:2]) + [r] for d, r in zip(DEPOSITS, rates)],
        "swaps": [[t, r] for (t, _), r in zip(SWAPS, rates[len(DEPOSITS):])],
        "nodes": nodes, "fixings": fixings, "priced": swaps,
    }


def close(a, b):
    """Compare nested JSON values, allowing tiny numeric noise."""
    if isinstance(a, dict) and isinstance(b, dict):
        return a.keys() == b.keys() and all(close(a[k], b[k]) for k in a)
    if isinstance(a, list) and isinstance(b, list):
        return len(a) == len(b) and all(map(close, a, b))
    if isinstance(a, float) and isinstance(b, float):
        return math.isclose(a, b, rel_tol=1e-12, abs_tol=1e-9)
    return a == b


def main():
    """Write or check every fixture file."""
    if ql.__version__ != PINNED:
        sys.exit(f"need QuantLib {PINNED}, found {ql.__version__}")
    stale = []
    for build in (calendar, schedules, flat, bootstrap):
        path = OUT / f"{build.__name__}.json"
        data = {"quantlib_version": ql.__version__, "script": "tools/generate_fixtures.py",
                "data": build()}
        data = json.loads(json.dumps(data))
        if "--check" in sys.argv:
            if not close(json.loads(path.read_text()), data):
                stale.append(path.name)
        else:
            path.write_text(json.dumps(data, indent=1) + "\n")
    if stale:
        sys.exit("fixtures differ: " + ", ".join(stale))
    print("fixtures ok")


if __name__ == "__main__":
    main()
