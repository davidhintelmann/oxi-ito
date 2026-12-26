# Intentional differences from QuantLib

Each entry names the test that fixes the behaviour. Results are compared with
QuantLib v1.44.1.

| Area | QuantLib | oxi-ito | Test |
|---|---|---|---|
| Evaluation date | Global, defaults to today | Always explicit in `Market` | By construction |
| Repricing | Observers mutate shared state | A new `Market` per change | `old_snapshot_is_unchanged` |
| Bootstrap root finder | Brent and Newton variants | Independent Brent method; roots agree within tolerance | `bootstrap_matches_quantlib` |
