# SPDX-License-Identifier: BSD-3-Clause
"""Exceptions raised by oxi_ito."""


class OxiItoError(Exception):
    """Base class of every error raised by this package."""


class InvalidInputError(OxiItoError, ValueError):
    """An argument is malformed or contradicts another."""


class MissingDataError(OxiItoError, LookupError):
    """The market lacks a curve, quote or fixing that pricing needs."""


class OutOfRangeError(OxiItoError, ValueError):
    """A date lies outside what a curve covers."""


class ConvergenceError(OxiItoError, ArithmeticError):
    """A numerical method did not reach an answer."""


class UnsupportedError(OxiItoError, NotImplementedError):
    """The combination asked for is not implemented."""
