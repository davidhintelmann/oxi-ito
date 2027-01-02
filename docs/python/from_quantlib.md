# Coming from QuantLib-Python

oxi-ito uses its own names. Two ideas differ most:

- **No global evaluation date.** The date belongs to a `Market`.
- **No handles or observers.** Instead of changing a quote in place, ask the
  market for a new version and price against that.

| QuantLib-Python | oxi-ito |
|---|---|
| `Settings.instance().evaluationDate = d` | `Market(d)` |
| `ql.Date(5, 2, 2009)` | `datetime.date(2009, 2, 5)` |
| `ql.Period("10Y")` | `"10Y"` |
| `ql.TARGET()`, `ql.UnitedStates(ql.UnitedStates.SOFR)` | `Calendar("TARGET")`, `Calendar("US-SOFR")` |
| `ql.UnitedStates(ql.UnitedStates.FederalReserve)` | `Calendar("US-FED")` |
| `ql.JointCalendar(a, b)` | `Calendar("US+UK")` |
| `calendar.advance(d, ql.Period("3M"), ql.ModifiedFollowing)` | `calendar.advance(d, "3M", convention="modified_following")` |
| `ql.MakeSchedule(...)`, `ql.Schedule(...)` | `Schedule(start, end, "6M", calendar="TARGET", ...)` |
| `ql.Thirty360(ql.Thirty360.BondBasis).yearFraction(a, b)` | `year_fraction(a, b, "30/360")` |
| `ql.Estr(handle)`, `ql.Sofr(handle)`, `ql.Tonar(handle)` | `"ESTR"`, `"SOFR"`, `"TONA"` |
| `ql.Euribor3M(handle)` | `"EURIBOR-3M"` |
| `index.valueDate(d)`, `index.maturityDate(d)` | `Index("EURIBOR-3M").value_date(d)`, `.maturity_date(d)` |
| `index.fixing(d)` | `market.rate("EURIBOR-3M", d)` |
| `ql.FlatForward(d, r, dc)` | `market.with_flat_curve(name, r, reference=d, day_count="ACT/365F")` |
| `ql.OISRateHelper(...)` with `ql.PiecewiseLogLinearDiscount(...)` | `market.with_ois_curve("ESTR", {"1Y": r1, "10Y": r10})` |
| `ql.DepositRateHelper(...)` | `"DEP-3M"`, `"ON"` or `"TN"` among the quotes |
| `ql.FraRateHelper(quote, 1, index)` | `"FRA-1X7"` among the quotes, for a six-month index |
| `ql.FuturesRateHelper(...)`, `ql.SofrFutureRateHelper(...)` | `"FUT-2026-06"` among the quotes, with `convexity={...}` |
| `ql.SwapRateHelper(..., discountingCurve=handle)` | `market.with_term_curve("EURIBOR-6M", {"10Y": r}, discount_curve="ESTR")` |
| `ql.PiecewiseLinearZero(...)` | `interpolation="linear_zero"` |
| `ql.PiecewiseLogCubicDiscount(...)` | `interpolation="monotone_cubic"` |
| `quote.setValue(r)` | `market = market.with_quote("ESTR", "10Y", r)` |
| `handle.linkTo(curve)` | pass a different market |
| `index.addFixing(d, r)` | `market.with_fixings("ESTR", {d: r})` |
| `curve.discount(d)` | `market.discount("ESTR", d)` |
| `ql.MakeOIS(ql.Period("10Y"), index, k)` | `OvernightSwap.from_tenor("10Y", trade_date=today, fixed_rate=k)` |
| `ql.VanillaSwap(...)`, `ql.MakeVanillaSwap(...)` | `TermSwap.from_tenor("10Y", index="EURIBOR-6M", trade_date=today, fixed_rate=k)` |
| `ql.Cap(leg, [k])`, `ql.MakeCapFloor(ql.CapFloor.Cap, ql.Period("5Y"), index, k)` | `CapFloor.from_tenor("5Y", index="EURIBOR-6M", trade_date=today, cap=k)` |
| `ql.Floor(leg, [k])`, `ql.Collar(leg, [cap], [floor])` | the same with `floor=k`, or with `cap` and `floor` |
| `ql.CappedFlooredOvernightIndexedCoupon(...)` | the option alone: `CapFloor.from_tenor(..., index="SOFR", cap=k)` |
| `ql.BachelierCapFloorEngine(curve, vol)`, `ql.BlackCapFloorEngine(curve, vol)` | `market.with_caplet_volatility("EURIBOR-6M", 0.008)`, or `kind="lognormal"` with `shift` |
| `ql.StrippedOptionletAdapter(...)`, `ql.ConstantOptionletVolatility(...)` | `market.with_caplet_volatility("EURIBOR-6M", {date: {strike: volatility}})` |
| `ql.BlackCompoundingOvernightIndexedCouponPricer(vol, effectiveVolatilityInput)` | the same with the overnight index, and `whole_periods` |
| `ql.OptionletStripper1(ql.CapFloorTermVolSurface(...), index)` | `market.with_cap_quotes("EURIBOR-6M", {"5Y": {0.03: 0.008}})` |
| `stripper.optionletVolatilities(i)` | `market.caplet_volatilities("EURIBOR-6M")` |
| `ql.Cap(leg, [k1, k2, k3])` | `CapFloor.from_tenor(..., cap=[k1, k2, k3])` |
| `cap.optionletsPrice()`, `cap.optionletsAtmForward()`, `cap.atmRate(curve)` | `[c.npv for c in value.caplets]`, `.forward` of each, `value.fair_rate` |
| `cap.impliedVolatility(price, ...)` | `cap.implied_volatility(market, price)` |
| `ql.Swaption(swap, ql.EuropeanExercise(d))` | `Swaption(swap, expiry=d)` |
| `ql.Settlement.Cash` with `CollateralizedCashPrice` or `ParYieldCurve` | `settlement="cash"` or `"par_yield"` |
| `ql.BachelierSwaptionEngine(curve, vol)`, `ql.BlackSwaptionEngine(curve, vol)` | `market.with_swaption_volatility("EURIBOR-6M", 0.008)`, or `kind="lognormal"` with `shift` |
| `ql.SwaptionVolatilityMatrix(...)` | `market.with_swaption_volatility("EURIBOR-6M", {"1Y": {"10Y": 0.008}})` |
| `ql.InterpolatedSwaptionVolatilityCube(...)` | the same with `smiles={"1Y": {"10Y": {"ATM+50": 0.0002}}}` |
| `swaption.annuity()`, `swaption.atmForward()`, `swaption.vega()` | `value.annuity`, `value.forward`, `value.vega` |
| `swaption.forwardPrice()` | `value.forward_premium`, paid when the swap starts and not at expiry |
| `swaption.impliedVolatility(price, ...)` | `swaption.implied_volatility(market, price)` |
| `ql.shiftedSabrVolatility(k, f, t, alpha, beta, nu, rho, shift, kind)` | `Sabr(alpha=..., beta=..., nu=..., rho=..., shift=...).volatility(f, k, t, kind="lognormal")` |
| `ql.SABRInterpolation(...)`, `ql.SabrSmileSection(...)` | `fit_sabr({strike: volatility}, forward=f, years=t, beta=0.5)` |
| `ql.SabrSwaptionVolatilityCube(...)` | `market.fit_sabr_swaptions("EURIBOR-6M", beta=0.5).market` |
| `ql.HullWhite(curve, a, sigma)` | `HullWhite(reversion=a, volatility=sigma)` |
| `ql.Gsr(curve, dates, sigmas, a)` | `HullWhite(reversion=a, volatility={date: sigma})`, each until its date |
| `ql.JamshidianSwaptionEngine(model)`, `ql.AnalyticCapFloorEngine(model)` | `model.price(option, market)` |
| `model.discountBondOption(kind, k, t, T)` | `model.bond_option(market, curve="ESTR", kind="call", strike=k, expiry=..., maturity=...)` |
| `ql.Swaption(swap, ql.BermudanExercise(dates))` | `BermudanSwaption(swap, exercise_dates=dates)` |
| `ql.TreeSwaptionEngine(model, steps)`, `ql.FdHullWhiteSwaptionEngine(model)`, `ql.Gaussian1dSwaptionEngine(gsr)` | `model.price(bermudan, market)`, with no steps to choose |
| a `ql.SwaptionHelper` for each exercise date | `bermudan.europeans` |
| `ql.CallableFixedRateBond(days, 100, schedule, [0.04], dc, ql.Following, 100, issue, calls)` | `CallableBond(Bond.fixed_rate(0.04, schedule, settlement_days=days), calls={date: 100.0})` |
| `ql.Callability(price, ql.Callability.Put, date)` | `puts={date: 100.0}`. Prices are clean |
| `ql.TreeCallableFixedRateBondEngine(model, steps)` | `model.price(bond, market)` |
| `bond.OAS(price, curve, dc, ...)` | `model.option_adjusted_spread(bond, market, price)` |
| `bond.effectiveDuration(...)`, `bond.effectiveConvexity(...)` | `value.duration`, `value.convexity`, exact and not by moving rates |
| `ql.HullWhite.convexityBias(...)` | `model.futures_convexity(future, market)` |
| `model.calibrate(helpers, ...)` with `ql.SwaptionHelper` or `ql.CapHelper` | `fit_hull_white(options, market).model` |
| `gsr.calibrateVolatilitiesIterative(...)` | `fit_hull_white(options, market, reversion=a, volatility="by_expiry")` |
| `ql.bachelierBlackFormula(...)`, `ql.bachelierBlackFormulaImpliedVol(...)` | `bachelier_price(...)`, `bachelier_volatility(...)`, also for arrays |
| `ql.Schedule(dates)` | `Schedule.from_dates(dates, step="6M")` |
| `ql.FixedRateBond(days, 100, schedule, [0.04], dc)` | `Bond.fixed_rate(0.04, schedule, settlement_days=days)` |
| `ql.ZeroCouponBond(...)` | `Bond.zero_coupon(maturity)` |
| `ql.FloatingRateBond(...)` | `FloatingRateBond("EURIBOR-6M", schedule, spread=s)` |
| `exCouponPeriod=ql.Period(6, ql.Days)` | `ex_coupon_days=6` |
| `ql.DiscountingBondEngine(handle)` | `discount_curve="ESTR"` when creating the bond |
| `bond.cleanPrice()`, `bond.dirtyPrice()` | `bond.price(market).clean_price`, `.dirty_price` |
| `bond.accruedAmount(d)` | `bond.accrued(d)` |
| `ql.BondFunctions.cleanPrice(bond, y, ...)` | `bond.clean_price_at(y, settlement)` |
| `ql.BondFunctions.bondYield(...)`, `bond.bondYield(...)` | `bond.yield_at(clean_price, settlement)` |
| `ql.BondFunctions.duration(...)`, `.convexity(...)`, `.basisPointValue(...)` | `bond.risk_at(y, settlement)` |
| `ql.SimpleThenCompounded` | `compounding="simple_then_compounded"` |
| `ql.BondFunctions.zSpread(...)` | `bond.z_spread(market, clean_price, frequency=2)` |
| `ql.ForwardRateAgreement(...)` | `Fra("EURIBOR-6M", start=d, fixed_rate=k)` |
| `ql.OvernightIndexFuture(...)` | `RateFuture("SOFR", "2026-06")` |
| `averagingMethod=ql.RateAveraging.Simple` | `averaging="simple"` |
| `lookbackDays=5, applyObservationShift=True` | `lookback=5, observation_shift=True` |
| `lockoutDays=2` | `lockout=2` |
| `paymentFrequency=ql.Semiannual` | `step="6M"` |
| `swap.NPV()` | `swap.price(market).npv` |
| `swap.fairRate()`, `swap.fairSpread()` | `.fair_rate`, `.fair_spread` |
| `swap.fixedLegBPS()`, `swap.overnightLegBPS()` | `.fixed_leg_bps`, `.overnight_leg_bps` |
| `swap.fixedLegNPV()`, `swap.overnightLegNPV()` | `.fixed_leg_npv`, `.overnight_leg_npv` |
| `ql.UnitedStates(...).holidayList(a, b)` | `calendar.holidays(a, b)` |
| a loop over instruments calling `NPV()` | `price_many([swap, bond, deposit], market)` |
| a loop over `quote.setValue(...)` and `NPV()` | `scenarios(swap, market, "ESTR", rows)`, or `{"ESTR": rows, "EURIBOR-6M": rows}` for several curves |
| the same move for every quote of a curve | `scenarios(swap, market, curve_shifts={"ESTR": [-0.01, 0.01]})`, or `market.with_curve_shift("ESTR", 0.01)` |
| a loop over rates and volatilities of swaptions or caps | `rate_ladder(swaption, market, rate_shifts, volatility_shifts)`, or `scenarios(..., swaption_volatility_shifts={"SOFR": [...]})` |
| the same with a Hull-White model that is calibrated each time | `rate_ladder(bermudan, market, rate_shifts, volatility_shifts, model=lambda m: fit_hull_white(options, m))` |
| bumping each quote for its sensitivity | `swap.quote_sensitivities(market, "ESTR")` |
| `ql.BlackScholesMertonProcess(spot, dividends, rates, vol)` | `market.with_underlying("ACME", 100.0, discount_curve="SOFR", dividend_yield=0.01, volatility=0.25)` |
| `ql.GarmanKohlagenProcess(spot, foreign, domestic, vol)` | the same, with the foreign curve as `dividend_curve="ESTR"` |
| `ql.BlackConstantVol(...)`, `ql.BlackVarianceCurve(...)` | `market.with_volatility("ACME", 0.25)`, or `{expiry: volatility}` |
| `ql.BlackVarianceSurface(...)` | `market.with_volatility("ACME", {expiry: {strike: volatility}})`, with `strikes="cubic"` for `"bicubic"` |
| `ql.GarmanKohlagenProcess(spot, foreign, domestic, vol)` | `market.with_fx("EURUSD", 1.17, base_curve="ESTR", quote_curve="SOFR", volatility=0.075)` |
| `ql.BlackVolatilitySurfaceDelta(...)` | `market.with_fx_smile("EURUSD", {"1M": {"ATM": 0.0725, "25RR": -0.0045, "25BF": 0.0017}})` |
| `ql.HestonModel(ql.HestonProcess(rates, dividends, spot, v0, kappa, theta, sigma, rho))` | `market.with_volatility("ACME", Heston(initial_variance=v0, mean_reversion=kappa, long_term_variance=theta, volatility_of_variance=sigma, correlation=rho))` |
| `ql.BatesModel(ql.BatesProcess(..., lambda, nu, delta))` | the same with `jumps=Jumps(per_year=lambda_, mean=nu, deviation=delta)` |
| `ql.AnalyticHestonEngine(model)`, `ql.BatesEngine(model)`, `ql.COSHestonEngine(model)` | `EuropeanOption(...).price(market)`; there is nothing to choose |
| `ql.FdHestonVanillaEngine(model, 200, 200, 80)`, `ql.FdHestonBarrierEngine(...)` | `AmericanOption(...).price(market)`, `BarrierOption(...).price(market)`; `finite_differences=FiniteDifferences(steps=200, prices=200)` for another grid |
| `ql.MCEuropeanHestonEngine(process, "PseudoRandom", timeStepsPerYear=n, ...)`, `ql.MCDiscreteArithmeticAPHestonEngine(...)` | `MonteCarlo(steps_per_year=n).price(option, market)`, for every option that `MonteCarlo` takes |
| `model.calibrate(helpers, ql.LevenbergMarquardt(), ql.EndCriteria(...))` with a `ql.HestonModelHelper` for each quote | `market.fit_heston("ACME")`, with `jumps=True` for `ql.BatesModel`; the quotes are those in the market |
| `ql.HestonSLVFDMModel(local, model, end, params, mixingFactor=m).leverageFunction()`, `ql.HestonSLVMCModel(...)`, given to `ql.FdHestonBarrierEngine` | `market.with_random_variance("ACME", model, mixing=m)`; every option then uses it |
| `helper.calibrationError()` | `fit.quotes`, `fit.error` |
| `ql.HestonBlackVolSurface(handle)` | `market.volatility("ACME", expiry, strike)` |
| `ql.BlackDeltaCalculator(...).strikeFromDelta(d)`, `.deltaFromStrike(k)` | `market.strike_for_delta("EURUSD", "put", 0.25, expiry)`, `option.quoted_delta(market)` |
| `ql.DeltaVolQuote.Spot`, `Fwd`, `PaSpot`, `PaFwd` | `"spot"`, `"forward"`, `"spot_premium_adjusted"`, `"forward_premium_adjusted"` |
| `ql.VanillaOption(ql.PlainVanillaPayoff(ql.Option.Call, k), ql.EuropeanExercise(d))` | `EuropeanOption("ACME", "call", strike=k, expiry=d)` |
| the same with `ql.AmericanExercise(today, d)` and `ql.QdFpAmericanEngine(process)` | `AmericanOption("ACME", "put", strike=k, expiry=d)` |
| the same with `ql.CashOrNothingPayoff(ql.Option.Call, k, 100)` or `ql.AssetOrNothingPayoff(...)` | `DigitalOption("ACME", "call", strike=k, expiry=d, payout=100)`, or `payout="asset"` |
| `ql.CashOrNothingPayoff(...)` with `ql.AmericanExercise(today, d, False)` and `ql.AnalyticDigitalAmericanEngine(process)` | `TouchOption("ACME", "one_touch", expiry=d, upper=k, payout=100)`, with `paid="expiry"` for `True` |
| `ql.AnalyticDigitalAmericanKOEngine(process)` | `TouchOption("ACME", "no_touch", ...)` |
| `ql.BarrierOption(ql.Barrier.DownOut, h, rebate, payoff, exercise)` | `BarrierOption("ACME", "call", "out", strike=k, expiry=d, lower=h, rebate=rebate)` |
| `ql.DoubleBarrierOption(ql.DoubleBarrier.KnockIn, l, u, 0.0, payoff, exercise)` | `BarrierOption("ACME", "call", "in", strike=k, expiry=d, lower=l, upper=u)` |
| `ql.AnalyticDoubleBarrierBinaryEngine(process)` | `TouchOption(..., lower=l, upper=u)` |
| `ql.DiscreteAveragingAsianOption(ql.Average.Arithmetic, sum, count, dates, payoff, exercise)` and `ql.ChoiAsianEngine(process)` | `AsianOption("ACME", "call", strike=k, expiry=d, dates=dates)`, with `market.with_past_prices("ACME", {d: price})` in place of `sum` and `count` |
| `ql.TurnbullWakemanAsianEngine(process)`, `ql.AnalyticDiscreteGeometricAveragePriceAsianEngine(process)` | `method="turnbull-wakeman"`, `average="geometric"` |
| `ql.ContinuousFixedLookbackOption(extreme, payoff, exercise)` | `LookbackOption("ACME", "call", strike=k, expiry=d, extreme=extreme)` |
| `ql.ContinuousFloatingLookbackOption(extreme, ql.FloatingTypePayoff(ql.Option.Call), exercise)` | the same without `strike` |
| `ql.VarianceSwap(ql.Position.Long, variance, notional, start, end)` and `ql.ReplicatingVarianceSwapEngine(...)` | `VarianceSwap("ACME", strike=volatility, dates=dates, quantity=notional)`; the strike is a volatility, and strikes for the replication are not needed |
| `ql.BasketOption(ql.MaxBasketPayoff(payoff), exercise)` and `ql.StulzEngine(p1, p2, rho)` | `RainbowOption("ACME", "BOLT", "call", pick="best", strike=k, expiry=d)`, with `market.with_correlation("ACME", "BOLT", rho)`; `pick="worst"` for `MinBasketPayoff` |
| `ql.SpreadBasketPayoff(payoff)` with `ql.KirkEngine(...)` or `ql.BjerksundStenslandSpreadEngine(...)` | `SpreadOption("ACME", "BOLT", "call", strike=k, expiry=d, method="kirk")` or `"bjerksund-stensland"`. Those engines take futures prices; here, spot prices and curves give the forwards |
| `ql.AverageBasketPayoff(payoff, weights)` with `ql.ChoiBasketEngine(processes, rho)` | `BasketOption({"ACME": 0.6, "BOLT": 0.4}, "call", strike=k, expiry=d)` |
| `ql.QuantoVanillaOption(...)` with `ql.QuantoEuropeanEngine(process, foreign, fx_vol, rho)` | `EuropeanOption(..., paid_in="EUR", fx="EURUSD")`, with the pair, its volatility and its correlation in the market. QuantLib's correlation is with the price of the underlying's currency, so its sign is the opposite if the option is paid in the pair's first currency |
| `ql.QuantoBarrierOption(...)`, `ql.FdmQuantoHelper(...)` | the same arguments of `BarrierOption` and `AmericanOption` |
| `option.qvega()`, `option.qlambda()` | `option.quanto_risk(market)`, then `.fx_vega`, `.correlation` |
| `ql.VanillaOption(payoff, ql.BermudanExercise(dates))` | `BermudanOption("ACME", "put", strike=k, exercise_dates=dates)` |
| `ql.FdBlackScholesVanillaEngine(process, 200, 200)`, `ql.FdBlackScholesBarrierEngine(...)` | `finite_differences=FiniteDifferences(steps=200, prices=200)` when creating the option |
| `ql.FdBlackScholesVanillaEngine(process, ql.DividendVector(dates, amounts))` | `market.with_underlying("ACME", 100.0, ..., cash_dividends={d: amount})` |
| `cashDividendModel=ql.FdBlackScholesVanillaEngine.Escrowed` | the same with volatilities by strike, which are read that way |
| `ql.LocalVolSurface(...)`, `localVol=True` in finite-difference engines | `FiniteDifferences(local_volatility=True)` |
| `ql.MCEuropeanEngine(process, "LowDiscrepancy", timeSteps=1, requiredSamples=n, seed=s)` | `MonteCarlo(paths=n, seed=s).price(option, market)`, then `.npv`, `.standard_error`; `method="random"` for `"PseudoRandom"` and `standard_error=e` for `requiredTolerance=e` |
| `ql.MCDiscreteArithmeticAPEngine(process, "LowDiscrepancy", controlVariate=True, ...)`, `ql.MCBarrierEngine(...)`, `ql.MCEuropeanBasketEngine(...)` | the same `MonteCarlo(...).price(option, market)`; the geometric average is always used as a control where it can be |
| `ql.MCDiscreteArithmeticASEngine(process, ...)` | `AsianOption("ACME", "call", expiry=d, dates=dates)` without `strike`, with `MonteCarlo` |
| `ql.MCBarrierEngine(..., timeSteps=n)`, which watches at each step | `BarrierOption(..., watched=dates)` |
| `ql.MaxBasketPayoff(payoff)` on more than two underlyings | `RainbowOption.of_many(["ACME", "BOLT", "CORE"], "call", pick="best", strike=k, expiry=d)`, with `MonteCarlo` |
| `ql.MCAmericanEngine(process, "PseudoRandom", timeSteps=n, requiredSamples=m, nCalibrationSamples=c)` | `MonteCarlo(paths=m, exercise_paths=c, steps_per_year=n).price(option, market)`. The functions for the regression are chosen for you |
| `ql.MCAmericanBasketEngine(...)` | the same, with `exercise="american"` or a list of dates when creating a `RainbowOption`, `SpreadOption` or `BasketOption` |
| a loop over quotes with a Monte Carlo engine of fixed seed | `scenarios(option, market, spots={...}, simulation=MonteCarlo())`, `ladder(option, market, "ACME", spots, simulation=MonteCarlo())` |
| Greeks of a simulated option, by moving quotes | `MonteCarlo(greeks=True).price(option, market)`, then `.greeks.delta["ACME"]` and `.greek_errors` |
| a payoff on whole paths, which Python cannot write | `PathOption("ACME", lambda prices: ..., dates=dates, expiry=d)`, with `MonteCarlo` |
| a custom payoff, which Python cannot write | `PayoffOption("ACME", lambda prices: ..., expiry=d)` |
| `ql.AnalyticEuropeanEngine(process, discount)` | `discount_curve="ESTR"` when creating the option |
| `option.NPV()`, `.delta()`, `.vega()`, `.theta()` | `option.price(market)`, then `.npv`, `.delta`, `.vega`, `.theta` |
| `option.impliedVolatility(price, process)` | `option.implied_volatility(market, price)` |
| `ql.blackFormula(ql.Option.Call, k, f, stdDev, df)` | `black_price("call", f, k, volatility, years, df)`, also on arrays |
| `ql.blackFormulaImpliedStdDev(...)` | `black_volatility("call", price, f, k, years, df)`, also on arrays |
| `spot.setValue(s)` in a loop over spot prices and volatilities | `ladder(option, market, "ACME", spots, volatility_shifts)` |
| the same for several quotes at once | `scenarios(option, market, spots={...}, volatility_shifts={...}, correlations={...})` |
| `RuntimeError` | `OxiItoError` and its subclasses |

## The same trade in both

```text
# QuantLib-Python
ql.Settings.instance().evaluationDate = ql.Date(5, 2, 2009)
swap = ql.MakeOIS(ql.Period("10Y"), ql.Estr(handle), 0.03)
swap.NPV()
quote.setValue(0.0340)
swap.NPV()

# oxi-ito
swap = oi.OvernightSwap.from_tenor("10Y", trade_date=date(2009, 2, 5), fixed_rate=0.03)
swap.price(market).npv
swap.price(market.with_quote("ESTR", "10Y", 0.0340)).npv
```

## Not available yet

- Under a Heston model: options paid in another currency, and parameters that change over time.
  With jumps, also options that depend on the path of the price or on early exercise, and
  simulation.
- Barriers on American options.
- Finite differences for options on several underlyings.
- Quanto options other than European, American and barrier options.
- Asian options on continuous averages.
- Lookback options watched continuously for only a part of their life. Lists of dates work.
- Local volatility from a function of your own together with cash dividends.
- Caps and floors inside bonds or swaps, or on each daily rate, and spreads inside the compounding of overnight
  rates.
- Amortizing and inflation bonds, and calls on floating-rate bonds.
- Fees paid on exercise of a Bermudan swaption.
- Bermudan swaptions settled in cash by the par yield.
- Yields of floating-rate bonds.
