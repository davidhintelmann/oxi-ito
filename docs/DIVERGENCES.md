# Intentional differences from QuantLib

Each entry names the test that fixes the behaviour. Results are compared with
QuantLib v1.44.1. Where QuantLib is wrong about the real world, oxi-ito follows
the real world and is tested against an official source.

| Area | QuantLib | oxi-ito | Test |
|---|---|---|---|
| Evaluation date | Global, defaults to today | Always explicit in `Market` | By construction |
| Repricing | Observers mutate shared state | A new `Market` per change | `old_snapshot_is_unchanged` |
| French settlement calendar | Ascension is always 10 May and Whit Monday 21 May, though both move with Easter; other holidays apply to every year | The official public holidays, each from the year it became law | `french_holidays_are_the_official_ones` |
| Simple averaging | Cannot be combined with lookback, lockout or observation shift | Any combination | `every_combination_follows_its_definition` |
| EURIBOR tenors | Any number of weeks or months | The five that are published: 1W, 1M, 3M, 6M and 12M | `bad_input_gives_errors` |
| Joint calendars | Closed if any member is closed, or only if all are | Only the first rule | `joint_calendars_are_sets` |
| Schedules whose adjusted dates are out of order | Returned as they are | An error | `general_schedules_match` |
| Bootstrap root finder | Brent and Newton variants | Independent Brent method; roots agree within tolerance | `bootstrap_matches_quantlib` |
