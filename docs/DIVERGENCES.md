# Intentional differences from QuantLib

Each entry names the test that fixes the behaviour. Results are compared with
QuantLib v1.44.1. Where QuantLib is wrong about the real world, oxi-ito follows
the real world and is tested against an official source. [SOURCES.md](SOURCES.md)
links to each source and to the code.

| Area | QuantLib | oxi-ito | Test |
|---|---|---|---|
| Evaluation date | Global, defaults to today | Always explicit in `Market` | By construction |
| Repricing | Observers mutate shared state | A new `Market` per change | `old_snapshot_is_unchanged` |
| French holidays (`FR`) | Ascension is always 10 May and Whit Monday 21 May; other holidays apply to every year | Both move with Easter; each holiday counts from the year it became law | `calendars_match_official_sources`, `historical_changes_are_followed` |
| German banks (`DE`) | Closed on Corpus Christi, open on 31 December | The Bundesbank's definition: the reverse of both. Reformation Day 2017 is a holiday, and 3 October only since 1990 | `calendars_match_official_sources` |
| `XETRA` and `FRANKFURT` | Open on 31 December | Closed, as on 3 October from 2014 to 2021, Whit Monday from 2015 to 2021, and 31 October 2017 | `calendars_match_official_sources` |
| `EUREX` | Open on Whit Monday 2015 | Closed | `calendars_match_official_sources` |
| `EUWAX` | Closed on Whit Monday, open on 31 December | The reverse of both; not confirmed, see [SOURCES.md](SOURCES.md) | None |
| `PARIS` | Closed on 24 and 31 December | Open; both are half days | `calendars_match_official_sources` |
| Japanese holidays (`JP`) | Equinoxes are wrong before 2000 and after 2100; holidays and substitute days apply before they became law | Matches the government's list from 1955 | `calendars_match_official_sources` |
| Martin Luther King Day | From 1983 in `US`, `US-FED`, `US-GOVT` and `US-SOFR` | From 1986, when it was first observed | `calendars_match_every_day` leaves out 1983 to 1985 |
| Reserve Banks before 1971 (`US-FED`) | Closed on the Friday before a Saturday 22 February or 30 May | Open, as for every other Saturday holiday; no source was found for those years | `calendars_match_every_day` leaves them out |
| Juneteenth 2021 (`US`) | Open on 18 June 2021 | Closed, as federal offices were | `calendars_match_official_sources` |
| Simple averaging, in swaps and floating-rate bonds | Cannot be combined with lookback, lockout or observation shift | Any combination | `every_combination_follows_its_definition` |
| EURIBOR tenors | Any number of weeks or months | The five that are published: 1W, 1M, 3M, 6M and 12M | `bad_input_gives_errors` |
| EURIBOR swap payments | By default, forecast over the payment period ("par coupons") | Forecast over the index's own dates, as the rate is defined; QuantLib's indexed coupons do the same | `curves_and_swaps_match_quantlib` |
| Futures ending on a holiday | The curve is read at the end date itself | The last overnight rate runs to the next business day, and only its share up to the end date counts | `futures_may_end_on_a_holiday` |
| Bond yields | Time counts to the payment date, moved off holidays | Time counts to the scheduled date, as the UK debt office's formulas do; `with_yield_to_payment_dates` gives QuantLib's results | `yields_match_quantlib` compares both |
| Simple interest up to the next payment, then compounding | Simple interest even if that payment is years away | At most the part beyond whole periods is simple, as in the US Treasury's auction rules | `treasury_examples` |
| Yields of zero-coupon bonds | Under ACT/ACT ISMA, time counts in whole years back from maturity | It counts in compounding periods, such as the half-years of a strip | `strips_follow_the_coupon_cycle` |
| ACT/ACT ISMA over dates on both sides of the reference period | An error | The parts before, inside and after are added up | `day_counts_match` |
| Curves solved from cubic interpolation | Quotes are fitted one at a time, over and over | All nodes are solved together by Newton's method | `curves_and_swaps_match_quantlib` |
| Joint calendars | Closed if any member is closed, or only if all are | Only the first rule | `joint_calendars_are_sets` |
| Schedules whose adjusted dates are out of order | Returned as they are | An error | `general_schedules_match` |
| Options on their expiry date | Worth nothing | Worth their intrinsic value until the day ends | `expiry_day_is_worth_the_intrinsic_value` |
| Rho with a separate discount curve | Both curves' times are measured in the discount curve's day count | Each curve uses its own | `greeks_match_differences` |
| Implied volatility | Brent's method on the whole pricing engine, between bounds you give | Newton's method on the logarithm of the price, without bounds; prices no volatility gives are errors | `implied_volatility_inverts_the_price` |
| Currency options | Valued on their expiry date, from today's spot price | Settled on the spot date of their expiry, from a spot rate that is itself for the spot date | `currency_options_settle_on_their_delivery_date` |
| Butterflies of currency options | `BlackVolatilitySurfaceDelta` needs a volatility for each delta | Read as brokers' strangles, which the smile must reprice; `butterfly="smile"` gives QuantLib's smile | `smiles_reproduce_their_quotes`, `surfaces_by_delta_match_quantlib` |
| Cubic volatility surfaces | Also curved between expiries | Curved between strikes; total variance is linear in time | `surfaces_by_strike_match_quantlib` compares them on the quoted expiries |
| Strikes for a delta | Nine digits, from an approximate inverse of the normal distribution | Full precision | `deltas_and_strikes_match_quantlib`, `strikes_return_their_delta` |
| Digital options on a smile | The volatility of the strike only | The slope of the smile counts too, as in a narrow spread of ordinary options | `digitals_follow_the_smile` |
| Heston and Bates models | About ten ways to integrate, with points and limits that you choose. QuantLib's own tests allow some of them errors of up to 0.2 for a price of 1 | One integral along a path fitted to each option, with as many points as it needs. Prices keep their digits however small they are | `far_strikes` in quantlib_heston.rs, `contours_agree` and `jumps_can_be_counted` in heston.rs |
| References of `testExponentialFitting4StrikesAndMaturities` | Four of the 44 are noise: 4.3e-39 instead of 3.6e-55, and three of about 1e-48 and 1e-58 | Computed again with 60 digits | `far_strikes` |
| Greeks under Heston and Bates | None from the engines | Exact, with the variance as given, and derivatives by each parameter | `greeks_match_differences` in tests/heston.rs |
| Fitting Heston and Bates models | From one start that you choose, with derivatives by small moves, and MINPACK's `lmdif` | From several starts, with exact derivatives, limits on parameters, and a report of what the quotes determine. Errors are at most as large as QuantLib's | `dax_calibration`, `models_are_recovered`, `uncertainty_is_that_of_noisy_quotes` |
| Cash dividends under Heston and Bates | None in the closed forms. Finite differences lower the price on each date | All methods agree on one meaning, in which the model describes the price without the known value of dividends up to expiry (escrowed) | `cash_dividends_lower_the_price_of_the_model`, and `fixtures` in quantlib_heston.rs |
| Variance swaps under Heston and Bates | Only from strikes that you give | The variance that the model expects, with its jumps | `variance_swaps_match_options` |
| Double knock-out options with a strike outside the barriers | `AnalyticDoubleBarrierEngine` gives wrong values, unlike QuantLib's Suo-Wang engine for calls and its trees | The payoff between the barriers, whatever the strike | `values_match_quantlib` in barriers.rs, which adds up QuantLib's values of two simpler options |
| Images for two barriers | Five on each side by default | As many as full precision needs | `two_levels_match_an_independent_series` |
| Payment on touch at some negative rates | NaN | Integrated over time | `two_levels_match_an_independent_series` |
| A price already beyond a barrier | An error | The barrier counts as touched | `published_values_with_one_barrier` |
| Rebates | At touch for knock-out and at expiry for knock-in options, on one barrier | Knock-out rebates also at expiry, and on two barriers | `parts_add_up_to_the_whole` covers their parts |
| American and barrier options under Heston | One grid, whose size you choose for both price and variance. With 50 to 100 variances, values are often 0.01 to 0.03 off for a price of 100 | Two grids, joined to cancel most of the error, and Greeks for every parameter | `values_match_quantlib`, `american_options_match_published_values` in quantlib_heston_paths.rs |
| Simulation under Heston | European and Asian options, one underlying | Every option that can be simulated, also on several underlyings and with early exercise, with Greeks | `european_options_and_greeks_match_exact_values`, `early_exercise_encloses_finite_differences` |
| Barriers watched daily | Only by simulation | A correction in closed form, or finite differences that look at each weekday | `daily_watching_is_corrected_for` |
| American options | `QdFpAmericanEngine` loses precision where the boundary behaves like a square root | Integrals are transformed to be smooth there, and the boundary is solved at all times together | `standard_grid_agrees_with_the_precise_one`, `values_match_quantlib` in american.rs |
| American options with two exercise boundaries | An error from `QdFpAmericanEngine` | Finite differences | `two_boundaries_are_left_to_a_grid`, `values_match_quantlib` in finite_differences.rs |
| Finite differences | One grid, with Crank-Nicolson or Douglas steps | Implicit steps on two grids, whose results are combined to cancel most of the error | `values_match_closed_forms` |
| Barriers by finite differences | `FdBlackScholesBarrierEngine` is about 0.005 from QuantLib's own closed form, for a price of 100 | About 0.001 from it | `values_match_quantlib` in finite_differences.rs allows for QuantLib's error |
| Cash dividends | Taken from the price on each date, or from the spot price at once (escrowed), as you choose for each engine | A property of the underlying, for all its options. One volatility for all strikes applies to the price itself, which drops on each date. Volatilities by strike are read as quoted, by Black's formula on the forward, so the known dividends do not vary (escrowed) | `cash_dividends_lower_the_price`, `quoted_volatilities_match_quantlibs_escrowed_dividends` |
| Local volatility with cash dividends | Not consistent with the surface at ex-dates | Smiles between expiries move with the dividends, and European options return their quotes | `quoted_volatilities_are_those_of_the_forward`, `local_volatility_with_dividends_reproduces_a_known_model` |
| Volatility beyond the quoted strikes or deltas | Stays the same, or follows the last segment | Follows the slope at the end, which fades over about one standard deviation. A smile that stops abruptly allows arbitrage | `smiles_level_off_beyond_their_quotes` |
| Quotes that contradict each other | Used as they are, or an error at some point inside `LocalVolSurface` | An error that names the expiry and strike when local volatility is asked for; `with_arbitrage_removed` finds the closest consistent quotes | `contradictions_are_refused_and_can_be_repaired`, `repairs_end_without_arbitrage` |
| Local volatility | `LocalVolSurface` takes derivatives of the surface by small moves, and may fail on arbitrage | Derivatives on the grid itself, corrected so that European options return their quotes; kept between 0.1 and 5 times the implied volatility | `local_volatility_returns_the_quotes`, `local_volatility_reproduces_a_known_model` |
| Volatility for Asian options | At the strike less the part of the average already paid in, which can be far from any price | At the average that the prices still to come need for the option to be at the money | `smiles_are_read_where_it_matters` |
| Today's price in an average | `TurnbullWakemanAsianEngine` treats it as unknown | It is known, which only moves the strike | `averages_so_far_count` |
| Arithmetic averages by Choi's method | `ChoiAsianEngine` is up to 0.02 off for a price of 100 if averaging starts late, and its calls and puts then contradict each other | Within 0.00001 of an independent method | `averages_match_an_independent_method`, `asian_options_match_quantlib` |
| Rates in geometric averages | One rate, that of the expiry | The forward to each date | `sensitivities_match_differences` in averages.rs |
| Results on different platforms | Can differ in the last digits, because each system has its own `exp` and `log` | The same to the last bit for simulations, which use this library's own functions | `values_never_change` |
| Simulated standard errors | Only meant for pseudo-random numbers | Also right for Sobol points, which are scrambled in 16 independent rounds | `standard_errors_are_right` |
| Average strikes by the geometric average | `AnalyticDiscreteGeometricAverageStrikeAsianEngine` takes the first date of the average for today, so dividends up to then are left out | Dividends count from today, as in Margrabe's formula | `average_strikes_match_quantlib` |
| Barrier and lookback prices watched on given dates | At each step of a simulation | The dates you list, by simulation or finite differences | `barriers_match_finite_differences`, `extremes_match_finite_differences` |
| Greeks by simulation | None | From the same paths after small moves, each with a standard error | `greeks_match_other_methods` |
| Simulated options with early exercise | A regression whose functions and degree you choose | Functions follow from the option. A control removes most of the chance in the value, and an upper bound shows what a better rule could add | `bounds_hold_the_published_values`, `exercise_on_some_dates_matches_a_grid` in early_exercise.rs |
| Exercise at any time, by simulation | On each step of the paths | Also on the last day before each cash dividend and on its ex-date | `exercise_at_any_time_is_nearly_continuous` in early_exercise.rs |
| Smiles in simulated baskets | One volatility for each process, or local volatility with cash dividends left out | Local volatility for every underlying, with cash dividends | `baskets_with_local_volatility_keep_each_smile` |
| Scrambled Sobol points | Burley's hash-based scrambling, or none | Random matrices and shifts; the points before scrambling are the same | `all_dimensions_match_quantlib` |
| Lookback options if the forward equals the spot price | NaN, from a division by zero | A formula without that division | `lookbacks_agree_where_formulas_meet` |
| Volatility for lookback options | At a fixed strike, even if the best price so far has passed it | At the best price so far in that case, because only prices beyond it matter | `smiles_are_read_where_it_matters` |
| Lookback prices watched daily | Only by simulation | A correction in closed form, or the real days on a grid | `lookbacks_are_worth_touch_options`, `daily_lookbacks_match_a_simulation` |
| Variance swaps | A sum over strikes that you give, without past prices | An integral over all strikes, with the returns so far, and swaps that start later | `variance_swaps_match_quantlib`, `variance_follows_its_definition` |
| Asian and lookback options with cash dividends or a smile | Cash dividends for averages only; local volatility only by simulation | Finite differences with both, and a closed form for averages if volatilities are quoted by strike | `lookbacks_with_a_dividend_match_an_integral`, `averages_with_one_volatility_match_an_integral`, `local_volatility_reproduces_a_known_model` in paths.rs |
| Variance swaps with cash dividends | Not taken into account | Taken out of returns, or left in as for an index | `variance_with_dividends_follows_its_definition` |
| Caps and jumps in variance swaps | None | A cap at a volatility of variance that you give, and jumps of your choice | `caps_limit_the_variance`, `jumps_add_the_variance_that_options_miss` |
| Correlations | A matrix given to each engine; Stulz's and Kirk's formulas take any number | In the `Market` by names. A set that no prices could have is an error, for every group whose correlations are all known | `groups_are_checked_as_soon_as_they_are_known` |
| Weighted baskets by Choi's method | `ChoiBasketEngine` takes the number of points from you | Points are chosen for each basket. Its values are within 0.0001 of published ones | `spread_and_basket_benchmarks`, `baskets_match_an_independent_integral` |
| Spread options | No default: Kirk, Bjerksund-Stensland, or other engines that you choose | Choi's method unless you choose another. Strikes can be negative | `spread_and_basket_benchmarks` |
| Risks of options on several underlyings | Only of those on the best or worst of two, and not to correlations | Each delta, gamma, vega and cross gamma, and each correlation | `risks_match_differences` in several.rs |
| Quanto options | Paid at a fixed rate of 1. You give the exchange rate's volatility and a correlation whose sign fits the engine | Paid at a rate that you choose. The sign follows from the way the pair is quoted, and curves and volatility from the pair in the `Market` | `the_sign_follows_from_the_pair`, `values_match_quantlib` in quantos.rs |
| American quanto options | Finite differences, about 0.002 off for a price of 100 after two years | As accurate as other American options | `values_match_quantlib` in quantos.rs |
| Greeks of American options | None from `QdFpAmericanEngine` | Exact derivatives | `greeks_match_differences` in american.rs |
| Root finders for curves, yields and spreads | Brent and Newton variants | Independent methods; roots agree within tolerance | `bootstrap_matches_quantlib`, `yields_match_quantlib` |
