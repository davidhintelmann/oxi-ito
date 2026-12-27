# SPDX-License-Identifier: BSD-3-Clause
"""Fast, thread-safe derivatives pricing.

Start with `Market`, which holds the evaluation date, curves and fixings. Swaps
(`OvernightSwap`, `TermSwap`), bonds (`Bond`, `FloatingRateBond`), `Deposit`, `Fra`
and `RateFuture` are priced against it. Rates are decimals: 0.03 is 3%.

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
    Bond,
    BondRisk,
    BondValue,
    Calendar,
    Deposit,
    DepositValue,
    FloatingRateBond,
    Fra,
    FraValue,
    FutureValue,
    Index,
    Market,
    OvernightSwap,
    RateFuture,
    Schedule,
    SwapValue,
    TermSwap,
    TermSwapValue,
    __version__,
    price_many,
    scenarios,
    year_fraction,
)

__all__ = [
    "Bond",
    "BondRisk",
    "BondValue",
    "Calendar",
    "ConvergenceError",
    "Deposit",
    "DepositValue",
    "FloatingRateBond",
    "Fra",
    "FraValue",
    "FutureValue",
    "Index",
    "InvalidInputError",
    "Market",
    "MissingDataError",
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
    "price_many",
    "scenarios",
    "year_fraction",
]
