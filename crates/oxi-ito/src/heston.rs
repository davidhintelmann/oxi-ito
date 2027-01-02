// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from S. Heston, "A closed-form solution for options with
// stochastic volatility" (1993), D. Bates, "Jumps and stochastic volatility" (1996), and
// S. Boyarchenko and S. Levendorskii, "Sinh-acceleration" (2019) for the integral.

//! The distribution of a price whose variance is random and which can jump.

use std::any::TypeId;

use oxi_ito_math::{Real, cos, exp, ln, sin, sin_cos, sinh};

use crate::black::{deviation_from_log, mills};
use crate::complex::{Complex, Jet};
use crate::error::finite;
use crate::{Error, Result};

/// The model of Heston, in which the variance of a price moves at random, and with
/// [`jumps`](Self::jumps) that of Bates.
///
/// The price $S$ and its variance $v$ follow
///
/// $$ \frac{dS}{S} = \mu\,dt + \sqrt{v}\,dW, \quad
///    dv = \kappa (\theta - v)\,dt + \sigma \sqrt{v}\,dZ, \quad dW\,dZ = \rho\,dt $$
///
/// All variances are per year: a variance of 0.04 is a volatility of 20%. Use it with
/// [`Volatility::heston`](crate::Volatility::heston).
///
/// European and digital options and variance swaps have a closed form. Options that can be
/// exercised early and those with barriers are valued by
/// [finite differences](crate::FiniteDifferenceEngine), and averages, extremes, whole paths and
/// several underlyings by [simulation](crate::MonteCarloEngine). These two do not take jumps.
///
/// Where a model alone does not match quotes closely enough,
/// [`Volatility::with_random_variance`](crate::Volatility::with_random_variance) scales it to them.
///
/// With cash dividends, the model describes the price without the known value of those up to
/// an option's expiry, as quotes by strike do.
///
/// ```
/// use oxi_ito::{Date, DayCount, DiscountCurve, EuropeanOption, Heston, Market};
/// use oxi_ito::{OptionKind::Put, Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let model = Heston {
///     initial_variance: 0.04,
///     mean_reversion: 1.5,
///     long_term_variance: 0.06,
///     volatility_of_variance: 0.5,
///     correlation: -0.7,
///     jumps: None,
/// };
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::heston(model)?)?;
///
/// let expiry = Date::new(2026, 12, 18)?;
/// let put = EuropeanOption::new("ACME", Put, 90.0, expiry)?;
/// assert!(put.price(&market)?.npv > 2.0);
/// // Prices fall when variance rises, so puts are dearer than calls.
/// let at = |strike| market.volatility("ACME", expiry, Some(strike));
/// assert!(at(80.0)? > at(100.0)? && at(100.0)? > at(120.0)?);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heston {
    /// Variance now, $v_0$.
    pub initial_variance: f64,
    /// How fast variance returns to its long-term level, $\kappa$, per year.
    pub mean_reversion: f64,
    /// The level to which variance returns, $\theta$.
    pub long_term_variance: f64,
    /// How much variance moves, $\sigma$.
    pub volatility_of_variance: f64,
    /// Correlation of the price and its variance, $\rho$.
    pub correlation: f64,
    /// Jumps of the price, if there are any.
    pub jumps: Option<Jumps>,
}

/// Jumps of a price at random times, whose logarithms are normally distributed.
///
/// Between jumps the price grows by less or more, so that they do not change its forward.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Jumps {
    /// How many jumps to expect in a year.
    pub per_year: f64,
    /// Average logarithm of the price after a jump over that before, such as -0.1.
    pub mean: f64,
    /// Standard deviation of that logarithm.
    pub deviation: f64,
}

/// Names of the parameters, in order.
pub(crate) const LABELS: [&str; ALL] = [
    "INITIAL VARIANCE",
    "MEAN REVERSION",
    "LONG-TERM VARIANCE",
    "VOLATILITY OF VARIANCE",
    "CORRELATION",
    "JUMPS PER YEAR",
    "MEAN JUMP",
    "JUMP DEVIATION",
];

/// Number of parameters, and of those that do not concern jumps.
pub(crate) const ALL: usize = 8;
pub(crate) const CALM: usize = 5;

impl Heston {
    /// The parameters in order, without those of jumps if there are none.
    pub(crate) fn quotes(&self) -> Vec<f64> {
        let mut all = vec![
            self.initial_variance,
            self.mean_reversion,
            self.long_term_variance,
            self.volatility_of_variance,
            self.correlation,
        ];
        if let Some(jumps) = self.jumps {
            all.extend([jumps.per_year, jumps.mean, jumps.deviation]);
        }
        all
    }

    pub(crate) fn from_quotes(quotes: &[f64]) -> Self {
        Self {
            initial_variance: quotes[0],
            mean_reversion: quotes[1],
            long_term_variance: quotes[2],
            volatility_of_variance: quotes[3],
            correlation: quotes[4],
            jumps: quotes.get(CALM..ALL).map(|own| Jumps {
                per_year: own[0],
                mean: own[1],
                deviation: own[2],
            }),
        }
    }
}

/// Checks parameters in the order of [`LABELS`].
pub(crate) fn check(quotes: &[f64]) -> Result<()> {
    for (i, (&x, label)) in quotes.iter().zip(LABELS).enumerate() {
        let name = label.to_ascii_lowercase();
        finite(&name, x)?;
        let (is_right, limits) = match i {
            1 => (x > 0.0, "above zero"),
            4 => (x.abs() < 1.0, "between -1 and 1"),
            6 => (true, ""),
            _ => (x >= 0.0, "zero or more"),
        };
        if !is_right {
            return Err(Error::invalid(format!(
                "the {name} must be {limits}, got {x}"
            )));
        }
    }
    Ok(())
}

/// Moves both variances so that their square roots change by the same amount.
pub(crate) fn shift<T: Real>(quotes: &[f64], by: T) -> Vec<T> {
    let mut all: Vec<T> = quotes.iter().map(|&x| x.into()).collect();
    for i in [0, 2] {
        let root = by + quotes[i].sqrt();
        all[i] = root * root;
    }
    all
}

/// All parameters, with zeros for those of jumps if there are none.
fn full<T: Real>(quotes: &[T]) -> [T; ALL] {
    std::array::from_fn(|i| quotes.get(i).copied().unwrap_or(0.0.into()))
}

/// `(1 - exp(-x)) / x`.
pub(crate) fn fading<T: Real>(x: T) -> T {
    if x.value().abs() < 0.5 {
        let mut sum = T::from(1.0);
        for k in (2..=17).rev() {
            sum = x * sum * (-1.0 / f64::from(k)) + 1.0;
        }
        sum
    } else {
        ((-x).exp() * -1.0 + 1.0) / x
    }
}

/// Variance to expect in some years, with that of jumps.
pub(crate) fn expected_variance<T: Real>(quotes: &[T], years: T) -> T {
    let [now, speed, level, _, _, often, mean, deviation] = full(quotes);
    let each = mean * mean + deviation * deviation;
    years * (level + (now - level) * fading(speed * years) + often * each)
}

/// Directions of derivatives: every parameter, and the years.
const DIRECTIONS: usize = ALL + 1;

/// How many jumps there are: a random number, or this many. The latter is then weighted by
/// its probability.
type Count = Option<u32>;

/// Logarithm of a factorial.
fn ln_factorial(n: u32) -> f64 {
    (2..=n).map(|i| ln(f64::from(i))).sum()
}

/// The logarithm of the expected power `z` of the price over its forward, without jumps.
fn calm<const N: usize>(p: &[Jet<N>; ALL], years: Jet<N>, z: Complex) -> Jet<N> {
    let [now, speed, level, wild, rho, ..] = *p;
    let one = Complex::new(1.0, 0.0);
    let q = Jet::constant(z * (z - one));
    let square = wild * wild;
    let pull = speed - rho * wild * Jet::constant(z);
    let d = (pull * pull - square * q).sqrt();
    let fade = (d * years).fading();
    // Of `d - pull` and `d + pull`, one is a sum, and the other follows from their product
    // without a difference of nearly equal numbers.
    // Logarithms stay on their principal branch along all contours: none crossed the cut for
    // 100,000 random sets of parameters.
    if pull.value.re > 0.0 {
        // This part needs no division by the volatility of variance, which can be zero.
        let relative = -(q / (pull + d));
        let x = (relative * square * years * fade).scale(-0.5);
        let start = q * years * fade / x.plus(1.0).scale(2.0);
        let rest = (fade * x.rising()).plus(-1.0) * relative;
        now * start + speed * level * years * rest
    } else {
        let gap = d - pull;
        let whole = (gap * (-(d * years)).exp() - square * q / gap) / d.scale(2.0);
        let start = q * years * fade / whole.scale(2.0);
        let rest = gap * years + whole.ln().scale(2.0);
        now * start - speed * level / square * rest
    }
}

/// What jumps add to it.
fn jumpy<const N: usize>(p: &[Jet<N>; ALL], years: Jet<N>, count: Count, z: Complex) -> Jet<N> {
    let [.., often, mean, deviation] = *p;
    if often.value == Complex::ZERO && often.slope.iter().all(|s| *s == Complex::ZERO) {
        return Jet::real(0.0);
    }
    let z = Jet::constant(z);
    let half = (deviation * deviation).scale(0.5);
    let each = mean * z + half * z * z;
    let drift = (mean + half).exp().plus(-1.0) * z;
    let average = often * years;
    let own = match count {
        None => average * each.exp().plus(-1.0),
        Some(n) => {
            let weight = (each + average.ln()).scale(f64::from(n)) - average;
            weight.plus(-ln_factorial(n))
        }
    };
    own - average * drift
}

/// The same for a real power, or infinity if it has no limit.
fn real_exponent(p: &[f64; ALL], years: f64, count: Count, z: f64) -> f64 {
    let [now, speed, level, wild, rho, often, mean, deviation] = *p;
    let q = z * (z - 1.0);
    let pull = speed - rho * wild * z;
    let inside = pull * pull - wild * wild * q;
    let calm = if inside >= 0.0 {
        if pull <= 0.0 {
            let d = inside.sqrt();
            let gap = d - pull;
            if gap * gap * exp(-d * years) <= wild * wild * q {
                return f64::INFINITY;
            }
        }
        let jets = p.map(Jet::<0>::real);
        let z = Complex::new(z, 0.0);
        calm(&jets, Jet::real(years), z).value.re
    } else {
        let d = (-inside).sqrt();
        let angle = 0.5 * d * years;
        let below = cos(angle) + pull * sin(angle) / d;
        if angle >= std::f64::consts::PI || below <= 0.0 {
            return f64::INFINITY;
        }
        now * q * sin(angle) / d / below
            + speed * level / (wild * wild) * (pull * years - 2.0 * ln(below))
    };
    let average = often * years;
    if average == 0.0 {
        return calm;
    }
    let half = 0.5 * deviation * deviation;
    let each = mean * z + half * z * z;
    let own = match count {
        None => average * (exp(each) - 1.0),
        Some(n) => f64::from(n) * (each + ln(average)) - average - ln_factorial(n),
    };
    calm + own - average * z * (exp(mean + half) - 1.0)
}

/// The integral's path, which crosses the real axis where the integrand is smallest there.
struct Contour {
    /// Where it crosses.
    middle: f64,
    width: f64,
    /// Angle by which its ends turn away from the vertical.
    tilt: f64,
    /// Logarithm of the integrand at the crossing.
    peak: f64,
}

/// Where a contour crosses the real axis.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Strip {
    /// Below zero, for a put.
    Below,
    /// Between zero and one, for a call less the forward, or a put less the strike.
    Between,
    /// Above one, for a call.
    Above,
}

/// `k` is the logarithm of the strike over the forward.
fn contour(p: &[f64; ALL], years: f64, count: Count, k: f64, strip: Strip) -> Result<Contour> {
    let place = |y: f64| match strip {
        Strip::Below => -exp(y),
        Strip::Between => (1.0 + exp(-y)).recip(),
        Strip::Above => 1.0 + exp(y),
    };
    let height =
        |z: f64| real_exponent(p, years, count, z) - (z - 1.0) * k - ln((z * (z - 1.0)).abs());
    let at = |y: f64| height(place(y));
    let lost = || {
        Error::NoConvergence(format!(
            "found no contour for the Heston model at a strike of {} times the forward",
            exp(k)
        ))
    };
    // Where it would be with a constant variance.
    let variance = expected_variance(p, years).max(1e-300);
    let mut middle = match strip {
        Strip::Between => 0.0,
        _ => ln(k.abs() / variance + variance.sqrt().recip()).clamp(-20.0, 30.0),
    };
    let mut lowest = at(middle);
    let mut left = 0;
    while !lowest.is_finite() {
        middle -= 1.0;
        lowest = at(middle);
        left += 1;
        if left > 200 {
            return Err(lost());
        }
    }
    // The height is convex, so it falls towards its only minimum.
    let (mut low, mut high) = (middle - 1.0, middle + 1.0);
    let (mut before, mut after) = (at(low), at(high));
    for _ in 0..400 {
        if before < lowest {
            (high, after, middle, lowest) = (middle, lowest, low, before);
            low = middle - 1.0;
            before = at(low);
        } else if after < lowest {
            (low, before, middle, lowest) = (middle, lowest, high, after);
            high = middle + 1.0;
            after = at(high);
        } else {
            break;
        }
    }
    while high - low > 0.1 {
        let is_right = high - middle > middle - low;
        let next = if is_right {
            0.5 * (middle + high)
        } else {
            0.5 * (low + middle)
        };
        let found = at(next);
        match (is_right, found < lowest) {
            (true, true) => (low, middle, lowest) = (middle, next, found),
            (true, false) => high = next,
            (false, true) => (high, middle, lowest) = (middle, next, found),
            (false, false) => low = next,
        }
    }
    // Where the integrand is at most `e` times larger. Its middle keeps away from powers
    // without a limit, even where they are close to the minimum.
    let edge = |mut out: f64, mut inside: f64| {
        while at(out) < lowest + 1.0 && (out - inside).abs() < 40.0 {
            out += out - inside;
        }
        for _ in 0..7 {
            let half = 0.5 * (inside + out);
            if at(half) < lowest + 1.0 {
                inside = half;
            } else {
                out = half;
            }
        }
        place(inside)
    };
    let (one, other) = (edge(low, middle), edge(high, middle));
    let z = 0.5 * (one + other);
    let width = (one - other).abs() / 8f64.sqrt();
    let peak = height(z);
    if !(width > 0.0 && peak.is_finite()) {
        return Err(lost());
    }

    // Far away, the exponent is a straight line, which falls fastest at this angle.
    let [now, speed, level, wild, rho, often, mean, deviation] = *p;
    let half = 0.5 * deviation * deviation;
    let average = often * years;
    let share = if wild > 0.0 {
        (now + speed * level * years) / wild
    } else {
        0.0
    };
    let along =
        share * rho + k + average * (exp(mean + half) - 1.0) - f64::from(count.unwrap_or(0)) * mean;
    let across = share * (1.0 - rho * rho).sqrt();
    let mut tilt = if across > 0.0 {
        -(along / across).clamp(-MOST, MOST)
    } else {
        0.0
    };
    if count.is_none() && average > 0.0 && mean * tilt < 0.0 {
        // The power of a jump first grows there, by no more than `e` at this angle.
        let limit = std::f64::consts::SQRT_2 * deviation / mean.abs();
        tilt = tilt.clamp(-limit, limit);
    }
    Ok(Contour {
        middle: z,
        width,
        tilt,
        peak,
    })
}

/// Largest tilt. An angle of 45 degrees or more would not fit a normal distribution.
const MOST: f64 = 0.4;

/// What an option out of the money pays on average, and how that moves. All numbers are over
/// `exp(scale)` and the forward.
struct Tail {
    scale: f64,
    /// The value and its first three derivatives by the logarithm of the strike.
    value: [f64; 4],
    /// Derivatives of the value by each parameter and by time.
    slope: [f64; DIRECTIONS],
    /// The same of the first derivative by the logarithm of the strike.
    cross: [f64; DIRECTIONS],
}

/// Sums over points of a contour.
struct Sum<'a, const N: usize> {
    path: &'a Contour,
    parameters: [Jet<N>; ALL],
    years: Jet<N>,
    count: Count,
    k: f64,
    turn: (f64, f64),
    /// Size of the largest term, among all sums and in that of the value.
    most: f64,
    size: f64,
    value: [f64; 4],
    slope: [f64; DIRECTIONS],
    cross: [f64; DIRECTIONS],
}

impl<const N: usize> Sum<'_, N> {
    /// Adds one point and returns the size of what it added.
    fn add(&mut self, s: f64, weight: f64) -> f64 {
        let (sin_tilt, cos_tilt) = self.turn;
        let width = self.path.width;
        let up = sinh(s);
        let along = (1.0 + up * up).sqrt();
        let z = Complex::new(
            self.path.middle + width * sin_tilt * (1.0 - along),
            width * up * cos_tilt,
        );
        let step = Complex::new(
            width * along * cos_tilt * weight,
            width * up * sin_tilt * weight,
        );
        let one = Complex::new(1.0, 0.0);
        let by_strike = one - z;
        let power = calm(&self.parameters, self.years, z)
            + jumpy(&self.parameters, self.years, self.count, z);
        let whole =
            power.value + by_strike * Complex::new(self.k, 0.0) - Complex::new(self.path.peak, 0.0);
        let mut term = Jet::<0>::constant(whole).exp().value * step / (z * (z - one));
        self.size = self.size.max(term.size());
        let first = term * by_strike;
        for (i, s) in power.slope.iter().enumerate() {
            self.slope[i] += (term * *s).re;
            self.cross[i] += (first * *s).re;
        }
        for sum in &mut self.value {
            *sum += term.re;
            term = term * by_strike;
        }
        let size = if N > 0 { term.size() } else { first.size() };
        self.most = self.most.max(size);
        size * exp(self.revival(z))
    }

    /// Logarithm of how much larger an integrand near `z` can be. Jumps turn it, and it
    /// is large again once all of them have gone round.
    fn revival(&self, z: Complex) -> f64 {
        let [.., often, mean, deviation] = self.parameters;
        let average = often.value.re * self.years.value.re;
        if self.count.is_some() || average == 0.0 {
            return 0.0;
        }
        let (mean, half) = (mean.value.re, 0.5 * deviation.value.re * deviation.value.re);
        let size = exp(mean * z.re + half * (z.re * z.re - z.im * z.im));
        let angle = mean * z.im + 2.0 * half * z.re * z.im;
        average * size * (1.0 - cos(angle))
    }

    /// Adds every point `step` apart up to `end`, or until nothing is added any more.
    /// Returns where that was.
    fn sweep(&mut self, start: f64, step: f64, end: f64) -> f64 {
        let mut quiet = 0;
        let mut s = start;
        while s <= end {
            quiet = if self.add(s, 1.0) <= 1e-18 * self.most {
                quiet + 1
            } else {
                0
            };
            if quiet == 3 {
                return s;
            }
            s += step;
        }
        end
    }
}

/// Integrates by the trapezoidal rule, whose error falls exponentially with the number of
/// points because the integrand is smooth on both sides of the contour.
fn integrate<const N: usize>(
    p: &[f64; ALL],
    years: f64,
    count: Count,
    k: f64,
    path: &Contour,
) -> Result<Tail> {
    let mut sum = Sum {
        path,
        parameters: std::array::from_fn(|i| Jet::<N>::variable(p[i], i)),
        years: Jet::variable(years, ALL),
        count,
        k,
        turn: sin_cos(path.tilt),
        most: 0.0,
        size: 0.0,
        value: [0.0; 4],
        slope: [0.0; DIRECTIONS],
        cross: [0.0; DIRECTIONS],
    };
    // Each halving squares the relative error, so that of the result is far smaller than
    // the last change. Jumps add ripples, for which that comes later.
    let has_ripples = count.is_none() && p[5] > 0.0;
    let (halvings, enough) = if has_ripples { (4, 1e-12) } else { (8, 1e-8) };
    // Large exponents have few digits after the decimal point.
    let rounding = 1e-15 * (1.0 + path.peak.abs());
    let mut step = 0.25;
    sum.add(0.0, 0.5);
    let end = sum.sweep(step, step, 45.0);
    let mut last = sum.value[0] * step;
    for _ in 0..halvings {
        sum.sweep(0.5 * step, step, end);
        step *= 0.5;
        let found = sum.value[0] * step;
        if (found - last).abs() <= enough * found.abs() + rounding * sum.size {
            let by = step * std::f64::consts::FRAC_1_PI;
            return Ok(Tail {
                scale: path.peak,
                value: sum.value.map(|x| x * by),
                slope: sum.slope.map(|x| x * by),
                cross: sum.cross.map(|x| x * by),
            });
        }
        last = found;
    }
    Err(Error::NoConvergence(format!(
        "the integral for the Heston model does not converge at a strike of {} times the forward",
        exp(k)
    )))
}

/// The value of a call for a `side` of 1, or of a put for -1.
fn option<const N: usize>(
    p: &[f64; ALL],
    years: f64,
    count: Count,
    k: f64,
    side: f64,
) -> Result<Tail> {
    // Given their number, jumps move the forward, and with it the option that is out of
    // the money.
    let centre = count.map_or(0.0, |n| {
        let drift = exp(p[6] + 0.5 * p[7] * p[7]) - 1.0;
        f64::from(n) * (p[6] + 0.5 * p[7] * p[7]) - p[5] * years * drift
    });
    let mut strip = if k > centre || k == centre && side > 0.0 {
        Strip::Above
    } else {
        Strip::Below
    };
    let mut path = contour(p, years, count, k, strip);
    // Close to a pole there is little room, because few moments exist. Then the contour
    // passes on its other side.
    if !path.as_ref().is_ok_and(|p| p.width > 0.01) {
        strip = Strip::Between;
        path = contour(p, years, count, k, strip);
    }
    let mut found = integrate::<N>(p, years, count, k, &path?)?;
    let wanted = if side > 0.0 {
        Strip::Above
    } else {
        Strip::Below
    };
    // Every pole that lies between adds the forward or the strike.
    if (strip == Strip::Above) != (wanted == Strip::Above) {
        found.add_pole(p, years, count, k, 1.0, side);
    }
    if (strip == Strip::Below) != (wanted == Strip::Below) {
        found.add_pole(p, years, count, k, 0.0, -side);
    }
    Ok(found)
}

impl Tail {
    /// Adds what the pole at `z` contributes, times `sign`.
    fn add_pole(&mut self, p: &[f64; ALL], years: f64, count: Count, k: f64, z: f64, sign: f64) {
        let jets: [Jet<DIRECTIONS>; ALL] = std::array::from_fn(|i| Jet::variable(p[i], i));
        // Without jumps, the logarithm of the expected power is zero at both.
        let there = jumpy(
            &jets,
            Jet::variable(years, ALL),
            count,
            Complex::new(z, 0.0),
        );
        let power = 1.0 - z;
        let height = there.value.re + power * k;
        if height > self.scale {
            let by = exp(self.scale - height);
            let all = (self.value.iter_mut())
                .chain(&mut self.slope)
                .chain(&mut self.cross);
            for sum in all {
                *sum *= by;
            }
            self.scale = height;
        }
        let size = sign * exp(height - self.scale);
        self.value[0] += size;
        for sum in &mut self.value[1..] {
            *sum += size * power;
        }
        for (i, s) in there.slope.iter().enumerate() {
            self.slope[i] += size * s.re;
            self.cross[i] += size * power * s.re;
        }
    }

    /// Adds another one.
    fn add(&mut self, other: &Self) {
        let by = exp(other.scale - self.scale);
        let pairs = (self.value.iter_mut().zip(&other.value))
            .chain(self.slope.iter_mut().zip(&other.slope))
            .chain(self.cross.iter_mut().zip(&other.cross));
        for (sum, x) in pairs {
            *sum += by * x;
        }
    }
}

/// Values without jumps, but with the derivative by their number. The first jump adds the
/// value after it, less that without it, and the drift that keeps the forward.
fn first_jump<const N: usize>(p: &[f64; ALL], years: f64, k: f64, side: f64) -> Result<Tail> {
    const RARE: f64 = 1e-14;
    let (mut without, mut with) = (*p, *p);
    without[5..].fill(0.0);
    with[5] = RARE;
    let mut tail = option::<N>(&without, years, None, k, side)?;
    let once = option::<0>(&with, years, Some(1), k, side)?;
    // Only for strikes without any real value is this limit reached.
    let by = (exp(once.scale - tail.scale) / RARE).min(1e290);
    let drift = exp(p[6] + 0.5 * p[7] * p[7]) - 1.0;
    let change = |i: usize| {
        let moved = drift * (tail.value[i + 1] - tail.value[i]);
        by * once.value[i] + years * (moved - tail.value[i])
    };
    (tail.slope[5], tail.cross[5]) = (change(0), change(1));
    Ok(tail)
}

fn tail<const N: usize>(p: &[f64; ALL], years: f64, k: f64, side: f64) -> Result<Tail> {
    if N > 0 && p[5] == 0.0 && (p[6], p[7]) != (0.0, 0.0) {
        return first_jump::<N>(p, years, k, side);
    }
    let whole = option::<N>(p, years, None, k, side);
    if whole.is_ok() || p[5] == 0.0 {
        return whole;
    }
    // Jumps of much the same size make the integrand swing. Given their number, it does not.
    let average = p[5] * years;
    let mut parts: Vec<Tail> = Vec::new();
    let mut most = f64::NEG_INFINITY;
    for n in 0..1000 {
        let part = option::<N>(p, years, Some(n), k, side)?;
        let size = part.scale + ln(part.value[0].max(f64::MIN_POSITIVE));
        most = most.max(size);
        parts.push(part);
        if f64::from(n) > average && size < most - 40.0 {
            break;
        }
    }
    let largest = parts.iter().map(|p| p.scale).fold(f64::MIN, f64::max);
    let mut total = Tail {
        scale: largest,
        value: [0.0; 4],
        slope: [0.0; DIRECTIONS],
        cross: [0.0; DIRECTIONS],
    };
    for part in &parts {
        total.add(part);
    }
    Ok(total)
}

/// The value of a function near a point, given its derivatives there.
fn near<T: Real>(
    [value, once, twice]: [f64; 3],
    slope: &[f64; DIRECTIONS],
    moves: &([T; DIRECTIONS], T),
) -> T {
    let (others, k) = moves;
    let mut total = *k * once + *k * *k * (0.5 * twice) + value;
    for (&x, &s) in others.iter().zip(slope) {
        if s != 0.0 {
            total += x * s;
        }
    }
    total
}

/// How far each argument is from its value, which leaves only its derivatives.
fn moves<T: Real>(p: &[T; ALL], years: T, k: T) -> ([T; DIRECTIONS], T) {
    let own = |x: T| x - x.value();
    let others = std::array::from_fn(|i| own(if i < ALL { p[i] } else { years }));
    (others, own(k))
}

fn tail_for<T: Real>(p: &[f64; ALL], years: f64, k: f64, side: f64) -> Result<Tail> {
    if TypeId::of::<T>() == TypeId::of::<f64>() {
        tail::<0>(p, years, k, side)
    } else {
        tail::<DIRECTIONS>(p, years, k, side)
    }
}

/// The distribution of the price at expiry around one strike: what the option out of the
/// money there is worth at expiry, over the forward.
pub(crate) struct Law<T> {
    /// 1 if that is the call, and -1 for the put.
    pub(crate) side: f64,
    pub(crate) value: T,
    /// Its derivative by the logarithm of the strike.
    pub(crate) slope: T,
}

impl<T: Real> Law<T> {
    /// What a call or, for a `sign` of -1, a put is worth at expiry.
    pub(crate) fn option(&self, sign: f64, forward: T, strike: f64) -> T {
        let own = forward * self.value;
        if sign == self.side {
            own
        } else {
            own + (forward - strike) * sign
        }
    }

    /// The probability of a price above the strike or, for a `sign` of -1, below it.
    pub(crate) fn chance(&self, sign: f64, forward: T, strike: f64) -> T {
        let own = self.slope * forward * (-self.side / strike);
        if sign == self.side {
            own
        } else {
            T::from(1.0) - own
        }
    }
}

/// `k` is the logarithm of the strike over the forward.
pub(crate) fn law<T: Real>(quotes: &[T], years: T, k: T) -> Result<Law<T>> {
    let p = full(quotes);
    let plain = p.map(Real::value);
    let side = if k.value() >= 0.0 { 1.0 } else { -1.0 };
    if expected_variance(&plain, years.value()) <= 0.0 {
        let zero = T::from(0.0);
        return Ok(Law {
            side,
            value: zero,
            slope: zero,
        });
    }
    let found = tail_for::<T>(&plain, years.value(), k.value(), side)?;
    let moves = moves(&p, years, k);
    let scale = exp(found.scale);
    let [v0, v1, v2, v3] = found.value;
    Ok(Law {
        side,
        value: near([v0, v1, v2], &found.slope, &moves) * scale,
        slope: near([v1, v2, v3], &found.cross, &moves) * scale,
    })
}

/// Logarithm of the square root of twice pi.
const LN_ROOT: f64 = 0.918_938_533_204_672_7;

/// The volatility at which Black's formula gives the price of the model.
pub(crate) fn volatility<T: Real>(quotes: &[T], years: f64, k: T) -> Result<T> {
    let p = full(quotes);
    let plain = p.map(Real::value);
    if expected_variance(&plain, years) <= 0.0 {
        return Ok(0.0.into());
    }
    let x = k.value();
    let side = if x >= 0.0 { 1.0 } else { -1.0 };
    let found = tail_for::<T>(&plain, years, x, side)?;
    let [value, once, twice, _] = found.value;
    // The logarithm of the price over the root of the forward times the strike.
    let goal = found.scale + ln(value) - 0.5 * x;
    let s = deviation_from_log(goal, -x.abs()).ok_or_else(|| {
        Error::NoConvergence(format!(
            "no volatility gives the price of the Heston model at a strike of {} times the forward",
            exp(x)
        ))
    })?;
    let root = years.sqrt();
    // Derivatives follow from those of both prices, all over the vega.
    let (d1, d2) = (-x / s + 0.5 * s, -x / s - 0.5 * s);
    let over = exp(found.scale + 0.5 * d1 * d1 + LN_ROOT);
    let by_strike = -side * mills(side * d2);
    let first = once * over - by_strike;
    let second =
        twice * over - (by_strike + s.recip()) - first * (2.0 * d1 / s + d1 * d2 / s * first);
    let slope = found.slope.map(|x| x * over / root);
    Ok(near(
        [s / root, first / root, second / root],
        &slope,
        &moves(&p, T::from(years), k),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxi_ito_math::{Curved, Dual};

    fn mixed(seed: usize) -> ([f64; ALL], f64, f64) {
        let pick = |salt: usize, from: &[f64]| {
            from[(seed * (salt * 7 + 5) + salt * seed / 3) % from.len()]
        };
        let jumps = pick(8, &[0.0, 0.0, 0.3, 2.0]);
        (
            [
                pick(1, &[1e-4, 0.01, 0.04, 0.3, 1.0]),
                pick(2, &[0.05, 0.5, 2.0, 8.0]),
                pick(3, &[0.005, 0.04, 0.2]),
                pick(4, &[1e-6, 0.05, 0.4, 1.0, 3.0]),
                pick(5, &[-0.95, -0.7, -0.2, 0.0, 0.5, 0.9]),
                jumps,
                pick(6, &[-0.3, -0.05, 0.1]),
                pick(7, &[0.02, 0.1, 0.25]),
            ],
            pick(9, &[1.0 / 365.0, 7.0 / 365.0, 0.25, 1.0, 5.0, 30.0]),
            pick(10, &[-1.5, -0.4, -0.1, -0.01, 0.0, 0.02, 0.1, 0.5, 1.2]),
        )
    }

    /// The integral over three contours, which is the call, the put, and either without
    /// its forward or strike.
    #[test]
    fn contours_agree() {
        for seed in 0..4000 {
            let (p, years, k) = mixed(seed);
            let sizes = expected_variance(&p, years).sqrt();
            if k.abs() > 3.0 * sizes {
                continue;
            }
            let on = |strip| -> Option<f64> {
                let path = contour(&p, years, None, k, strip).ok()?;
                let found = integrate::<0>(&p, years, None, k, &path).ok()?;
                (path.width > 0.01).then(|| exp(found.scale) * found.value[0])
            };
            let (call, put) = (on(Strip::Above), on(Strip::Below));
            let Some(between) = on(Strip::Between) else {
                continue;
            };
            let allowed = 1e-12 * exp(k).max(1.0);
            for (found, pole) in [(call, 1.0), (put, exp(k))] {
                let Some(found) = found else { continue };
                let gap = (found - between - pole).abs();
                assert!(gap < allowed, "{seed}: {p:?} {years} {k}: {gap}");
            }
        }
    }

    /// With a certain variance, the model is that of Black, also for prices that are too
    /// small for a floating-point number.
    #[test]
    fn certain_variance_is_black() {
        for wild in [0.0, 1e-9, 1e-7] {
            for years in [0.003, 0.5, 20.0] {
                for k in [-3.0, -0.8, -0.05, 0.0, 0.01, 0.3, 2.0] {
                    let found = volatility(&[0.04, 1.5, 0.04, wild, -0.5], years, k).unwrap();
                    assert!(
                        (found - 0.2).abs() < 1e-8 + 2.0 * wild,
                        "{years} {k}: {found}"
                    );
                }
            }
        }
    }

    #[test]
    fn derivatives_match_differences() {
        for seed in 0..600 {
            let (mut p, years, k) = mixed(seed);
            p[3] = p[3].max(0.05);
            let jump = usize::from(p[5] > 0.0) * 3;
            let quotes = &p[..CALM + jump];
            let own = |q: &[f64], years: f64, k: f64| {
                volatility(q, years, k).unwrap_or_else(|e| {
                    panic!(
                        "{q:?} {years} {k} {e} {:?}",
                        tail::<0>(&full(q), years, k, k.signum()).map(|t| (t.scale, t.value[0]))
                    )
                })
            };
            let base = own(quotes, years, k);
            let lifted: Vec<Dual<9>> = (quotes.iter().enumerate())
                .map(|(i, &x)| Dual::variable(x, i))
                .collect();
            let found = volatility(&lifted, years, Dual::variable(k, 8)).unwrap();
            assert!((found.value() - base).abs() < 1e-12 * base);
            let h = 1e-5;
            for i in 0..quotes.len() {
                let size = h * p[i].abs().max(1e-2);
                let at = |by: f64| {
                    let mut q = quotes.to_vec();
                    q[i] += by;
                    own(&q, years, k)
                };
                let expected = (at(size) - at(-size)) / (2.0 * size);
                let error = (found.derivative(i) - expected).abs();
                assert!(
                    error < 1e-5 * (1.0 + expected.abs()),
                    "{seed} {i}: {p:?} {years} {k}: {} {expected}",
                    found.derivative(i)
                );
            }
            let step = 1e-3 * (base * years.sqrt()).min(1.0);
            let line = Curved::<1>::variable(k, 0);
            let still: Vec<Curved<1>> = quotes.iter().map(|&x| x.into()).collect();
            let bent = volatility(&still, years, line).unwrap();
            let (up, down) = (own(quotes, years, k + step), own(quotes, years, k - step));
            let once = (up - down) / (2.0 * step);
            let twice = (up + down - 2.0 * base) / (step * step);
            assert!(
                (bent.slopes()[0] - once).abs() < 1e-3 * (1.0 + once.abs()),
                "{seed}: {} {once}",
                bent.slopes()[0]
            );
            assert!(
                (bent.second() - twice).abs() < 1e-2 * (1.0 + twice.abs()),
                "{seed}: {} {twice}",
                bent.second()
            );
        }
    }

    /// The sensitivity to jumps when there are none yet.
    #[test]
    fn first_jumps_count() {
        for wild in [1e-3, 0.5, 2.0] {
            for (mean, deviation) in [(-0.3, 0.02), (-0.1, 0.0), (0.05, 0.2), (0.0, 0.0)] {
                for years in [0.02, 0.25, 4.0] {
                    for k in [-0.35, -0.05, 0.0, 0.2] {
                        let model = |often| [0.04, 1.5, 0.03, wild, -0.6, often, mean, deviation];
                        let at = |often: f64| law(&model(often), years, k).unwrap();
                        let lifted: [Dual<1>; ALL] =
                            std::array::from_fn(|i| Dual::variable(model(0.0)[i], i.abs_diff(5)));
                        let found = law(&lifted, years.into(), k.into()).unwrap();
                        let h = 1e-4;
                        let (none, one, two) = (at(0.0), at(h), at(2.0 * h));
                        let slope = |x: fn(&Law<f64>) -> f64| {
                            (4.0 * x(&one) - 3.0 * x(&none) - x(&two)) / (2.0 * h)
                        };
                        let pairs = [
                            (found.value.derivative(0), slope(|l| l.value)),
                            (found.slope.derivative(0), slope(|l| l.slope)),
                        ];
                        for (found, expected) in pairs {
                            let gap = (found - expected).abs();
                            assert!(
                                gap < 2e-6,
                                "{mean} {deviation} {years} {k}: {found} {expected}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// Summed over the number of jumps, prices are the same.
    #[test]
    fn jumps_can_be_counted() {
        let mut compared = 0;
        for seed in 0..3000 {
            let (p, years, k) = mixed(seed);
            if p[5] == 0.0 || k.abs() > 4.0 * expected_variance(&p, years).sqrt() {
                continue;
            }
            let side = if k >= 0.0 { 1.0 } else { -1.0 };
            let Ok(whole) = option::<0>(&p, years, None, k, side) else {
                continue;
            };
            let most = p[5] * years;
            let mut sum = 0.0;
            for n in 0..(most + 12.0 * most.sqrt() + 20.0) as u32 {
                let part = option::<0>(&p, years, Some(n), k, side).unwrap();
                sum += exp(part.scale) * part.value[0];
            }
            let gap = (exp(whole.scale) * whole.value[0] - sum).abs();
            assert!(gap < 1e-11 * exp(k).max(1.0), "{p:?} {years} {k}: {gap}");
            compared += 1;
        }
        assert!(compared > 300, "{compared}");
    }

    /// Values of an integral with four million points along a straight line, computed
    /// outside this library, for parameters that are hard: many jumps of much the same
    /// size, and long expiries with few moments.
    #[test]
    fn hard_cases_match_a_fine_grid() {
        let cases = [
            (
                [0.00235, 0.0247, 0.0131, 0.424, 0.475, 3.53, -0.492, 0.0167],
                9.94,
                -1.58,
                0.1299618625382,
            ),
            (
                [0.00103, 0.329, 0.222, 1.36, 0.952, 0.0, 0.0, 0.0],
                28.6,
                1.44,
                0.8611007038215,
            ),
            (
                [0.00805, 0.0394, 0.018, 2.68, 0.487, 0.0, 0.0, 0.0],
                25.8,
                1.78,
                0.0094644321771,
            ),
        ];
        for (p, years, k, expected) in cases {
            let found = law(&p, years, k).unwrap().value;
            assert!((found - expected).abs() < 1e-12, "{p:?}: {found}");
        }
    }
}
