# oxi-ito: project plan

Approved 2026-12-26. "Verified" means I read it in source or ran it today; "inferred" means judgment.

## 1. Summary and positioning

- oxi-ito is a Rust port of QuantLib for parallel, Python-driven pricing: immutable `Send + Sync` market snapshots, bindings that release the GIL and take NumPy arrays, and numeric code generic enough to differentiate.
- Milestone 1 prices one €STR overnight indexed swap (OIS) on a bootstrapped curve, with quote sensitivities, from an installable wheel.

**Why not contribute to libitofin?**

- For instrument coverage alone, contributing there is the better choice. oxi-ito will trail it on breadth for a long time.
- The case for a separate project is architectural. libitofin's issue #42 closed the `Rc` versus `Arc` question as "Locked" on `Rc`. A thread-safe, differentiable core would change nearly every type it has.
- Verified in its source: 218 of 272 Python classes are `unsendable`, nothing releases the GIL, `Real` is `f64`, and there is no autodiff. Its design page describes frozen snapshots with `rayon`, but the code has no `rayon` use.
- The gap could close: it has gone from nothing to 0.53 since June 2026, with nearly all commits by one contributor. Its last push was 23 November.
- **Stop rule:** if milestone 1 misses its thread-scaling or sensitivity criteria, stop and offer the findings to libitofin.

## 2. Licensing and attribution

- BSD-3-Clause for every crate and the wheel. QuantLib is named only descriptively ("a Rust port of QuantLib; not affiliated").
- `LICENSE` holds our copyright plus QuantLib's full notice list. `THIRD_PARTY_NOTICES.md` holds everything else. Both ship in each published crate and in the wheel through `license-files`.
- Ported files start with an SPDX line, the QuantLib path and tag, and the original copyright holders. Independent files say "independent implementation" and cite the paper used.
- **Numerical Recipes files (27 cite it):** never port. Implement from original papers without opening the QuantLib source, and test against its outputs. This affects milestone 1, because QuantLib's `brent.hpp` says it was inspired by that book; ours comes from Brent (1973).
- **MINPACK:** do not port `lmdif.cpp`. Choose a permissive crate or write our own in milestone 4.
- **Sun error function:** use the `libm` crate and carry its notices.
- **Jäckel, Matsumoto-Nishimura, Joe-Kuo:** port with notices intact when milestone 4 needs them.
- CI fails on a missing header, a missing wheel notice, or a dependency license outside the `cargo-deny` allowlist.

## 3. Architecture

**Crates**

```
oxi-ito-math   Real trait, dual numbers, solvers, interpolation, RNG
oxi-ito-time   dates, calendars, day counts, schedules
      \          /
       oxi-ito        market, curves, instruments, engines, guides
          |
     oxi-ito-py       PyO3 module; PyPI only
(later) oxi-ito-ffi   C ABI for Go
```

- Pricing stays in one crate because QuantLib's `instruments`, `pricingengines`, `termstructures`, `cashflows` and `indexes` include each other in cycles (verified from its includes).

**Replacing observers, handles and lazy objects: immutable snapshots**

- `Market` is an `Arc`-backed value holding the evaluation date, quotes, fixings, curve definitions and settings. `market.with_quote(id, x)` returns a new `Market`.
- Each curve is built once, on first use, in a `OnceLock`. A new snapshot reuses every curve whose inputs did not change.

One example, three designs: the 10Y quote moves and a swap is repriced.

- **`Arc` observer graph:** the quote locks, notifies the curve, which notifies the swap; the next NPV call rebuilds. It is closest to QuantLib, but needs locks on every node and lets another thread see a half-updated market. Rejected.
- **Version-numbered graph:** the quote's version rises; the swap compares versions on read and rebuilds. No callbacks, but state is still shared and mutable, so scenarios need copies or locks. Rejected.
- **Snapshots (chosen):** `m2 = m1.with_quote("10Y", x)`; `engine.price(&swap, &m2)` rebuilds only the affected curve. `m1` stays valid, so a thousand scenarios are a thousand independent values. The cost is that callers must pass the new market explicitly.

**Other decisions**

- **Evaluation date and fixings:** always read from `Market`. There is no global and no fallback to the system clock. A missing past fixing is an error naming the index and date.
- **Types:** instruments are plain data. Conventions, built-in curves and payoffs are enums, for speed and exhaustive checks. Engines implement `PricingEngine<I>`. Rejected: trait objects everywhere, which copies QuantLib's hierarchy.
- **User extensions:** curves and payoffs have a `Custom(Arc<dyn …>)` variant. Python objects plug in there; they reacquire the GIL, so they are documented as slow and called with whole arrays where possible. They use bumped, not automatic, sensitivities.
- **Number type:** curves, cash-flow maths and closed forms are generic over our own small `Real` trait. Dates, times, quotes and instruments stay `f64`. Python sees only `f64` values and gradient arrays.
  - Bootstrapping solves in `f64`, then takes one dual-number Newton step per pillar. That yields exact derivatives without differentiating the solver.
  - Costs: noisier signatures and more compile time, limited by instantiating only `f64` and one dual type. Milestone 1 measures both.
  - Rejected: `f64` only, because retrofitting is expensive; exposing `num-dual`, because it would tie our API to a 0.x crate. Reverse mode waits for a measured need.
- **Errors:** one `thiserror` enum (invalid input, missing market data, out of range, no convergence, unsupported). User input never panics; clippy denies `unwrap`, `expect` and `panic` in library code.
- **Speed:** precomputed schedules and time fractions, no allocation in inner loops, parallel batches through an optional `rayon` feature. Hand-written SIMD only after a benchmark justifies it.
- **`unsafe`:** forbidden everywhere except the binding crate, where each use needs a written reason.
- **Minimum Rust 1.88:** the highest floor among the planned dependencies (`proptest`); PyO3 0.30 needs 1.85.
- **Core dependencies:** `thiserror`, `libm`, optional `rayon`. Anything else needs a reason in its pull request.

## 4. Python bindings

- **Tools:** PyO3 0.30, `numpy` crate 0.30, maturin 1.17.
- **Python 3.12 and later.** 3.10 is past end of life and current NumPy requires 3.12.
- **Three wheels per platform:** `abi3` for 3.12+ standard builds, `cp314t` for free-threaded 3.14, and `abi3t` for 3.15+ on both builds. One stable-ABI wheel cannot cover free-threaded 3.14.
- **Platforms:** Linux x86-64 and arm64 (manylinux), macOS arm64 and x86-64, Windows x86-64. musllinux on request.
- **Style:** Pythonic names only, with a QuantLib-to-oxi-ito lookup page. No `ql`-compatible layer: it would bring back global state.

```python
# QuantLib-Python
ql.Settings.instance().evaluationDate = ql.Date(5, 2, 2009)
handle = ql.RelinkableYieldTermStructureHandle()
swap = ql.MakeOIS(ql.Period("10Y"), ql.Estr(handle), 0.03,
                  discountingTermStructure=handle)
handle.linkTo(curve)
quote.setValue(0.0340)
swap.NPV()

# oxi-ito
market = oi.Market(date(2009, 2, 5)).with_ois_curve("ESTR", {"1Y": 0.01153, "10Y": 0.0338})
swap = oi.OvernightSwap.from_tenor("10Y", trade_date=date(2009, 2, 5), fixed_rate=0.03, notional=1e6)
swap.price(market).npv
swap.price(market.with_quote("ESTR", "10Y", 0.0340)).npv
oi.price_many(swaps, market)                       # NumPy array out
oi.scenarios(swap, market, "ESTR", quote_matrix)   # one row per scenario
```

- All classes are frozen and `Sync`. Bootstrapping, pricing and batch calls release the GIL; simple getters do not.
- Array inputs: quote matrices, strikes, dates (`datetime64[D]`) and curve query times. Scalars take `datetime.date`. pandas works through NumPy, with no pandas dependency.
- Exceptions derive from `OxiItoError`. Invalid input is also a `ValueError`; missing market data is also a `LookupError`.
- Stubs come from `maturin generate-stubs` and are committed; CI regenerates them, fails on a difference, and runs `stubtest`. PyO3 still calls this feature "in active development", so `pyo3-stub-gen` is the fallback.

## 5. Correctness

- **Pin v1.44.1** (17 December 2026), not the development commit in the brief. The two already differ in 45 files across the curve, cash-flow and OIS code I compared.
- **Both sources of expected values:** ported C++ test cases, plus JSON fixtures from the `QuantLib==1.44.1` wheel. I ran that wheel: it reproduces QuantLib's cached €STR swap NPV (0.001730450147).
- Each fixture records the QuantLib version, script and inputs. A CI job regenerates them and fails on drift. C++ generators only where Python lacks access.
- **Tolerances:** use QuantLib's own when a test is ported. Otherwise:
  - closed form: 1e-12 relative
  - iterative: 1e-10 on rates and 1e-8 per 100 notional
  - finite difference: 1e-6 relative on the same grid
  - Monte Carlo: exact for a fixed seed, and within 3 standard errors of a reference
- Loosening a tolerance needs a stated reason. Intentional differences go in `docs/DIVERGENCES.md`, each with a test. Where QuantLib is wrong about the real world, follow the real world and test against an official source.
- **Property tests** for calendars, schedules, interpolation and bootstrap round trips. **Fuzzing** for date and tenor parsing. **Benchmarks** for bootstrap, reprice and batch pricing. No speed claim without a published benchmark.

## 6. Documentation

- rustdoc carries all four parts: the summary is the crate front page; usage, tutorials and best practices are `guide` modules built from Markdown with `include_str!`, so their examples run as doctests.
- KaTeX, pinned by version, is loaded through `--html-in-header`, including on docs.rs. `missing_docs` is denied.
- Each engine page has the same headings: model, assumptions, method, references, QuantLib counterpart, tolerance, example.
- **Python API:** docstrings in the Rust source feed `help()`, the stubs and a small static site built by `pdoc`. Python examples run under pytest.

## 7. Module map

- `time`: `oxi-ito-time`. M1 for TARGET and two day counts; M2 for the rest.
- `math`: `oxi-ito-math`. Each part arrives with its first user, from M1 to M5.
- `patterns`, `handle`, `settings`, `indexmanager`: replaced by `Market`, M1.
- `quotes`, `currencies`, `indexes`: `oxi-ito`, M1 for €STR; M2 for the main currencies and indexes.
- `cashflows`, `termstructures/yield`, swaps and bonds: `oxi-ito`, M1 and M2.
- `termstructures/volatility`, `processes`, `methods`, equity `pricingengines`: `oxi-ito`, M3 and M4.
- `models`: Heston, Bates and Heston with local volatility in M4; Hull-White and SABR in M5. Market models are excluded: large and specialised.
- Credit and inflation: M6, limited to credit default swaps and zero-coupon inflation swaps.
- `experimental`, `legacy`, deprecated features: excluded. Any exception needs its own proposal.

## 8. Milestones

Every milestone ships its Python surface, guide pages, fixtures and notices. "Suite" means Rust, Python, doctest and fixture jobs all pass.

- **M1, OIS slice (0.1).** Section 9 gives scope. Exit criteria:
  - The cached NPV matches within 1e-11, and all 33 €STR swap quotes in QuantLib's bootstrap test reprice within 1e-8.
  - Quote sensitivities match central differences within 1e-6 relative.
  - A test pricing from 4 Python threads runs at least 2.5 times faster than from 1, on a machine with 4 or more physical cores. Hosted CI runners have only 2, so there the test requires 1.5.
  - Compile-time assertions show that public types are `Send + Sync`.
  - A clean environment installs the wheel and runs the tutorial.
  - Risk: generic code proves too awkward. Response: narrow `Real` to curves and closed forms.
- **M2, rates core (0.2).** Term-rate swaps, deposits, forward rate agreements, futures, multi-curve, fixed and floating bonds, major calendars, more interpolations. Exit: suite passes on the ported swap, bond and piecewise-curve cases; calendars match fixtures for every day from 2000 to 2050. Risk: convention details; response is fixtures first.
- **M3, equity and FX options (0.3).** Volatility surfaces, Black-Scholes, European, American, barrier, finite differences, implied and local volatility, Asian, lookback, basket and quanto options, variance swaps, Python-defined payoffs. Exit: suite passes; array pricing equals scalar pricing exactly; a Python payoff matches its built-in twin. Risk: callback overhead.
- **M4, simulation and Heston (0.4).** Random numbers, Sobol, parallel Monte Carlo (including for the Asian, lookback and basket options of M3), Heston pricing and calibration, with jumps and with local volatility. Exit: suite passes; results are identical on 1 and 8 threads; calibration recovers known parameters. Risk: optimizer licensing and quality.
- **M5, rates volatility (0.5).** Caps, floors, swaptions, SABR, Hull-White, Bermudan swaptions. Exit: suite passes on the ported cases. Risk: tree and calibration differences.
- **M6, credit, inflation and 1.0.** Section 7's limited credit and inflation, then API freeze. Exit: suite passes; `cargo-semver-checks` passes against the release candidate; no public item lacks docs.

**1.0 covers** the M1 to M6 instruments and engines, not parity with QuantLib. **Out of scope:** Go bindings, GPU code, market data downloads, trade booking, energy and insurance products, and market models.

## 9. Task lists

### Milestone 1 (done, released as 0.1.1)

1. Workspace, lints, license files, header check, CI skeleton.
2. Fixture generator pinned to QuantLib 1.44.1, with the first OIS fixtures.
3. Dates, tenors, Actual/360 and Actual/365 Fixed.
4. TARGET calendar, business-day adjustment, schedules.
5. `Real` trait and dual numbers, with property tests.
6. Independent Brent solver; log-linear interpolation.
7. Error type and `Market` snapshot: date, quotes, fixings, `with_quote`.
8. Discount curves: flat, interpolated and `Custom`.
9. €STR index; compounded overnight coupon with past, today's and future fixings.
10. Fixed and overnight legs, `OvernightSwap`, discounting engine: NPV, fair rate, basis-point value. Matches the cached NPV on a flat curve.
11. Deposit and OIS curve inputs; bootstrap; curve reuse between snapshots.
12. Quote sensitivities through dual numbers.
13. Parallel batch and scenario pricing, with benchmarks.
14. Python module: dates, market, swap, results, exceptions, GIL release.
15. NumPy batch calls, generated stubs, thread-scaling test.
16. rustdoc guides and tutorial, Python site, QuantLib lookup page.
17. Wheel builds, clean-install tests, release dry run. Publishing waits for your go-ahead.

Left out of M1: arithmetic averaging, lookback, lockout and observation shift. All four arrived in M2.

### Milestone 2 (done, released as 0.2.0)

Goal: price swaps, bonds, deposits, forward rate agreements (FRAs) and futures in six currencies (EUR, USD, GBP, JPY, CHF, CAD), on several curves at once, with exact sensitivities to every quote.

**How we work**

- All work happens on `milestone-2`. Each group below is one pull request to `main`, merged with a merge commit; the branch then continues.
- Every task includes its Python API, stubs, docs, copyright notices and QuantLib 1.44.1 fixtures. Fixtures come before code.

**Pull request 1: dates and housekeeping**

1. Add `ci-ok`, update the GitHub actions behind the Node.js 20 warnings, and bring `docs/PLAN.md` up to date.
2. Calendars: US (settlement, government bond, SOFR, NYSE), Canada (settlement, Toronto exchange), UK, Germany (settlement, Frankfurt, Xetra, Eurex, Euwax), France (settlement, exchange), Japan, Switzerland, and joint calendars.
3. Day counts: 30/360 (US, European), Actual/Actual (ISDA, ISMA). Schedules: any frequency, forward and backward, stubs, end of month.

**Pull request 2: indexes**

4. Currencies. Overnight indexes SOFR, SONIA, TONA, SARON and CORRA. Term index EURIBOR, with the usual tenors.
5. Overnight options left out of milestone 1: simple averaging, lookback, lockout and observation shift.

**Pull request 3: curves**

6. Interpolations: linear on zero rates, flat forward, and monotone cubic. Cubic curves are solved as a whole, because each quote affects its neighbours.
7. Curve inputs: term deposits, FRAs, and futures with a convexity adjustment you supply.
8. Term-rate swaps, as instruments and as curve inputs.
9. Multi-curve: forecast on one curve and discount on another. Sensitivities cover the quotes of both, including the effect of discount quotes on the forecast curve.

**Pull request 4: instruments**

10. Deposits, FRAs and futures as priced instruments.
11. Zero-coupon and fixed-rate bonds: clean and dirty price, accrued interest, yield, duration, convexity, ex-coupon dates.
12. Floating-rate bonds, and spread over a curve (Z-spread).

**Pull request 5: scale and release**

13. `price_many` accepts mixed instruments; `scenarios` can move several curves together.
14. Tutorials for multi-curve pricing and bonds; a longer QuantLib lookup page.
15. Benchmarks, then release 0.2.0 after your approval.

**Done when**

- Calendars match QuantLib on every day from 2000 to 2050.
- Ported QuantLib swap, bond and piecewise-curve tests pass at QuantLib's own tolerances. Cases for features outside this milestone are listed as skipped, with the reason.
- Every curve input reprices within 1e-8. Sensitivities, including across curves, match central differences within 1e-6 of the largest entry.
- The milestone 1 benchmarks are no more than 10% slower, and the thread test still reaches 2.5 times on 4 real cores.

**Left for later**

Convex-monotone curves, global bootstrap, cross-currency and basis swaps, callable, amortizing and inflation bonds, and other calendars.

**Risks**

- Market conventions are easy to get subtly wrong. Fixtures first is the control.
- Multi-curve sensitivities are the hardest part. If the design in task 9 fails its check, I stop and bring you options.

**Decisions**

1. **Currencies?** Decided: EUR, USD, GBP, JPY, CHF and CAD are all required in 0.2.
2. **May 0.2 change the 0.1 API where needed?** Decided: yes, with a short migration note. `OvernightSwap` and `with_ois_curve` should keep working as they are.

### Milestone 3 (done, released as 0.3.0)

Goal: price equity and FX options (European, American, barrier, digital, Asian, lookback, basket and quanto) and variance swaps, by closed form and by finite differences, on volatility surfaces, with your own payoffs from Python.

Work is organised as in milestone 2: branch `milestone-3`, one pull request for each group, fixtures before code.

**Pull request 1: Black-Scholes**

1. Normal distribution and square root in the number type, so that option formulas have exact curve sensitivities.
2. Spots, dividend yields and volatilities in `Market`: an underlying grows on one curve and pays a yield, as a rate or on a second curve. Volatility is constant or varies with expiry.
3. European options: value, Greeks, and sensitivities to curve quotes.
4. Implied volatility. Black's formula and its inverse on NumPy arrays.

**Pull request 2: volatility surfaces and FX**

5. Surfaces by expiry and strike, with checks for arbitrage, and surfaces defined by user code.
6. FX pairs: spot dates, delivery dates, premium currency and the usual delta definitions. Smiles from at-the-money, risk reversal and butterfly quotes.
7. FX options, valued to their delivery date, with sensitivities to volatility quotes.

**Pull request 3: closed forms beyond Black-Scholes**

8. Digital options, paying cash or the asset, at expiry or on touch.
9. American options by the Andersen, Lake and Offengenden method, which is fast and accurate enough to be the default.
10. Barrier options, single and double, with rebates. A correction for barriers watched only once a day.

**Pull request 4: finite differences**

11. A one-dimensional solver for European, American, Bermudan and barrier options.
12. Cash dividends on known dates, for every exercise style.
13. Payoffs written in Python, called once per grid rather than once per point.
14. Local volatility from a surface by Dupire's formula, used by the finite-difference solver.

**Pull request 5: averages, extremes and variance**

15. Asian options on averages taken on given dates, with past prices as fixings: geometric in closed form, arithmetic by the Turnbull-Wakeman and Choi methods.
16. Lookback options with fixed and floating strikes, watched continuously or daily, in closed form.
17. Variance swaps, valued from the options across a surface's strikes, with the variance realised so far.
    Added on request: cash dividends for all three; local volatility for Asian and lookback options, by finite differences; caps, jumps and quoted levels for variance swaps.

**Pull request 6: several underlyings**

18. Correlations in `Market`, between underlyings and with exchange rates. A set that no real prices could have is an error.
19. Basket and spread options: the best or worst of two by Stulz's formula, spreads by Kirk and by Bjerksund and Stensland, and weighted baskets by Choi's method.
20. Quanto options, paid in another currency at a fixed rate: European, American and barrier.

**Pull request 7: scale and release**

21. `scenarios` moves spots, volatilities and correlations as well as curves; ladders of spots and volatilities on NumPy arrays.
22. Tutorials for equity and FX options, the QuantLib lookup page, benchmarks, then release 0.3.0 after your approval.

**Done when**

- Ported QuantLib tests for European, American, barrier, digital, Asian, lookback, basket, quanto, variance swap, local volatility and FX delta cases pass at QuantLib's own tolerances. Cases outside this milestone are listed as skipped, with the reason.
- Closed forms match QuantLib within 1e-12 relative. Finite differences match the closed forms and QuantLib within the error the grid allows, stated for each case.
- Approximations (arithmetic Asian options, spreads and baskets) state their error against an independent method, and the docs say which are approximations.
- On a local volatility surface, European options reprice to the surface they came from within the grid's error.
- Implied volatility recovers the volatility it was given wherever the price determines it.
- Array pricing equals scalar pricing exactly.
- A Python payoff matches its built-in twin exactly on the same grid. Its overhead is measured and published.
- Milestone 1 and 2 benchmarks are no more than 10% slower than in 0.2.0.

**Decisions**

1. **Include local volatility, Asian, lookback, basket and quanto options, and variance swaps?** Decided: yes, all of them in this milestone.

**Left for later**

What needs Monte Carlo waits for milestone 4: lookbacks watched on dates of your choice, and American options on several underlyings. Heston is also in milestone 4.

**Risks**

- Calls into Python may be slow. Passing whole arrays is the control; if a payoff written in Python still costs more than twice its built-in twin, I bring you options.
- Local volatility magnifies any roughness in a surface. The arbitrage checks of task 5 come first, and a surface that fails them is refused.
- The scope grew from five pull requests to seven. If 0.3 is needed sooner, it can be released after pull request 4, with 5 and 6 following in 0.4.
- FX quoting conventions differ by pair and expiry. Each one needs a published source, listed in `docs/SOURCES.md`.

### Milestone 4 (done, released as 0.4.0)

Goal: price by simulation what has no formula, with an error estimate and the same result on any number of threads, and price and calibrate the Heston model, with jumps and with local volatility on top.

Work is organised as in milestones 2 and 3: branch `milestone-4`, one pull request for each group, fixtures before code.

**Pull request 1: random numbers and the simulation engine**

1. Random numbers from a counter-based generator (Philox), so that every path has its own numbers whichever thread computes it. Inverse normal distribution.
2. Sobol sequences with Joe and Kuo's direction numbers, randomised so that they also give an error estimate. Brownian bridges.
3. An engine that adds up paths in fixed blocks, in a fixed order. Every result has a standard error, and you give either a number of paths or the error you accept.
4. European options as the first user, checked against Black-Scholes, with cash dividends, smiles and local volatility.

**Pull request 2: options on paths and on several underlyings**

5. Asian options, including average strikes, with the geometric average as control variate.
6. Lookback and barrier options watched on dates of your choice.
7. Baskets, spreads and rainbows on any number of underlyings, with cash dividends, and with local volatility so that whole smiles count.
8. Payoffs on whole paths written in Python, called with arrays of many paths at once.
9. Greeks: derivatives along each path where the payoff is smooth, and otherwise the same random numbers for both prices.

**Pull request 3: early exercise**

10. American and Bermudan options by regression (Longstaff and Schwartz), on one or several underlyings. New paths price the exercise rule that the first ones found, so the estimate is not biased upwards.
11. An upper bound from the dual method, which shows how far from the best the exercise rule can be.

**Pull request 4: Heston in closed form**

12. The Heston model as a volatility in `Market`. European options by Fourier integration, stable for long and short expiries, with exact sensitivities.
13. Digital options and variance swaps under Heston.
14. Jumps in the price (Bates model), for the options of tasks 12 and 13.
    Added on 2026-12-30: cash dividends for European and digital options under both models. The model describes the price without the known value of dividends up to expiry, and pull request 6 must do the same.

**Pull request 5: calibration**

15. A least-squares solver (Levenberg-Marquardt), written from the original papers. MINPACK and Numerical Recipes code is not used.
16. Calibration of Heston, with or without jumps, to a surface or to FX smiles, with weights, limits on parameters, exact derivatives and a report of the fit.

**Pull request 6: Heston for other options**

17. Simulation by Andersen's quadratic-exponential scheme, for every option of groups 2 and 3.
18. Finite differences in price and variance, for American and barrier options.

Results: American and barrier options agree with QuantLib's fine grids within 0.01 for a price of 100, and with the published values of Ikonen and Toivanen within 0.001. Simulated European values and Greeks are within chance of exact ones. Variance swaps with cash dividends now work under Heston too. An American option takes 0.09 s, or 0.33 s with Greeks; 65,536 simulated paths of a European option take 0.07 s on 8 threads and 0.24 s on one. A simulated Bermudan option takes 0.19 s and 0.53 s, which is 2.8 times as fast and just short of the goal of 3. Benchmarks of earlier milestones did not change. The simulated steps reproduce 15 published errors of long steps by Andersen. For models whose variance stays near zero and is strongly correlated with the price, finite differences were up to 0.02 off after a year, and 0.4 after four in an extreme case; pull request 7 reduced this to 0.01 and 0.05. In such models, simulated deltas of American options can be 0.02 off, because the exercise rule is not the best one; finite differences, the default, do not have this error.

**Pull request 7: Heston with local volatility**

19. A leverage function that makes Heston reprice a whole volatility surface, found by finite differences for the joint density of price and variance, and checked by simulation. A mixing factor sets how much of the movement in volatility comes from Heston.
20. European, American, barrier and touch options on it, by finite differences and by simulation.

Results: `with_random_variance` adds a Heston model to any surface. European options come back within 0.002 by finite differences, usually 0.0005, and within about 0.01 by simulation with 50 steps a year. Values agree with the published ones of QuantLib's "moustache" test for double no-touch options, whose limit is 0.01, within 0.007. No mixing gives local volatility exactly, and all of the model that the surface came from gives its own values within 0.015. The simulated error is much larger, up to 1.5, for a model that hardly fits the surface and whose variance is mostly close to zero, with full mixing; finite differences do not have this error. Simulation with local volatility, also that released in 0.3.0, was up to 0.2 too high near quotes if strikes are joined by straight lines. Since pull request 8 it is 0.02 to 0.05 too high there, and within about 0.01 with cubic strikes. The grid now also places prices and variances better for Heston models alone.

**Pull request 8: scale and release**

21. `scenarios` and `ladder` with simulation, using the same random numbers in every scenario.
22. Tutorials for simulation and Heston, the QuantLib lookup page, benchmarks, then release 0.4.0 after your approval.

Results: every scenario takes the same random numbers, so differences between scenarios are at least five times more exact than the values in the case tested. QuantLib's tests of Sobol points are ported: `testSobol`, both tests of skipping, `testHighDimensionalIntegrals` in 1,000 dimensions and the one on bounds. The others test points or direction numbers that oxi-ito does not have, and are listed with the reason in `sobol_quantlib.rs`.

**Done when**

- Results are identical, to the last bit, on 1 and 8 threads, and for a fixed seed on every platform that CI tests.
- Simulated prices are within 3 standard errors of closed forms, finite differences or QuantLib. Repeated runs with different seeds show that the standard errors are right.
- Ported QuantLib tests for low-discrepancy sequences, Asian, lookback, basket and American simulation, and Heston pricing and calibration pass at QuantLib's own tolerances. Cases outside this milestone are listed as skipped, with the reason.
- Heston values match published reference values and QuantLib within 1e-10 for a price of 100.
- Calibration recovers the parameters that made its quotes.
- Heston with local volatility reprices European options to the surface it came from within the grid's error, stated for each case. Without Heston's randomness it gives the prices of local volatility, and with a flat leverage function those of Heston.
- Simulation on 8 threads is at least 3 times faster than on 1, on a machine with 4 physical cores.
- Milestone 1 to 3 benchmarks are no more than 10% slower than in 0.3.0, except the nine listed below, which were accepted.

**Decisions** (2026-12-30)

1. **Finite differences for Heston (task 18)?** Decided: yes.
2. **Jumps (Bates model)?** Decided: yes, for European options and calibration.
3. **Heston with local volatility on top (stochastic local volatility)?** Decided: yes, in 0.4, as pull request 7. It does not include jumps.

**Risks**

- Identical results on every platform need the same arithmetic everywhere. System functions such as `exp` can differ in the last digit, so where needed `libm` replaces them, at some cost in speed.
- Heston parameters are often hard to tell apart from quotes. The report shows this instead of hiding it.
- The density of the variance grows without limit near zero when Feller's condition fails, which is usual for currencies. Task 19 needs a grid made for that, and simulation is the control.
- The scope grew from seven pull requests to eight. If 0.4 is needed sooner, it can be released after pull request 6, with 7 following in 0.5.
- Regression can miss the best exercise rule on many underlyings. The upper bound of task 11 is the control.

**Checked at the start** (2026-12-30): QuantLib 1.44.1 is still the latest release. libitofin has had no push since 23 November.

### Milestone 5 task list (0.5)

Goal: price options on interest rates (caps, floors and swaptions, including Bermudan ones) from quoted volatilities, SABR smiles and the Hull-White model.

Work is organised as before: branch `milestone-5`, one pull request for each group, fixtures before code.

**Pull request 1: caps and floors** (done)

1. Bachelier's formula, its implied volatility, and Black's formula with shifted rates, so that rates can be negative.
2. Volatilities of the rate of one period in `Market`: normal, lognormal or shifted, by date and strike.
3. Caps, floors and collars on EURIBOR and on overnight rates averaged over each period, with Greeks, the value of each period, implied volatility, and exact sensitivities to curve and volatility quotes.

**Pull request 2: volatilities from quoted caps** (done)

4. Volatilities of single periods solved from quotes for whole caps, by expiry and strike, with sensitivities to the quotes. On overnight rates, a quote acts until the end of each period, while the volatilities solved from it fall during the period. Both can be changed.
5. Between the ends of two caps, level volatilities joined by short ramps, because straight lines can swing to negative volatilities. Unusual quotes are reported and never dropped.
6. Caps, floors and collars whose strikes change from one period to the next.

**Pull request 3: European swaptions** (done)

7. Volatilities by expiry, swap length and strike in `Market`, also as smiles by distance from the forward rate on top of a table at the money.
8. Swaptions on overnight and EURIBOR swaps, settled by delivery or in cash, with Greeks, implied volatility and exact sensitivities. In cash, both by the value of the swap and by the older formula of the par yield.

**Pull request 4: SABR** (done)

9. The formulas of Hagan and others for normal and lognormal volatilities, with shifted rates.
10. Calibration to quoted smiles, with the solver of milestone 4 and its report of the fit. SABR smiles in the volatilities of tasks 2 and 7. Each smile reports the strikes where its formula implies negative probabilities.
    - As a second choice, the grid method of P. Hagan and D. Kumar, "Arbitrage Free SABR" (2013), for low strikes and long expiries. The formulas stay the default. The grid needs care: with 500 points and 6 standard deviations, as the paper allows, a 10-year volatility came out at 132 basis points instead of 85. Formula E.5a of the paper has a term, ρνα/4, that does not belong there. Cells of one width in standard deviations solve this: 400 of them are within 0.03 basis points of exact volatilities near the forward.

**Pull request 5: Hull-White** (done)

11. The model with one factor, fitted exactly to the curve: bonds, caps, floors and European swaptions in closed form.
12. Calibration to swaptions or caps, with a volatility that can change over time.
    - Also the difference between futures and forward rates under the model, for curves solved from futures.
    - Swaptions match QuantLib's engine within 1e-8 of the notional, not 1e-12, because its solver stops within 1e-8 of a rate. They match the same formula with an exact solver within 1e-12.
    - One test is looser than QuantLib's: the fitted reversion may differ by 0.00013 instead of 0.000013. QuantLib's engine takes each floating coupon for a loan that ends with it, but the rate of one coupon there ends a day later. That changes one price by 0.002%, and the quotes say little about reversion. The fitted volatility keeps QuantLib's tolerance.

**Pull request 6: Bermudan swaptions and callable bonds** (done)

13. Bermudan swaptions under Hull-White, with Greeks, checked against QuantLib and by simulation.
14. Callable bonds under Hull-White.
    - Also bonds that the holder can sell back, days of notice, the spread that a price implies (OAS), and exact duration and convexity.
    - Both are valued by integration from one date to the one before, with an error near 1e-14, so there are no steps to choose.
    - Bermudan swaptions match QuantLib's engines within 4e-6 of the notional and callable bonds its tree within 0.0035 per 100. These are the errors of QuantLib's grids. A separate simulation of the short rate agrees within chance.
    - QuantLib's stored values for Bermudan swaptions and callable bonds have the errors of coarse trees, so finer grids replace them in the tests.
    - A Bermudan swaption with 9 dates takes 2.3 ms with Greeks, and a bond with 8 calls 2.2 ms, or 13 ms for the spread that a price implies. Time grows with the number of dates: calls on every business day for 8 years take a few seconds. Benchmarks of earlier milestones did not change.

**Pull request 7: scenarios and release** (done, except for the release)

15. `scenarios` and `ladder` with volatilities of rates. Tutorial, the QuantLib lookup page, benchmarks, then release 0.5.0 after your approval.
    - `scenarios` also shifts whole curves. Futures are quoted as prices, so these fall when rates rise.
    - `rate_ladder` is a function of its own, because what moves is a set of curves and not one price.
    - Both take a Hull-White model in Python, or a function that fits one in every scenario. A model that stays the same together with moving volatilities is an error, because they would have no effect.

**Done when**

- Ported QuantLib tests for caps and floors, swaptions, cap volatilities, SABR, Hull-White and Bermudan swaptions pass at QuantLib's own tolerances. Cases outside this milestone are listed as skipped, with the reason.
- Closed forms match QuantLib within 1e-12 of the notional on the same curve.
- Quoted caps and swaptions are repriced from the volatilities solved or fitted to them, exactly or within the error that the report states.
- A Bermudan swaption with one exercise date has the value of the European one, and with more dates never less than the best of those.
- Sensitivities to quotes match central differences within 1e-6 relative.
- Benchmarks of milestones 1 to 4 are no more than 10% slower than in 0.4.0.

**Decisions**

1. **Callable bonds under Hull-White, in group 6?** Decided: yes. They were left out of 0.2 for lack of a model, and need little more than a Bermudan swaption does.
2. **Constant maturity swaps, whose rate is that of a swap?** Decided: not in 0.5. They need a further adjustment that depends on the whole smile.
3. **A second factor (G2++)?** Decided: not in 0.5. One factor is the usual choice for Bermudan swaptions, and a second doubles the work of group 5 and slows group 6.
4. **Caps on Term SOFR?** Decided: after 0.5. They need a new index with its own curve, and its fixings are licensed.
5. **Floors and caps on each daily rate?** Decided: after 0.5, because each day becomes an option of its own. The Bank of Canada's group recommends such floors for CORRA loans.
6. **SABR without arbitrage, on a grid?** Decided: yes, in group 4, as a second choice.

**Possible after 0.5**

- Term SOFR as an index with its own curve, and caps on it. Users supply its fixings, which are licensed.
- Floors and caps on each daily rate.
- Constant maturity swaps.
- A second factor for Hull-White (G2++).
- **Smiles free of arbitrage without a model.** F. Le Floc'h and C. Oosterlee, "Model-free stochastic collocation for an arbitrage-free implied volatility", [part I](https://doi.org/10.1007/s10203-019-00238-x) and [part II](https://doi.org/10.3390/risks7010030) (2019), fit a rising polynomial or spline to quotes. It follows smiles that SABR cannot, and values constant maturity swaps without replication. It would suit short-dated share options most, and come together with those swaps.
- **SABR without a lowest rate, for any beta.** Le Floc'h and Kennedy solve the model of Antonov and others on the grid used here, with few changes. Shifts do the same job in markets today.

**Risks**

- Quotes for caps on overnight rates follow conventions that are not published in one place. A paper settles those for SOFR, and for other currencies only some are known. Each can be chosen, and [SOURCES.md](SOURCES.md) lists the sources. It also says [how to check them with one real quote](SOURCES.md#check-a-quote-for-a-cap-on-overnight-rates).
- SABR's formula allows arbitrage at low strikes and is inaccurate at long expiries. In a test at 30 years it gave 99 basis points, the grid of task 10 gave 91, and a simulation 72. Fitting to quotes hides much of this near the quoted strikes, but not beyond them.
- One factor moves all rates together, so a Hull-White model cannot fit all swaptions at once. Calibration is to those that matter for one trade.

**Checked at the start** (2026-12-31): QuantLib 1.44.1 is still the latest release. libitofin has had no push since 23 November.

## 10. CI and releases

- **Each pull request:** format, clippy, tests on stable and 1.88, doctests, `cargo-deny`, header check, stub check, Python 3.12, 3.14, 3.14t and 3.15 on Linux. Independent jobs run in parallel.
- **Nightly:** other platforms, fixture regeneration, short fuzz runs, benchmarks (reported, not gating).
- **Release:** one version for all crates and the wheel. A tag builds everything, tests each wheel in a clean environment, then waits for manual approval before trusted publishing to PyPI and crates.io.

## 11. Constraints kept for Go

- Results and instruments stay plain data with no borrowed lifetimes in the public API, so they can cross a C ABI as opaque pointers.
- Snapshots are thread-safe, which suits goroutines moving between threads.
- Error variants have stable numeric codes, and no generic type is the only way to reach a feature.
- Python types never appear outside `oxi-ito-py`. Custom curves and payoffs use object-safe traits, so C callbacks can implement them.

## 12. Risks, questions and unverified assumptions

**Decisions**

1. **Go ahead as a separate project?** Decided: yes, with the stop rule in section 1.
2. **Start with rates or options?** Decided: both are required, and the OIS comes first. Rates continue in M2, equity and FX options arrive in M3, and rate options in M5; none of these may be cut from 1.0. In an overnight indexed swap (OIS), one side pays a fixed rate, the other pays the compounded overnight rate, here €STR. It tests snapshots, bootstrapping and sensitivities together. A European option is easier but would prove little.
3. **Pythonic API only, without QuantLib-style names?** Decided: yes, with the lookup page.
4. **Reserve `oxi-ito` on crates.io and PyPI now?** Decided: yes, with a minimal placeholder release on each, which is public and permanent. It follows task 1, so the license files are in place, and needs your crates.io and PyPI accounts. Both names returned "not found" on 2026-12-26.

**Main risks**

- libitofin becomes thread-safe first. Recheck at each milestone.
- QuantLib's breadth pulls scope outward. The 1.0 list is the limit.
- Copied code slips in from a restricted source. Headers and review are the control.

**Measured during milestone 1** (8-thread Linux machine, 2026-12-26)

- Exact sensitivities agree with central differences within 1e-6, and all 33 quoted swaps reprice within 1e-8.
- Four Python threads price 3.4 times faster than one, against the required 2.5.
- One quote change and reprice on a 13-quote curve takes about 76 microseconds in Rust. All 13 sensitivities as well: about 124 microseconds.

**Measured during milestone 2** (same machine on mains power, 2026-12-27)

- Compared with milestone 1, pricing takes 1% more time, solving a curve 6% more and sensitivities 7% less. The limit is 10% more.
- Four Python threads price 3.4 to 3.8 times faster than one, against the required 2.5.
- One quote change and reprice on a 13-quote curve takes about 76 microseconds. All 13 sensitivities as well: about 99 microseconds.
- With €STR discounting and a EURIBOR curve, an €STR quote change and reprice takes about 0.20 milliseconds, and its sensitivities as well about 0.30.
- On 8 threads, 1,000 mixed instruments take about 1.1 milliseconds, and 1,000 scenarios that move both curves about 72.
- A 10-year bond takes about 3 microseconds to price on a curve, 7 for its yield and 10 for its Z-spread.

**Measured during milestone 3** (same machine on battery power, 2026-12-29)

- Compared with 0.2.0, run alternately, the milestone 1 and 2 benchmarks take 0.80 to 1.05 times as long. The limit is 1.10.
- A payoff written in Python has exactly the value of its built-in twin if it consists of straight lines and names its bends. It takes 1% to 6% longer on the same grid. The limit is twice as long.
- On 8 threads, a ladder of 101 spot prices and 11 volatilities takes about 0.6 milliseconds for a European option, and 101 scenarios of a spread option about 0.5.
- A European option with its Greeks takes about 0.3 microseconds, an American one about 110 and a basket of four about 500. An American option by finite differences takes about 3 milliseconds.

**Measured during milestone 4** (same machine, 2026-12-30)

- A European option on 65,536 Sobol paths takes about 0.5 milliseconds on 8 threads, 3.2 times faster than on 1. With local volatility it takes about 60, 3.1 times faster. The limit is 3 times.
- Over 4,000 seeds, simulated calls and puts show no bias, and standard errors match the true spread within 3%.
- With one volatility, an option on the average of 12 prices takes about 3.5 milliseconds for 65,536 paths on 8 threads, 3.8 times faster than on 1. On a smile, which needs local volatility, it takes about 66, and about 540 with Greeks. A payoff on whole paths written in Python takes 1.1 to 1.7 times as long as its built-in twin.
- An option on one underlying that can be exercised on 12 dates takes about 23 milliseconds for 32,768 paths that show when to exercise and 65,536 that find the value, 3.3 times faster on 8 threads than on 1. With an upper bound it takes about 145, 3.8 times faster.
- For the best of two, three and five prices with 9 exercise dates over three years, values and upper bounds agree with table 2 of Andersen and Broadie (2004). Values are at most 0.07 below the best estimates there, for prices of 90 to 110.
- Compared with pull request 2, run alternately on one core, the older benchmarks take 0.97 to 1.02 times as long.
- The price of a European option under a Heston model takes about 16 microseconds, and 59 with its Greeks, or 113 with jumps. For 100,000 random sets of parameters, with expiries from half a day to 60 years, the integral always converged. For 8,000 sets, half of them with jumps, two independent ways to value each option agreed within 4e-12 of the forward or the strike.
- Fitting a Heston model to the 104 quotes on the DAX in QuantLib's tests takes about 0.2 seconds from all starting points, or 0.02 from the model of the day before. With jumps it takes about 1.8 and 0.05. Errors are as small as QuantLib's. Fits run 2.6 to 2.8 times faster on 8 threads than on 1.
- At the end of the milestone, simulation is 3.0 to 3.7 times faster on 8 threads than on 1. It is about 3.1 for an option with 12 exercise dates, where single runs gave 2.7 to 3.5. An American option under a Heston model scaled to a surface takes about 0.16 seconds, and 20 scenarios of a simulated average on a smile about 1.2.
- After pull request 8 the benchmarks of milestones 1 to 3 take as long as after pull request 7. No further ones exceed the limit, apart from differences of about 0.01 between runs.
- **Still above the limit:** five benchmarks take more than 1.10 times as long as in 0.3.0, because exponentials and logarithms no longer use instructions that differ between processors: implied volatility 1.27, a European option with Greeks 1.21, Black's formula 1.19, a bond yield 1.16 and a bond on a ready curve 1.11. That is about 10 to 100 nanoseconds each for options and up to about 1.2 microseconds for a bond yield. Decided on 2026-12-30: accepted, because results are then the same on every platform. The Z-spread takes 0.66 times as long.
- **Found while measuring pull request 2, accepted on 2026-12-30:** the pricers that use Choi's method are also slower than in 0.3.0, from the same cause: an average of 52 prices 1.14, a spread 1.13 and a basket of four 1.10. Their values agree with 0.3.0 within 1e-13. Pull request 2 itself slowed nothing down.
- **Found while measuring pull request 4, accepted on 2026-12-30:** an option on a surface by strike, with Greeks, takes 1.15 times as long as in 0.3.0, about 0.05 microseconds more. Of that, 1.03 comes from pull request 4 and the rest from the exponentials and logarithms above. The other benchmarks take 0.99 to 1.03 times as long as after pull request 3.
- **Found while measuring pull request 5, accepted on 2026-12-30:** compared with 0.3.0, sensitivities of a European option to curve quotes take 1.18 times as long, about 0.1 microseconds more, and a lookback option with Greeks 1.11. Pull request 5 slowed nothing down: benchmarks take 0.99 to 1.02 times as long as after pull request 4.

**Measured during milestone 5** (same machine, 2026-12-31)

- After pull request 1 the benchmarks of milestones 1 to 3 take 0.98 to 1.04 times as long as in 0.4.0.
- A 10-year cap on EURIBOR with its Greeks takes about 5 microseconds, and its sensitivities to €STR quotes about 6.
- After pull request 2 they take 0.99 to 1.04 times as long as in 0.4.0. Solving 70 quotes for whole caps, 10 lengths with 7 strikes each, takes about 0.26 milliseconds.
- After pull request 3 they take 0.98 to 1.03 times as long as in 0.4.0. A 5-year option on a 10-year EURIBOR swap with its Greeks takes about 5 microseconds, and its sensitivities to €STR quotes about 7.
- After pull request 4 (2027-01-01) they take 0.98 to 1.03 times as long as in 0.4.0. Caps and swaptions take 1.00 to 1.03 times as long as after pull request 3. The 10-year cap with its Greeks now takes 6.5 microseconds, and already took 6.4 after pull request 3, not the 5 measured after pull request 1. A SABR volatility takes about 0.19 microseconds by formula and 0.75 milliseconds on a grid, and a fit to 7 quotes 0.24 milliseconds.
- After pull request 5 (2027-01-01) they take 0.96 to 1.02 times as long as in 0.4.0. Under a Hull-White model, a 5-year option on a 10-year EURIBOR swap with its Greeks takes about 77 microseconds and a 10-year cap about 17. Fitting 9 volatilities to 9 swaptions takes about 1.7 milliseconds.
- After pull request 6 (2027-01-01) they take 0.96 to 1.02 times as long as in 0.4.0.
- After pull request 7 (2027-01-02) they take up to 1.05 times as long as in 0.4.0, so none exceeds the limit. A ladder of 15 points takes about 0.2 milliseconds for a swaption, and 23 for a Bermudan swaption with 9 dates whose model is fitted again at every point.

**Not verified**

- Whether QuantLib-Python releases the GIL, and any like-for-like speed comparison with it.
- `cargo-semver-checks`, planned for M6.
- Licensing choices are cautious engineering policy, not legal advice.

**Sources:** the five repositories at the commits in the brief; [libitofin issue 42](https://github.com/bitbrew-dev/libitofin/issues/42); [PyO3 changelog](https://github.com/PyO3/pyo3/blob/main/CHANGELOG.md); [maturin changelog](https://github.com/PyO3/maturin/blob/main/Changelog.md); [rust-numpy changelog](https://github.com/PyO3/rust-numpy/blob/main/CHANGELOG.md); [Python abi3t guide](https://docs.python.org/3.15/howto/abi3t-migration.html); crates.io and PyPI metadata.
