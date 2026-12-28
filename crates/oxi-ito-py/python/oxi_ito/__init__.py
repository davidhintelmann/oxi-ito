# SPDX-License-Identifier: BSD-3-Clause
"""Fast, thread-safe derivatives pricing.

Start with `Market`, which holds the evaluation date, curves and fixings. Swaps
(`OvernightSwap`, `TermSwap`), bonds (`Bond`, `FloatingRateBond`), `Deposit`, `Fra`
and `RateFuture` are priced against it, as are options (`EuropeanOption`). Rates and
volatilities are decimals: 0.03 is 3%.

oxi-ito is a port of QuantLib and is not affiliated with it.
"""

from ._exceptions import (
    ConvergenceError,
    InvalidInputError,
    MissingDataError,
    OutOfRangeError,
    OxiItoError,
    UnsupportedError,
)
from ._native import (
    Arbitrage,
    Bond,
    BondRisk,
    BondValue,
    Calendar,
    Deposit,
    DepositValue,
    EuropeanOption,
    FloatingRateBond,
    Fra,
    FraValue,
    FutureValue,
    FxPair,
    Index,
    Market,
    OptionValue,
    OvernightSwap,
    RateFuture,
    Schedule,
    SwapValue,
    TermSwap,
    TermSwapValue,
    __version__,
    black_price,
    black_volatility,
    price_many,
    scenarios,
    year_fraction,
)

__all__ = [
    "Arbitrage",
    "Bond",
    "BondRisk",
    "BondValue",
    "Calendar",
    "ConvergenceError",
    "Deposit",
    "DepositValue",
    "EuropeanOption",
    "FloatingRateBond",
    "Fra",
    "FraValue",
    "FutureValue",
    "FxPair",
    "Index",
    "InvalidInputError",
    "Market",
    "MissingDataError",
    "OptionValue",
    "OutOfRangeError",
    "OvernightSwap",
    "OxiItoError",
    "RateFuture",
    "Schedule",
    "SwapValue",
    "TermSwap",
    "TermSwapValue",
    "UnsupportedError",
    "__version__",
    "black_price",
    "black_volatility",
    "price_many",
    "scenarios",
    "year_fraction",
]
