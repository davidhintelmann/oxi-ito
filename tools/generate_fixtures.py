# SPDX-License-Identifier: BSD-3-Clause
"""Generate the JSON fixtures from QuantLib-Python.

Usage: python tools/generate_fixtures.py [--check]

With --check, compare against the committed files instead of writing them.
Numbers may differ by 1e-12 relative, which allows for platform libm changes. Those in
LOOSER may differ by more.
"""

import json
import math
import pathlib
import random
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


CALENDARS = {
    "TARGET": TARGET,
    "US": ql.UnitedStates(ql.UnitedStates.Settlement),
    "US-FED": ql.UnitedStates(ql.UnitedStates.FederalReserve),
    "US-GOVT": ql.UnitedStates(ql.UnitedStates.GovernmentBond),
    "US-SOFR": ql.UnitedStates(ql.UnitedStates.SOFR),
    "NYSE": ql.UnitedStates(ql.UnitedStates.NYSE),
    "CA": ql.Canada(ql.Canada.Settlement),
    "TSX": ql.Canada(ql.Canada.TSX),
    "UK": ql.UnitedKingdom(ql.UnitedKingdom.Settlement),
    "DE": ql.Germany(ql.Germany.Settlement),
    "FRANKFURT": ql.Germany(ql.Germany.FrankfurtStockExchange),
    "XETRA": ql.Germany(ql.Germany.Xetra),
    "EUREX": ql.Germany(ql.Germany.Eurex),
    "EUWAX": ql.Germany(4),  # Euwax, which QuantLib-Python does not name
    "FR": ql.France(ql.France.Settlement),
    "PARIS": ql.France(ql.France.Exchange),
    "JP": ql.Japan(),
    "CH": ql.Switzerland(),
}
CALENDARS["US+UK"] = ql.JointCalendar(CALENDARS["US"], CALENDARS["UK"], ql.JoinHolidays)
CONVENTIONS = {
    "unadjusted": ql.Unadjusted, "following": ql.Following, "preceding": ql.Preceding,
    "modified_following": ql.ModifiedFollowing, "modified_preceding": ql.ModifiedPreceding,
}


def calendars():
    """Weekday holidays of every calendar as "MMDD" lists, by year."""
    result = {}
    for name, calendar in CALENDARS.items():
        years = {str(y): [] for y in range(1901, 2200)}
        # holidayList cannot reach QuantLib's last date, a Tuesday.
        last = ql.Date(31, 12, 2199)
        closed = list(calendar.holidayList(ql.Date(1, 1, 1901), last - 1))
        for d in closed + ([] if calendar.isBusinessDay(last) else [last]):
            years[str(d.year())].append(f"{d.month():02}{d.dayOfMonth():02}")
        result[name] = {y: " ".join(days) for y, days in years.items()}
    return result


def day_counts():
    """Year fractions, with and without a reference period."""
    aa, t = ql.ActualActual, ql.Thirty360
    counters = {
        "ACT/360": ql.Actual360(), "ACT/365F": ql.Actual365Fixed(),
        "ACT/ACT ISDA": aa(aa.ISDA), "ACT/ACT ISMA": aa(aa.ISMA),
        "30/360 US": t(t.USA), "30/360": t(t.BondBasis), "30E/360": t(t.European),
    }
    rng = random.Random(1)
    days = [ql.Date(*d) for d in (
        (28, 2, 2023), (28, 2, 2024), (29, 2, 2024), (1, 3, 2024), (30, 1, 2024), (31, 1, 2024),
        (30, 8, 2024), (31, 8, 2024), (31, 12, 2024), (1, 1, 2025), (28, 2, 2025), (31, 3, 2025))]
    pairs = [(a, b) for a in days for b in days]
    first = ql.Date(1, 1, 1990)
    pairs += [(first + rng.randrange(20000), first + rng.randrange(20000)) for _ in range(150)]
    plain = [[a.ISO(), b.ISO(), {n: c.yearFraction(a, b) for n, c in counters.items()}]
             for a, b in pairs]
    # Coupon periods with accruals inside, before and across them.
    referenced = []
    isma = counters["ACT/ACT ISMA"]
    for months in (1, 3, 6, 12):
        for _ in range(60):
            start = first + rng.randrange(15000)
            end = start + ql.Period(months, ql.Months)
            a = start + rng.randrange(-40 * months, 30 * months)
            b = a + rng.randrange(1, 90 * months)
            try:
                value = isma.yearFraction(a, b, start, end)
            except RuntimeError:
                value = None
            referenced.append([a.ISO(), b.ISO(), start.ISO(), end.ISO(), value])
    return {"plain": plain, "referenced": referenced}


def advances():
    """Tenor steps on several calendars and conventions."""
    rng = random.Random(2)
    cases = []
    names = ["TARGET", "US-GOVT", "UK", "JP", "US+UK"]
    for i in range(400):
        name, (rule, convention) = rng.choice(names), rng.choice(list(CONVENTIONS.items()))
        date = ql.Date(1, 1, 2000) + rng.randrange(15000)
        if i % 3 == 0:
            date = ql.Date.endOfMonth(date)
        tenor = f"{rng.randrange(-24, 25)}{rng.choice('DWMY')}"
        eom = rng.random() < 0.5
        moved = CALENDARS[name].advance(date, ql.Period(tenor), convention, eom)
        cases.append([name, date.ISO(), tenor, rule, eom, moved.ISO()])
    return cases


def general_schedules():
    """Forward and backward schedules with stubs and mixed conventions."""
    rng = random.Random(3)
    rules = {"forward": ql.DateGeneration.Forward, "backward": ql.DateGeneration.Backward}
    cases = []
    while len(cases) < 400:
        name = rng.choice(["NONE", "TARGET", "US-GOVT", "UK", "JP"])
        calendar = ql.NullCalendar() if name == "NONE" else CALENDARS[name]
        start = ql.Date(1, 1, 2000) + rng.randrange(9000)
        if rng.random() < 0.3:
            start = ql.Date.endOfMonth(start)
        end = start + rng.randrange(20, 2500)
        if rng.random() < 0.3:
            end = ql.Date.endOfMonth(end)
        step = rng.choice(["1M", "3M", "6M", "1Y", "4W", "28D"])
        rule, eom = rng.choice(list(rules)), rng.random() < 0.5
        convention, last = rng.choice(list(CONVENTIONS)), rng.choice(list(CONVENTIONS))
        first = start + rng.randrange(1, 300) if rng.random() < 0.3 else None
        penultimate = end - rng.randrange(1, 300) if rng.random() < 0.3 else None
        if first and first >= (penultimate or end) or penultimate and penultimate <= start:
            continue
        try:
            made = ql.Schedule(start, end, ql.Period(step), calendar, CONVENTIONS[convention],
                               CONVENTIONS[last], rules[rule], eom, first or ql.Date(),
                               penultimate or ql.Date())
        except RuntimeError:
            continue
        dates = list(made)
        cases.append({
            "calendar": name, "start": start.ISO(), "end": end.ISO(), "step": step,
            "direction": rule, "end_of_month": eom, "convention": convention,
            "end_convention": last, "first": first and first.ISO(),
            "next_to_last": penultimate and penultimate.ISO(),
            "dates": " ".join(d.ISO() for d in dates),
            "regular": "".join("ny"[made.isRegular(i)] for i in range(1, len(dates))),
        })
    return cases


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


OVERNIGHT = {
    # name: class, calendar, deposit-free swap quotes, payment lag, payment step
    "ESTR": (ql.Estr, "TARGET", 0.0193, 1, "1Y"),
    "SOFR": (ql.Sofr, "US-SOFR", 0.0365, 2, "1Y"),
    "SONIA": (ql.Sonia, "UK", 0.0372, 0, "1Y"),
    "TONA": (ql.Tonar, "JP", 0.0073, 2, "1Y"),
    "SARON": (ql.Saron, "CH", -0.0004, 2, "1Y"),
    "CORRA": (ql.Corra, "CA", 0.0225, 1, "6M"),
}
ACCRUALS = [  # averaging, lookback, lockout, observation shift
    ("compounded", 0, 0, False), ("simple", 0, 0, False), ("compounded", 2, 0, False),
    ("compounded", 5, 0, True), ("compounded", 0, 2, False), ("compounded", 3, 1, False),
    ("compounded", 2, 2, True),
]


def accrual_arguments(averaging, lookback, lockout, shift):
    """QuantLib's names for the ways of averaging overnight rates."""
    simple = averaging == "simple"
    result = {"averagingMethod": ql.RateAveraging.Simple if simple else ql.RateAveraging.Compound,
              "lockoutDays": lockout, "applyObservationShift": shift}
    return result | ({"lookbackDays": lookback} if lookback else {})


def accrual_json(accrual):
    """The same choices under oxi-ito's names."""
    return dict(zip(("averaging", "lookback", "lockout", "observation_shift"), accrual))


def indexes():
    """Conventions, dates and forecasts of every index."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    handle = ql.YieldTermStructureHandle(ql.FlatForward(today, 0.03, ql.Actual365Fixed()))
    made = {name: entry[0](handle) for name, entry in OVERNIGHT.items()}
    made |= {f"EURIBOR-{t}": ql.Euribor(ql.Period(t), handle) for t in ("1W", "1M", "3M", "6M", "12M")}
    rng = random.Random(4)
    result = {}
    for name, index in made.items():
        index.clearFixings()
        calendar, days = index.fixingCalendar(), []
        while len(days) < 60:
            d = today + rng.randrange(1, 4000)
            d = ql.Date.endOfMonth(d) if rng.random() < 0.3 else d
            if calendar.isBusinessDay(d):
                value = index.valueDate(d)
                days.append([d.ISO(), value.ISO(), index.maturityDate(value).ISO(), index.fixing(d)])
        result[name] = {"currency": index.currency().code(), "dates": days,
                        "day_count": {"Actual/360": "ACT/360",
                                      "Actual/365 (Fixed)": "ACT/365F"}[index.dayCounter().name()]}
    return {"as_of": today.ISO(), "curve_rate": 0.03, "indexes": result}


def overnight():
    """Curves in six currencies, and swaps with every way of averaging."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    markets = []
    for name, (family, calendar, level, lag, step) in OVERNIGHT.items():
        calendar = CALENDARS[calendar]
        quotes = [[t, round(level + 0.0007 * i, 6)]
                  for i, t in enumerate(("1M", "3M", "6M", "1Y", "18M", "2Y", "5Y", "10Y"))]
        past = list(calendar.businessDayList(ql.Date(1, 8, 2025), today - 1))
        fixings = [[d.ISO(), round(level + 1e-4 * math.sin(i), 8)] for i, d in enumerate(past)]
        family().clearFixings()
        family().addFixings(past, [v for _, v in fixings])
        # A plain curve for each index, and curves quoted on other averages for one.
        for accrual in ACCRUALS if name == "SOFR" else ACCRUALS[:1]:
            spot = {"SONIA": 0, "CORRA": 1}.get(name, 2)
            options = accrual_arguments(*accrual)
            helpers_ = [ql.OISRateHelper(
                spot, ql.Period(t), ql.QuoteHandle(ql.SimpleQuote(r)), family(), paymentLag=lag,
                paymentFrequency=ql.Period(step).frequency(), **options) for t, r in quotes]
            curve = ql.PiecewiseLogLinearDiscount(
                today, helpers_, ql.Actual365Fixed(), ql.IterativeBootstrap(1.0e-14))
            handle = ql.YieldTermStructureHandle(curve)
            index = family(handle)
            nodes = [[d.ISO(), v] for d, v in curve.nodes()]
            swaps = []
            start = calendar.advance(today, spot, ql.Days)
            seasoned = calendar.adjust(ql.Date(15, 9, 2025))
            for used in ACCRUALS if accrual == ACCRUALS[0] else [accrual]:
                for begin, tenor in ((start, "18M"), (seasoned, "2Y"), (today, "3M")):
                    swap = ql.MakeOIS(
                        ql.Period(tenor), index, level, ql.Period(0, ql.Days), effectiveDate=begin,
                        nominal=1e6, overnightLegSpread=0.001, paymentLag=lag,
                        paymentFrequency=ql.Period(step).frequency(),
                        discountingTermStructure=handle, **accrual_arguments(*used))
                    swaps.append({"start": begin.ISO(), "tenor": tenor, "accrual": accrual_json(used),
                                  "result": swap_result(swap)})
            markets.append({"index": name, "payment_lag": lag, "step": step, "quotes": quotes,
                            "accrual": accrual_json(accrual), "fixings": fixings, "nodes": nodes,
                            "fixed_rate": level, "spread": 0.001, "swaps": swaps})
    return {"as_of": today.ISO(), "notional": 1e6, "markets": markets}


INTERPOLATIONS = {
    "flat_forward": ql.PiecewiseLogLinearDiscount,
    "linear_zero": ql.PiecewiseLinearZero,
    "monotone_cubic": ql.PiecewiseLogCubicDiscount,
}
TERM_SWAPS = [["2Y", 0.0223], ["3Y", 0.0231], ["5Y", 0.0245], ["7Y", 0.0257], ["10Y", 0.0271],
              ["15Y", 0.0284], ["20Y", 0.0287], ["30Y", 0.0281]]
CURVES = [
    # index, quotes, convexity adjustments, whether to discount on ESTR
    ("ESTR", [["ON", 0.0193], ["1M", 0.0194], ["3M", 0.0195], ["6M", 0.0197], ["1Y", 0.0201],
              ["2Y", 0.0208], ["3Y", 0.0215], ["5Y", 0.0229], ["7Y", 0.0241], ["10Y", 0.0256],
              ["15Y", 0.0270], ["20Y", 0.0274], ["30Y", 0.0268]], {}, False),
    ("ESTR", [["1M", 0.0194], ["FUT-2026-06", 98.02], ["FUT-2026-09", 97.99],
              ["FUT-2026-12", 97.95], ["2Y", 0.0208], ["5Y", 0.0229]],
     {"FUT-2026-12": 0.0001}, False),
    # The first contract has started, so part of its rate is already fixed.
    ("SOFR", [["FUT-2025-12", 96.31], ["FUT-2026-03", 96.35], ["FUT-2026-06", 96.42],
              ["FUT-2026-09", 96.50], ["2Y", 0.0342], ["5Y", 0.0345], ["10Y", 0.0361]],
     {"FUT-2026-09": 0.00005}, False),
    ("EURIBOR-6M", [["DEP-6M", 0.0213]] + TERM_SWAPS, {}, False),
    ("EURIBOR-6M", [["DEP-6M", 0.0213], ["FRA-1X7", 0.0214], ["FRA-3X9", 0.0216],
                    ["FRA-6X12", 0.0219], ["FRA-12X18", 0.0225]] + TERM_SWAPS, {}, True),
    ("EURIBOR-3M", [["DEP-1M", 0.0194], ["DEP-3M", 0.0202], ["FUT-2026-06", 97.96],
                    ["FUT-2026-09", 97.93], ["FUT-2026-12", 97.88], ["FUT-2027-03", 97.82]]
     + TERM_SWAPS, {"FUT-2026-12": 0.00008, "FUT-2027-03": 0.00012}, True),
]


def curve_helper(label, quote, index, convexity, discount):
    """The QuantLib equivalent of one curve input."""
    kind, _, rest = label.rpartition("-") if label[:3] in ("DEP", "FRA") else ("", "", label)
    calendar = index.fixingCalendar()
    overnight = isinstance(index, ql.OvernightIndex)
    if kind == "DEP":
        return ql.DepositRateHelper(quote, ql.Period(rest), 2, calendar, ql.ModifiedFollowing,
                                    True, index.dayCounter())
    if kind == "FRA":
        return ql.FraRateHelper(quote, int(rest.split("X")[0]), index)
    if label == "ON":
        return ql.DepositRateHelper(quote, ql.Period("1D"), 0, calendar, ql.Following, False,
                                    index.dayCounter())
    if label.startswith("FUT"):
        year, month = map(int, label.split("-")[1:])
        start = ql.Date.nthWeekday(3, ql.Wednesday, month, year)
        adjustment = ql.QuoteHandle(ql.SimpleQuote(convexity.get(label, 0.0)))
        if not overnight:
            return ql.FuturesRateHelper(quote, start, index, adjustment)
        end = start + ql.Period("3M")
        end = ql.Date.nthWeekday(3, ql.Wednesday, end.month(), end.year())
        return ql.OvernightIndexFutureRateHelper(quote, start, end, index, adjustment)
    if overnight:
        return ql.OISRateHelper(2, ql.Period(label), quote, index)
    return ql.SwapRateHelper(quote, ql.Period(label), calendar, ql.Annual, ql.ModifiedFollowing,
                             ql.Thirty360(ql.Thirty360.BondBasis), index, ql.QuoteHandle(),
                             ql.Period("0D"), discount)


def term_swap(index, handle, start, tenor, rate, spread, receive):
    """A standard swap of a yearly fixed rate against EURIBOR."""
    mf, backward = ql.ModifiedFollowing, ql.DateGeneration.Backward
    end = start + ql.Period(tenor)
    legs = [ql.Schedule(start, end, step, TARGET, mf, mf, backward, False)
            for step in (ql.Period("1Y"), index.tenor())]
    swap = ql.VanillaSwap(ql.Swap.Receiver if receive else ql.Swap.Payer, 1e6, legs[0], rate,
                          ql.Thirty360(ql.Thirty360.BondBasis), legs[1], index, spread,
                          index.dayCounter(), True)
    swap.setPricingEngine(ql.DiscountingSwapEngine(handle))
    return swap


def curves():
    """Every curve input and interpolation, on one curve and on two."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    ql.IborCoupon.createIndexedCoupons()
    past = {"SOFR": ql.Date(1, 12, 2025), "EURIBOR-3M": ql.Date(1, 1, 2025),
            "EURIBOR-6M": ql.Date(1, 1, 2025)}
    families = {"ESTR": ql.Estr, "SOFR": ql.Sofr, "EURIBOR-3M": ql.Euribor3M,
                "EURIBOR-6M": ql.Euribor6M}
    fixings = {}
    for name, start in past.items():
        index = families[name]()
        index.clearFixings()
        level = 0.0365 if name == "SOFR" else 0.021
        days = list(index.fixingCalendar().businessDayList(start, today - 1))
        rates = [round(level + 1e-4 * math.sin(i), 8) for i in range(len(days))]
        index.addFixings(days, rates)
        fixings[name] = [[d.ISO(), r] for d, r in zip(days, rates)]

    def build(entry, interpolation, discount):
        name, labels, convexity, _ = entry
        quotes = [ql.SimpleQuote(rate) for _, rate in labels]
        inputs = [curve_helper(label, ql.QuoteHandle(q), families[name](), convexity, discount)
                  for (label, _), q in zip(labels, quotes)]
        curve = INTERPOLATIONS[interpolation](today, inputs, ql.Actual365Fixed(),
                                              ql.IterativeBootstrap(1.0e-14))
        return quotes, curve, ql.YieldTermStructureHandle(curve)

    markets = []
    for entry in CURVES:
        name, labels, convexity, two_curves = entry
        for interpolation in INTERPOLATIONS:
            base = build(CURVES[0], interpolation, ql.YieldTermStructureHandle())
            quotes, curve, handle = build(
                entry, interpolation, base[2] if two_curves else ql.YieldTermStructureHandle())
            dates = [today + n for n in (1, 40, 100, 200, 300, 500, 800, 1500)]
            dates.append(curve.dates()[-1])
            case = {"index": name, "interpolation": interpolation, "quotes": labels,
                    "convexity": convexity, "discount_curve": "ESTR" if two_curves else None,
                    "nodes": [[d.ISO(), curve.discount(d)] for d in curve.dates()],
                    "discounts": [[d.ISO(), curve.discount(d)] for d in dates], "swaps": []}
            if name.startswith("EURIBOR"):
                index = families[name](handle)
                discount = base[2] if two_curves else handle
                for start, tenor, rate, spread, receive in (
                        ((18, 3, 2026), "10Y", 0.027, 0.0, False),
                        ((10, 11, 2025), "5Y", 0.024, 0.001, True),
                        ((31, 8, 2026), "18M", 0.022, 0.0, False),
                        ((19, 9, 2025), "7Y", 0.026, -0.0005, False)):
                    start = ql.Date(*start)
                    swap = term_swap(index, discount, start, tenor, rate, spread, receive)
                    result = {"npv": swap.NPV(), "fair_rate": swap.fairRate(),
                              "fair_spread": swap.fairSpread(), "fixed_leg_npv": swap.fixedLegNPV(),
                              "floating_leg_npv": swap.floatingLegNPV(),
                              "fixed_leg_bps": swap.fixedLegBPS(),
                              "floating_leg_bps": swap.floatingLegBPS()}
                    bumped = {}
                    sources = {name: quotes} | ({"ESTR": base[0]} if two_curves else {})
                    for source, moved in sources.items() if not case["swaps"] else ():
                        bumped[source] = []
                        for quote in moved:
                            level, values = quote.value(), []
                            step = 1e-3 if level > 1 else 1e-5
                            for sign in (1, -1):
                                quote.setValue(level + sign * step)
                                values.append(swap.NPV())
                            quote.setValue(level)
                            bumped[source].append((values[0] - values[1]) / (2 * step))
                    case["swaps"].append({
                        "start": start.ISO(), "tenor": tenor, "fixed_rate": rate, "spread": spread,
                        "receive_fixed": receive, "result": result, "bumped": bumped})
            markets.append(case)
    return {"as_of": today.ISO(), "notional": 1e6, "estr": CURVES[0][1], "fixings": fixings,
            "markets": markets}


NODES = {  # zero rates at 1, 2, 5, 10, 20 and 40 years
    "ESTR": [0.0201, 0.0208, 0.0229, 0.0256, 0.0279, 0.0265],
    "SOFR": [0.0359, 0.0351, 0.0358, 0.0383, 0.0402, 0.0391],
    "SONIA": [0.0372, 0.0369, 0.0385, 0.0418, 0.0455, 0.0441],
    "EURIBOR-3M": [0.0212, 0.0219, 0.0240, 0.0265, 0.0286, 0.0271],
    "EURIBOR-6M": [0.0216, 0.0223, 0.0245, 0.0271, 0.0291, 0.0275],
}


def curve_market(today):
    """Curves with known nodes, indexes that read them, and past fixings."""
    ql.Settings.instance().evaluationDate = today
    ql.IborCoupon.createIndexedCoupons()
    families = {"ESTR": ql.Estr, "SOFR": ql.Sofr, "SONIA": ql.Sonia,
                "EURIBOR-3M": ql.Euribor3M, "EURIBOR-6M": ql.Euribor6M}
    nodes, fixings, handles, indexes = {}, {}, {}, {}
    for name, rates in NODES.items():
        dates = [today] + [today + ql.Period(y, ql.Years) for y in (1, 2, 5, 10, 20, 40)]
        values = [1.0] + [math.exp(-r * (d - today) / 365) for r, d in zip(rates, dates[1:])]
        nodes[name] = [[d.ISO(), v] for d, v in zip(dates, values)]
        curve = ql.DiscountCurve(dates, values, ql.Actual365Fixed())
        handles[name] = ql.YieldTermStructureHandle(curve)
        index = indexes[name] = families[name](handles[name])
        index.clearFixings()
        days = list(index.fixingCalendar().businessDayList(ql.Date(1, 8, 2025), today - 1))
        past = [round(rates[0] + 1e-4 * math.sin(i), 8) for i in range(len(days))]
        index.addFixings(days, past)
        fixings[name] = [[d.ISO(), r] for d, r in zip(days, past)]
    return {"as_of": today.ISO(), "nodes": nodes, "fixings": fixings}, handles, indexes


def money_market():
    """Deposits, forward rate agreements and futures."""
    today = ql.Date(16, 3, 2026)
    data, handles, indexes = curve_market(today)
    data |= {"deposits": [], "fras": [], "futures": []}
    for name, start, tenor in (("ESTR", (18, 3, 2026), "1M"), ("ESTR", (2, 1, 2026), "6M"),
                               ("SOFR", (31, 8, 2026), "18M"), ("SONIA", (31, 3, 2026), "1W"),
                               ("EURIBOR-6M", (18, 3, 2026), "6M")):
        index, start = indexes[name], ql.Date(*start)
        monthly = tenor[-1] == "M"
        end = index.fixingCalendar().advance(
            start, ql.Period(tenor), ql.ModifiedFollowing if monthly else ql.Following, monthly)
        years = index.dayCounter().yearFraction(start, end)
        flows = [ql.SimpleCashFlow(-1e6, start), ql.SimpleCashFlow(1e6 * (1 + 0.03 * years), end)]
        npv = ql.CashFlows.npv(flows, handles[name].currentLink(), False, today, today)
        fair = (handles[name].discount(start) / handles[name].discount(end) - 1) / years \
            if start > today else None
        data["deposits"].append({"index": name, "start": start.ISO(), "tenor": tenor,
                                 "end": end.ISO(), "rate": 0.03, "npv": npv, "fair_rate": fair})
    for name, start in (("EURIBOR-3M", (18, 6, 2026)), ("EURIBOR-6M", (30, 11, 2026)),
                        ("EURIBOR-6M", (17, 3, 2026)), ("EURIBOR-3M", (18, 3, 2026))):
        for discount in (name, "ESTR"):
            fra = ql.ForwardRateAgreement(indexes[name], ql.Date(*start), ql.Position.Long, 0.02,
                                          1e6, handles[discount])
            data["fras"].append({"index": name, "start": ql.Date(*start).ISO(), "rate": 0.02,
                                 "discount_curve": discount, "npv": fra.NPV(),
                                 "amount": fra.amount(), "fair_rate": fra.forwardRate().rate()})
    for name, year, month in (("SOFR", 2026, 6), ("SOFR", 2025, 12), ("SONIA", 2027, 3),
                              ("ESTR", 2026, 9), ("EURIBOR-3M", 2026, 6), ("EURIBOR-3M", 2028, 12)):
        start = ql.Date.nthWeekday(3, ql.Wednesday, month, year)
        end = start + ql.Period("3M")
        end = ql.Date.nthWeekday(3, ql.Wednesday, end.month(), end.year())
        convexity = ql.QuoteHandle(ql.SimpleQuote(0.0002))
        if name.startswith("EURIBOR"):
            rate = indexes[name].fixing(indexes[name].fixingDate(start))
            price = 100 * (1 - rate - convexity.value())
        else:
            price = ql.OvernightIndexFuture(indexes[name], start, end, convexity).NPV()
        data["futures"].append({"index": name, "year": year, "month": month, "convexity": 0.0002,
                                "price": price})
    return data


COMPOUNDINGS = {
    "simple": ql.Simple, "compounded": ql.Compounded, "continuous": ql.Continuous,
    "simple_then_compounded": ql.SimpleThenCompounded,
    "compounded_then_simple": ql.CompoundedThenSimple,
}
DAY_COUNTS = {
    "ACT/ACT ISMA": lambda: ql.ActualActual(ql.ActualActual.ISMA),
    "ACT/360": ql.Actual360, "ACT/365F": ql.Actual365Fixed,
    "30/360 US": lambda: ql.Thirty360(ql.Thirty360.USA),
    "30E/360": lambda: ql.Thirty360(ql.Thirty360.European),
}
# name, start, maturity, step, coupons, day count, calendar, settlement days,
# ex-coupon business days, extra schedule and price terms, settlement dates for yields
BONDS = [
    ("treasury", "2024-11-15", "2034-11-15", "6M", [0.0425], "ACT/ACT ISMA", "US-GOVT", 1, 0, {},
     ["2026-03-17", "2026-05-14", "2026-05-15", "2034-06-01"]),
    ("gilt", "2025-06-07", "2035-12-07", "6M", [0.0475], "ACT/ACT ISMA", "UK", 1, 6, {},
     ["2026-03-17", "2026-05-28", "2026-05-29", "2026-06-01", "2026-06-05", "2035-12-03"]),
    ("bund", "2026-01-09", "2036-02-15", "1Y", [0.026], "ACT/ACT ISMA", "TARGET", 2, 0, {},
     ["2026-01-09", "2026-03-18", "2027-02-15", "2030-07-01"]),
    ("short first coupon", "2025-12-01", "2031-03-31", "6M", [0.031], "ACT/ACT ISMA", "TARGET", 2,
     0, {"end_of_month": True}, ["2025-12-15", "2026-03-18"]),
    ("long last coupon", "2025-05-20", "2030-09-20", "6M", [0.0375], "ACT/ACT ISMA", "US-GOVT", 1,
     0, {"next_to_last_date": "2029-11-20"}, ["2026-03-17", "2030-01-10"]),
    ("step-up", "2025-02-28", "2029-02-28", "1Y", [0.02, 0.025, 0.03], "30E/360", "CH", 2, 0,
     {"redemption": 101.5}, ["2026-03-18", "2028-03-15"]),
    ("corporate", "2025-08-31", "2032-08-31", "3M", [0.055], "30/360 US", "US", 1, 0, {},
     ["2026-03-17", "2026-08-31"]),
    ("not issued yet", "2026-04-15", "2029-04-15", "6M", [0.035], "ACT/365F", "UK", 1, 0,
     {"issue_date": "2026-04-15"}, ["2026-04-15"]),
    ("zero", None, "2033-05-14", None, [], "ACT/ACT ISMA", "TARGET", 2, 0, {}, ["2026-03-18"]),
    ("zero, off par", None, "2027-01-30", None, [], "ACT/365F", "US-GOVT", 1, 0,
     {"redemption": 98.0}, ["2026-03-17"]),
]
# index, start, maturity, step, spread, averaging, lookback, lockout, shift, ex-coupon days
FLOATERS = [
    ("EURIBOR-3M", "2025-11-20", "2030-11-20", "3M", 0.0045, None, 0, 0, False, 0),
    ("EURIBOR-6M", "2025-09-30", "2028-09-30", "6M", -0.001, None, 0, 0, False, 10),
    ("SOFR", "2026-01-15", "2029-01-15", "3M", 0.0062, "compounded", 5, 0, False, 0),
    ("SOFR", "2026-01-15", "2028-01-15", "3M", 0.0, "compounded", 2, 0, True, 0),
    ("SOFR", "2026-02-02", "2027-02-02", "3M", 0.003, "simple", 0, 0, False, 0),
    ("SONIA", "2025-12-22", "2030-12-22", "3M", 0.004, "compounded", 5, 0, False, 0),
    ("ESTR", "2026-03-19", "2028-03-19", "6M", 0.002, "compounded", 0, 2, False, 0),
]


def date_of(text):
    """Read a date, or nothing."""
    return ql.DateParser.parseISO(text) if text else ql.Date()


def curve_result(bond, handle, z_spreads=True):
    """A bond's value on a curve, and prices with a spread over it."""
    bond.setPricingEngine(ql.DiscountingBondEngine(handle))
    result = {"settlement": bond.settlementDate().ISO(), "npv": bond.NPV(),
              "clean_price": bond.cleanPrice(), "dirty_price": bond.dirtyPrice(),
              "accrued": bond.accruedAmount(), "z_spreads": []}
    for frequency in (None, ql.Annual, ql.Semiannual) if z_spreads else ():
        kind = ql.Compounded if frequency else ql.Continuous
        price = ql.BondFunctions.cleanPrice(bond, handle.currentLink(), 0.0125, ql.Actual365Fixed(),
                                            kind, frequency or ql.NoFrequency)
        result["z_spreads"].append([frequency, 0.0125, price])
    return result


def bonds():
    """Fixed, zero-coupon and floating-rate bonds."""
    today = ql.Date(16, 3, 2026)
    data, handles, indexes = curve_market(today)
    data |= {"face": 1e6, "bonds": [], "floaters": []}
    mf, none = ql.ModifiedFollowing, ql.NullCalendar()
    for (name, start, maturity, step, coupons, day_count, calendar, days, ex, terms,
         settlements) in BONDS:
        dc, cal = DAY_COUNTS[day_count](), CALENDARS[calendar]
        redemption, issue = terms.get("redemption", 100.0), date_of(terms.get("issue_date"))

        def build(convention):
            if not start:
                return ql.ZeroCouponBond(days, cal, 1e6, date_of(maturity), convention, redemption,
                                         issue)
            schedule = ql.Schedule(date_of(start), date_of(maturity), ql.Period(step), none,
                                   ql.Unadjusted, ql.Unadjusted, ql.DateGeneration.Backward,
                                   terms.get("end_of_month", False), ql.Date(),
                                   date_of(terms.get("next_to_last_date")))
            return ql.FixedRateBond(days, 1e6, schedule, coupons, dc, convention, redemption, issue,
                                    cal, ql.Period(ex, ql.Days), cal)

        frequency = 12 // ql.Period(step or "1Y").length() if (step or "1Y")[-1] == "M" else 1
        moved, plain = build(mf), build(ql.Unadjusted)
        yields = []
        for settlement in map(date_of, settlements):
            for kind, compounding in COMPOUNDINGS.items():
                for bond, payment_dates in ((moved, True), (plain, False)):
                    args = (0.041, dc, compounding, frequency)
                    rate = ql.InterestRate(*args)
                    price = ql.BondFunctions.cleanPrice(bond, *args, settlement)
                    f = ql.BondFunctions
                    macaulay = f.duration(bond, rate, ql.Duration.Macaulay, settlement) \
                        if kind == "compounded" else None
                    yields.append({
                        "settlement": settlement.ISO(), "compounding": kind, "yield": 0.041,
                        "to_payment_dates": payment_dates, "clean_price": price,
                        "accrued": bond.accruedAmount(settlement),
                        "modified_duration": f.duration(bond, rate, ql.Duration.Modified,
                                                        settlement),
                        "macaulay_duration": macaulay,
                        "convexity": f.convexity(bond, rate, settlement),
                        "basis_point_value": f.basisPointValue(bond, rate, settlement)})
        data["bonds"].append({
            "name": name, "start": start, "maturity": maturity, "step": step, "coupons": coupons,
            "day_count": day_count, "calendar": calendar, "settlement_days": days,
            "ex_coupon_days": ex, "terms": terms, "frequency": frequency,
            "curve": curve_result(moved, handles["ESTR"]), "yields": yields})
    for index, start, maturity, step, spread, averaging, lookback, lockout, shift, ex in FLOATERS:
        ibor, cal = indexes[index], indexes[index].fixingCalendar()
        schedule = ql.Schedule(date_of(start), date_of(maturity), ql.Period(step), cal, mf, mf,
                               ql.DateGeneration.Backward, False)
        if averaging is None:
            bond = ql.FloatingRateBond(2, 1e6, schedule, ibor, ibor.dayCounter(), mf, 2, [1.0],
                                       [spread], [], [], False, 100.0, ql.Date(),
                                       ql.Period(ex, ql.Days), cal)
        else:
            kind = ql.RateAveraging.Simple if averaging == "simple" else ql.RateAveraging.Compound
            leg = ql.OvernightLeg([1e6], schedule, ibor, ibor.dayCounter(), mf, [1.0], [spread],
                                  False, kind, cal, 0, lookback, lockout, shift)
            bond = ql.Bond(2, cal, ql.Date(), leg)
        for discount in (index, "ESTR"):
            data["floaters"].append({
                "index": index, "start": start, "maturity": maturity, "step": step,
                "spread": spread, "averaging": averaging, "lookback": lookback, "lockout": lockout,
                "observation_shift": shift, "ex_coupon_days": ex, "discount_curve": discount,
                "curve": curve_result(bond, handles[discount])})
    return data


def european_options():
    """European options under Black-Scholes, with their Greeks."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365, a360, null = ql.Actual365Fixed(), ql.Actual360(), ql.NullCalendar()
    # The dividend and funding curves use different day counts on purpose.
    flat = lambda rate, dc: ql.FlatForward(today, rate, dc)
    rate_nodes = [("2026-03-16", 1.0), ("2026-09-16", 0.982), ("2027-03-16", 0.9655),
                  ("2031-03-17", 0.835)]
    vol_nodes = [("2026-06-19", 0.31), ("2027-03-19", 0.27), ("2029-03-16", 0.255)]
    sloped_rate = ql.DiscountCurve([date_of(d) for d, _ in rate_nodes],
                                   [v for _, v in rate_nodes], a365)
    sloped_vol = ql.BlackVarianceCurve(today, [date_of(d) for d, _ in vol_nodes],
                                       [v for _, v in vol_nodes], a365)
    cases = []

    def add(spot, strike, expiry, rate, dividend, vol, discount=None):
        funding = flat(rate, a360) if rate is not None else sloped_rate
        surface = ql.BlackConstantVol(today, null, vol, a365) if vol is not None else sloped_vol
        process = ql.BlackScholesMertonProcess(
            ql.QuoteHandle(ql.SimpleQuote(spot)),
            ql.YieldTermStructureHandle(flat(dividend, a365)),
            ql.YieldTermStructureHandle(funding), ql.BlackVolTermStructureHandle(surface))
        engine = ql.AnalyticEuropeanEngine(process) if discount is None else \
            ql.AnalyticEuropeanEngine(process, ql.YieldTermStructureHandle(flat(discount, a360)))
        result = {}
        for kind, side in (("call", ql.Option.Call), ("put", ql.Option.Put)):
            option = ql.VanillaOption(ql.PlainVanillaPayoff(side, strike),
                                      ql.EuropeanExercise(date_of(expiry)))
            option.setPricingEngine(engine)
            result[kind] = {"npv": option.NPV(), "delta": option.delta(), "gamma": option.gamma(),
                            "vega": option.vega(), "theta": option.theta(), "rho": option.rho(),
                            "dividend_rho": option.dividendRho()}
        cases.append({"spot": spot, "strike": strike, "expiry": expiry, "rate": rate,
                      "dividend_yield": dividend, "volatility": vol, "discount_rate": discount,
                      **result})

    for expiry in ("2026-03-17", "2026-06-19", "2027-03-19", "2031-03-17"):
        for strike in (60.0, 90.0, 100.0, 110.0, 180.0):
            for rate, dividend in ((0.04, 0.0), (-0.005, 0.03)):
                for vol in (0.08, 0.2, 0.7):
                    add(100.0, strike, expiry, rate, dividend, vol)
    for expiry in ("2026-04-17", "2026-06-19", "2026-12-18", "2028-06-16", "2029-03-16"):
        for strike in (80.0, 100.0, 125.0):
            add(100.0, strike, expiry, None, 0.015, None)
            add(100.0, strike, expiry, None, 0.015, None, 0.045)
    return {"as_of": today.ISO(), "rate_nodes": rate_nodes, "volatility_nodes": vol_nodes,
            "cases": cases}


def volatility_surfaces():
    """FX deltas and strikes, and volatility surfaces by strike and by delta."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365, null, dv = ql.Actual365Fixed(), ql.NullCalendar(), ql.DeltaVolQuote
    kinds = {"spot": dv.Spot, "forward": dv.Fwd, "spot_premium_adjusted": dv.PaSpot,
             "forward_premium_adjusted": dv.PaFwd}
    deltas = []
    for name, kind in kinds.items():
        for base, quote in ((0.995, 0.989), (0.93, 0.85), (1.01, 0.9)):
            for deviation in (0.01, 0.07, 0.25, 0.6):
                row = {"convention": name, "base_discount": base, "quote_discount": quote,
                       "deviation": deviation, "strikes": []}
                for option, side in (("call", ql.Option.Call), ("put", ql.Option.Put)):
                    calculator = ql.BlackDeltaCalculator(side, kind, 1.25, quote, base, deviation)
                    for delta in (0.05, 0.1, 0.25, 0.4):
                        try:
                            strike = calculator.strikeFromDelta(delta if option == "call" else -delta)
                        except RuntimeError:
                            strike = None
                        row["strikes"].append([option, delta, strike])
                    for strike in (1.0, 1.25, 1.4):
                        row.setdefault("deltas", []).append(
                            [option, strike, calculator.deltaFromStrike(strike)])
                row["delta_neutral"] = calculator.atmStrike(dv.AtmDeltaNeutral)
                deltas.append(row)

    # A share: quoted strikes are the same at each expiry, as QuantLib requires.
    expiries = ["2026-06-19", "2026-12-18", "2027-12-17", "2029-03-16"]
    strikes = [70.0, 85.0, 95.0, 100.0, 105.0, 120.0, 140.0]
    vols = [[0.42, 0.34, 0.295, 0.275, 0.26, 0.245, 0.25], [0.37, 0.315, 0.285, 0.27, 0.26, 0.24, 0.235],
            [0.33, 0.295, 0.275, 0.265, 0.258, 0.242, 0.232], [0.31, 0.285, 0.27, 0.264, 0.258, 0.246, 0.236]]
    matrix = ql.Matrix(len(strikes), len(expiries))
    for i, _ in enumerate(strikes):
        for j, _ in enumerate(expiries):
            matrix[i][j] = vols[j][i]
    by_strike = {"expiries": expiries, "strikes": strikes, "volatilities": vols}
    for method in ("linear", "cubic"):
        surface = ql.BlackVarianceSurface(
            today, null, [date_of(d) for d in expiries], strikes, matrix, a365,
            ql.BlackVarianceSurface.ConstantExtrapolation,
            ql.BlackVarianceSurface.ConstantExtrapolation)
        if method == "cubic":
            surface.setInterpolation("bicubic")
        # Between expiries QuantLib's bicubic surface is also curved in time.
        days = expiries if method == "cubic" else expiries + ["2026-04-17", "2026-09-18", "2028-06-16"]
        by_strike[method] = [[d, k, surface.blackVol(date_of(d), k, True)]
                             for d in days for k in (60.0, 70.0, 77.5, 90.0, 100.0, 102.0, 133.0, 150.0)]

    # A currency pair: smile volatilities at 10, 25 delta and at the money.
    expiries = ["2026-04-16", "2026-06-16", "2027-03-16", "2028-03-16"]
    quotes = [[0.0725, -0.0045, 0.0017, -0.0082, 0.0055], [0.0740, -0.0060, 0.0020, -0.0110, 0.0068],
              [0.0765, -0.0070, 0.0023, -0.0130, 0.0082], [0.0785, -0.0072, 0.0024, -0.0135, 0.0088]]
    # QuantLib-Python cannot pass the arguments that BlackVolatilitySurfaceDelta needs for this,
    # so its steps are followed with QuantLib's own calculator, variance curve and spline.
    columns = [[atm + bf10 - rr10 / 2, atm + bf25 - rr25 / 2, atm, atm + bf25 + rr25 / 2,
                atm + bf10 + rr10 / 2] for atm, rr25, bf25, rr10, bf10 in quotes]
    curves = [ql.BlackVarianceCurve(today, [date_of(d) for d in expiries], [row[i] for row in columns],
                                    a365, False) for i in range(5)]
    spot, quote_rate, base_rate = 1.17, 0.036, 0.021
    by_delta = {"expiries": expiries, "quotes": quotes, "spot": spot, "quote_rate": quote_rate,
                "base_rate": base_rate, "smiles": {}}
    quote_curve, base_curve = (ql.FlatForward(today, r, a365) for r in (quote_rate, base_rate))
    for name, short, long in (("regular", dv.Spot, dv.Fwd), ("adjusted", dv.PaSpot, dv.PaFwd)):
        rows = by_delta["smiles"][name] = []
        for expiry in expiries + ["2026-03-30", "2026-05-15", "2026-12-18", "2027-09-17"]:
            day = date_of(expiry)
            kind = short if expiry <= "2027-03-16" else long
            points = []
            for curve, delta in zip(curves, (-0.1, -0.25, None, 0.25, 0.1)):
                vol = curve.blackVol(day, 1.0, True)
                side = ql.Option.Call if (delta or 1) > 0 else ql.Option.Put
                calculator = ql.BlackDeltaCalculator(
                    side, kind, spot, quote_curve.discount(day), base_curve.discount(day),
                    vol * math.sqrt(a365.yearFraction(today, day)))
                points.append((calculator.strikeFromDelta(delta) if delta
                               else calculator.atmStrike(dv.AtmDeltaNeutral), vol))
            spline = ql.CubicNaturalSpline(*map(list, zip(*points)))
            for k in (0.95, 1.08, 1.14, 1.17, 1.19, 1.23, 1.4):
                rows.append([expiry, k, spline(min(max(k, points[0][0]), points[-1][0]))])
    return {"as_of": today.ISO(), "deltas": deltas, "by_strike": by_strike, "by_delta": by_delta}


def digital_and_barrier_options():
    """Digital, touch and barrier options at a flat volatility."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365, null = ql.Actual365Fixed(), ql.NullCalendar()
    calls = (("call", ql.Option.Call), ("put", ql.Option.Put))
    spot = 100.0
    markets, digitals, touches, barriers = [], [], [], []

    def value(option, engine):
        option.setPricingEngine(engine)
        npv = option.NPV()
        # QuantLib has no value for a payment on touch at some negative rates.
        return None if math.isnan(npv) else npv

    for rate, dividend, vol in ((0.04, 0.01, 0.2), (0.01, 0.06, 0.35), (-0.005, 0.0, 0.1),
                                (0.05, 0.05, 0.6)):
        markets.append({"rate": rate, "dividend_yield": dividend, "volatility": vol})
        market = len(markets) - 1
        flat = lambda x: ql.YieldTermStructureHandle(ql.FlatForward(today, x, a365))
        process = ql.BlackScholesMertonProcess(
            ql.QuoteHandle(ql.SimpleQuote(spot)), flat(dividend), flat(rate),
            ql.BlackVolTermStructureHandle(ql.BlackConstantVol(today, null, vol, a365)))
        for expiry in ("2026-04-17", "2026-12-18", "2029-03-16"):
            day = date_of(expiry)
            european = ql.EuropeanExercise(day)
            for strike in (80.0, 100.0, 115.0):
                for kind, side in calls:
                    for payout, payoff in ((10.0, ql.CashOrNothingPayoff(side, strike, 10.0)),
                                           ("asset", ql.AssetOrNothingPayoff(side, strike))):
                        option = ql.VanillaOption(payoff, european)
                        option.setPricingEngine(ql.AnalyticEuropeanEngine(process))
                        digitals.append({
                            "market": market, "expiry": expiry, "strike": strike, "kind": kind,
                            "payout": payout, "npv": option.NPV(), "delta": option.delta(),
                            "gamma": option.gamma(), "vega": option.vega(), "theta": option.theta(),
                            "rho": option.rho(), "dividend_rho": option.dividendRho()})

            for level, side in ((80.0, ql.Option.Put), (97.0, ql.Option.Put), (103.0, ql.Option.Call),
                                (130.0, ql.Option.Call)):
                for payout, payoff in ((10.0, ql.CashOrNothingPayoff(side, level, 10.0)),
                                       ("asset", ql.AssetOrNothingPayoff(side, level))):
                    row = {"market": market, "expiry": expiry, "payout": payout,
                           "lower": level if level < spot else None,
                           "upper": level if level > spot else None}
                    for name, at_expiry, engine in (
                            ("one_touch", False, ql.AnalyticDigitalAmericanEngine),
                            ("one_touch_at_expiry", True, ql.AnalyticDigitalAmericanEngine),
                            ("no_touch", True, ql.AnalyticDigitalAmericanKOEngine)):
                        option = ql.VanillaOption(payoff, ql.AmericanExercise(today, day, at_expiry))
                        row[name] = value(option, engine(process))
                    touches.append(row)
            for lower, upper in ((90.0, 115.0), (70.0, 135.0), (96.0, 200.0)):
                payoff = ql.CashOrNothingPayoff(ql.Option.Call, 100.0, 10.0)
                row = {"market": market, "expiry": expiry, "payout": 10.0, "lower": lower, "upper": upper}
                engine = ql.AnalyticDoubleBarrierBinaryEngine(process)
                try:
                    for name, kind in (("no_touch", ql.DoubleBarrier.KnockOut),
                                       ("one_touch_at_expiry", ql.DoubleBarrier.KnockIn)):
                        row[name] = value(ql.DoubleBarrierOption(kind, lower, upper, 0.0, payoff,
                                                                 european), engine)
                    # Touching one level first, or the other first, at the moment of the touch.
                    row["one_touch"] = sum(
                        value(ql.DoubleBarrierOption(kind, lower, upper, 0.0, payoff,
                                                     ql.AmericanExercise(today, day)), engine)
                        for kind in (ql.DoubleBarrier.KIKO, ql.DoubleBarrier.KOKI))
                except RuntimeError:  # QuantLib's series did not converge
                    continue
                touches.append(row)

            for strike in (85.0, 100.0, 120.0):
                for kind, side in calls:
                    payoff = ql.PlainVanillaPayoff(side, strike)
                    base = {"market": market, "expiry": expiry, "strike": strike, "kind": kind}
                    for level in (75.0, 95.0, 105.0, 130.0):
                        below = level < spot
                        for rebate in (0.0, 3.0):
                            for knock, barrier in (
                                    ("out", ql.Barrier.DownOut if below else ql.Barrier.UpOut),
                                    ("in", ql.Barrier.DownIn if below else ql.Barrier.UpIn)):
                                option = ql.BarrierOption(barrier, level, rebate, payoff, european)
                                barriers.append({
                                    **base, "knock": knock, "rebate": rebate,
                                    "lower": level if below else None, "upper": None if below else level,
                                    "npv": value(option, ql.AnalyticBarrierEngine(process))})
                    ordinary = ql.VanillaOption(payoff, european)
                    ordinary.setPricingEngine(ql.AnalyticEuropeanEngine(process))
                    for lower, upper in ((90.0, 115.0), (70.0, 135.0)):
                        # AnalyticDoubleBarrierEngine is wrong for strikes outside the levels. The
                        # option is then one at the nearest level and cash, or never pays.
                        inside = min(max(strike, lower), upper)
                        extra = (inside - strike) * (1 if kind == "call" else -1)
                        out = 0.0
                        if extra >= 0:
                            option = ql.DoubleBarrierOption(
                                ql.DoubleBarrier.KnockOut, lower, upper, 0.0,
                                ql.PlainVanillaPayoff(side, inside), european)
                            out = value(option, ql.AnalyticDoubleBarrierEngine(process, 25))
                        if extra > 0:
                            option = ql.DoubleBarrierOption(
                                ql.DoubleBarrier.KnockOut, lower, upper, 0.0,
                                ql.CashOrNothingPayoff(side, inside, extra), european)
                            out += value(option, ql.AnalyticDoubleBarrierBinaryEngine(process))
                        for knock, npv in (("out", out), ("in", ordinary.NPV() - out)):
                            barriers.append({**base, "knock": knock, "rebate": 0.0, "lower": lower,
                                             "upper": upper, "npv": npv})
    return {"as_of": today.ISO(), "spot": spot, "markets": markets, "digitals": digitals,
            "touches": touches, "barriers": barriers}


def american_options():
    """American options, by QuantLib's most precise scheme."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365, null = ql.Actual365Fixed(), ql.NullCalendar()
    scheme = ql.QdFpTanhSinhIterationScheme(25, 30, 1e-10)
    cases = []
    for rate, dividend in ((0.04, 0.0), (0.03, 0.05), (0.05, 0.05), (0.0, 0.03), (0.02, -0.01),
                           (-0.005, 0.02), (0.09, 0.02)):
        for vol in (0.1, 0.25, 0.7):
            flat = lambda x: ql.YieldTermStructureHandle(ql.FlatForward(today, x, a365))
            process = ql.BlackScholesMertonProcess(
                ql.QuoteHandle(ql.SimpleQuote(100.0)), flat(dividend), flat(rate),
                ql.BlackVolTermStructureHandle(ql.BlackConstantVol(today, null, vol, a365)))
            engine = ql.QdFpAmericanEngine(process, scheme)
            for expiry in ("2026-03-23", "2026-06-19", "2027-03-19", "2031-03-17"):
                exercise = ql.AmericanExercise(today, date_of(expiry))
                for strike in (80.0, 100.0, 125.0):
                    row = {"rate": rate, "dividend_yield": dividend, "volatility": vol,
                           "expiry": expiry, "strike": strike}
                    for kind, side in (("call", ql.Option.Call), ("put", ql.Option.Put)):
                        option = ql.VanillaOption(ql.PlainVanillaPayoff(side, strike), exercise)
                        option.setPricingEngine(engine)
                        row[kind] = option.NPV()
                    cases.append(row)
    # Mostly from testQdAmericanEngines of QuantLib's test suite, where expected values
    # come from the less accurate QD+ scheme.
    extremes = []
    for kind, spot, strike, days, vol, rate, dividend in (
            ("put", 100.0, 120.0, 3650, 0.25, 0.10, 0.03), ("call", 120.0, 100.0, 3650, 0.25, 0.03, 0.10),
            ("put", 100.0, 1e-8, 365, 0.25, 0.02, 0.02), ("call", 100.0, 1e-7, 365, 0.25, 0.05, 0.01),
            ("call", 100.0, 50.0, 365, 0.0, 0.05, 0.01), ("put", 100.0, 120.0, 14600, 0.0, 0.01, 0.50),
            ("put", 100.0, 120.0, 365, 0.0, 0.05, 0.01), ("put", 100.0, 120.0, 365, 0.0, 0.0, 0.05),
            ("put", 100.0, 120.0, 365, 0.01, 0.01, 0.05), ("call", 100.0, 100.0, 365, 0.005, 0.03, 0.05),
            ("put", 1e-6, 120.0, 365, 0.25, -0.075, 0.05), ("call", 1e-6, 120.0, 365, 0.25, 0.075, 0.05),
            ("put", 100.0, 120.0, 1, 0.25, 0.05, 0.0), ("put", 100.0, 100.0, 1, 0.25, 0.05, 0.0),
            ("call", 100.0, 100.0, 365, 0.25, 0.0, 0.025), ("call", 100.0, 100.0, 365, 0.25, 0.05, 0.0),
            ("call", 1e10, 100.0, 365, 0.25, 0.01, 0.05), ("call", 100.0, 1e10, 365, 0.25, 0.01, 0.05),
            ("call", 100.0, 100.0, 365, 5.0, 0.01, 0.05), ("call", 100.0, 100.0, 365, 0.25, 0.10, 2.0),
            ("call", 100.0, 100.0, 62050, 0.25, 0.01, 0.002), ("put", 100.0, 90.0, 547, 0.4, 0.5, -0.5),
            ("put", 100.0, 90.0, 547, 0.4, 1e-6, -0.05)):
        flat = lambda x: ql.YieldTermStructureHandle(ql.FlatForward(today, x, a365))
        process = ql.BlackScholesMertonProcess(
            ql.QuoteHandle(ql.SimpleQuote(spot)), flat(dividend), flat(rate),
            ql.BlackVolTermStructureHandle(ql.BlackConstantVol(today, null, vol, a365)))
        side = ql.Option.Call if kind == "call" else ql.Option.Put
        option = ql.VanillaOption(ql.PlainVanillaPayoff(side, strike),
                                  ql.AmericanExercise(today, today + days))
        option.setPricingEngine(ql.QdFpAmericanEngine(process, scheme))
        extremes.append({"kind": kind, "spot": spot, "strike": strike, "days": days,
                         "volatility": vol, "rate": rate, "dividend_yield": dividend,
                         "npv": option.NPV()})
    return {"as_of": today.ISO(), "spot": 100.0, "cases": cases, "extremes": extremes}


def finite_differences():
    """Options with cash dividends and rates that change over time, on fine grids."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365, null = ql.Actual365Fixed(), ql.NullCalendar()
    rate_nodes = [("2026-03-16", 1.0), ("2026-09-16", 0.989), ("2027-03-16", 0.969),
                  ("2031-03-17", 0.80)]
    vol_nodes = [("2026-06-19", 0.34), ("2027-03-19", 0.27), ("2031-03-17", 0.25)]
    dividends = [("2026-05-14", 2.5), ("2026-11-12", 2.5), ("2027-05-13", 3.0)]
    markets = [
        {"rate": 0.04, "dividend_yield": 0.01, "volatility": 0.25, "dividends": dividends},
        {"rate": None, "dividend_yield": 0.0, "volatility": None, "dividends": dividends},
        {"rate": None, "dividend_yield": 0.03, "volatility": None, "dividends": []},
        {"rate": -0.01, "dividend_yield": -0.04, "volatility": 0.15, "dividends": []},
        {"rate": 0.05, "dividend_yield": 0.0, "volatility": 0.08, "dividends": [("2026-05-14", 6.0)]},
    ]
    exercise_dates = ["2026-04-17", "2026-06-19", "2026-09-18", "2026-12-18", "2027-03-19"]
    cases = []
    for i, market in enumerate(markets):
        rates = ql.DiscountCurve([date_of(d) for d, _ in rate_nodes], [v for _, v in rate_nodes],
                                 a365) if market["rate"] is None else \
            ql.FlatForward(today, market["rate"], a365)
        vols = ql.BlackVarianceCurve(today, [date_of(d) for d, _ in vol_nodes],
                                     [v for _, v in vol_nodes], a365) \
            if market["volatility"] is None else \
            ql.BlackConstantVol(today, null, market["volatility"], a365)
        process = ql.BlackScholesMertonProcess(
            ql.QuoteHandle(ql.SimpleQuote(100.0)),
            ql.YieldTermStructureHandle(ql.FlatForward(today, market["dividend_yield"], a365)),
            ql.YieldTermStructureHandle(rates), ql.BlackVolTermStructureHandle(vols))
        paid = ql.DividendVector([date_of(d) for d, _ in market["dividends"]],
                                 [v for _, v in market["dividends"]])
        for kind, side in (("call", ql.Option.Call), ("put", ql.Option.Put)):
            for strike in (85.0, 100.0, 120.0):
                payoff = ql.PlainVanillaPayoff(side, strike)
                result = {"market": i, "kind": kind, "strike": strike, "expiry": "2027-03-19"}
                expiry = date_of(result["expiry"])
                for name, exercise in (
                        ("european", ql.EuropeanExercise(expiry)),
                        ("american", ql.AmericanExercise(today, expiry)),
                        ("bermudan", ql.BermudanExercise([date_of(d) for d in exercise_dates]))):
                    option = ql.VanillaOption(payoff, exercise)
                    option.setPricingEngine(
                        ql.FdBlackScholesVanillaEngine(process, paid, 2000, 1600, 2))
                    result[name] = option.NPV()
                    # The dividends are taken from the spot price at once, and the rest has
                    # the volatility. That is how quoted volatilities are read.
                    if market["dividends"] and name != "bermudan":
                        option.setPricingEngine(ql.FdBlackScholesVanillaEngine(
                            process, paid, 2000, 1600, 2, ql.FdmSchemeDesc.Douglas(), False, -1.0,
                            ql.FdBlackScholesVanillaEngine.Escrowed))
                        result[name + "_escrowed"] = option.NPV()
                for name, barrier, level in (("above_75", ql.Barrier.DownOut, 75.0),
                                             ("below_130", ql.Barrier.UpOut, 130.0)):
                    option = ql.BarrierOption(barrier, level, 0.0, payoff,
                                              ql.EuropeanExercise(expiry))
                    option.setPricingEngine(
                        ql.FdBlackScholesBarrierEngine(process, paid, 2000, 1600, 2))
                    result[name] = option.NPV()
                cases.append(result)
    return {"as_of": today.ISO(), "spot": 100.0, "rate_nodes": rate_nodes,
            "volatility_nodes": vol_nodes, "exercise_dates": exercise_dates, "markets": markets,
            "cases": cases}


def averages_and_extremes():
    """Asian and lookback options, and variance swaps."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365, null = ql.Actual365Fixed(), ql.NullCalendar()

    def process(spot, rate, dividend, vol):
        surface = ql.BlackConstantVol(today, null, vol, a365) if isinstance(vol, float) else vol
        return ql.BlackScholesMertonProcess(
            ql.QuoteHandle(ql.SimpleQuote(spot)),
            ql.YieldTermStructureHandle(ql.FlatForward(today, dividend, a365)),
            ql.YieldTermStructureHandle(ql.FlatForward(today, rate, a365)),
            ql.BlackVolTermStructureHandle(surface))

    sides = (("call", ql.Option.Call), ("put", ql.Option.Put))
    asians = []
    plans = [("2026-12-18", [today + 30 * i for i in range(1, 10)], []),
             ("2027-03-16", [today + 7 * i for i in range(40, 53)], []),
             ("2026-12-18", [today + 45 * i for i in range(1, 6)], [97.0, 104.5, 101.25])]
    for expiry, dates, past in plans:
        for rate, dividend, vol in ((0.04, 0.0, 0.25), (0.01, 0.05, 0.6)):
            model = process(100.0, rate, dividend, vol)
            for strike in (85.0, 100.0, 120.0):
                case = {"expiry": expiry, "dates": [d.ISO() for d in dates], "past": past,
                        "rate": rate, "dividend_yield": dividend, "volatility": vol,
                        "strike": strike}
                for kind, side in sides:
                    payoff = ql.PlainVanillaPayoff(side, strike)
                    exercise = ql.EuropeanExercise(date_of(expiry))
                    arithmetic = ql.DiscreteAveragingAsianOption(
                        ql.Average.Arithmetic, sum(past), len(past), dates, payoff, exercise)
                    arithmetic.setPricingEngine(ql.TurnbullWakemanAsianEngine(model))
                    result = {"turnbull_wakeman": arithmetic.NPV(),
                              "turnbull_wakeman_delta": arithmetic.delta(),
                              "turnbull_wakeman_gamma": arithmetic.gamma()}
                    arithmetic.setPricingEngine(ql.ChoiAsianEngine(model, 20, 2 << 14))
                    result["choi"] = arithmetic.NPV()
                    geometric = ql.DiscreteAveragingAsianOption(
                        ql.Average.Geometric, math.prod(past), len(past), dates, payoff, exercise)
                    geometric.setPricingEngine(
                        ql.AnalyticDiscreteGeometricAveragePriceAsianEngine(model))
                    result |= {"geometric": geometric.NPV(), "geometric_delta": geometric.delta(),
                               "geometric_gamma": geometric.gamma()}
                    case[kind] = result
                asians.append(case)

    lookbacks = []
    for expiry in ("2026-06-19", "2028-03-16"):
        for rate, dividend, vol in ((0.04, 0.0, 0.25), (0.01, 0.05, 0.6), (-0.01, 0.0, 0.1)):
            model = process(100.0, rate, dividend, vol)
            exercise = ql.EuropeanExercise(date_of(expiry))
            for kind, side in sides:
                extremes = (100.0, 88.0) if (kind == "call") else (100.0, 113.0)
                for extreme in extremes:
                    option = ql.ContinuousFloatingLookbackOption(
                        extreme, ql.FloatingTypePayoff(side), exercise)
                    option.setPricingEngine(ql.AnalyticContinuousFloatingLookbackEngine(model))
                    lookbacks.append({"expiry": expiry, "rate": rate, "dividend_yield": dividend,
                                      "volatility": vol, "kind": kind, "strike": None,
                                      "extreme": extreme, "npv": option.NPV()})
                for extreme in (100.0, 113.0 if kind == "call" else 88.0):
                    for strike in (80.0, 100.0, 125.0):
                        option = ql.ContinuousFixedLookbackOption(
                            extreme, ql.PlainVanillaPayoff(side, strike), exercise)
                        option.setPricingEngine(ql.AnalyticContinuousFixedLookbackEngine(model))
                        lookbacks.append(
                            {"expiry": expiry, "rate": rate, "dividend_yield": dividend,
                             "volatility": vol, "kind": kind, "strike": strike,
                             "extreme": extreme, "npv": option.NPV()})

    swaps = []
    for expiry in ("2026-06-19", "2027-03-16"):
        for smile in ([(100.0, 0.2)], [(50.0, 0.3), (100.0, 0.2), (135.0, 0.13)],
                      [(70.0, 0.34), (90.0, 0.27), (100.0, 0.25), (120.0, 0.24)]):
            quoted = [k for k, _ in smile]
            strikes = [20.0 + 0.25 * i for i in range(1521)]
            values = [v for _, v in smile]

            def variance(k):
                if k <= quoted[0]:
                    return values[0] ** 2
                if k >= quoted[-1]:
                    return values[-1] ** 2
                i = next(i for i, q in enumerate(quoted) if q >= k)
                share = (k - quoted[i - 1]) / (quoted[i] - quoted[i - 1])
                return (1 - share) * values[i - 1] ** 2 + share * values[i] ** 2

            matrix = ql.Matrix(len(strikes), 1)
            for i, k in enumerate(strikes):
                matrix[i][0] = math.sqrt(variance(k))
            surface = ql.BlackVarianceSurface(today, null, [date_of(expiry)], strikes, matrix, a365)
            swap = ql.VarianceSwap(ql.Position.Long, 0.04, 1.0, today, date_of(expiry))
            swap.setPricingEngine(ql.ReplicatingVarianceSwapEngine(
                process(100.0, 0.03, 0.0, surface), 0.25, [k for k in strikes if k >= 100.0],
                [k for k in strikes if k <= 100.0]))
            swaps.append({"expiry": expiry, "rate": 0.03, "smile": smile,
                          "variance": swap.variance(), "npv": swap.NPV()})
    return {"as_of": today.ISO(), "asian": asians, "lookback": lookbacks, "variance_swaps": swaps}


def simulated():
    """Options without a closed form in oxi-ito: average strikes, and the best of three."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365, null = ql.Actual365Fixed(), ql.NullCalendar()

    def process(spot, rate, dividend, vol):
        return ql.BlackScholesMertonProcess(
            ql.QuoteHandle(ql.SimpleQuote(spot)),
            ql.YieldTermStructureHandle(ql.FlatForward(today, dividend, a365)),
            ql.YieldTermStructureHandle(ql.FlatForward(today, rate, a365)),
            ql.BlackVolTermStructureHandle(ql.BlackConstantVol(today, null, vol, a365)))

    sides = (("call", ql.Option.Call), ("put", ql.Option.Put))
    dates = [today + 30 * i for i in range(1, 11)]
    exercise = ql.EuropeanExercise(dates[-1])
    strikes = []
    for rate, dividend, vol in ((0.04, 0.0, 0.25), (0.01, 0.05, 0.6)):
        model = process(100.0, rate, dividend, vol)
        for kind, side in sides:
            payoff = ql.PlainVanillaPayoff(side, 100.0)  # The engines ignore this strike.
            geometric = ql.DiscreteAveragingAsianOption(
                ql.Average.Geometric, 1.0, 0, dates, payoff, exercise)
            geometric.setPricingEngine(
                ql.AnalyticDiscreteGeometricAverageStrikeAsianEngine(model))
            arithmetic = ql.DiscreteAveragingAsianOption(
                ql.Average.Arithmetic, 0.0, 0, dates, payoff, exercise)
            arithmetic.setPricingEngine(ql.MCPRDiscreteArithmeticASEngine(
                model, requiredSamples=100_000, seed=42, antitheticVariate=True))
            strikes.append({"rate": rate, "dividend_yield": dividend, "volatility": vol,
                            "kind": kind, "geometric": geometric.NPV(),
                            "arithmetic": arithmetic.NPV(),
                            "arithmetic_error": arithmetic.errorEstimate()})

    spots, volatilities, pairs = [100.0, 95.0, 105.0], [0.25, 0.35, 0.2], [0.4, 0.2, -0.3]
    matrix = ql.Matrix(3, 3, 1.0)
    for (i, j), rho in zip(((0, 1), (0, 2), (1, 2)), pairs):
        matrix[i][j] = matrix[j][i] = rho
    model = ql.StochasticProcessArray(
        [process(s, 0.04, 0.015, v) for s, v in zip(spots, volatilities)], matrix)
    several = []
    for pick, make in (("best", ql.MaxBasketPayoff), ("worst", ql.MinBasketPayoff)):
        for kind, side in sides:
            option = ql.BasketOption(make(ql.PlainVanillaPayoff(side, 100.0)), exercise)
            option.setPricingEngine(ql.MCPREuropeanBasketEngine(
                model, timeSteps=1, requiredSamples=200_000, seed=42, antitheticVariate=True))
            several.append({"pick": pick, "kind": kind, "npv": option.NPV(),
                            "error": option.errorEstimate()})
    return {"as_of": today.ISO(), "expiry": dates[-1].ISO(), "dates": [d.ISO() for d in dates],
            "average_strikes": strikes,
            "three": {"rate": 0.04, "dividend_yield": 0.015, "spots": spots,
                      "volatilities": volatilities, "correlations": pairs, "strike": 100.0,
                      "values": several}}


def early_exercise():
    """Options on two underlyings with early exercise, by finite differences in two dimensions."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365, null = ql.Actual365Fixed(), ql.NullCalendar()

    def process(spot, dividend, vol):
        return ql.BlackScholesMertonProcess(
            ql.QuoteHandle(ql.SimpleQuote(spot)),
            ql.YieldTermStructureHandle(ql.FlatForward(today, dividend, a365)),
            ql.YieldTermStructureHandle(ql.FlatForward(today, 0.05, a365)),
            ql.BlackVolTermStructureHandle(ql.BlackConstantVol(today, null, vol, a365)))

    first, second = process(100.0, 0.06, 0.25), process(95.0, 0.03, 0.35)
    dates = [today + 73 * i for i in range(1, 6)]
    rights = (("dates", ql.BermudanExercise(dates)), ("american", ql.AmericanExercise(today, dates[-1])))
    call, put = ql.Option.Call, ql.Option.Put
    cases = []
    for name, kind, strike, payoff in (
            ("best", "call", 100.0, ql.MaxBasketPayoff(ql.PlainVanillaPayoff(call, 100.0))),
            ("best", "put", 110.0, ql.MaxBasketPayoff(ql.PlainVanillaPayoff(put, 110.0))),
            ("worst", "put", 100.0, ql.MinBasketPayoff(ql.PlainVanillaPayoff(put, 100.0))),
            ("spread", "put", 5.0, ql.SpreadBasketPayoff(ql.PlainVanillaPayoff(put, 5.0))),
            ("average", "put", 100.0, ql.AverageBasketPayoff(ql.PlainVanillaPayoff(put, 100.0),
                                                            [0.5, 0.5]))):
        case = {"name": name, "kind": kind, "strike": strike}
        for right, exercise in rights:
            option = ql.BasketOption(payoff, exercise)
            values = []
            for size in (100, 200):
                option.setPricingEngine(ql.Fd2dBlackScholesVanillaEngine(
                    first, second, 0.3, size, size, size // 2))
                values.append(option.NPV())
            case[right] = values[1]
            case[right + "_error"] = abs(values[1] - values[0])
        cases.append(case)
    return {"as_of": today.ISO(), "dates": [d.ISO() for d in dates], "rate": 0.05,
            "spots": [100.0, 95.0], "dividend_yields": [0.06, 0.03], "volatilities": [0.25, 0.35],
            "correlation": 0.3, "cases": cases}


def heston():
    """European and digital options under the models of Heston and Bates."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365 = ql.Actual365Fixed()
    rate, dividend, spot = 0.05, 0.03, 100.0
    curve, paid = (ql.YieldTermStructureHandle(ql.FlatForward(today, r, a365))
                   for r in (rate, dividend))
    price = ql.QuoteHandle(ql.SimpleQuote(spot))
    # Mostly those of testDifferentIntegrals and testAndersenPiterbargPricing.
    models = {
        "equity": (0.07, 2.0, 0.04, 0.55, -0.8), "high_correlation": (0.07, 1.0, 0.04, 0.55, 0.9),
        "calm": (0.07, 1.0, 0.04, 0.025, -0.75), "wild": (0.07, 1.0, 0.04, 2.0, -0.75),
        "limit": (0.07, 0.4, 0.04, 0.5, 0.8), "rising": (0.1, 1.0, 0.1, 0.75, 0.8),
    }
    jumps = (None, (0.1, -0.3, 0.05), (3.0, 0.02, 0.1))
    integration = ql.AnalyticHestonEngine.AndersenPiterbarg
    cases = []
    for name, (v0, kappa, theta, sigma, rho) in models.items():
        for jump in jumps:
            if jump and name not in ("equity", "rising"):
                continue
            if jump:
                model = ql.BatesModel(ql.BatesProcess(
                    curve, paid, price, v0, kappa, theta, sigma, rho, *jump))
                engine = ql.BatesEngine(model, 1e-14, 10_000_000)
            else:
                model = ql.HestonModel(ql.HestonProcess(
                    curve, paid, price, v0, kappa, theta, sigma, rho))
                engine = ql.AnalyticHestonEngine(
                    model, integration,
                    ql.FourierIntegration.gaussLobatto(1e-12, 1e-12, 1_000_000), 1e-15)
            values = []
            for days in (7, 91, 365, 3650):
                for strike in (60.0, 90.0, 100.0, 115.0, 170.0):
                    option = ql.VanillaOption(ql.PlainVanillaPayoff(ql.Option.Call, strike),
                                              ql.EuropeanExercise(today + days))
                    option.setPricingEngine(engine)
                    values.append({"expiry": (today + days).ISO(), "strike": strike,
                                   "call": option.NPV()})
            cases.append({"name": name, "model": [v0, kappa, theta, sigma, rho], "jumps": jump,
                          "values": values})
    # The parameters of testAnalyticPDFHestonEngine.
    model = ql.HestonModel(ql.HestonProcess(curve, paid, price, 0.1, 4.0, 0.05, 1.0, -0.5))
    engine = ql.AnalyticPDFHestonEngine(model, 1e-9, 1_000_000)
    digitals = []
    for strike in (70.0, 90.0, 100.0, 120.0, 150.0):
        option = ql.VanillaOption(ql.CashOrNothingPayoff(ql.Option.Call, strike, 1.0),
                                  ql.EuropeanExercise(today + 181))
        option.setPricingEngine(engine)
        digitals.append({"strike": strike, "call": option.NPV()})
    return {"as_of": today.ISO(), "spot": spot, "rate": rate, "dividend_yield": dividend,
            "cases": cases,
            "digitals": {"model": [0.1, 4.0, 0.05, 1.0, -0.5], "expiry": (today + 181).ISO(),
                         "values": digitals},
            "cash_dividends": heston_with_dividends(today, curve, paid)}


def heston_with_dividends(today, curve, paid):
    """Options on a share whose known dividends are taken off its price first (escrowed)."""
    dividends, expiry = ((60, 2.0), (240, 3.0)), today + 365
    worth = sum(amount * curve.discount(today + days) / paid.discount(today + days)
                for days, amount in dividends)
    price = ql.QuoteHandle(ql.SimpleQuote(100.0 - worth))
    parameters = (0.07, 2.0, 0.04, 0.55, -0.8)
    model = ql.HestonModel(ql.HestonProcess(curve, paid, price, *parameters))
    engine = ql.AnalyticHestonEngine(
        model, ql.AnalyticHestonEngine.AndersenPiterbarg,
        ql.FourierIntegration.gaussLobatto(1e-12, 1e-12, 1_000_000), 1e-15)
    values = []
    for strike in (60.0, 90.0, 100.0, 115.0, 170.0):
        option = ql.VanillaOption(ql.PlainVanillaPayoff(ql.Option.Call, strike),
                                  ql.EuropeanExercise(expiry))
        option.setPricingEngine(engine)
        values.append({"strike": strike, "call": option.NPV()})
    return {"model": parameters, "expiry": expiry.ISO(), "values": values,
            "dividends": [{"date": (today + days).ISO(), "amount": amount}
                          for days, amount in dividends]}


def heston_paths():
    """American, barrier and geometric Asian options under the model of Heston."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365 = ql.Actual365Fixed()
    curve, paid = (ql.YieldTermStructureHandle(ql.FlatForward(today, r, a365))
                   for r in (0.04, 0.01))
    price = ql.QuoteHandle(ql.SimpleQuote(100.0))
    models = {"calm": (0.04, 1.5, 0.04, 0.3, -0.9), "equity": (0.05, 1.7, 0.07, 0.6, -0.65),
              "rising": (0.02, 1.5, 0.03, 0.3, 0.4)}
    expiry = today + 365
    # Coarser grids are off by a few cents, mostly for want of variances and of steps.
    grid = (300, 250, 200, 0, ql.FdmSchemeDesc.ModifiedCraigSneyd())
    cases = []
    for name, parameters in models.items():
        model = ql.HestonModel(ql.HestonProcess(curve, paid, price, *parameters))
        american = []
        for kind, strike in ((ql.Option.Put, 90.0), (ql.Option.Put, 110.0),
                             (ql.Option.Call, 100.0)):
            option = ql.VanillaOption(ql.PlainVanillaPayoff(kind, strike),
                                      ql.AmericanExercise(today, expiry))
            option.setPricingEngine(ql.FdHestonVanillaEngine(model, *grid))
            american.append({"kind": "put" if kind == ql.Option.Put else "call",
                             "strike": strike, "npv": option.NPV(), "delta": option.delta(),
                             "gamma": option.gamma()})
        barriers = []
        for label, kind, level in (("down", ql.Barrier.DownOut, 85.0),
                                   ("up", ql.Barrier.UpOut, 130.0)):
            option = ql.BarrierOption(kind, level, 2.0,
                                      ql.PlainVanillaPayoff(ql.Option.Call, 100.0),
                                      ql.EuropeanExercise(expiry))
            option.setPricingEngine(ql.FdHestonBarrierEngine(model, *grid))
            barriers.append({"side": label, "level": level, "rebate": 2.0, "strike": 100.0,
                             "npv": option.NPV(), "delta": option.delta()})
        process = ql.HestonProcess(curve, paid, price, *parameters)
        dates = [today + days for days in (73, 146, 219, 292, 365)]
        asians = []
        for strike in (90.0, 100.0, 110.0):
            option = ql.DiscreteAveragingAsianOption(
                ql.Average.Geometric, dates, ql.PlainVanillaPayoff(ql.Option.Call, strike),
                ql.EuropeanExercise(expiry))
            option.setPricingEngine(
                ql.AnalyticDiscreteGeometricAveragePriceAsianHestonEngine(process))
            asians.append({"strike": strike, "npv": option.NPV()})
        cases.append({"name": name, "model": parameters, "american": american,
                      "barriers": barriers, "geometric": asians})
    return {"as_of": today.ISO(), "expiry": expiry.ISO(), "rate": 0.04, "dividend_yield": 0.01,
            "spot": 100.0, "averaged": [(today + d).ISO() for d in (73, 146, 219, 292, 365)],
            "cases": cases}


def local_heston():
    """Options under Heston models scaled to a surface with one volatility."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365 = ql.Actual365Fixed()
    curve, paid = (ql.YieldTermStructureHandle(ql.FlatForward(today, r, a365))
                   for r in (0.04, 0.01))
    price = ql.QuoteHandle(ql.SimpleQuote(100.0))
    volatility = 0.25
    expiry = today + 365
    local = ql.LocalConstantVol(today, volatility, a365)
    black = ql.BlackVolTermStructureHandle(
        ql.BlackConstantVol(today, ql.NullCalendar(), volatility, a365))
    formula = ql.AnalyticEuropeanEngine(ql.BlackScholesMertonProcess(price, paid, curve, black))
    # Settings of QuantLib's own tests, on a grid of 201 prices and 401 variances.
    settings = ql.HestonSLVFokkerPlanckFdmParams(
        201, 401, 500, 30, 2.0, 0, 2, 0.1, 1e-4, 10000, 1e-5, 1e-5, 2.5e-6, 1.0, 0.1, 0.9, 1e-5,
        ql.FdmHestonGreensFct.ZeroCorrelation, ql.FdmSquareRootFwdOp.Log,
        ql.FdmSchemeDesc.ModifiedCraigSneyd())
    cases = []
    for name, parameters, mixing in (("equity", (0.05, 1.7, 0.07, 0.6, -0.65), 1.0),
                                     ("currency", (0.06, 2.0, 0.06, 0.5, 0.2), 0.8)):
        model = ql.HestonModel(ql.HestonProcess(curve, paid, price, *parameters))
        leverage = ql.HestonSLVFDMModel(local, model, expiry + 1, settings, False,
                                        ql.DateVector(), mixing).leverageFunction()
        grid = (200, 200, 100, 0, ql.FdmSchemeDesc.ModifiedCraigSneyd(), leverage, mixing)
        # How far QuantLib is from the surface it started from.
        option = ql.VanillaOption(ql.PlainVanillaPayoff(ql.Option.Call, 100.0),
                                  ql.EuropeanExercise(expiry))
        option.setPricingEngine(formula)
        exact = option.NPV()
        option.setPricingEngine(ql.FdHestonVanillaEngine(model, *grid))
        missed = option.NPV() - exact
        american = []
        for strike in (90.0, 110.0):
            option = ql.VanillaOption(ql.PlainVanillaPayoff(ql.Option.Put, strike),
                                      ql.AmericanExercise(today, expiry))
            option.setPricingEngine(ql.FdHestonVanillaEngine(model, *grid))
            american.append({"strike": strike, "npv": option.NPV()})
        barriers = []
        for side, kind, level in (("up", ql.Barrier.UpOut, 130.0),
                                  ("down", ql.Barrier.DownOut, 85.0)):
            option = ql.BarrierOption(kind, level, 0.0,
                                      ql.PlainVanillaPayoff(ql.Option.Call, 100.0),
                                      ql.EuropeanExercise(expiry))
            option.setPricingEngine(ql.FdHestonBarrierEngine(model, *grid))
            barriers.append({"side": side, "level": level, "npv": option.NPV()})
        cases.append({"name": name, "model": parameters, "mixing": mixing, "missed": missed,
                      "american": american, "barriers": barriers})
    return {"as_of": today.ISO(), "expiry": expiry.ISO(), "rate": 0.04, "dividend_yield": 0.01,
            "spot": 100.0, "volatility": volatility, "cases": cases}


def calibration():
    """Quotes of options on the DAX from the tests of QuantLib, and its fits of both models."""
    today = ql.Date(5, 7, 2002)
    ql.Settings.instance().evaluationDate = today
    a365 = ql.Actual365Fixed()
    days = (13, 41, 75, 165, 256, 345, 524, 703)
    rates = (0.0357, 0.0349, 0.0341, 0.0355, 0.0359, 0.0368, 0.0386, 0.0401)
    curve = ql.YieldTermStructureHandle(ql.ZeroCurve(
        [today, *(today + d for d in days)], [0.0357, *rates], a365))
    dividends = ql.YieldTermStructureHandle(ql.FlatForward(today, 0.0, a365))
    strikes = (3400, 3600, 3800, 4000, 4200, 4400, 4500, 4600, 4800, 5000, 5200, 5400, 5600)
    volatilities = (
        (0.6625, 0.4875, 0.4204, 0.3667, 0.3431, 0.3267, 0.3121, 0.3121),
        (0.6007, 0.4543, 0.3967, 0.3511, 0.3279, 0.3154, 0.2984, 0.2921),
        (0.5084, 0.4221, 0.3718, 0.3327, 0.3155, 0.3027, 0.2919, 0.2889),
        (0.4541, 0.3869, 0.3492, 0.3149, 0.2963, 0.2926, 0.2819, 0.2800),
        (0.4060, 0.3607, 0.3330, 0.2999, 0.2887, 0.2811, 0.2751, 0.2775),
        (0.3726, 0.3396, 0.3108, 0.2781, 0.2788, 0.2722, 0.2661, 0.2686),
        (0.3550, 0.3277, 0.3012, 0.2781, 0.2781, 0.2661, 0.2661, 0.2681),
        (0.3428, 0.3209, 0.2958, 0.2740, 0.2688, 0.2627, 0.2580, 0.2620),
        (0.3302, 0.3062, 0.2799, 0.2631, 0.2573, 0.2533, 0.2504, 0.2544),
        (0.3343, 0.2959, 0.2705, 0.2540, 0.2504, 0.2464, 0.2448, 0.2462),
        (0.3460, 0.2845, 0.2624, 0.2463, 0.2425, 0.2385, 0.2373, 0.2422),
        (0.3857, 0.2860, 0.2578, 0.2399, 0.2357, 0.2327, 0.2312, 0.2351),
        (0.3976, 0.2860, 0.2607, 0.2356, 0.2297, 0.2268, 0.2241, 0.2320))
    periods = [ql.Period((d + 3) // 7, ql.Weeks) for d in days]
    spot = ql.QuoteHandle(ql.SimpleQuote(4468.17))

    def fit(model, engine):
        helpers = []
        for strike, row in zip(strikes, volatilities):
            for period, volatility in zip(periods, row):
                helper = ql.HestonModelHelper(
                    period, ql.TARGET(), 4468.17, strike,
                    ql.QuoteHandle(ql.SimpleQuote(volatility)), curve, dividends,
                    ql.BlackCalibrationHelper.ImpliedVolError)
                helper.setPricingEngine(engine)
                helpers.append(helper)
        model.calibrate(helpers, ql.LevenbergMarquardt(1e-8, 1e-8, 1e-8),
                        ql.EndCriteria(400, 40, 1e-8, 1e-8, 1e-8))
        squares = sum((100 * h.calibrationError())**2 for h in helpers)
        return {"parameters": list(model.params()), "squares": squares}

    heston = ql.HestonModel(ql.HestonProcess(
        curve, dividends, spot, 0.1, 1.0, 0.1, 0.5, -0.5))
    bates = ql.BatesModel(ql.BatesProcess(
        curve, dividends, spot, 0.0433, 1.0, 0.0433, 1.0, 0.0, 1.1098, -0.1285, 0.1702))
    expiries = [ql.TARGET().advance(today, p) for p in periods]
    return {"as_of": today.ISO(), "spot": 4468.17, "strikes": strikes,
            "expiries": [{"date": e.ISO(), "discount": curve.discount(e),
                          "volatilities": [row[i] for row in volatilities]}
                         for i, e in enumerate(expiries)],
            "heston": fit(heston, ql.AnalyticHestonEngine(heston, 128)),
            "bates": fit(bates, ql.BatesEngine(bates, 128))}


def sobol():
    """Checksums of Sobol points in 1,024 dimensions, the first ones and some late ones."""
    result = {}
    for name, skipped in (("first", 0), ("late", 0xFEDCBA98)):
        points = ql.SobolRsg(1024, 0, ql.SobolRsg.JoeKuoD6)
        if skipped:
            points.skipTo(skipped)
        checksum = 0
        for _ in range(100):
            for x in points.nextSequence().value():
                checksum = (checksum * 0x100000001B3 ^ round(x * 2**32)) % 2**64
        result[name] = hex(checksum)
    return result


def several_underlyings():
    """Best and worst of two, spreads, weighted baskets and quanto options."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    a365, null = ql.Actual365Fixed(), ql.NullCalendar()

    def curve(rate):
        return ql.YieldTermStructureHandle(ql.FlatForward(today, rate, a365))

    def surface(vol):
        return ql.BlackVolTermStructureHandle(ql.BlackConstantVol(today, null, vol, a365))

    def process(spot, rate, dividend, vol):
        return ql.BlackScholesMertonProcess(ql.QuoteHandle(ql.SimpleQuote(spot)), curve(dividend),
                                            curve(rate), surface(vol))

    sides = (("call", ql.Option.Call), ("put", ql.Option.Put))
    pairs = []
    for expiry in ("2026-06-19", "2028-03-16"):
        for spots, dividends, vols in (((100.0, 105.0), (0.0, 0.02), (0.25, 0.3)),
                                       ((110.0, 90.0), (0.03, 0.02), (0.3, 0.2)),
                                       ((60.0, 95.0), (0.01, 0.0), (0.6, 0.12))):
            models = [process(s, 0.04, q, v) for s, q, v in zip(spots, dividends, vols)]
            for rho in (-0.95, -0.3, 0.0, 0.5, 0.9, 0.99):
                engines = {"stulz": ql.StulzEngine(*models, rho),
                           "kirk": ql.KirkEngine(*models, rho),
                           "bjerksund_stensland": ql.BjerksundStenslandSpreadEngine(*models, rho)}
                for kind, side in sides:
                    case = {"expiry": expiry, "rate": 0.04, "spots": spots,
                            "dividend_yields": dividends, "volatilities": vols,
                            "correlation": rho, "kind": kind}

                    def value(payoff, strike, engine):
                        plain = ql.PlainVanillaPayoff(side, strike)
                        option = ql.BasketOption(payoff(plain),
                                                 ql.EuropeanExercise(date_of(expiry)))
                        option.setPricingEngine(engines[engine])
                        return option.NPV()

                    case["best"] = [[k, value(ql.MaxBasketPayoff, k, "stulz")]
                                    for k in (75.0, 100.0, 130.0)]
                    case["worst"] = [[k, value(ql.MinBasketPayoff, k, "stulz")]
                                     for k in (60.0, 90.0, 110.0)]
                    for engine in ("kirk", "bjerksund_stensland"):
                        case[engine] = [[k, value(ql.SpreadBasketPayoff, k, engine)]
                                        for k in (0.0, 5.0, 25.0)]
                    pairs.append(case)

    # Correlations of a book of four, from QuantLib's test-suite/basketoption.cpp.
    rho = [[1.0, 0.5, 0.35, 0.35], [0.5, 1.0, 0.5, 0.6], [0.35, 0.5, 1.0, -0.1],
           [0.35, 0.6, -0.1, 1.0]]
    spots, vols, dividends = [80.0, 120.0, 100.0, 100.0], [0.3, 0.4, 0.2, 0.35], \
        [0.01, 0.03, 0.07, 0.04]
    baskets = []
    for weights, strikes in (([0.25, 0.25, 0.25, 0.25], (70.0, 100.0, 140.0)),
                             ([2.0, 1.0, -1.0, -1.5], (-20.0, 0.0, 30.0)),
                             ([1.0, -1.0], (-45.0, -40.0, 5.0))):
        n = len(weights)
        models = [process(*x) for x in zip(spots[:n], [0.03] * n, dividends, vols)]
        matrix = ql.Matrix(n, n)
        for i in range(n):
            for j in range(n):
                matrix[i][j] = rho[i][j]
        engine = ql.ChoiBasketEngine(models, matrix, 30.0, 200000, True, True)
        for strike in strikes:
            for kind, side in sides:
                option = ql.BasketOption(
                    ql.AverageBasketPayoff(ql.PlainVanillaPayoff(side, strike), ql.Array(weights)),
                    ql.EuropeanExercise(date_of("2027-09-16")))
                option.setPricingEngine(engine)
                baskets.append({"weights": weights, "strike": strike, "kind": kind,
                                "npv": option.NPV()})

    scheme = ql.QdFpTanhSinhIterationScheme(25, 30, 1e-10)
    quantos = []
    for expiry in ("2026-06-19", "2028-03-16"):
        date = date_of(expiry)
        for paid, own, dividend, vol, fx_vol, corr in (
                (0.02, 0.045, 0.01, 0.2, 0.1, 0.3), (0.05, 0.01, 0.0, 0.45, 0.15, -0.7),
                (0.03, 0.03, 0.04, 0.3, 0.08, 1.0)):
            model = process(100.0, paid, dividend, vol)
            rates = (curve(own), surface(fx_vol), ql.QuoteHandle(ql.SimpleQuote(corr)))
            # The same growth from a dividend yield, as QuantLib's precise engine for American
            # options has no quanto version.
            same = process(100.0, paid, dividend + paid - own + corr * vol * fx_vol, vol)
            for kind, side in sides:
                for strike in (85.0, 100.0, 120.0):
                    payoff = ql.PlainVanillaPayoff(side, strike)
                    case = {"expiry": expiry, "payout_rate": paid, "rate": own,
                            "dividend_yield": dividend, "volatility": vol,
                            "fx_volatility": fx_vol, "correlation": corr, "kind": kind,
                            "strike": strike}
                    option = ql.QuantoVanillaOption(payoff, ql.EuropeanExercise(date))
                    option.setPricingEngine(ql.QuantoEuropeanEngine(model, *rates))
                    case["european"] = {
                        "npv": option.NPV(), "delta": option.delta(), "gamma": option.gamma(),
                        "vega": option.vega(), "fx_vega": option.qvega(),
                        "correlation": option.qlambda(), "rho": option.rho() + option.qrho(),
                        "dividend_rho": option.dividendRho()}
                    option = ql.VanillaOption(payoff, ql.AmericanExercise(today, date))
                    option.setPricingEngine(ql.QdFpAmericanEngine(same, scheme))
                    case["american"] = option.NPV()
                    for name, barrier, level in (("above_80", ql.Barrier.DownOut, 80.0),
                                                 ("below_130", ql.Barrier.UpOut, 130.0)):
                        option = ql.QuantoBarrierOption(barrier, level, 1.5, payoff,
                                                        ql.EuropeanExercise(date))
                        option.setPricingEngine(ql.QuantoBarrierEngine(model, *rates))
                        case[name] = option.NPV()
                    quantos.append(case)
    return {"as_of": today.ISO(), "pairs": pairs,
            "basket": {"expiry": "2027-09-16", "rate": 0.03, "spots": spots, "volatilities": vols,
                       "dividend_yields": dividends, "correlations": rho, "cases": baskets},
            "quantos": quantos}


def caps_and_floors():
    """Caps, floors and collars on EURIBOR and overnight rates, and Bachelier's formula."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    ql.IborCoupon.createIndexedCoupons()
    day_count, null = ql.Actual365Fixed(), ql.nullDouble()
    curves = {"ESTR": 0.021, "SOFR": 0.036, "EURIBOR-3M": 0.0225, "EURIBOR-6M": 0.024}
    handles = {n: ql.YieldTermStructureHandle(ql.FlatForward(today, r, day_count))
               for n, r in curves.items()}
    made = {"ESTR": ql.Estr(handles["ESTR"]), "SOFR": ql.Sofr(handles["SOFR"]),
            "EURIBOR-3M": ql.Euribor3M(handles["EURIBOR-3M"]),
            "EURIBOR-6M": ql.Euribor6M(handles["EURIBOR-6M"])}
    fixings = {}
    for name, index in made.items():
        index.clearFixings()
        days = list(index.fixingCalendar().businessDayList(ql.Date(1, 9, 2025), today - 1))
        rates = [round(curves[name] + 1e-4 * math.sin(i), 8) for i in range(len(days))]
        index.addFixings(days, rates)
        fixings[name] = [[d.ISO(), r] for d, r in zip(days, rates)]

    # Volatilities by date and strike, one for each kind.
    dates = [ql.Date(16, 9, 2026), ql.Date(16, 9, 2028), ql.Date(16, 3, 2032), ql.Date(16, 3, 2037)]
    strikes = [-0.01, 0.01, 0.02, 0.03, 0.05]
    kinds = {"normal": (ql.Normal, 0.0, 0.0080, 0.0004),
             "lognormal": (ql.ShiftedLognormal, 0.0, 0.30, 0.02),
             "shifted": (ql.ShiftedLognormal, 0.03, 0.17, 0.01)}
    surfaces, flat = {}, {}
    for kind, (code, shift, level, step) in kinds.items():
        own = strikes[1:] if kind == "lognormal" else strikes
        rows = [[round(level + step * (abs(j - 2) - 0.3 * j - 0.6 * i), 6) for j in range(len(own))]
                for i in range(len(dates))]
        quotes = [[ql.QuoteHandle(ql.SimpleQuote(v)) for v in row] for row in rows]
        stripped = ql.StrippedOptionlet(0, TARGET, ql.Following, made["EURIBOR-6M"], dates, own,
                                        quotes, day_count, code, shift)
        surface = ql.StrippedOptionletAdapter(stripped)
        surface.enableExtrapolation()
        surfaces[kind] = {"strikes": own, "rows": rows, "shift": shift, "flat": level, "checks": [
            [d.ISO(), k, surface.volatility(d, k)]
            for d in (dates[0], ql.Date(1, 7, 2027), dates[2], ql.Date(3, 11, 2035))
            for k in (0.012, 0.02, 0.0444)]}
        flat[kind] = ql.OptionletVolatilityStructureHandle(ql.ConstantOptionletVolatility(
            today, TARGET, ql.Following, level, day_count, code, shift))
        surfaces[kind]["handle"] = ql.OptionletVolatilityStructureHandle(surface)

    def leg_of(name, start, tenor):
        index = made[name]
        mf = ql.ModifiedFollowing
        schedule = ql.Schedule(start, start + ql.Period(tenor), index.tenor(), TARGET, mf, mf,
                               ql.DateGeneration.Backward, False)
        return ql.IborLeg([1e6], schedule, index, index.dayCounter(), ql.ModifiedFollowing)

    term = []
    spot, seasoned = ql.Date(18, 3, 2026), ql.Date(18, 11, 2025)
    for name, start, tenor in (("EURIBOR-6M", spot, "5Y"), ("EURIBOR-6M", seasoned, "10Y"),
                               ("EURIBOR-3M", ql.Date(16, 9, 2026), "2Y")):
        for limits in ({"cap": 0.03}, {"floor": 0.0175}, {"cap": 0.02, "floor": 0.02},
                       {"cap": 0.035, "floor": 0.01}):
            for kind, (code, shift, _, _) in kinds.items():
                leg = leg_of(name, start, tenor)
                if "cap" in limits and "floor" in limits:
                    option = ql.Collar(leg, [limits["cap"]], [limits["floor"]])
                elif "cap" in limits:
                    option = ql.Cap(leg, [limits["cap"]])
                else:
                    option = ql.Floor(leg, [limits["floor"]])
                engine = ql.BachelierCapFloorEngine if code == ql.Normal else ql.BlackCapFloorEngine
                case = {"index": name, "start": start.ISO(), "tenor": tenor, "kind": kind,
                        **limits}
                for label, surface in (("flat", flat[kind]), ("smile", surfaces[kind]["handle"])):
                    option.setPricingEngine(engine(handles["ESTR"], surface))
                    case[label] = {"npv": option.NPV(), "vega": option.vega(),
                                   "prices": list(option.optionletsPrice()),
                                   "deltas": list(option.optionletsDelta()),
                                   "forwards": list(option.optionletsAtmForward())}
                case["fair_rate"] = option.atmRate(handles["ESTR"].currentLink())
                term.append(case)

    overnight = []
    for name, calendar, lag in (("ESTR", TARGET, 1), ("SOFR", CALENDARS["US-SOFR"], 2)):
        index, level = made[name], curves[name]
        # Not started, under way, and starting after the volatilities begin.
        for start in (ql.Date(18, 3, 2026), ql.Date(16, 1, 2026), ql.Date(17, 9, 2029)):
            end = calendar.adjust(start + ql.Period("3M"), ql.ModifiedFollowing)
            for accrual in (("compounded", 0, 0, False), ("compounded", 5, 0, True),
                            ("compounded", 5, 2, False), ("simple", 0, 0, False)):
                averaging, lookback, lockout, shifted = accrual
                pay = calendar.advance(end, lag, ql.Days)
                coupon = ql.OvernightIndexedCoupon(
                    pay, 1e6, start, end, index, 1.0, 0.0, ql.Date(), ql.Date(), index.dayCounter(),
                    False, ql.RateAveraging.Simple if averaging == "simple"
                    else ql.RateAveraging.Compound, lookback if lookback else ql.nullInt(), lockout,
                    shifted)
                for kind in kinds:
                    for whole in (False, True):
                        case = {"index": name, "start": start.ISO(), "end": end.ISO(),
                                "payment_lag": lag, "accrual": accrual_json(accrual),
                                "kind": kind, "whole_periods": whole, "options": []}
                        for smile in (False, True):
                            handle = surfaces[kind]["handle"] if smile else flat[kind]
                            pricer = (ql.BlackAveragingOvernightIndexedCouponPricer
                                      if averaging == "simple"
                                      else ql.BlackCompoundingOvernightIndexedCouponPricer)
                            pricer = pricer(handle, whole)
                            for side, strike in (("cap", level + 0.002), ("floor", level - 0.001)):
                                capped = ql.CappedFlooredOvernightIndexedCoupon(
                                    coupon, *((strike, null) if side == "cap" else (null, strike)))
                                capped.setPricer(pricer)
                                rate = capped.rate()
                                # Forward rates come from the coupon without its option.
                                forward = coupon.rate()
                                paid = coupon.accrualPeriod() * 1e6 * handles[name].discount(pay)
                                value = (forward - rate) if side == "cap" else (rate - forward)
                                case["options"].append({"smile": smile, "side": side,
                                                        "strike": strike, "forward": forward,
                                                        "npv": value * paid})
                        overnight.append(case)
    for surface in surfaces.values():
        del surface["handle"]

    rng = random.Random(21)
    formula = []
    for _ in range(300):
        forward = rng.uniform(-0.01, 0.06)
        deviation = 10 ** rng.uniform(-4, -1.3)
        strike = forward + deviation * rng.uniform(-5, 5)
        kind = rng.choice(("call", "put"))
        option = ql.Option.Call if kind == "call" else ql.Option.Put
        formula.append([kind, forward, strike, deviation,
                        ql.bachelierBlackFormula(option, strike, forward, deviation, 0.97)])
    return {"as_of": today.ISO(), "notional": 1e6, "curves": curves, "fixings": fixings,
            "dates": [d.ISO() for d in dates], "surfaces": surfaces, "term": term,
            "overnight": overnight, "formula": formula}


def cap_quotes():
    """Volatilities of single periods from quotes for whole caps, and strikes that change."""
    day_count = ql.Actual365Fixed()
    ql.IborCoupon.createIndexedCoupons()
    smooth = ["1Y", "18M", "2Y", "30M", "3Y", "42M", "4Y", "54M", "5Y"]
    # From QuantLib's test-suite/optionletstripper.cpp, which also has the curves below.
    tenors = ["1Y", "18M", "2Y", "3Y", "4Y", "5Y", "6Y", "7Y", "8Y", "9Y", "10Y", "12Y", "15Y",
              "20Y", "25Y", "30Y"]
    lognormal = (
        "28.7 27.4 25.6 24.5 22.7 14.8  9.6  9.0 11.0 13.9 16.6 19.0 21.4 "
        "30.3 25.8 22.0 20.3 19.0 15.3 12.6 11.8 14.7 16.5 18.0 19.2 21.2 "
        "30.3 25.7 21.6 19.6 18.2 15.4 13.4 12.7 14.9 16.6 18.0 19.2 21.2 "
        "30.5 26.6 22.6 20.3 19.0 16.7 15.1 14.4 16.0 17.2 18.3 19.3 20.9 "
        "29.4 26.1 21.6 20.1 19.0 17.1 15.8 15.1 16.3 17.2 18.1 18.8 20.1 "
        "27.6 24.8 21.2 19.9 18.9 17.2 16.0 15.5 16.2 17.0 17.7 18.3 19.5 "
        "26.0 23.7 21.0 19.8 18.8 17.2 16.1 15.6 16.1 16.7 17.3 17.9 19.0 "
        "25.0 23.1 20.8 19.6 18.7 17.2 16.2 15.6 16.0 16.5 17.0 17.5 18.5 "
        "24.4 22.6 20.6 19.5 18.6 17.1 16.1 15.6 15.8 16.2 16.6 17.1 18.0 "
        "23.9 22.2 20.4 19.3 18.5 17.0 16.0 15.5 15.6 15.9 16.3 16.8 17.7 "
        "23.5 21.9 20.2 19.2 18.3 16.9 15.9 15.4 15.4 15.6 16.0 16.4 17.3 "
        "22.7 21.2 19.7 18.7 17.9 16.6 15.6 15.1 14.9 15.0 15.3 15.7 16.5 "
        "22.0 20.6 19.2 18.3 17.5 16.2 15.3 14.7 14.4 14.4 14.7 15.1 15.8 "
        "21.1 19.7 18.5 17.6 16.8 15.6 14.7 14.2 13.8 13.8 14.0 14.4 15.1 "
        "20.4 19.2 18.0 17.1 16.4 15.2 14.3 13.8 13.4 13.4 13.7 14.0 14.8 "
        "20.0 18.7 17.6 16.7 16.0 14.8 14.0 13.5 13.1 13.2 13.5 13.9 14.6")
    # The last of the third row is 2.68 there, which makes the cap worth less than the shorter one.
    normal = (
        "0.49 0.39 0.34 0.31 0.34 0.37 0.50 0.75 0.99 1.21 1.64 2.44 4.29 "
        "0.44 0.36 0.33 0.31 0.33 0.35 0.45 0.65 0.83 1.00 1.32 1.93 3.30 "
        "0.40 0.35 0.33 0.31 0.33 0.34 0.41 0.55 0.69 0.82 1.08 1.56 2.70 "
        "0.42 0.39 0.38 0.37 0.38 0.39 0.43 0.54 0.64 0.74 0.94 1.31 2.18 "
        "0.46 0.43 0.42 0.41 0.42 0.43 0.47 0.56 0.66 0.75 0.93 1.28 2.07 "
        "0.49 0.47 0.46 0.45 0.46 0.47 0.51 0.59 0.68 0.76 0.93 1.25 1.99 "
        "0.51 0.49 0.49 0.48 0.49 0.50 0.54 0.62 0.70 0.78 0.94 1.24 1.94 "
        "0.52 0.51 0.51 0.51 0.52 0.53 0.56 0.63 0.71 0.79 0.94 1.23 1.89 "
        "0.53 0.52 0.52 0.52 0.53 0.54 0.57 0.65 0.72 0.79 0.94 1.21 1.83 "
        "0.55 0.54 0.54 0.54 0.55 0.56 0.59 0.66 0.72 0.79 0.91 1.15 1.71 "
        "0.56 0.56 0.56 0.56 0.57 0.58 0.61 0.67 0.72 0.78 0.89 1.09 1.59 "
        "0.59 0.58 0.58 0.59 0.59 0.60 0.63 0.68 0.73 0.78 0.86 1.03 1.45 "
        "0.61 0.61 0.61 0.61 0.62 0.62 0.64 0.69 0.73 0.77 0.85 1.02 1.44 "
        "0.62 0.62 0.63 0.63 0.64 0.64 0.65 0.69 0.72 0.76 0.82 0.96 1.32 "
        "0.62 0.63 0.63 0.63 0.65 0.66 0.66 0.68 0.72 0.74 0.80 0.93 1.25 "
        "0.62 0.62 0.62 0.62 0.66 0.67 0.67 0.67 0.72 0.72 0.78 0.90 1.25")
    discounting = {
        42124: -0.00292, 42129: -0.00292, 42143: -0.001441, 42221: -0.00117, 42254: -0.001204,
        42282: -0.001212, 42313: -0.001223, 42345: -0.001236, 42374: -0.001221, 42405: -0.001238,
        42465: -0.001262, 42495: -0.00125, 42587: -0.001256, 42681: -0.001233, 42772: -0.00118,
        42860: -0.001108, 43227: -0.000619, 43956: 0.000833, 44321: 0.001617, 44686: 0.002414,
        45051: 0.003183, 45418: 0.003883, 45782: 0.004514, 46147: 0.005074, 46512: 0.005606,
        47609: 0.006856, 49436: 0.00813, 51263: 0.008709, 53087: 0.009136, 56739: 0.009601,
        60392: 0.009384}
    forwarding = {
        42124: 0.000649, 42313: 0.000649, 42436: 0.000684, 42556: 0.000717, 42618: 0.000745,
        42800: 0.000872, 42830: 0.000905, 42860: 0.000954, 43227: 0.001532, 43591: 0.002319,
        43956: 0.003147, 44321: 0.003949, 44686: 0.004743, 45051: 0.00551, 45418: 0.006198,
        45782: 0.006798, 46147: 0.007339, 46512: 0.007832, 46878: 0.008242, 47245: 0.008614,
        47609: 0.008935, 47973: 0.009205, 48339: 0.009443, 48704: 0.009651, 49069: 0.009818,
        49436: 0.009952, 49800: 0.010054, 50165: 0.010146, 50530: 0.010206, 50895: 0.010266,
        51263: 0.010315, 51627: 0.010365, 51991: 0.010416, 52356: 0.010468, 52722: 0.010519,
        53087: 0.010571, 54913: 0.010757, 56739: 0.010806, 60392: 0.010423, 64045: 0.010217}

    def nodes(today, zeros):
        """Discount factors, between which forward rates are constant here but not in QuantLib."""
        dates = [ql.Date(d) for d in zeros]
        return [[d.ISO(), math.exp(-r * day_count.yearFraction(today, d))]
                for d, r in zip(dates, zeros.values())]

    def table(text, scale, columns):
        values = [round(float(v) * scale, 12) for v in text.split()]
        return [values[i:i + columns] for i in range(0, len(values), columns)]

    def bump(level, step, count):
        """A smile whose level rises with the length of the cap."""
        return [[round(level * (1 + 0.05 * i) + step * (abs(j - 2) - 0.3 * j), 8)
                 for j in range(count)] for i in range(len(smooth))]

    own = [0.01, 0.02, 0.03, 0.04, 0.05]
    flat = {42124: 0.03, 64045: 0.03}
    cases = [
        ("normal", ql.Normal, 0.0, ql.Date(30, 4, 2015), smooth, own, bump(0.0070, 2e-4, 5), flat),
        ("lognormal", ql.ShiftedLognormal, 0.0, ql.Date(30, 4, 2015), smooth, own,
         bump(0.25, 0.01, 5), flat),
        ("shifted", ql.ShiftedLognormal, 0.03, ql.Date(30, 4, 2015), smooth, own,
         bump(0.13, 0.005, 5), flat),
        ("lognormal", ql.ShiftedLognormal, 0.0, ql.Date(28, 10, 2013), tenors,
         [0.015, 0.0175, 0.02, 0.0225, 0.025, 0.03, 0.035, 0.04, 0.05, 0.06, 0.07, 0.08, 0.1],
         table(lognormal, 0.01, 13), {41575: 0.04, 64045: 0.04}),
        ("normal", ql.Normal, 0.0, ql.Date(30, 4, 2015), tenors,
         [-0.005, -0.0025, -0.00125, 0.0, 0.00125, 0.0025, 0.005, 0.01, 0.015, 0.02, 0.03, 0.05,
          0.1], table(normal, 0.01, 13), forwarding),
    ]
    result = []
    for kind, code, shift, today, lengths, strikes, rows, zeros in cases:
        ql.Settings.instance().evaluationDate = today
        discount = discounting if zeros is forwarding else zeros
        curves = {}
        for name, rates in (("EURIBOR-6M", zeros), ("DISCOUNT", discount)):
            points = nodes(today, rates)
            curve = ql.DiscountCurve([ql.Date(d) for d in rates], [p[1] for p in points], day_count)
            curves[name] = (points, ql.YieldTermStructureHandle(curve))
        index = ql.Euribor6M(curves["EURIBOR-6M"][1])
        index.clearFixings()
        pay = curves["DISCOUNT"][1]
        engine = ql.BachelierCapFloorEngine if code == ql.Normal else ql.BlackCapFloorEngine
        case = {"as_of": today.ISO(), "kind": kind, "shift": shift, "tenors": lengths,
                "strikes": strikes, "quotes": rows,
                "curves": {n: c[0] for n, c in curves.items()}, "prices": []}
        for tenor, row in zip(lengths, rows):
            prices = []
            for strike, quote in zip(strikes, row):
                cap = ql.MakeCapFloor(ql.CapFloor.Cap, ql.Period(tenor), index, strike)
                cap = ql.as_capfloor(cap) if hasattr(ql, "as_capfloor") else cap
                volatility = ql.QuoteHandle(ql.SimpleQuote(quote))
                cap.setPricingEngine(
                    engine(pay, volatility) if code == ql.Normal
                    else engine(pay, volatility, day_count, shift))
                prices.append(cap.NPV())
            case["prices"].append(prices)
        if lengths is smooth:
            surface = ql.CapFloorTermVolSurface(0, TARGET, ql.Following,
                                                [ql.Period(t) for t in lengths], strikes,
                                                ql.Matrix(rows), day_count)
            stripper = ql.OptionletStripper1(surface, index, ql.nullDouble(), 1e-14, 1000, pay,
                                             code, shift)
            case["solved"] = [[d.ISO(), list(stripper.optionletVolatilities(i))]
                              for i, d in enumerate(stripper.optionletFixingDates())]
        result.append(case)

    # Strikes that change, with the flat volatility of the first case.
    today = ql.Date(30, 4, 2015)
    ql.Settings.instance().evaluationDate = today
    curve = ql.YieldTermStructureHandle(ql.FlatForward(today, 0.03, day_count))
    index = ql.Euribor6M(curve)
    start = ql.Date(5, 5, 2015)
    mf = ql.ModifiedFollowing
    schedule = ql.Schedule(start, ql.Date(5, 5, 2018), index.tenor(), TARGET, mf, mf,
                           ql.DateGeneration.Backward, False)
    leg = ql.IborLeg([1e6], schedule, index, index.dayCounter(), mf)
    caps, floors = [0.03, 0.031, 0.033, 0.036, 0.04, 0.045], [0.01, 0.01, 0.015, 0.02, 0.02, 0.025]
    changing = {"as_of": today.ISO(), "start": start.ISO(), "tenor": "3Y", "rate": 0.03,
                "volatility": 0.008, "notional": 1e6, "caps": caps, "floors": floors}
    for name, option in (("cap", ql.Cap(leg, caps)), ("floor", ql.Floor(leg, floors)),
                         ("collar", ql.Collar(leg, caps, floors))):
        option.setPricingEngine(ql.BachelierCapFloorEngine(
            curve, ql.QuoteHandle(ql.SimpleQuote(0.008))))
        changing[name] = option.NPV()
    return {"cases": result, "changing": changing}


def swaptions():
    """European swaptions on EURIBOR and overnight swaps, by delivery and in cash."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    ql.IborCoupon.createIndexedCoupons()
    day_count, mf = ql.Actual365Fixed(), ql.ModifiedFollowing
    curves = {"ESTR": 0.021, "SOFR": 0.036, "EURIBOR-6M": 0.024, "EURIBOR-3M": 0.0225}
    handles = {n: ql.YieldTermStructureHandle(ql.FlatForward(today, r, day_count))
               for n, r in curves.items()}
    term = {"EURIBOR-6M": ql.Euribor6M(handles["EURIBOR-6M"]),
            "EURIBOR-3M": ql.Euribor3M(handles["EURIBOR-3M"])}
    overnight = {"ESTR": ql.Estr(handles["ESTR"]), "SOFR": ql.Sofr(handles["SOFR"])}

    # Volatilities at the money, and how far those of other strikes lie from them, for fewer swaps.
    expiries, lengths = ["1M", "1Y", "5Y", "10Y", "20Y"], ["1Y", "2Y", "5Y", "10Y", "30Y"]
    smile_expiries, smile_lengths = ["1Y", "10Y"], ["2Y", "10Y", "30Y"]
    offsets = [-0.01, -0.005, 0.0, 0.005, 0.01]
    kinds = {"normal": (ql.Normal, 0.0, 0.0080, 0.0006),
             "lognormal": (ql.ShiftedLognormal, 0.0, 0.30, 0.03),
             "shifted": (ql.ShiftedLognormal, 0.03, 0.15, 0.01)}
    base = ql.EuriborSwapIsdaFixA(ql.Period("10Y"), handles["EURIBOR-6M"], handles["ESTR"])
    short = ql.EuriborSwapIsdaFixA(ql.Period("1Y"), handles["EURIBOR-6M"], handles["ESTR"])
    surfaces, used = {}, {}
    for kind, (code, shift, level, step) in kinds.items():
        rows = [[round(level * (1 + 0.1 * math.sin(i + 2 * j)) - step * 0.2 * i, 8)
                 for j in range(len(lengths))] for i in range(len(expiries))]
        spreads = [[[round(step * (200 * abs(k) - 40 * k) * (1 - 0.1 * i - 0.15 * j), 8)
                     for k in offsets] for j in range(len(smile_lengths))]
                   for i in range(len(smile_expiries))]
        matrix = ql.SwaptionVolatilityMatrix(
            TARGET, mf, [ql.Period(t) for t in expiries], [ql.Period(t) for t in lengths],
            ql.Matrix(rows), day_count, True, code,
            ql.Matrix([[shift] * len(lengths)] * len(expiries)))
        cube = ql.InterpolatedSwaptionVolatilityCube(
            ql.SwaptionVolatilityStructureHandle(matrix),
            [ql.Period(t) for t in smile_expiries], [ql.Period(t) for t in smile_lengths], offsets,
            [[ql.QuoteHandle(ql.SimpleQuote(v)) for v in row]
             for table in spreads for row in table], base, short, False)
        checks = []
        for date in (ql.Date(16, 3, 2027), ql.Date(20, 9, 2029), ql.Date(17, 3, 2031)):
            for months in (24, 84, 120, 264):
                length = ql.Period(months, ql.Months)
                forward = cube.atmStrike(date, length)
                own = [matrix.volatility(date, length, 0.0)]
                own += [cube.volatility(date, length, forward + x) for x in (-0.0072, 0.0, 0.0031)]
                checks.append([date.ISO(), f"{months}M", forward, own])
        surfaces[kind] = {"shift": shift, "flat": level, "rows": rows, "spreads": spreads,
                          "checks": checks}
        used[kind] = (code, shift, level, ql.SwaptionVolatilityStructureHandle(cube))

    settlements = {
        "delivery": (ql.Settlement.Physical, ql.Settlement.PhysicalOTC),
        "cash": (ql.Settlement.Cash, ql.Settlement.CollateralizedCashPrice),
        "par_yield": (ql.Settlement.Cash, ql.Settlement.ParYieldCurve)}

    def values(swap, expiry, discount, smile):
        result = []
        for kind, (code, shift, level, cube) in used.items():
            for settlement, method in settlements.items():
                option = ql.Swaption(swap, ql.EuropeanExercise(expiry), *method)
                normal = code == ql.Normal
                engine = ql.BachelierSwaptionEngine if normal else ql.BlackSwaptionEngine
                if smile:
                    option.setPricingEngine(engine(discount, cube))
                else:
                    quote = ql.QuoteHandle(ql.SimpleQuote(level))
                    option.setPricingEngine(engine(discount, quote, day_count) if normal
                                            else engine(discount, quote, day_count, shift))
                result.append({
                    "kind": kind, "smile": smile, "settlement": settlement, "npv": option.NPV(),
                    "annuity": option.annuity(), "forward": option.atmForward(),
                    "strike": option.strike(), "vega": option.vega(), "delta": option.delta(),
                    "deviation": option.stdDev()})
        return result

    cases = []
    for name, expiry, tenor in (("EURIBOR-6M", "3M", "5Y"), ("EURIBOR-6M", "2Y", "7Y"),
                                ("EURIBOR-6M", "5Y", "10Y"), ("EURIBOR-6M", "9Y", "30Y"),
                                ("EURIBOR-3M", "1Y", "1Y")):
        date = TARGET.advance(today, ql.Period(expiry), mf)
        start = TARGET.advance(date, 2, ql.Days)
        for receive in (False, True):
            for rate, spread in ((0.0275, 0.0), (0.02, 0.0), (0.03, 0.002)):
                swap = term_swap(term[name], handles["ESTR"], start, tenor, rate, spread, receive)
                case = {"index": name, "expiry": date.ISO(), "start": start.ISO(), "tenor": tenor,
                        "rate": rate, "spread": spread, "receive": receive, "payment_lag": 0}
                # Before the first expiry of the smiles QuantLib goes on in straight lines.
                smiles = (False, True) if expiry in ("2Y", "5Y", "9Y") else (False,)
                case["values"] = [v for s in smiles for v in values(swap, date, handles["ESTR"], s)]
                cases.append(case)
    for name, calendar, lag in (("ESTR", TARGET, 1), ("SOFR", CALENDARS["US-SOFR"], 2),
                                ("SOFR", CALENDARS["US-SOFR"], 0)):
        for expiry, tenor in (("6M", "2Y"), ("5Y", "10Y")):
            date = calendar.advance(today, ql.Period(expiry), mf)
            start = calendar.advance(date, 2, ql.Days)
            for receive in (False, True):
                for rate, spread in ((0.03, 0.0), (0.0325, 0.001)):
                    swap = make(handles[name], overnight[name], start, tenor, rate, spread, lag,
                                receive)
                    cases.append({
                        "index": name, "expiry": date.ISO(), "start": start.ISO(), "tenor": tenor,
                        "rate": rate, "spread": spread, "receive": receive, "payment_lag": lag,
                        "values": values(swap, date, handles[name], False)})
    return {"as_of": today.ISO(), "notional": 1e6, "curves": curves, "expiries": expiries,
            "lengths": lengths, "smile_expiries": smile_expiries, "smile_lengths": smile_lengths,
            "offsets": offsets, "surfaces": surfaces, "cases": cases}


def sabr_on_a_grid(forward, years, alpha, beta, nu, rho, strikes, cells=9000, steps=100):
    """Out-of-the-money options in the equation of Hagan and Kumar, "Arbitrage Free SABR" (2013).

    Their own scheme: cells of one width in the rate and Crank-Nicolson, after a few implicit
    steps. It is independent of oxi-ito, whose cells have one width in standard deviations.
    """
    rest = 1 - beta
    angle = nu / 2 * 5 * math.sqrt(years)
    away = 2 / nu * math.sinh(angle) * (math.cosh(angle) + rho * math.sinh(angle)) * alpha
    top = (forward**rest + rest * away) ** (1 / rest)
    place = round(forward / (top / cells) + 0.5)
    width = forward / (place - 0.5)
    middles = [(i + 0.5) * width for i in range(cells)]
    speeds, growths = [], []
    for x in middles:
        y = (x**rest - forward**rest) / (alpha * rest)
        size = (alpha * x**beta) ** 2 * (1 + 2 * rho * nu * y + (nu * y) ** 2)
        same = abs(x - forward) < 1e-9 * forward
        slope = beta * forward ** (beta - 1) if same else (x**beta - forward**beta) / (x - forward)
        speeds.append(size / 2 / width**2)
        growths.append(rho * nu * alpha * slope)
    mass = [0.0] * cells
    mass[place - 1] = 1.0
    low = high = now = 0.0
    step = years / steps
    for length, part in [(step / 2, 1.0)] * 4 + [(step, 0.5)] * (steps - 2):
        old = [s * math.exp(g * now) for s, g in zip(speeds, growths)]
        now += length
        new = [s * math.exp(g * now) for s, g in zip(speeds, growths)]
        # Masses vanish at both ends, half a cell beyond the outer middles.
        def flow(pace, m):
            p = [0.0] + [a * b for a, b in zip(pace, m)] + [0.0]
            p[0], p[-1] = -p[1], -p[-2]
            return p
        p = flow(old, mass)
        weight = length * (1 - part)
        right = [m + weight * (p[i] - 2 * p[i + 1] + p[i + 2]) for i, m in enumerate(mass)]
        low += weight * 2 * p[1]
        high += weight * 2 * p[-2]
        weight = length * part
        scratch, before = [0.0] * cells, 0.0
        for i in range(cells):
            own = 1 + weight * new[i] * (3 if i in (0, cells - 1) else 2)
            left = weight * new[i - 1] if i else 0.0
            over = 1 / (own - left * (scratch[i - 1] if i else 0.0))
            scratch[i] = weight * new[i + 1] * over if i + 1 < cells else 0.0
            before = (right[i] + left * before) * over
            right[i] = before
        for i in range(cells - 2, -1, -1):
            right[i] += scratch[i] * right[i + 1]
        mass = right
        low += weight * 2 * new[0] * mass[0]
        high += weight * 2 * new[-1] * mass[-1]
    result = []
    for k in strikes:
        up = k >= forward
        total = high * (cells * width - k) if up else low * k
        for x, m in zip(middles, mass):
            near, far = x - width / 2, x + width / 2
            a, b = (max(near, k), far) if up else (near, min(far, k))
            if b > a:
                total += m * (b - a) / width * abs((a + b) / 2 - k)
        result.append(total)
    return result


def sabr():
    """SABR volatilities by formula, options without volatility of volatility, and on a grid."""
    formulas = []
    models = [(0.035, 0.5, 0.4, -0.2, 0.0), (0.3, 0.6, 0.02, 0.01, 0.0), (0.2, 1.0, 0.5, -0.6, 0.0),
              (0.009, 0.05, 0.35, 0.3, 0.03), (0.06, 0.7, 1.2, 0.0, 0.02), (0.04, 0.5, 0.0, 0.0, 0.01),
              (0.02, 0.25, 0.3, -0.9, 0.03)]
    for alpha, beta, nu, rho, shift in models:
        for forward in (0.039, 0.012):
            for years in (0.25, 5.0, 20.0):
                strikes = [forward + d for d in (-0.011, -0.005, -1e-4, 0.0, 1e-7, 0.004, 0.02, 0.08)]
                of = lambda kind: [ql.shiftedSabrVolatility(k, forward, years, alpha, beta, nu, rho,
                                                            shift, kind) for k in strikes]
                formulas.append({
                    "alpha": alpha, "beta": beta, "nu": nu, "rho": rho, "shift": shift,
                    "forward": forward, "years": years, "strikes": strikes,
                    "normal": of(ql.Normal), "lognormal": of(ql.ShiftedLognormal)})
    # With a constant volatility the distribution is known.
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    free = ql.YieldTermStructureHandle(ql.FlatForward(today, 0.0, ql.Actual365Fixed()))
    constant = []
    for forward, alpha, beta in ((0.03, 0.05, 0.5), (0.01, 0.06, 0.5), (0.05, 0.03, 0.3),
                                 (0.03, 0.2, 0.9)):
        for years in (1, 10, 30):
            strikes = [round(forward * m, 8) for m in (0.1, 0.5, 0.9, 1.0, 1.2, 2.0)]
            values = []
            for k in strikes:
                kind = ql.Option.Call if k >= forward else ql.Option.Put
                option = ql.VanillaOption(ql.PlainVanillaPayoff(kind, k),
                                          ql.EuropeanExercise(today + 365 * years))
                option.setPricingEngine(ql.AnalyticCEVEngine(forward, alpha, beta, free))
                values.append(option.NPV())
            constant.append({"forward": forward, "alpha": alpha, "beta": beta, "years": years,
                             "strikes": strikes, "values": values})
    grid = []
    for forward, years, alpha, beta, nu, rho in ((1.0, 1.0, 0.35, 0.25, 1.0, -0.1),
                                                 (0.06, 5.0, 0.033, 0.5, 0.35, -0.2),
                                                 (0.03, 2.0, 0.08, 0.6, 0.5, 0.4)):
        strikes = [round(forward * m, 8) for m in (0.1, 0.5, 0.9, 1.0, 1.2, 1.6)]
        grid.append({"forward": forward, "years": years, "alpha": alpha, "beta": beta, "nu": nu,
                     "rho": rho, "strikes": strikes,
                     "values": sabr_on_a_grid(forward, years, alpha, beta, nu, rho, strikes)})
    # Both methods approximate the model, which a grid in the rate and its volatility solves.
    full = []
    for years, nu in ((1, 0.5), (5, 0.35), (10, 0.35)):
        alpha = 0.008 / math.sqrt(0.06)
        strikes = [0.04, 0.06, 0.08, 0.1]
        engine = ql.FdSabrVanillaEngine(0.06, alpha, 0.5, nu, -0.2, free, 50, 400, 60)
        values = []
        for k in strikes:
            option = ql.VanillaOption(ql.PlainVanillaPayoff(ql.Option.Call, k),
                                      ql.EuropeanExercise(today + 365 * years))
            option.setPricingEngine(engine)
            values.append(round(option.NPV(), 12))
        full.append({"forward": 0.06, "years": years, "alpha": alpha, "beta": 0.5, "nu": nu,
                     "rho": -0.2, "strikes": strikes, "values": values})
    return {"formulas": formulas, "constant": constant, "grid": grid, "full": full}


def jamshidian(curve, model, expiry, swap, receive):
    """A swaption without the error of QuantLib's solver, which stops within 1e-8 of a rate."""
    reversion, volatility = model
    today, years = curve.referenceDate(), (expiry - curve.referenceDate()) / 365
    flat = reversion < 1e-8
    variance = volatility**2 * (years if flat
                                else -math.expm1(-2 * reversion * years) / (2 * reversion))

    def reach(date):
        time = (date - today) / 365 - years
        return math.sqrt(variance) * (time if flat
                                      else -math.expm1(-reversion * time) / reversion)

    fixed = [ql.as_fixed_rate_coupon(c) for c in swap.fixedLeg()]
    flows = [(c.date(), -c.amount()) for c in fixed]
    notional = fixed[0].nominal()
    flows += [(fixed[0].accrualStartDate(), notional), (fixed[-1].date(), -notional)]
    flows = [(amount * curve.discount(date), reach(date)) for date, amount in flows]
    low, high = -60.0, 60.0
    for _ in range(100):
        middle = (low + high) / 2
        if math.fsum(v * math.exp(-g * middle - g * g / 2) for v, g in flows) > 0:
            high = middle
        else:
            low = middle
    sign = -1 if receive else 1
    return math.fsum(sign * v * math.erfc(sign * (high + g) / math.sqrt(2)) / 2 for v, g in flows)


def hull_white():
    """Hull-White: options on bonds, and swaptions with volatilities that change over time."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    ql.IborCoupon.createIndexedCoupons()
    a365, mf = ql.Actual365Fixed(), ql.ModifiedFollowing
    nodes = [(0, 1.0), (1, 0.98), (2, 0.9585), (5, 0.885), (10, 0.765), (20, 0.57), (40, 0.33)]
    dates = [today + ql.Period(y, ql.Years) for y, _ in nodes]
    curve = ql.YieldTermStructureHandle(ql.DiscountCurve(dates, [p for _, p in nodes], a365))
    forecast = ql.YieldTermStructureHandle(ql.FlatForward(today, 0.0285, a365))
    models = [(1e-9, 0.009), (0.03, 0.01), (0.15, 0.014)]

    bonds = []
    for reversion, volatility in models:
        model = ql.HullWhite(curve, reversion, volatility)
        for expiry, maturity in ((90, 455), (1000, 1365), (1826, 5478), (3652, 14000)):
            t, end = expiry / 365, maturity / 365
            forward = curve.discount(end) / curve.discount(t)
            for moneyness in (0.9, 1.0, 1.04):
                strike = moneyness * forward
                bonds.append([reversion, volatility, expiry, maturity, strike]
                             + [model.discountBondOption(kind, strike, t, end)
                                for kind in (ql.Option.Call, ql.Option.Put)])

    # One curve and payment at the end of each period, where the engine is exact.
    calendar = CALENDARS["US-SOFR"]
    sofr = ql.Sofr(curve)
    swaptions = []
    for reversion, volatility in models:
        engine = ql.JamshidianSwaptionEngine(ql.HullWhite(curve, reversion, volatility))
        for expiry, tenor in (("3M", "2Y"), ("5Y", "10Y"), ("9Y", "30Y")):
            date = calendar.advance(today, ql.Period(expiry), mf)
            start = calendar.advance(date, 2, ql.Days)
            for receive, rate in ((False, 0.029), (False, 0.01), (True, 0.0275), (True, 0.05)):
                swap = make(curve, sofr, start, tenor, rate, 0.0, 0, receive)
                option = ql.Swaption(swap, ql.EuropeanExercise(date))
                option.setPricingEngine(engine)
                swaptions.append({
                    "reversion": reversion, "volatility": volatility, "expiry": date.ISO(),
                    "start": start.ISO(), "tenor": tenor, "rate": rate, "receive": receive,
                    "npv": option.NPV(),
                    "exact": jamshidian(curve, (reversion, volatility), date, swap, receive)})

    # Volatility that changes on two dates, and swaps on two curves or with late payments, by
    # integration on a grid.
    steps = [today + 700, today + 2500]
    levels = [0.007, 0.011, 0.0085]
    stepped = []
    for reversion in (0.02, 0.1):
        model = ql.Gsr(curve, steps, [ql.QuoteHandle(ql.SimpleQuote(v)) for v in levels],
                       [ql.QuoteHandle(ql.SimpleQuote(reversion))], 39.0)
        process = model.stateProcess()
        variances = [[d, process.variance(0.0, 0.0, d / 365)] for d in (300, 700, 1500, 4000)]
        engine = ql.Gaussian1dSwaptionEngine(model, 4096, 9.0, True, False, curve)
        cases = []
        for name, index, lag in (("SOFR", sofr, 2), ("EURIBOR-6M", ql.Euribor6M(forecast), 0)):
            own = index.fixingCalendar()
            for expiry, tenor in (("1Y", "5Y"), ("8Y", "10Y")):
                date = own.advance(today, ql.Period(expiry), mf)
                start = own.advance(date, 2, ql.Days)
                for receive, rate in ((False, 0.03), (True, 0.025)):
                    swap = (term_swap(index, curve, start, tenor, rate, 0.0, receive)
                            if name == "EURIBOR-6M"
                            else make(curve, index, start, tenor, rate, 0.0, lag, receive))
                    option = ql.Swaption(swap, ql.EuropeanExercise(date))
                    option.setPricingEngine(engine)
                    cases.append({"index": name, "expiry": date.ISO(), "start": start.ISO(),
                                  "tenor": tenor, "rate": rate, "receive": receive,
                                  "payment_lag": lag, "npv": option.NPV()})
        stepped.append({"reversion": reversion, "variances": variances, "swaptions": cases})

    return {"as_of": today.ISO(), "notional": 1e6, "nodes": [
                [d.ISO(), p] for d, (_, p) in zip(dates, nodes)], "forecast": 0.0285,
            "bonds": bonds, "swaptions": swaptions,
            "steps": [d.ISO() for d in steps], "levels": levels, "stepped": stepped}


def bermudan_swaptions():
    """Options to enter a swap on several dates under Hull-White, by integration and on grids."""
    today = ql.Date(16, 3, 2026)
    ql.Settings.instance().evaluationDate = today
    ql.IborCoupon.createIndexedCoupons()
    a365 = ql.Actual365Fixed()
    nodes = [(0, 1.0), (1, 0.98), (2, 0.9585), (5, 0.885), (10, 0.765), (20, 0.57), (40, 0.33)]
    dates = [today + ql.Period(y, ql.Years) for y, _ in nodes]
    curve = ql.YieldTermStructureHandle(ql.DiscountCurve(dates, [p for _, p in nodes], a365))
    forecast = ql.YieldTermStructureHandle(ql.FlatForward(today, 0.0285, a365))
    steps, levels = [today + 700, today + 2500], [0.007, 0.011, 0.0085]
    sofr, euribor = ql.Sofr(curve), ql.Euribor6M(forecast)
    cases = []
    for reversion in (0.02, 0.1):
        model = ql.Gsr(curve, steps, [ql.QuoteHandle(ql.SimpleQuote(v)) for v in levels],
                       [ql.QuoteHandle(ql.SimpleQuote(reversion))], 30.0)
        engine = ql.Gaussian1dSwaptionEngine(model, 256, 8.0, True, False, curve)
        for name, index in (("SOFR", sofr), ("EURIBOR-6M", euribor)):
            calendar = index.fixingCalendar()
            for first, tenor in ((1, "9Y"), (5, "15Y")):
                start = calendar.advance(today, ql.Period(first, ql.Years))
                for receive, rate in ((False, 0.03), (True, 0.025)):
                    swap = (term_swap(index, curve, start, tenor, rate, 0.0, receive)
                            if name == "EURIBOR-6M"
                            else make(curve, index, start, tenor, rate, 0.0, 0, receive))
                    starts = [ql.as_coupon(c).accrualStartDate() for c in swap.fixedLeg()]
                    exercise = [calendar.advance(d, -5, ql.Days) for d in starts]
                    option = ql.Swaption(swap, ql.BermudanExercise(exercise))
                    option.setPricingEngine(engine)
                    cases.append({"reversion": reversion, "index": name, "start": start.ISO(),
                                  "tenor": tenor, "rate": rate, "receive": receive,
                                  "exercise": [d.ISO() for d in exercise], "npv": option.NPV()})

    # The swaps of QuantLib's own test, where its stored values are those of coarse grids. Dates of
    # the fixed leg are moved to business days here, like those of the other leg.
    today = ql.Date(15, 2, 2002)
    ql.Settings.instance().evaluationDate = today
    settlement = ql.Date(19, 2, 2002)
    flat = ql.YieldTermStructureHandle(ql.FlatForward(settlement, 0.04875825, a365))
    index = ql.Euribor6M(flat)
    calendar = index.fixingCalendar()
    start = calendar.advance(settlement, 1, ql.Years)
    end = calendar.advance(start, 5, ql.Years)

    def swap(rate):
        fixed = ql.Schedule(start, end, ql.Period("1Y"), calendar, ql.ModifiedFollowing,
                            ql.ModifiedFollowing, ql.DateGeneration.Forward, False)
        floating = ql.Schedule(start, end, ql.Period("6M"), calendar, ql.ModifiedFollowing,
                               ql.ModifiedFollowing, ql.DateGeneration.Forward, False)
        found = ql.VanillaSwap(ql.Swap.Payer, 1000.0, fixed, rate,
                               ql.Thirty360(ql.Thirty360.BondBasis), floating, index, 0.0,
                               index.dayCounter())
        found.setPricingEngine(ql.DiscountingSwapEngine(flat))
        return found

    fair = swap(0.0).fairRate()
    model = ql.HullWhite(flat, 0.048696, 0.0058904)
    stored = []
    for factor in (0.8, 1.0, 1.2):
        one = swap(factor * fair)
        starts = [ql.as_coupon(c).accrualStartDate() for c in one.fixedLeg()]
        for early in (0, 10):
            exercise = [calendar.adjust(d - early) for d in starts]
            option = ql.Swaption(one, ql.BermudanExercise(exercise))
            values = []
            for engine in (ql.TreeSwaptionEngine(model, 50),
                           ql.FdHullWhiteSwaptionEngine(model, 1200, 1000, 0, 1e-8)):
                option.setPricingEngine(engine)
                values.append(option.NPV())
            stored.append({"rate": factor * fair, "exercise": [d.ISO() for d in exercise],
                           "tree": values[0], "grid": values[1]})
    return {"as_of": "2026-03-16", "notional": 1e6, "nodes": [
                [d.ISO(), p] for d, (_, p) in zip(dates, nodes)], "forecast": 0.0285,
            "steps": [d.ISO() for d in steps], "levels": levels, "swaptions": cases,
            "stored": {"as_of": today.ISO(), "settlement": settlement.ISO(), "start": start.ISO(),
                       "end": end.ISO(), "curve": 0.04875825, "reversion": 0.048696,
                       "volatility": 0.0058904, "cases": stored}}


def callable_bonds():
    """Bonds that the issuer or the holder can end early, on trees."""
    a365, thirty = ql.Actual365Fixed(), ql.Thirty360(ql.Thirty360.BondBasis)
    target = ql.TARGET()
    today = ql.Date(3, 6, 2004)
    ql.Settings.instance().evaluationDate = today
    settlement = target.advance(today, 3, ql.Days)
    issue = target.adjust(today - 100)
    maturity = target.advance(issue, 10, ql.Years)
    schedule = ql.Schedule(issue, maturity, ql.Period("6M"), target, ql.ModifiedFollowing,
                           ql.ModifiedFollowing, ql.DateGeneration.Backward, False)
    curve = ql.YieldTermStructureHandle(ql.FlatForward(settlement, 0.032, a365))
    after = lambda years: [target.advance(issue, y, ql.Years) for y in years]
    calls = [(d, 110.0, ql.Callability.Call) for d in after((2, 4, 6, 8))]
    puts = [(d, 100.0, ql.Callability.Put) for d in after((1, 3, 5, 7, 9))]
    par = [(d, 101.0, ql.Callability.Call) for d in after((2, 4, 6, 8))]
    cases = []
    for reversion, volatility in ((0.1, 0.01), (0.03, 0.012)):
        model = ql.HullWhite(curve, reversion, volatility)
        for rights in (calls, puts, calls + puts, par, par[1:2]):
            list_ = ql.CallabilitySchedule()
            for date, price, kind in rights:
                list_.append(ql.Callability(ql.BondPrice(price, ql.BondPrice.Clean), kind, date))
            bond = ql.CallableFixedRateBond(3, 100.0, schedule, [0.05], thirty,
                                            ql.ModifiedFollowing, 100.0, issue, list_)
            prices = []
            for steps in (240, 960):
                bond.setPricingEngine(ql.TreeCallableFixedRateBondEngine(model, steps, curve))
                prices.append(bond.cleanPrice())
            cases.append({"reversion": reversion, "volatility": volatility,
                          "calls": [[d.ISO(), p] for d, p, k in rights if k == ql.Callability.Call],
                          "puts": [[d.ISO(), p] for d, p, k in rights if k == ql.Callability.Put],
                          "clean_prices": prices, "accrued": bond.accruedAmount()})
    return {"as_of": today.ISO(), "settlement": settlement.ISO(), "issue": issue.ISO(),
            "maturity": maturity.ISO(), "curve": 0.032, "rate": 0.05,
            "dates": [d.ISO() for d in schedule], "bonds": cases}


# QuantLib's optimiser stops at parameters that depend on the last digits of the processor's maths.
LOOSER = {"calibration": 1e-6}


def close(a, b, tolerance=1e-12):
    """Compare nested JSON values, allowing tiny numeric noise."""
    if isinstance(a, dict) and isinstance(b, dict):
        return a.keys() == b.keys() and all(close(a[k], b[k], tolerance) for k in a)
    if isinstance(a, list) and isinstance(b, list):
        return len(a) == len(b) and all(close(x, y, tolerance) for x, y in zip(a, b))
    if isinstance(a, float) and isinstance(b, float):
        return math.isclose(a, b, rel_tol=tolerance, abs_tol=1e-9)
    return a == b


def main():
    """Write or check every fixture file."""
    if ql.__version__ != PINNED:
        sys.exit(f"need QuantLib {PINNED}, found {ql.__version__}")
    stale = []
    for build in (calendars, day_counts, advances, schedules, general_schedules, flat, bootstrap,
                  indexes, overnight, curves, money_market, bonds, european_options,
                  volatility_surfaces, digital_and_barrier_options, american_options,
                  finite_differences, averages_and_extremes, several_underlyings, simulated,
                  early_exercise, heston, heston_paths, local_heston, calibration, sobol,
                  caps_and_floors, cap_quotes, swaptions, sabr, hull_white, bermudan_swaptions,
                  callable_bonds):
        path = OUT / f"{build.__name__}.json"
        data = {"quantlib_version": ql.__version__, "script": "tools/generate_fixtures.py",
                "data": build()}
        data = json.loads(json.dumps(data))
        if "--check" in sys.argv:
            tolerance = LOOSER.get(build.__name__, 1e-12)
            if not close(json.loads(path.read_text()), data, tolerance):
                stale.append(path.name)
        else:
            path.write_text(json.dumps(data, indent=1) + "\n")
    if stale:
        sys.exit("fixtures differ: " + ", ".join(stale))
    print("fixtures ok")


if __name__ == "__main__":
    main()
