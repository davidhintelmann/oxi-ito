# SPDX-License-Identifier: BSD-3-Clause
"""Regenerate the Python type stubs from the Rust source.

Usage: python tools/update_stubs.py [--check]

maturin writes the stubs. It cannot yet describe NumPy arrays or dictionary
contents, so those types are filled in here. Every replacement must match the
stated number of times, which catches changes in maturin's output.
"""

import pathlib
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
CRATE = ROOT / "crates/oxi-ito-py"
STUB = CRATE / "python/oxi_ito/_native.pyi"

NUMBERS = "SupportsGetItem[int, SupportsFloat | SupportsIndex]"
REPLACEMENTS = [
    ("from _typeshed import Incomplete, SupportsGetItem\n",
     "import numpy as np\nimport numpy.typing as npt\nfrom collections.abc import Callable, Mapping, Sequence\n", 1),
    ("SupportsIndex, final\n", "SupportsIndex, final, overload\n", 1),
    (") -> Incomplete:", ") -> npt.NDArray[np.float64]:", 5),
    ("quotes: Incomplete", "quotes: npt.ArrayLike", 1),
    ("dates: Any", "dates: npt.ArrayLike", 1),
    ("rates: dict", "rates: dict[date, float]", 1),
    ("prices: dict", "prices: dict[date, float]", 1),
    ("volatility_quotes: dict", "volatility_quotes: Mapping[str, npt.ArrayLike]", 3),
    ("def with_cap_quotes(self, /, index: str, quotes: dict,",
     "def with_cap_quotes(self, /, index: str, "
     "quotes: Mapping[str, float] | Mapping[str, float | Mapping[Any, float]],", 1),
    (f"SupportsFloat | SupportsIndex | {NUMBERS} | None", "float | Sequence[float] | None", 2),
    ("volatility: SupportsFloat | SupportsIndex | dict, *, smiles: dict | None",
     "volatility: float | Mapping[Any, Mapping[str, float | Mapping[Any, float]]] | "
     "Mapping[Any, Mapping[str, Sabr]], *, "
     "smiles: Mapping[Any, Mapping[str, Mapping[Any, float]]] | None", 1),
    ("quotes: dict", "quotes: dict[str, float]", 2),
    ("convexity: dict", "convexity: dict[str, float]", 2),
    ("def correlations(self, /) -> dict:",
     "def correlations(self, /) -> dict[tuple[str, str], float]:", 2),
    ("def correlation(self, /) -> dict:",
     "def correlation(self, /) -> dict[tuple[str, str], float]:", 1),
    ("def cross_gamma(self, /) -> dict:",
     "def cross_gamma(self, /) -> dict[tuple[str, str], float]:", 1),
    ("weights: Any | None = None, limits: dict | None = None",
     "weights: str | Callable[[date, float], float] | None = None, "
     "limits: Mapping[str, float | tuple[float, float]] | None = None", 1),
    ("start: Heston | None = None, strikes: dict | None = None",
     "start: Heston | None = None, strikes: Mapping[date, Sequence[float]] | None = None", 1),
    ("strikes: SupportsGetItem[int, SupportsFloat | SupportsIndex]",
     "strikes: Sequence[float] | npt.NDArray[np.float64]", 1),
    ("def fit_sabr(volatilities: Mapping,", "def fit_sabr(volatilities: Mapping[float, float],", 1),
    ("weights: Any | None = None, grid", "weights: str | Sequence[float] | None = None, grid", 3),
    ("reversion: SupportsFloat | SupportsIndex, volatility: SupportsFloat | SupportsIndex | dict)",
     "reversion: float, volatility: float | Mapping[date, float])", 1),
    ("def fit_hull_white(options: SupportsGetItem[int, Swaption | CapFloor], market: Market, *, "
     "reversion: SupportsFloat | SupportsIndex | tuple[SupportsFloat | SupportsIndex, "
     "SupportsFloat | SupportsIndex] | None = None, "
     "volatility: str | SupportsGetItem[int, date] | None = None, weights: Any | None = None)",
     "def fit_hull_white(options: Sequence[Swaption | CapFloor], market: Market, *, "
     "reversion: float | tuple[float, float] | None = None, "
     "volatility: str | Sequence[date] | None = None, "
     "weights: str | Sequence[float] | None = None)", 1),
    ("    def price(self, /, option: Swaption | CapFloor | BermudanSwaption | CallableBond, "
     "market: Market) -> Any:",
     "    @overload\n"
     "    def price(self, /, option: CallableBond, market: Market) -> CallableBondValue: ...\n"
     "    @overload\n"
     "    def price(self, /, option: Swaption | CapFloor | BermudanSwaption, "
     "market: Market) -> HullWhiteValue:", 1),
    ("calls: dict | None = None, puts: dict | None = None",
     "calls: Mapping[date, float] | None = None, puts: Mapping[date, float] | None = None", 1),
    ("def smiles(self, /) -> dict:", "def smiles(self, /) -> dict[str, SabrFit]:", 1),
    (") -> dict:", ") -> dict[str, float]:", 55),
    # A dictionary of numbers is no dictionary of `SupportsFloat`, but it is such a mapping.
    ("volatility_strikes: dict[str, SupportsFloat | SupportsIndex]",
     "volatility_strikes: Mapping[str, float]", 4),
    ("correlations: dict[tuple[str, str], SupportsFloat | SupportsIndex]",
     "correlations: Mapping[tuple[str, str], float]", 1),
    ("weights: dict", "weights: dict[str, float]", 1),
    (f"rates: {NUMBERS}", "rates: Sequence[float] | npt.NDArray[np.float64]", 1),
    ("instruments: SupportsGetItem[int, ", "instruments: Sequence[", 1),
    ("curve: Any | None", "curve: str | Mapping[str, npt.ArrayLike] | None", 1),
    ("spots: dict", "spots: Mapping[str, npt.ArrayLike]", 1),
    ("volatility_shifts: dict", "volatility_shifts: Mapping[str, npt.ArrayLike]", 3),
    ("curve_shifts: dict", "curve_shifts: Mapping[str, npt.ArrayLike]", 1),
    ("model: HullWhite | Any | None",
     "model: HullWhite | Callable[[Market], HullWhite | HullWhiteFit] | None", 2),
    ("curves: SupportsGetItem[int, str] | None", "curves: Sequence[str] | None", 1),
    ("rate_shifts: Incomplete", "rate_shifts: npt.ArrayLike", 1),
    ("correlations: dict | None", "correlations: Mapping[tuple[str, str], npt.ArrayLike] | None", 1),
    ("spots: Incomplete", "spots: npt.ArrayLike", 1),
    ("volatility_shifts: Incomplete", "volatility_shifts: npt.ArrayLike", 2),
    ("volatility: SupportsFloat | SupportsIndex | dict | Heston | Any",
     "volatility: float | dict[date, float] | dict[date, dict[float, float]] | "
     "Heston | Callable[[float, float], float]", 1),
    ("volatility: SupportsFloat | SupportsIndex | dict,",
     "volatility: float | dict[date, float] | dict[date, dict[float, float]] | "
     "dict[date, Sabr],", 1),
    ("def black_price(kind: Any, forward: Any, strike: Any, volatility: Any, years: Any, "
     "discount: Any | None",
     "def black_price(kind: npt.ArrayLike, forward: npt.ArrayLike, strike: npt.ArrayLike, "
     "volatility: npt.ArrayLike, years: npt.ArrayLike, discount: npt.ArrayLike | None", 1),
    ("def black_volatility(kind: Any, price: Any, forward: Any, strike: Any, years: Any, "
     "discount: Any | None",
     "def black_volatility(kind: npt.ArrayLike, price: npt.ArrayLike, forward: npt.ArrayLike, "
     "strike: npt.ArrayLike, years: npt.ArrayLike, discount: npt.ArrayLike | None", 1),
    ("def bachelier_price(kind: Any, forward: Any, strike: Any, volatility: Any, years: Any, "
     "discount: Any | None",
     "def bachelier_price(kind: npt.ArrayLike, forward: npt.ArrayLike, strike: npt.ArrayLike, "
     "volatility: npt.ArrayLike, years: npt.ArrayLike, discount: npt.ArrayLike | None", 1),
    ("def bachelier_volatility(kind: Any, price: Any, forward: Any, strike: Any, years: Any, "
     "discount: Any | None",
     "def bachelier_volatility(kind: npt.ArrayLike, price: npt.ArrayLike, forward: npt.ArrayLike, "
     "strike: npt.ArrayLike, years: npt.ArrayLike, discount: npt.ArrayLike | None", 1),
    (" | str = ...,", " | str = 1.0,", 2),
    ("smiles: dict", "smiles: dict[Any, dict[str, float]]", 1),
    (f"values: {NUMBERS}", "values: Sequence[float] | npt.NDArray[np.float64]", 3),
    (f" | {NUMBERS},", " | Sequence[float],", 1),
    ("dates: SupportsGetItem[int, date]", "dates: Sequence[date]", 6),
    ("watched: str | SupportsGetItem[int, date] = ...",
     "watched: str | Sequence[date] = \"continuously\"", 3),
    ("underlying: str | SupportsGetItem[int, str]", "underlying: str | Sequence[str]", 1),
    ("underlyings: SupportsGetItem[int, str]", "underlyings: Sequence[str]", 1),
    ("cash_dividends: dict | None", "cash_dividends: dict[date, float] | None", 1),
    ("payoff: Any", "payoff: Callable[[npt.NDArray[np.float64]], npt.ArrayLike]", 2),
    ("exercise: str | SupportsGetItem[int, date] = ...",
     "exercise: str | Sequence[date] = \"european\"", 5),
    (f"bends: {NUMBERS} = ...", "bends: Sequence[float] = ()", 1),
    ("-> list:", "-> list[date]:", 1),
    ("regular: SupportsGetItem[int, bool]", "regular: Sequence[bool]", 1),
]


def generate() -> str:
    """Return the finished stub text."""
    with tempfile.TemporaryDirectory() as out:
        subprocess.run(
            [sys.executable, "-m", "maturin", "generate-stubs", "--out", out,
             "--interpreter", sys.executable, "--features", "stubs,stable-abi"],
            cwd=CRATE, check=True,
        )
        text = (pathlib.Path(out) / "oxi_ito/_native.pyi").read_text()
    for old, new, count in REPLACEMENTS:
        if text.count(old) != count:
            sys.exit(f"expected {count} of {old!r} in the generated stub, found {text.count(old)}")
        text = text.replace(old, new)
    return text


def main():
    """Write the stub, or compare it when asked to check."""
    text = generate()
    if "--check" not in sys.argv:
        STUB.write_text(text)
    elif text != STUB.read_text():
        sys.exit("stubs are out of date: run tools/update_stubs.py")
    print("stubs ok")


if __name__ == "__main__":
    main()
