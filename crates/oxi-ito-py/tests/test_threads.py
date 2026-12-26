# SPDX-License-Identifier: BSD-3-Clause
"""Milestone 1 exit criterion: Python threads price in parallel."""

import os
import time
from concurrent.futures import ThreadPoolExecutor
from datetime import date

import pytest

import oxi_ito as oi

TODAY = date(2009, 2, 5)
QUOTES = {f"{n}Y": 0.02 + 0.0003 * n for n in range(1, 31)}


def work(job):
    """Rebuild a curve and price on it, many times."""
    market, swap, count = job
    total = 0.0
    for i in range(count):
        total += swap.price(market.with_quote("ESTR", "10Y", 0.023 + 1e-7 * i)).npv
    return total


def timed(threads, count):
    """Best of several runs, to discount interruptions."""
    market = oi.Market(TODAY).with_ois_curve("ESTR", QUOTES)
    swap = oi.OvernightSwap.from_tenor("30Y", trade_date=TODAY, fixed_rate=0.03)
    jobs = [(market, swap, count // threads)] * threads
    best = float("inf")
    with ThreadPoolExecutor(threads) as pool:
        for _ in range(5):
            begin = time.perf_counter()
            list(pool.map(work, jobs))
            best = min(best, time.perf_counter() - begin)
    return best


CPUS = os.cpu_count() or 1
# CPUs usually come in hyper-threaded pairs, so only 8 of them imply the 4 real
# cores that the 2.5 target assumes. GitHub's 4-CPU runners have 2 cores, where
# 4 threads reach about 2.4. Code that held the GIL would stay near 1.
REQUIRED = 2.5 if CPUS >= 8 else 1.5


@pytest.mark.skipif(CPUS < 4, reason="needs 4 CPUs")
def test_four_threads_price_in_parallel():
    one, four = timed(1, 2000), timed(4, 2000)
    print(f"1 thread {one:.3f}s, 4 threads {four:.3f}s, {one / four:.2f} times faster")
    assert one / four >= REQUIRED
