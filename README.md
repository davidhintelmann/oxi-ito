# oxi-ito

A Rust port of [QuantLib](https://github.com/lballabio/QuantLib) built for
parallel, Python-driven pricing. It is independent of, and not endorsed by, the
QuantLib project.

Markets are immutable snapshots, so they can be shared between threads. Curve
code is differentiable, so quote sensitivities need no bumping.

**Status:** early. It prices overnight indexed swaps in EUR, USD, GBP, JPY,
CHF and CAD, EURIBOR swaps, caps, floors and swaptions, bonds, deposits, forward rate agreements and futures, on
several curves at once, and European, American, Bermudan, digital, barrier, Asian and
lookback options and variance swaps on shares and currencies, with cash dividends, local
volatility, payoffs of your own and simulation. Heston models value these too, with
jumps for European and digital options and variance swaps, and can be fitted or scaled to quotes.
SABR models do the same for the smiles of caps and swaptions, and Hull-White models move whole
curves, and value Bermudan swaptions and callable bonds. Options can depend on several underlyings, with
early exercise, and on whole paths of prices, or be paid in another currency at a fixed rate. See
[the plan](docs/PLAN.md) for what comes next and [known differences from QuantLib](docs/DIVERGENCES.md).
[Sources](docs/SOURCES.md) lists where calendars and conventions come from.

## Develop

```sh
cargo test --all-features                 # Rust tests and doc examples
cargo bench -p oxi-ito                    # benchmarks
cd crates/oxi-ito-py && maturin develop --release && pytest
```

`tools/` holds the scripts that regenerate fixtures, type stubs and dependency
licenses. CI fails if their outputs are out of date.

License: BSD-3-Clause. See [LICENSE](LICENSE), which includes QuantLib's notices.
