# Intentional differences from QuantLib

Each entry names the test that fixes the behaviour. Results are compared with
QuantLib v1.44.1.

| Area | QuantLib | oxi-ito | Test |
|---|---|---|---|
| Evaluation date | Global, defaults to today | Always explicit in `Market` | By construction |
| Repricing | Observers mutate shared state | A new `Market` per change | `old_snapshot_is_unchanged` |
| French settlement calendar | Ascension is always 10 May and Whit Monday 21 May, though both move with Easter | The same, so that results agree; for real French settlement dates use another source | `calendars_match_every_day` |
| Joint calendars | Closed if any member is closed, or only if all are | Only the first rule | `joint_calendars_are_sets` |
| Schedules whose adjusted dates are out of order | Returned as they are | An error | `general_schedules_match` |
| Bootstrap root finder | Brent and Newton variants | Independent Brent method; roots agree within tolerance | `bootstrap_matches_quantlib` |
