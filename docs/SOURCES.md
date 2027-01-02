# Sources

Where the facts in oxi-ito come from, for review and maintenance.
[DIVERGENCES.md](DIVERGENCES.md) lists where they lead to results that differ
from QuantLib.

## Calendars

The rules are in [`holidays.rs`](../crates/oxi-ito-time/src/holidays.rs), one function for
each calendar. Names are matched to rules in the
[`SINGLE`](../crates/oxi-ito-time/src/calendar.rs#L132) table. The test
[`calendars_match_official_sources`](../crates/oxi-ito-time/tests/quantlib.rs#L75) compares each
calendar with [the official days](../fixtures/official_calendars.json), and
[`calendars_match_every_day`](../crates/oxi-ito-time/tests/quantlib.rs#L45) compares it with
QuantLib in years where QuantLib is right.

"Checked" gives the first and last years compared with a source, then the last date.
Exact dates for each source are under `from` and `to` in
[the official days](../fixtures/official_calendars.json).

| Calendar | Currency | Meaning | Rule | Sources | Checked |
|---|---|---|---|---|---|
| `TARGET` | EUR | T2, the euro payment system | [`target`](../crates/oxi-ito-time/src/holidays.rs#L121) | [T2 opening days](https://www.ecb.europa.eu/paym/target/t2/html/index.en.html), [2000 decision](https://www.ecb.europa.eu/press/pr/date/1999/html/pr990715_1.en.html), [2001 decision](https://www.ecb.europa.eu/press/pr/date/2000/html/pr000525_2.en.html), [calendar since 2002](https://www.ecb.europa.eu/press/pr/date/2000/html/pr001214_4.en.html), [€STR history](https://data-api.ecb.europa.eu/service/data/EST/B.EU000A2X2A25.WT?format=csvdata) | 2019 to 2026 (last: 2026-12-23) |
| `US-FED` | USD | Reserve Banks, which settle dollar payments | [`us_federal_reserve`](../crates/oxi-ito-time/src/holidays.rs#L185) | [Federal Reserve K.8](https://www.federalreserve.gov/aboutthefed/k8.htm), [Reserve Bank holiday schedules](https://www.frbservices.org/about/holiday-schedules/), [federal funds rate history](https://markets.newyorkfed.org/api/rates/unsecured/effr/search.json?startDate=2026-01-01&endDate=2026-12-31), [H.10 exchange rates 1990–1999](https://www.federalreserve.gov/releases/h10/hist/dat96_ja.htm) | 2000 to 2030 (last: 2030-12-31) |
| `US` | USD | Days off for federal employees | [`us_settlement`](../crates/oxi-ito-time/src/holidays.rs#L175) | [Office of Personnel Management](https://www.opm.gov/policy-data-oversight/pay-leave/federal-holidays/), [5 U.S.C. 6103](https://www.law.cornell.edu/uscode/text/5/6103) | 2012 to 2029 (last: 2029-12-31) |
| `US-GOVT` | USD | US government bonds | [`us_government_bond`](../crates/oxi-ito-time/src/holidays.rs#L192) | [SIFMA schedule](https://www.sifma.org/resources/general/holiday-schedule), [Treasury yields](https://home.treasury.gov/resource-center/data-chart-center/interest-rates/daily-treasury-rates.csv/2026/all?type=daily_treasury_yield_curve&field_tdr_date_value=2026&page&_format=csv) | 1990 to 2026 (last: 2026-12-31) |
| `US-SOFR` | USD | Days with a SOFR rate | [`us_sofr`](../crates/oxi-ito-time/src/holidays.rs#L205) | [SOFR history](https://markets.newyorkfed.org/api/rates/secured/sofr/search.json?startDate=2026-01-01&endDate=2026-12-31) | 2018 to 2026 (last: 2026-12-23) |
| `NYSE` | USD | New York Stock Exchange | [`nyse`](../crates/oxi-ito-time/src/holidays.rs#L209) | [NYSE holidays](https://www.nyse.com/trade/hours-calendars), [Cboe VIX history](https://cdn.cboe.com/api/global/us_indices/daily_prices/VIX_History.csv) | 1990 to 2021; 2027 to 2029 (last: 2029-12-31) |
| `UK` | GBP | Bank holidays in England | [`uk`](../crates/oxi-ito-time/src/holidays.rs#L266) | [GOV.UK bank holidays](https://www.gov.uk/bank-holidays.json), [SONIA history](https://www.bankofengland.co.uk/boeapps/database/_iadb-fromshowcolumns.asp?csv.x=yes&Datefrom=01/Jan/2026&Dateto=31/Dec/2026&SeriesCodes=IUDSOIA&CSVF=TN&UsingCodes=Y&VPD=Y&VFD=N) | 1998 to 2029 (last: 2029-12-31) |
| `JP` | JPY | National and bank holidays | [`japan`](../crates/oxi-ito-time/src/holidays.rs#L375) | [Cabinet Office list](https://www8.cao.go.jp/chosei/shukujitsu/syukujitsu.csv), [Bank of Japan holidays](https://www.boj.or.jp/en/about/outline/holi.htm), [Japan Exchange holidays](https://www.jpx.co.jp/english/corporate/about-jpx/calendar/index.html), [call rate history](https://www.stat-search.boj.or.jp/api/v1/getDataCode?format=csv&lang=en&db=FM01&startDate=202601&endDate=202612&code=STRDCLUCON) | 1955 to 2027 (last: 2027-12-31) |
| `CH` | CHF | Swiss franc settlement and SARON | [`switzerland`](../crates/oxi-ito-time/src/holidays.rs#L356) | [SARON history](https://data.snb.ch/api/cube/snbgwdzid/data/csv/en?fromDate=2026-01-01&toDate=2026-12-31), [SIX currency holidays](https://www.six-group.com/en/market-data/news-tools/trading-currency-holiday-calendar.html) | 2009 to 2026 (last: 2026-12-18) |
| `CA` | CAD | Banks in Toronto and CORRA | [`canada`](../crates/oxi-ito-time/src/holidays.rs#L259) | [CORRA history](https://www.bankofcanada.ca/valet/observations/AVG.INTWO/csv?start_date=1997-01-01), [Payments Canada closures](https://www.payments.ca/system-closure-schedule) | 1998 to 2026 (last: 2026-12-23) |
| `TSX` | CAD | Toronto Stock Exchange | [`toronto`](../crates/oxi-ito-time/src/holidays.rs#L247) | [TSX holidays](https://www.tsx.com/en/trading/calendars-and-trading-hours/calendar) | 2026 to 2027 (last: 2027-12-31) |
| `DE` | EUR | National bank business days | [`germany`](../crates/oxi-ito-time/src/holidays.rs#L308) | [Bundesbank leaflet, page 3](https://www.bundesbank.de/resource/blob/671010/004a37865a3c96af7ddc08e057c3833d/472B63F073F071307366337C94F8C870/zv-merkblatt-feiertage-data.pdf), [Unification Treaty, article 2](https://www.gesetze-im-internet.de/einigvtr/art_2.html) | 2025 to 2026 (last: 2026-12-31), worked out from the leaflet |
| `FRANKFURT` | EUR | Frankfurt Stock Exchange | [`frankfurt`](../crates/oxi-ito-time/src/holidays.rs#L318) | [Deutsche Börse, current years](https://www.cashmarket.deutsche-boerse.com/cash-en/trading/trading-calendar-and-trading-hours), [archive from 2010](https://www.cashmarket.deutsche-boerse.com/cash-en/trading/trading-calendar-and-trading-hours/trading-calendar) | 2010 to 2027 (last: 2027-12-31) |
| `XETRA` | EUR | Xetra | [`frankfurt`](../crates/oxi-ito-time/src/holidays.rs#L318) | Same as `FRANKFURT` | 2010 to 2027 (last: 2027-12-31) |
| `EUREX` | EUR | Eurex | [`eurex`](../crates/oxi-ito-time/src/holidays.rs#L325) | [Eurex holiday regulations](https://www.eurex.com/ex-en/trade/trading-calendar/holiday-regulations), [archive from 2012](https://www.eurex.com/ex-en/trade/trading-calendar/trading-calendar-archive) | 2012 to 2027 (last: 2027-12-31) |
| `EUWAX` | EUR | Stuttgart Stock Exchange | [`euwax`](../crates/oxi-ito-time/src/holidays.rs#L330) | [Börse Stuttgart market hours](https://www.boerse-stuttgart.de/en/investing/market-hours/) | **Not confirmed**, see below |
| `FR` | EUR | Public holidays in France | [`france`](../crates/oxi-ito-time/src/holidays.rs#L336) | [French government list](https://calendrier.api.gouv.fr/jours-feries/metropole.json); history of [1 May](https://www.vie-publique.fr/questions-reponses/274183-six-questions-sur-la-journee-du-1er-mai), [8 May](https://www.info.gouv.fr/actualite/pourquoi-le-8-mai-est-il-un-jour-ferie-en-france), [other dates](https://www.herodote.net/jours_feries_jours_chomes-mot-635.php) | 2006 to 2031 (last: 2031-12-31) |
| `PARIS` | EUR | Euronext Paris | [`paris`](../crates/oxi-ito-time/src/holidays.rs#L352) | [Euronext 2026 and 2027](https://www.euronext.com/en/trading/trading-hours-holidays), [2021](https://www.euronext.com/sites/default/files/2020-11/241120_Euronext_Holiday%20Calendar%202021.pdf), [2020](https://www.euronext.com/en/media/2555/download) | 2020 to 2021; 2026 to 2027 (last: 2027-12-31) |

Rules shared by several calendars: [`us_common`](../crates/oxi-ito-time/src/holidays.rs#L140), [`german_core`](../crates/oxi-ito-time/src/holidays.rs#L293),
[`easter_sunday`](../crates/oxi-ito-time/src/holidays.rs#L40) and [`equinox`](../crates/oxi-ito-time/src/holidays.rs#L368).

### Please check by hand

These sites refuse automated access, so open them in a browser:

- [ ] **`EUWAX`:** compare the calendar with the exchange's
  [market hours](https://www.boerse-stuttgart.de/en/investing/market-hours/). It is
  closed on 24 and 31 December and open on Whit Monday, based only on search results
  for the exchange's
  [December 2026 report](https://www.boerse-stuttgart.de/de-de/nachrichten/taeglicher-marktbericht/2026/12/anthropic-zieht-heute-in-den-nasdaq-100-ein/)
  and [event calendar](https://www.boerse-stuttgart.de/de-de/service/eventkalender/).
- [ ] **`FR`:** the history of 8 May, on the
  [government's page](https://www.info.gouv.fr/actualite/pourquoi-le-8-mai-est-il-un-jour-ferie-en-france).
  It affects only years before 1982.
- [ ] **CORRA:** its conventions, on the
  [Bank of Canada's page](https://www.bankofcanada.ca/rates/interest-rates/corra/methodology-calculating-corra/).
  Its publication days are already confirmed.

### Not confirmed

- **`NYSE` from 2022 to 2026:** no source used here covers these years. The rule is the
  same as in the years on either side.
- **Years outside the "Checked" column** follow the same rules without a source to
  compare with. Governments can also change future holidays.
- **`JP` after 2027:** the government announces the equinox days a year ahead. Later
  ones are computed.

### Known differences between a source and its calendar

- **`CA` and payments:** the Lynx payment system stays open on Family Day and the
  Civic Holiday, although no CORRA is published. `CA` is closed on both, as banks in
  Toronto are.
- **`NYSE`:** the exchange's page prints 5 July for Independence Day in 2028 and
  2029. Its note on closing early the day before, 3 July, shows that 4 July is meant.
- **`US-FED` before 1986:** exchange rates from New York are also missing on days
  such as 12 February and Election Day. This calendar follows federal holidays only.
- Single days without a rate, or with one too many, are listed with reasons under
  `EXCEPTIONS` in [the update tool](../tools/update_official_calendars.py).

## Interest rate indexes

Conventions are in [`index.rs`](../crates/oxi-ito/src/index.rs) and come from QuantLib;
[`indexes_match_quantlib`](../crates/oxi-ito/tests/overnight.rs#L106) checks them. The rate histories above
confirm each overnight index's calendar. The pages below are for checking the other
conventions by hand; only the last column has been confirmed there.

| Index | Publisher | Confirmed |
|---|---|---|
| ESTR | [European Central Bank](https://www.ecb.europa.eu/stats/financial_markets_and_interest_rates/euro_short-term_rate/html/index.en.html), [methodology](https://www.ecb.europa.eu/stats/euro-short-term-rates/interest_rate_benchmarks/shared/pdf/ecb.ESTER_methodology_and_policies.en.pdf) | |
| SOFR | [New York Fed](https://www.newyorkfed.org/markets/reference-rates/additional-information-about-reference-rates) | 360-day year |
| SONIA | [Bank of England](https://www.bankofengland.co.uk/markets/sonia-benchmark/sonia-key-features-and-policies) | |
| TONA | [Bank of Japan](https://www.boj.or.jp/en/statistics/outline/exp/exmutan.htm) | |
| SARON | [SIX](https://www.six-group.com/en/market-data/indices/switzerland/saron.html) | 360-day year |
| CORRA | [Bank of Canada](https://www.bankofcanada.ca/rates/interest-rates/corra/methodology-calculating-corra/) (open by hand) | |
| EURIBOR | [EMMI](https://www.emmi-benchmarks.eu/benchmarks/euribor/), [end of three tenors in 2018](https://www.isda.org/2018/06/06/euribor-discontinuation-of-tenors/) | Five tenors; published on TARGET days |

Swap start dates come from QuantLib. No source was found for how often CORRA swaps
usually pay, so the payment step is left to the user.

## Futures and EURIBOR swaps

The rules are in [`future`](../crates/oxi-ito/src/bootstrap.rs#L331) and
[`TermSwap`](../crates/oxi-ito/src/term_swap.rs#L50).

| Convention | Source |
|---|---|
| EURIBOR futures: priced at 100 less the rate, which is fixed two business days before the third Wednesday | [ICE contract page](https://www.ice.com/products/38527986/Three-Month-Euribor-Futures) |
| SOFR futures: daily compounding from one third Wednesday to the next, and named here after the month in which that period starts | [CME filing with its regulator](https://cftc.gov/filings/ptc/ptc041918cmedcm002.pdf) |
| EURIBOR swaps: 30/360 fixed leg, against 3-month EURIBOR for one year and 6-month EURIBOR beyond | [ICE Swap Rate](https://www.ice.com/iba/isdafix/currencies-tenors) |

### Please check by hand

- [ ] **Futures on €STR, SONIA, TONA, SARON and CORRA** are assumed to follow the same
  dates as SOFR futures. Compare with each exchange's contract page.
- [ ] **EURIBOR swaps** are assumed to pay fixed once a year and not to keep to month
  ends. Both come from QuantLib; no public source was found.

## Bonds and money market instruments

The rules are in [`Bond`](../crates/oxi-ito/src/bond.rs#L694) and
[`Deposit`](../crates/oxi-ito/src/money_market.rs#L38).

| Convention | Source |
|---|---|
| US Treasury prices from yields: simple interest for part of a period, then half-yearly compounding. [`treasury_examples`](../crates/oxi-ito/tests/bonds.rs#L673) checks all seven worked examples | [31 CFR part 356, appendix B, section II](https://www.law.cornell.edu/cfr/text/31/appendix-B_to_part_356) |
| UK gilt prices from yields: half-yearly periods counted back from maturity, with payments not moved off holidays | [Debt Management Office formulas](https://www.dmo.gov.uk/media/1sljygul/yldeqns.pdf) |
| Gilts settling after the ex-dividend date, seven business days before a payment, go without the coupon. That is `ex_coupon_days=6`: the first day without it is the sixth | [Debt Management Office](https://dmo.gov.uk/responsibilities/gilt-market/about-gilts) |
| Settlement one business day after the trade: gilts and Japanese government bonds | [UK taskforce report](https://assets.publishing.service.gov.uk/media/6603f31bc34a860011be762c/Accelerated_Settlement_Taskforce_Report.pdf), [Japan Securities Clearing Corporation](https://www.jpx.co.jp/jscc/en/cash/jgbcc/jgb_settlement_t1.html) |
| Settlement two business days after the trade: other bonds in Europe | [ICMA paper of December 2023](https://www.icmagroup.org/assets/ICMA-briefing-paper-Trading-bonds-with-different-settlement-cycles-Dec-2023.pdf) |
| Three-month SOFR and EURIBOR futures: each contract is worth 2,500 per point | [CME filing with its regulator](https://cftc.gov/filings/ptc/ptc041918cmedcm002.pdf), [ICE contract page](https://www.ice.com/products/38527986/Three-Month-Euribor-Futures) |

### Please check by hand

- [ ] **Settlement in Canada and the United States:** assumed to be one business day.
  The Bank of Canada's [notice](https://www.bankofcanada.ca/2024/05/move-t1-settlement-government-canada-securities-auctions/)
  was seen only as a search result, and no official page was read for US Treasuries.
- [ ] **Settlement in Europe** is planned to shorten to one business day. Bonds take
  `settlement_days` from the user, so only the tutorial's advice would change.
- [ ] **Futures on €STR, SONIA, TONA, SARON and CORRA:** compare the value of a point
  with each exchange's contract page.
- [ ] **Forward rate agreements** settle at the start of the period, discounted at the
  index rate. This comes from QuantLib; no public source was found.

## Currency options

| Convention | Code | Source |
|---|---|---|
| Spot dates, expiry dates and delivery dates | [fx.rs](../crates/oxi-ito/src/fx.rs) | [Foreign exchange date conventions](https://en.wikipedia.org/wiki/Foreign_exchange_date_conventions), which cites I. J. Clark, "Foreign Exchange Option Pricing" (2010), pages 1 to 11 |
| Delta definitions; spot deltas up to one year and forward deltas after that; premium currency; delta-neutral strikes | [fx.rs](../crates/oxi-ito/src/fx.rs) | [D. Reiswich and U. Wystup, "FX volatility smile construction" (2009)](https://hdl.handle.net/10419/40186), sections 1.3 and 1.4 and tables 2 and 3 |
| Risk reversals and brokers' strangles | [smile.rs](../crates/oxi-ito/src/smile.rs) | The same paper, "Risk Reversal" and "Market Strangle", with tables 4 to 8 |

- US holidays: one on the day between trade and spot date does not delay the spot date,
  and one on the spot date does. The page above treats spot dates of pairs without the
  dollar the same way: they may settle on a US holiday, but not as spot trades.
- The premium currency of `CADCHF`, `CADJPY`, `CHFJPY`, `GBPCAD`, `GBPCHF` and `GBPJPY`
  follows from the paper's order of currencies; its table does not list these pairs.
- In the paper's USDJPY example, the strike at the money (90.86) is that of deltas without
  premium adjustment. Its own table 3 gives 90.52 for the adjusted deltas it uses
  elsewhere in the example, and so does oxi-ito.

### Please check by hand

Clark's book was not available to read. If you have it, compare chapter 1 with
`spot_date` and `expiry_date`, and the tables of conventions with `premium_currency`
and `delta_convention`, in [fx.rs](../crates/oxi-ito/src/fx.rs).

## Option formulas

| Formula | Code | Source |
|---|---|---|
| Options on rates that can be negative | [bachelier.rs](../crates/oxi-ito/src/bachelier.rs) | L. Bachelier, ["Théorie de la spéculation"](http://www.numdam.org/item/ASENS_1900_3_17__21_0/), Annales scientifiques de l'École Normale Supérieure 17 (1900). The solver for volatility is original to oxi-ito |
| Volatility of averaged overnight rates | [caplet_volatility.rs](../crates/oxi-ito/src/caplet_volatility.rs) | A. Lyashenko and F. Mercurio, ["Looking Forward to Backward-Looking Rates"](https://www.deriscope.com/docs/Lyashenko_Mercurio_2019.pdf) (2019), section 6.3, which gives the same variance, also for a period under way |
| Volatilities of single periods from quotes for whole caps | [cap_quotes.rs](../crates/oxi-ito/src/cap_quotes.rs) | ["What Can Go Wrong During Caplet Stripping?"](https://arxiv.org/html/2605.05140v2) (2026): level volatilities joined by straight lines, quotes that hold until the end of each period, and total variance as a check of quotes. Its table 2 is a test. A. Backwell and J. Hayes, ["Expected and Unexpected Jumps in the Overnight Rate"](https://papers.ssrn.com/sol3/papers.cfm?abstract_id=3989108) (2022): volatility truly falls after meetings of a central bank, so unusual quotes are kept |
| Conventions of caps on overnight rates | [cap_floor.rs](../crates/oxi-ito/src/cap_floor.rs) | ["What Can Go Wrong During Caplet Stripping?"](https://arxiv.org/html/2605.05140v2) (2026), sections 1 and 2, for caps on SOFR: options on every period including the first, payment typically 2 business days late, and quotes for whole caps that ignore the fall of volatility. A. Lesniewski, [lecture 5](https://mfe.baruch.cuny.edu/wp-content/uploads/2019/12/IRC_Lecture5_2019.pdf) (2019), for term rates: the first period is left out unless the start is forward. A [survey of 15 dealers](https://www.bankofengland.co.uk/-/media/boe/files/markets/benchmarks/rfr/statement-working-group-srfrr-swaption-caps-floor.pdf) published by the Bank of England (2020), for SONIA: most prefer one option on the compounded rate of each period, periods of 3 months, and ACT/365 |
| Payment delays of overnight swaps, for caps that match them | [cap_floor.rs](../crates/oxi-ito/src/cap_floor.rs) | €STR 1 business day: [CME](https://cmegroup.com/market-data/files/cme-eurstr-ois-clearing-and-eonia-ois-conversion.pdf) (2021), page 4. CORRA 1, SONIA 0, SARON 2 and TONA 2: [Clarus](https://www.clarusft.com/ois-swap-nuances/) |
| Swaptions | [swaption.rs](../crates/oxi-ito/src/swaption.rs) | Bachelier's and Black's formulas on the forward swap rate. QuantLib's code for the discounting of the par yield |
| Settlement of swaptions | [swaption.rs](../crates/oxi-ito/src/swaption.rs) | ISDA, ["Swaptions: settlement and consequences of discounting changes"](https://www.isda.org/a/W17TE/Swaptions_Settlement-and-Consequences-of-discounting-changes-memorandum.pdf) (2020): collateralized cash price is the present value of the difference between two fixed legs, and is the default in euros for trades since [November 2018](https://www.isda.org/2018/11/26/market-practice-change-for-settlement-of-eur-swaptions-to-collateralized-cash-price); the par yield does the same with the swap rate as discount rate. ARRC, [consultation](https://www.newyorkfed.org/medialibrary/Microsites/arrc/files/2020/ARRC_Swaption_Consultation.pdf) (2020), says the same and that dollar swaptions are settled by clearing or by collateralized cash price. The [survey of 15 dealers](https://www.bankofengland.co.uk/-/media/boe/files/markets/benchmarks/rfr/statement-working-group-srfrr-swaption-caps-floor.pdf) of the Bank of England (2020), for SONIA: 8 prefer collateralized cash price and 6 cleared delivery |
| SABR volatilities | [sabr.rs](../crates/oxi-ito/src/sabr.rs) | P. Hagan, D. Kumar, A. Lesniewski and D. Woodward, ["Managing Smile Risk"](https://iphone.next-finance.net/IMG/pdf/pdf_SABR.pdf) (2002): (2.17) for lognormal and (B.69) for normal volatilities |
| SABR on a grid | [sabr_grid.rs](../crates/oxi-ito/src/sabr_grid.rs) | P. Hagan and D. Kumar, "Arbitrage Free SABR" (2013): equations (1.8) to (1.15). Cells of one width in standard deviations, and steps by the Lawson-Swayne scheme: F. Le Floc'h and G. Kennedy, ["Finite difference techniques for arbitrage-free SABR"](https://ssrn.com/abstract=2402001) (draft of October 2015, published in 2017): sections 5, 6, 8.5 and 8.7. That the scheme gives no negative probability at the forward rate from the second step on: F. Le Floc'h, ["Positive second order finite difference methods on Fokker-Planck equations with Dirac initial data"](https://ssrn.com/abstract=2605160) (2015), for constant volatility |
| Hull-White model: options on bonds, swaptions and futures | [hull_white.rs](../crates/oxi-ito/src/hull_white.rs), [exponentials.rs](../crates/oxi-ito/src/exponentials.rs) | M. Henrard, ["Explicit bond option and swaption formula in Heath-Jarrow-Morton one factor model"](https://econwpa.ub.uni-muenchen.de/econ-wp/fin/papers/0310/0310009.pdf) (2003), theorem 3; ["Overnight indexed swaps and floored compounded instrument in HJM one-factor model"](https://econwpa.ub.uni-muenchen.de/econ-wp/fin/papers/0402/0402008.pdf) (2004), theorem 4, for caps on overnight rates; and ["Eurodollar futures and options: convexity adjustment in HJM one-factor model"](https://econwpa.ub.uni-muenchen.de/econ-wp/fin/papers/0503/0503005.pdf) (2005), theorem 1. For futures on averages of overnight rates, compared with ["SOFR futures"](https://arxiv.org/pdf/2401.15728v2), appendix E |
| Bermudan swaptions and callable bonds | [stopping.rs](../crates/oxi-ito/src/stopping.rs), [hull_white_early.rs](../crates/oxi-ito/src/hull_white_early.rs) | Integration from one exercise date to the one before, split where the best choice changes: A. Andricopoulos, M. Widdicks, P. Duck and D. Newton, ["Universal option valuation using quadrature methods"](https://ideas.repec.org/a/eee/jfinec/v67y2003i3p447-471.html), Journal of Financial Economics 67 (2003), of which only the abstract was read. Gauss-Legendre panels, and the measure in which the rate has no drift, follow from Henrard's formulas above |
| Calibration of Hull-White models | [hull_white_fit.rs](../crates/oxi-ito/src/hull_white_fit.rs) | The solver of the Heston calibration, with exact derivatives |
| Loans on CORRA, for caps and floors that hedge them | [cap_floor.rs](../crates/oxi-ito/src/cap_floor.rs) | Bank of Canada, [recommended terms](https://www.bankofcanada.ca/wp-content/uploads/2021/11/recommended-terms-for-CORRA-based-loans-nov-2021.pdf) (2021): `lookback=5` without observation shift and no payment delay. Floors apply to each daily rate, which is not available here |
| American options | [early_exercise.rs](../crates/oxi-ito/src/early_exercise.rs) | L. Andersen, M. Lake and D. Offengenden, ["High-performance American option pricing"](https://www.risk.net/journal-of-computational-finance/2464632/high-performance-american-option-pricing), Journal of Computational Finance 20 (2016), as implemented in QuantLib |
| Barrier and touch options | [walk.rs](../crates/oxi-ito/src/walk.rs), [barrier.rs](../crates/oxi-ito/src/barrier.rs) | Derived from the [reflection principle](https://en.wikipedia.org/wiki/Reflection_principle_(Wiener_process)), and checked against QuantLib and an independent series |
| Barriers watched daily | [barrier.rs](../crates/oxi-ito/src/barrier.rs) | M. Broadie, P. Glasserman and S. Kou, ["A continuity correction for discrete barrier options"](https://ideas.repec.org/a/bla/mathfi/v7y1997i4p325-349.html), Mathematical Finance 7 (1997) |
| Local volatility | [grid.rs](../crates/oxi-ito/src/grid.rs) | B. Dupire, "Pricing with a smile", Risk 7 (1994), in terms of total implied variance as in J. Gatheral, "The Volatility Surface" (2006) and Theorem 5.1 of [this paper](https://arxiv.org/abs/2608.05198) |
| Cash dividends with quoted volatilities | [rest.rs](../crates/oxi-ito/src/rest.rs) | H. Buehler, ["Volatility and Dividends II: Consistent Cash Dividends"](https://www.quantitative-research.de/dl/Volatility%20and%20Dividends%20II%20-%20Consistent%20Cash%20Dividends.pdf): the price is the value of future dividends plus a part without jumps |
| Repair of quotes | [repair.rs](../crates/oxi-ito/src/repair.rs) | C. Hildreth, ["A quadratic programming procedure"](https://ideas.repec.org/a/wly/navlog/v4y1957i1p79-85.html), Naval Research Logistics Quarterly 4 (1957), with the conditions of P. Carr and D. Madan that `volatility_arbitrage` checks |
| Heston model | [heston.rs](../crates/oxi-ito/src/heston.rs) | S. L. Heston, ["A closed-form solution for options with stochastic volatility with applications to bond and currency options"](https://ideas.repec.org/a/oup/rfinst/v6y1993i2p327-43.html), Review of Financial Studies 6 (1993), in the stable form of H. Albrecher, P. Mayer, W. Schoutens and J. Tistaert, ["The little Heston trap"](https://www.ma.imperial.ac.uk/~ajacquie/IC_Num_Methods/IC_Num_Methods_Docs/Literature/HestonTrap.pdf), Wilmott (2007) |
| Jumps in the Heston model | [heston.rs](../crates/oxi-ito/src/heston.rs) | D. S. Bates, ["Jumps and stochastic volatility: exchange rate processes implicit in Deutsche mark options"](https://ideas.repec.org/a/oup/rfinst/v9y1996i1p69-107.html), Review of Financial Studies 9 (1996) |
| Integral for the Heston model | [heston.rs](../crates/oxi-ito/src/heston.rs) | S. Boyarchenko and S. Levendorskii, ["Sinh-acceleration: efficient evaluation of probability distributions, option pricing, and Monte Carlo simulations"](https://arxiv.org/pdf/1808.05295), International Journal of Theoretical and Applied Finance 22 (2019). The choice of the path and the sum over the number of jumps are original to oxi-ito |
| Finite differences for the Heston model | [plane.rs](../crates/oxi-ito/src/plane.rs) | K. J. in 't Hout and S. Foulon, ["ADI finite difference schemes for option pricing in the Heston model with correlation"](https://arxiv.org/abs/0811.3427), International Journal of Numerical Analysis and Modeling 7 (2010), after K. J. in 't Hout and B. D. Welfert, ["Unconditional stability of second-order ADI schemes applied to multi-dimensional diffusion equations with mixed derivative terms"](https://doi.org/10.1016/j.apnum.2008.03.016), Applied Numerical Mathematics 59 (2009). Early exercise: S. Ikonen and J. Toivanen, ["Operator splitting methods for American option pricing"](https://doi.org/10.1016/j.aml.2004.06.010), Applied Mathematics Letters 17 (2004) |
| Heston models scaled to a surface | [plane.rs](../crates/oxi-ito/src/plane.rs), [swing.rs](../crates/oxi-ito/src/swing.rs) | I. Gyöngy, ["Mimicking the one-dimensional marginal distributions of processes having an Itô differential"](https://doi.org/10.1007/BF00699039), Probability Theory and Related Fields 71 (1986); M. Wyns and K. J. in 't Hout, ["An adjoint method for the exact calibration of stochastic local volatility models"](https://arxiv.org/abs/1609.00232), Journal of Computational Science 24 (2018). The transpose of whole steps, and simulated steps that follow the leverage, are original to oxi-ito |
| Simulation of the Heston model | [swing.rs](../crates/oxi-ito/src/swing.rs) | L. Andersen, ["Simple and efficient simulation of the Heston stochastic volatility model"](https://ideas.repec.org/a/rsk/journ0/2160370.html), Journal of Computational Finance (2008) |
| Fitting of models | [least_squares.rs](../crates/oxi-ito/src/least_squares.rs), [calibration.rs](../crates/oxi-ito/src/calibration.rs) | K. Levenberg, ["A method for the solution of certain non-linear problems in least squares"](https://doi.org/10.1090/qam/10666), Quarterly of Applied Mathematics 2 (1944); D. W. Marquardt, ["An algorithm for least-squares estimation of nonlinear parameters"](https://doi.org/10.1137/0111030), Journal of the Society for Industrial and Applied Mathematics 11 (1963); H. B. Nielsen, "Damping parameter in Marquardt's method", Technical University of Denmark, IMM-REP-1999-05 (1999); J. J. Moré, ["The Levenberg-Marquardt algorithm: implementation and theory"](https://doi.org/10.1007/BFb0067700), Lecture Notes in Mathematics 630 (1978). Limits and starting points are original to oxi-ito |
| Exponentials and logarithms | [elementary.rs](../crates/oxi-ito-math/src/elementary.rs) | P. T. P. Tang, "Table-driven implementation of the exponential function", ACM Transactions on Mathematical Software 15 (1989), and the same for the logarithm, 16 (1990) |
| Random numbers | [random.rs](../crates/oxi-ito-math/src/random.rs) | J. K. Salmon and others, "Parallel random numbers: as easy as 1, 2, 3" (2011); test vectors from [the authors' library](https://github.com/DEShawResearch/random123) |
| Sobol points | [sobol.rs](../crates/oxi-ito-math/src/sobol.rs) | S. Joe and F. Y. Kuo, [direction numbers](https://web.maths.unsw.edu.au/~fkuo/sobol/) (2008); J. Matousek, "On the L2-discrepancy for anchored boxes" (1998), for scrambling |
| Inverse normal distribution | [normal.rs](../crates/oxi-ito-math/src/normal.rs) | M. J. Wichura, "Algorithm AS 241", Applied Statistics 37 (1988) |
| Simulation | [simulation.rs](../crates/oxi-ito/src/simulation.rs) | A. B. Owen, "Monte Carlo variance of scrambled net quadrature" (1997); T. F. Chan and others, "Algorithms for computing the sample variance" (1983) |
| Control for averages | [claim.rs](../crates/oxi-ito/src/claim.rs) | A. G. Z. Kemna and A. C. F. Vorst, "A pricing method for options based on average asset values", Journal of Banking and Finance 14 (1990), with W. Margrabe, "The value of an option to exchange one asset for another", Journal of Finance 33 (1978), for average strikes |
| Simulated Greeks | [simulation.rs](../crates/oxi-ito/src/simulation.rs) | P. Glasserman, "Monte Carlo Methods in Financial Engineering" (2003), chapter 7. The size of the moves is original to oxi-ito |
| Simulated early exercise | [exercise.rs](../crates/oxi-ito/src/exercise.rs) | F. A. Longstaff and E. S. Schwartz, ["Valuing American options by simulation: a simple least-squares approach"](https://ideas.repec.org/a/oup/rfinst/v14y2001i1p113-47.html), Review of Financial Studies 14 (2001). The functions in the regression and the control are original to oxi-ito |
| Upper bound for early exercise | [simulation.rs](../crates/oxi-ito/src/simulation.rs) | L. Andersen and M. Broadie, ["Primal-dual simulation algorithm for pricing multidimensional American options"](https://business.columbia.edu/sites/default/files-efs/pubfiles/1234/1234.pdf), Management Science 50 (2004). Its table 2 is a test |
| Greeks with early exercise | [simulation.rs](../crates/oxi-ito/src/simulation.rs) | V. Piterbarg, ["Computing deltas of callable Libor exotics in forward Libor models"](https://ideas.repec.org/a/rsk/journ0/2160553.html), Journal of Computational Finance: deltas follow from the best time of exercise and the deltas of what is paid then |
| Brownian bridge | [bridge.rs](../crates/oxi-ito/src/bridge.rs) | R. E. Caflisch, W. Morokoff and A. Owen, "Valuation of mortgage-backed securities using Brownian bridges" (1997) |
| Steps with local volatility | [route.rs](../crates/oxi-ito/src/route.rs) | P. E. Kloeden and E. Platen, "Numerical Solution of Stochastic Differential Equations" (1992), section 15.1 |
| Early exercise on a grid | [grid.rs](../crates/oxi-ito/src/grid.rs) | C. Reisinger and J. H. Witte, ["On the use of policy iteration as an easy way of pricing American options"](https://arxiv.org/abs/1012.4976), SIAM Journal on Financial Mathematics 3 (2012) |
| Options on arithmetic averages | [average.rs](../crates/oxi-ito/src/average.rs) | J. Choi, ["Sum of all Black-Scholes-Merton models"](https://arxiv.org/abs/1805.03172), Journal of Futures Markets 38 (2018); S. Turnbull and L. Wakeman, ["A quick algorithm for pricing European average options"](https://ideas.repec.org/a/cup/jfinqa/v26y1991i03p377-389_00.html), Journal of Financial and Quantitative Analysis 26 (1991) |
| Lookback options | [lookback.rs](../crates/oxi-ito/src/lookback.rs) | Derived from the distribution of the highest price, as in B. Goldman, H. Sosin and M. Gatto, ["Path dependent options: buy at the low, sell at the high"](https://scilit.com/publications/792f35abbce59788c510654a18c8347b), Journal of Finance 34 (1979). Checked against QuantLib, published values and touch options |
| Lookback prices watched daily | [lookback.rs](../crates/oxi-ito/src/lookback.rs) | M. Broadie, P. Glasserman and S. Kou, ["Connecting discrete and continuous path-dependent options"](https://ideas.repec.org/a/spr/finsto/v3y1999i1p55-82.html), Finance and Stochastics 3 (1999) |
| Variance swaps | [variance_swap.rs](../crates/oxi-ito/src/variance_swap.rs) | K. Demeterfi, E. Derman, M. Kamal and J. Zou, ["A guide to volatility and variance swaps"](https://www.econbiz.de/Record/a-guide-to-volatility-and-variance-swaps/10007338975), Journal of Derivatives 6 (1999). The payoff and vega notional are as in [this overview](https://en.wikipedia.org/wiki/Variance_swap) |
| Dividends in variance swaps | [variance_swap.rs](../crates/oxi-ito/src/variance_swap.rs) | S. White, ["Equity Variance Swaps with Dividends"](https://quant.opengamma.io/Equity-Variance-Swaps-with-Dividends-OpenGamma.pdf), OpenGamma. That the close before the ex-date is lowered by the dividend, if the parties agree so: [GlobalCapital](https://www.globalcapital.com/article/k65fp0vccs2x/streamlining-variance-swaps-trading-standardizing-documentation-in-the-interdealer-market) |
| Caps and jumps in variance swaps | [variance_swap.rs](../crates/oxi-ito/src/variance_swap.rs) | Original to oxi-ito: Black's formula on the variance, and the squared less the hedged part of a jump. Checked against integrals and a model with known jumps |
| Averages and extremes on a grid | [course.rs](../crates/oxi-ito/src/course.rs) | Original to oxi-ito. Checked against closed forms, integrals and a simulation |
| Best or worst of two prices | [joint.rs](../crates/oxi-ito/src/joint.rs) | R. Stulz, ["Options on the minimum or the maximum of two risky assets"](https://econpapers.repec.org/RePEc:eee:jfinec:v:10:y:1982:i:2:p:161-185), Journal of Financial Economics 10 (1982) |
| Spreads | [joint.rs](../crates/oxi-ito/src/joint.rs) | P. Bjerksund and G. Stensland, ["Closed form spread option valuation"](https://ideas.repec.org/a/taf/quantf/v14y2014i10p1785-1794.html), Quantitative Finance 14 (2014); E. Kirk, "Correlation in the energy markets", in "Managing Energy Price Risk" (1995), as implemented in QuantLib |
| Weighted baskets | [joint.rs](../crates/oxi-ito/src/joint.rs) | J. Choi, as for averages. The choice of the first factor and of the number of points is original to oxi-ito |
| Two normal variables | [bivariate.rs](../crates/oxi-ito-math/src/bivariate.rs) | D. Owen, "Tables for computing bivariate normal probabilities", Annals of Mathematical Statistics 27 (1956), as described [here](https://en.wikipedia.org/wiki/Owen%27s_T_function) |
| Payment in another currency | [quanto.rs](../crates/oxi-ito/src/quanto.rs) | The growth of the price falls by the correlation times both volatilities, as described [here](https://en.wikipedia.org/wiki/Quanto). Checked against QuantLib and two values published by E. Haug |

### Please check by hand

- [ ] Simulated Greeks move prices by 5% of the standard deviation at expiry for payoffs that
  jump, and by 10% or 20% for gammas. That is a choice of oxi-ito, in
  [simulation.rs](../crates/oxi-ito/src/simulation.rs), and was only tested against finite
  differences. The papers of Kemna and Vorst and of Margrabe, and Glasserman's book, were not
  read; the formulas were derived again.
- [ ] The factor for jumps in the Heston model, in
  [heston.rs](../crates/oxi-ito/src/heston.rs), was derived again. Of the paper by Bates, only a
  summary was read, because no copy that allows automated access was found. The factor was
  tested against QuantLib and against a sum over the number of jumps. The formulas without jumps
  were compared with equations 10, 17 and 18 of Heston, 2 of Albrecher and others, and 3.11 to
  3.16 of Boyarchenko and Levendorskii, whose tables 4 to 8 are a test. Heston's own form is
  wrong for some long expiries, as Albrecher and others explain.
- [ ] Andersen's paper on simulating the Heston model was read in its version of December 2006,
  "Efficient simulation of the Heston stochastic volatility model". [swing.rs](../crates/oxi-ito/src/swing.rs)
  follows propositions 5 to 7 and 9 with a border of 1.5, and a test reproduces 15 errors of long
  steps from tables 2 to 4. Two formulas seem misprinted there: (42) leaves out the
  probability that the variance is zero, and the summary below it leaves out the variance and the
  factor for correlation, which (35) has. Check whether the version in the Journal of Computational
  Finance corrects them.
- [ ] The paper of in 't Hout and Foulon was read. Steps follow its equation (2.19) with the
  parameter of 1/3 and the damping at the start that it recommends. That of Ikonen and Toivanen
  covers constant volatility. Its splitting, (8) and (10), is joined to these steps as in method
  (4.4) of L. Boen and K. J. in 't Hout, ["Operator splitting schemes for American options under
  the two-asset Merton jump-diffusion model"](https://arxiv.org/abs/1912.06809) (2019), which was
  read too. The paper of in 't Hout and Welfert was not. Four things are original to oxi-ito: square
  roots of variances that are evenly spaced only near zero, more steps while the variance stays
  near zero, two fully implicit steps after each kink where these papers take
  four half steps, and joining two grids.
- [ ] For Heston models scaled to a surface, sections 5 to 8 of the paper by Wyns and in 't Hout
  were read. The leverage follows its equations (7.1) and (7.2). There, density and values take
  separate steps through time, and European options match up to the error of these. Here the density
  takes the transpose of the steps of values. The paper mentions that this matches exactly but
  can make the expected variance erratic, because such steps end with an explicit part. So the
  expected variance is taken before that part, from the chances that the moves of a step start
  from. The paper of Gyöngy was read except for its proofs. By its theorem 4.6, a process whose
  squared volatility is the expected one at each price and time has the same distribution on each
  date, so the leverage has to make that expectation the squared local volatility. The theorem
  assumes volatilities that are bounded and stay above zero. Heston's variance does neither, and
  the theorem does not say that a leverage exists. That European options come back is thus checked
  by tests, such as `european_options_keep_the_value_of_the_surface`. The simulated step, with noise on a scale on which the leverage
  is one, was derived for oxi-ito and is checked by tests only.
- [ ] With cash dividends, a Heston model describes the price without the known value of those
  up to an option's expiry. That is how quotes by strike are read too. If your desk lets the
  price itself follow the model, its parameters differ.
- [ ] Under a Heston model, vega is for one shift in the square roots of both variances, and
  delta keeps the variance as it is. Both are choices of oxi-ito. Compare them with what your
  desk does.
- [ ] The papers on fitting by Levenberg and Nielsen were read. A test checks that steps solve
  Levenberg's equations (10), and damping changes by Nielsen's rule (2.5) with his values 2, 3
  and 3. Marquardt's paper was not read: his damping was only checked against its descriptions by
  Nielsen, equation (1.9), and by R. H. Barham and W. Drane, "An algorithm for least squares
  estimation of nonlinear parameters when some of the parameters are linear", Technometrics 14
  (1972), equation (7). Moré's paper, for scales that never shrink, was not read either.
- [ ] Whether the starting points in [calibration.rs](../crates/oxi-ito/src/calibration.rs) find
  the best fit for your underlyings, and whether quotes should count equally or by vega, is worth
  comparing with your desk.
- [ ] The functions in the regression for early exercise and the use of prices on the day of
  exercise as a control are choices of oxi-ito, in
  [exercise.rs](../crates/oxi-ito/src/exercise.rs). They were tested against finite differences,
  QuantLib and published values for up to five underlyings. Of Andersen and Broadie's paper,
  only the pages on bounds and results for shares were read, and of the others only summaries.
- [ ] A correlation of two underlyings with local volatility holds for each step. Prices at
  expiry are then slightly less correlated than that. Compare it with what your desk does.
- [ ] Options on several underlyings read one volatility for each: at the forward for baskets
  and spreads, and at the strike for the best and worst of two. That is a choice of oxi-ito,
  in [basket.rs](../crates/oxi-ito/src/basket.rs), and has no source. Compare it with what
  your desk does. The papers of Stulz, Kirk, Bjerksund and Stensland, and Owen were not read
  in full, and no page was found that confirms the title of Kirk's chapter.
- [ ] For options paid in another currency, the volatility of the exchange rate is taken at
  its forward, and a correlation holds for the whole time up to expiry. Smiles of the exchange
  rate change real prices further. Check with a dealer's quote that the sign of the
  correlation is what you expect.
- [ ] The strike whose volatility is used for Asian and lookback options is a choice of
  oxi-ito, in [asian.rs](../crates/oxi-ito/src/asian.rs) and
  [lookback.rs](../crates/oxi-ito/src/lookback.rs). Of the papers on averages, lookbacks and
  variance, only abstracts were read; the methods were derived again and tested against
  independent calculations. For daily prices, moving the highest price by 0.5826 of a day's
  standard deviation was tested against a grid and a simulation.
- [ ] Whether dividends are taken out of returns depends on the contract. By default they are,
  which search results describe as usual for single shares, with caps at 2.5 times the strike,
  while index swaps usually leave dividends in. No term sheet was read, and the documents
  linked above were seen only as extracts.
- [ ] Variance swaps follow the usual terms: 252 days, no mean subtracted, and division by
  the number of returns. Compare them with a term sheet of yours, also for what happens on
  days when a market is closed unexpectedly, which oxi-ito leaves to your list of dates.
- [ ] Three choices of oxi-ito have no source: the way smiles level off beyond their last
  quotes, in [spline.rs](../crates/oxi-ito-math/src/spline.rs); how far repaired quotes stay
  from arbitrage; and measuring repairs by the sum of squared changes in volatility, in
  [repair.rs](../crates/oxi-ito/src/repair.rs). Compare them with what your market data
  provider or desk does. Hildreth's and Buehler's papers were not read in full.
- [ ] Dupire's article and Gatheral's book were not read; the formula was checked against a
  model whose local volatility is known. Correcting the local volatility so that European
  options return their quotes, and the speed of that correction, are choices of oxi-ito.
  If you have them, compare them with `calibrate` in
  [grid.rs](../crates/oxi-ito/src/grid.rs).
- [ ] For caps on overnight rates, that quotes ignore the fall of volatility during each period, and
  that the first period has an option, rest on one paper about SOFR. Nothing was found for €STR,
  SONIA, SARON, TONA and CORRA, nor payment delays of their caps rather than swaps. One real quote
  with its price settles this for a currency:
  [how to check](#check-a-quote-for-a-cap-on-overnight-rates).
- [ ] The par yield discounts each fixed payment by its own day count, as QuantLib does. ISDA's own
  definition was seen only in the summaries linked above. A formula that counts every payment as a full
  period, as some articles give it, differs by the day counts alone.
- [ ] ISDA's page on the change of November 2018 in euros was seen only as a search result. Valuing the
  par yield with Black's formula is usual but not free of arbitrage against options settled by delivery:
  see R. Pietersz, F. Sengers and M. Michielon,
  [2020](https://ideas.repec.org/a/wsi/ijtafx/v23y2020i04ns0219024920500284.html), of which only the
  abstract was seen.
- [ ] That dealers quote premiums of swaptions as paid when the swap starts was found in no source that
  could be read. It only matters for `forward_premium`, in
  [swaption.rs](../crates/oxi-ito/src/swaption.rs). Compare it with a confirmation of yours.
- [ ] For SABR on a grid, the paper of Lawson and Swayne (1976) was not read. Its scheme is taken from
  Le Floc'h and Kennedy, whose published values the grid returns. The strike of their table 1 is not
  given: its prices and volatilities only agree for puts at 0.8. Formula (E.5a) of Hagan and Kumar has a term, a quarter of rho nu alpha, that
  contradicts their (1.6a); it is not used.
- [ ] For the Hull-White model, the first papers were not read: Hull and White (1990), Jamshidian (1989),
  and Kirikos and Novak (1997) for futures. The formulas are those of Henrard, linked above, and
  agree with QuantLib and with integrals over time.
- [ ] For Bermudan swaptions and callable bonds, the paper of Andricopoulos and others (2003) and its
  corrigendum (Journal of Financial Economics 73, 2004, page 603) were not read, because they are not
  free. The method in [stopping.rs](../crates/oxi-ito/src/stopping.rs) was written without them. It agrees
  with QuantLib's finite differences, integration and trees, and with a simulation of the short rate.
- [ ] That a Bermudan swaption exercised within a period enters the swap from the next common start of both
  legs, and that a call price is clean, are usual but not universal. Compare them with your contract. So are
  calendar days for the notice, in [callable_bond.rs](../crates/oxi-ito/src/callable_bond.rs).
- [ ] Formulas for simple averages and for overnight rates with a lookback are an approximation of
  oxi-ito: time passes evenly in the model, which changes values by about one part in 10,000. The
  adjustment for a payment delay is left out, as for swaps. Both are described in
  [hull_white.rs](../crates/oxi-ito/src/hull_white.rs).
- [ ] The usual limits for a reversion, -0.1 to 1, are a choice of oxi-ito, in
  [hull_white_fit.rs](../crates/oxi-ito/src/hull_white_fit.rs).
- [ ] Interpolating alpha, nu and rho in straight lines between expiries and lengths of swaps follows
  QuantLib. That keeps every smile free of arbitrage by strike on the grid, but
  arbitrage between expiries is not checked. Compare volatilities between your quotes with those of your provider.
- [ ] Volatilities of single periods are level between the ends of two caps, and an unusual quote is
  one whose periods have 1.5 times the volatility of those before and after, or less than both
  divided by 1.5. That threshold is a choice of oxi-ito, in
  [cap_quotes.rs](../crates/oxi-ito/src/cap_quotes.rs). It finds both quotes that the paper on
  stripping doubts, where the paper uses a statistical test.
- [ ] The full papers were not read. The American method follows QuantLib's code. For
  daily watching, only the shift of the barrier (0.5826 of a day's standard deviation) was
  confirmed, from search results; counting weekdays and using the true level on the last
  day are choices of oxi-ito. Both methods are tested against independent calculations.
  If you have the papers, compare them with
  [american.rs](../crates/oxi-ito/src/american.rs) and
  [barrier.rs](../crates/oxi-ito/src/barrier.rs).

#### Check a quote for a cap on overnight rates

**What is not known.** For €STR, SONIA, SARON, TONA and CORRA, no public source says

- whether a quoted volatility holds until the end of each period, as documented for SOFR, or falls as
  the rates become known;
- whether the first period has an option;
- how many business days after each period a cap pays.

**What you need.** One real cap, with all of these from the same source at the same time:

- its quoted volatility, and whether it is normal or lognormal;
- its price paid at the start, for a known notional;
- currency, strike, trade date, start date, length, and length of the periods;
- whether the first period is included, and the payment delay, if the source says so;
- quotes of overnight swaps on that day, or at least the rate at the money and the curve used for
  discounting.

Caps of 1 to 3 years show the difference best. Examples in articles or from chatbots do not help, as
their prices are often made up. An indicative quote from a dealer, the confirmation of a trade, or the
pricing screen for caps in Bloomberg or LSEG would do.

**How to tell.** Calculate the volatility from the price in both ways, and see which one is the quote:

```python
market = oi.Market(trade_date).with_ois_curve("SONIA", {"1Y": ..., "3Y": ...})
cap = oi.CapFloor.from_tenor("3Y", index="SONIA", trade_date=trade_date, cap=strike)
print(cap.implied_volatility(market, price))                        # holds until the end
print(cap.implied_volatility(market, price, whole_periods=False))   # falls during each period
```

The answers are far apart. For a cap over 3 years on SONIA at the money, with rates of 3.85% and a
volatility of 85 basis points, prices in basis points of the notional are:

| Volatility | First period left out | First period included |
| --- | --- | --- |
| Falls during each period | 104.8 | 107.2 |
| Holds until the end of each period | 111.1 | 115.4 |

If neither fits, try `first_period=False` and other values of `payment_lag`. The delay changes the price
by about 0.01% for each day, so read it from the source instead.

**What to change.** Nothing in the code for your own use: pass `falling_quotes=True`, `first_period` or
`payment_lag` to `Market.with_cap_quotes`. Please add what you found, with its source and date, to the
table above, so that the defaults can follow.

## QuantLib

Ported from [release 1.44.1](https://github.com/lballabio/QuantLib/tree/v1.44.1). Each
source file names its originals and their authors.

| oxi-ito | QuantLib |
|---|---|
| [holidays.rs](../crates/oxi-ito-time/src/holidays.rs) | [target.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/calendars/target.cpp), [unitedstates.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/calendars/unitedstates.cpp), [canada.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/calendars/canada.cpp), [unitedkingdom.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/calendars/unitedkingdom.cpp), [germany.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/calendars/germany.cpp), [france.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/calendars/france.cpp), [japan.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/calendars/japan.cpp), [switzerland.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/calendars/switzerland.cpp) |
| [calendar.rs](../crates/oxi-ito-time/src/calendar.rs) | [calendar.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/calendar.cpp), [jointcalendar.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/calendars/jointcalendar.cpp) |
| [daycount.rs](../crates/oxi-ito-time/src/daycount.rs) | [actual360.hpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/daycounters/actual360.hpp), [actual365fixed.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/daycounters/actual365fixed.cpp), [actualactual.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/daycounters/actualactual.cpp), [thirty360.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/daycounters/thirty360.cpp) |
| [schedule.rs](../crates/oxi-ito-time/src/schedule.rs) | [schedule.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/time/schedule.cpp), [fixedratecoupon.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/cashflows/fixedratecoupon.cpp) |
| [index.rs](../crates/oxi-ito/src/index.rs) | [iborindex.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/indexes/iborindex.cpp), [estr.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/indexes/ibor/estr.cpp), [sofr.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/indexes/ibor/sofr.cpp), [sonia.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/indexes/ibor/sonia.cpp), [tonar.hpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/indexes/ibor/tonar.hpp), [saron.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/indexes/ibor/saron.cpp), [corra.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/indexes/ibor/corra.cpp), [euribor.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/indexes/ibor/euribor.cpp) |
| [swap.rs](../crates/oxi-ito/src/swap.rs) | [makeois.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/makeois.cpp), [overnightindexedswap.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/overnightindexedswap.cpp) |
| [plan.rs](../crates/oxi-ito/src/plan.rs) | [overnightindexedcoupon.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/cashflows/overnightindexedcoupon.cpp), [overnightindexedcouponpricer.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/cashflows/overnightindexedcouponpricer.cpp), [cashflows.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/cashflows/cashflows.cpp) |
| [bootstrap.rs](../crates/oxi-ito/src/bootstrap.rs) | [oisratehelper.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/termstructures/yield/oisratehelper.cpp), [ratehelpers.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/termstructures/yield/ratehelpers.cpp), [overnightindexfutureratehelper.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/termstructures/yield/overnightindexfutureratehelper.cpp) |
| [term_swap.rs](../crates/oxi-ito/src/term_swap.rs) | [makevanillaswap.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/makevanillaswap.cpp), [fixedvsfloatingswap.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/fixedvsfloatingswap.cpp), [vanillaswap.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/vanillaswap.cpp), [iborcoupon.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/cashflows/iborcoupon.cpp) |
| [bond.rs](../crates/oxi-ito/src/bond.rs) | [bond.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/bond.cpp), [fixedratebond.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/bonds/fixedratebond.cpp), [zerocouponbond.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/bonds/zerocouponbond.cpp), [floatingratebond.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/bonds/floatingratebond.cpp), [bondfunctions.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/pricingengines/bond/bondfunctions.cpp), [discountingbondengine.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/pricingengines/bond/discountingbondengine.cpp), [cashflows.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/cashflows/cashflows.cpp), [fixedratecoupon.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/cashflows/fixedratecoupon.cpp), [floatingratecoupon.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/cashflows/floatingratecoupon.cpp), [interestrate.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/interestrate.cpp), [zerospreadedtermstructure.hpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/termstructures/yield/zerospreadedtermstructure.hpp) |
| [money_market.rs](../crates/oxi-ito/src/money_market.rs) | [forwardrateagreement.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/forwardrateagreement.cpp), [overnightindexfuture.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/overnightindexfuture.cpp) |
| [interpolation.rs](../crates/oxi-ito-math/src/interpolation.rs) | [cubicinterpolation.hpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/math/interpolations/cubicinterpolation.hpp) |
| [early_exercise.rs](../crates/oxi-ito/src/early_exercise.rs) | [qdfpamericanengine.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/pricingengines/vanilla/qdfpamericanengine.cpp), [qdplusamericanengine.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/pricingengines/vanilla/qdplusamericanengine.cpp) |
| [cap_floor.rs](../crates/oxi-ito/src/cap_floor.rs) | [capfloor.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/capfloor.cpp), [makecapfloor.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/makecapfloor.cpp), [blackcapfloorengine.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/pricingengines/capfloor/blackcapfloorengine.cpp), [bacheliercapfloorengine.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/pricingengines/capfloor/bacheliercapfloorengine.cpp), [blackovernightindexedcouponpricer.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/cashflows/blackovernightindexedcouponpricer.cpp) |
| [cap_quotes.rs](../crates/oxi-ito/src/cap_quotes.rs) | [optionletstripper.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/termstructures/volatility/optionlet/optionletstripper.cpp), [optionletstripper1.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/termstructures/volatility/optionlet/optionletstripper1.cpp) |
| [swaption.rs](../crates/oxi-ito/src/swaption.rs) | [swaption.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/swaption.cpp), [makeswaption.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/instruments/makeswaption.cpp), [blackswaptionengine.hpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/pricingengines/swaption/blackswaptionengine.hpp) |
| [swaption_volatility.rs](../crates/oxi-ito/src/swaption_volatility.rs) | [swaptionvolmatrix.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/termstructures/volatility/swaption/swaptionvolmatrix.cpp), [swaptionvolstructure.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/termstructures/volatility/swaption/swaptionvolstructure.cpp), [interpolatedswaptionvolatilitycube.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/termstructures/volatility/swaption/interpolatedswaptionvolatilitycube.cpp) |
| [sabr.rs](../crates/oxi-ito/src/sabr.rs) | [sabr.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/termstructures/volatility/sabr.cpp) |
| [hull_white.rs](../crates/oxi-ito/src/hull_white.rs) | [hullwhite.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/models/shortrate/onefactormodels/hullwhite.cpp), [gaussian1djamshidianswaptionengine.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/pricingengines/swaption/gaussian1djamshidianswaptionengine.cpp) |
| [caplet_volatility.rs](../crates/oxi-ito/src/caplet_volatility.rs) | [strippedoptionletadapter.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/termstructures/volatility/optionlet/strippedoptionletadapter.cpp), [blackovernightindexedcouponpricer.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/cashflows/blackovernightindexedcouponpricer.cpp) |
| [engine.rs](../crates/oxi-ito/src/engine.rs) | [discountingswapengine.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/ql/pricingengines/swap/discountingswapengine.cpp) |
| [quantlib.rs](../crates/oxi-ito/tests/quantlib.rs) | [overnightindexedswap.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/overnightindexedswap.cpp) |
| [cap_quotes.rs](../crates/oxi-ito/tests/cap_quotes.rs) | [optionletstripper.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/optionletstripper.cpp) |
| [swaptions.rs](../crates/oxi-ito/tests/swaptions.rs) | [swaption.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/swaption.cpp) |
| [sabr.rs](../crates/oxi-ito/tests/sabr.rs) | [interpolations.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/interpolations.cpp), [noarbsabr.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/noarbsabr.cpp) |
| [hull_white.rs](../crates/oxi-ito/tests/hull_white.rs) | [gsr.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/gsr.cpp) |
| [hull_white_fit.rs](../crates/oxi-ito/tests/hull_white_fit.rs) | [shortratemodels.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/shortratemodels.cpp) |
| [caps.rs](../crates/oxi-ito/tests/caps.rs) | [capfloor.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/capfloor.cpp) |
| [fx_delta.rs](../crates/oxi-ito/tests/fx_delta.rs) | [blackdeltacalculator.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/blackdeltacalculator.cpp) |
| [american.rs](../crates/oxi-ito/tests/american.rs) | [americanoption.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/americanoption.cpp) |
| [barriers.rs](../crates/oxi-ito/tests/barriers.rs) | [barrieroption.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/barrieroption.cpp), [doublebarrieroption.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/doublebarrieroption.cpp), [digitaloption.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/digitaloption.cpp) |
| [averages.rs](../crates/oxi-ito/tests/averages.rs) | [lookbackoptions.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/lookbackoptions.cpp) |
| [bonds.rs](../crates/oxi-ito/tests/bonds.rs) | [bonds.cpp](https://github.com/lballabio/QuantLib/blob/v1.44.1/test-suite/bonds.cpp) |

## Yearly maintenance

1. Run `python tools/update_official_calendars.py`. It downloads the machine-readable
   sources again in a few seconds.
2. Add the new year for exchanges to `TRANSCRIBED` in that file. The links are above.
3. Update the "Checked" column above from the dates that the tool prints.
4. Read `git diff fixtures`, then run `cargo test`. A failure names the calendar and
   its source.
5. Correct the rule in `holidays.rs`. If QuantLib now differs, update `corrected` in
   the tests and `DIVERGENCES.md`.
6. Run `python tools/check_doc_links.py --fix --online`. It moves the links to the
   right lines and tries every web address.

Sites that refuse programs are reported as "open by hand", not as errors. Add them to
[the list above](#please-check-by-hand).
