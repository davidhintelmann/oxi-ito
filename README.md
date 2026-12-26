# oxi-ito

A Rust port of [QuantLib](https://github.com/lballabio/QuantLib) built for
parallel, Python-driven pricing. It is independent of, and not endorsed by, the
QuantLib project.

Markets are immutable snapshots, so they can be shared between threads. Curve
code is differentiable, so quote sensitivities need no bumping.

**Status:** early. Version 0.1 covers one instrument, the €STR overnight indexed
swap. See [the plan](docs/PLAN.md) for what comes next and
[known differences from QuantLib](docs/DIVERGENCES.md).

License: BSD-3-Clause. See [LICENSE](LICENSE), which includes QuantLib's notices.
