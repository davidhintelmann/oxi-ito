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
| Simple averaging | Cannot be combined with lookback, lockout or observation shift | Any combination | `every_combination_follows_its_definition` |
| EURIBOR tenors | Any number of weeks or months | The five that are published: 1W, 1M, 3M, 6M and 12M | `bad_input_gives_errors` |
| EURIBOR swap payments | By default, forecast over the payment period ("par coupons") | Forecast over the index's own dates, as the rate is defined; QuantLib's indexed coupons do the same | `curves_and_swaps_match_quantlib` |
| Futures ending on a holiday | The curve is read at the end date itself | The last overnight rate runs to the next business day, and only its share up to the end date counts | `futures_may_end_on_a_holiday` |
| Curves solved from cubic interpolation | Quotes are fitted one at a time, over and over | All nodes are solved together by Newton's method | `curves_and_swaps_match_quantlib` |
| Joint calendars | Closed if any member is closed, or only if all are | Only the first rule | `joint_calendars_are_sets` |
| Schedules whose adjusted dates are out of order | Returned as they are | An error | `general_schedules_match` |
| Bootstrap root finder | Brent and Newton variants | Independent Brent method; roots agree within tolerance | `bootstrap_matches_quantlib` |
