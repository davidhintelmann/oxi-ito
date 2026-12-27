// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/time/calendars/{target,unitedstates,canada,
// unitedkingdom,germany,france,japan,switzerland}.cpp
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2003 Kawanishi Tomoya
// Copyright (C) 2003, 2004, 2005, 2006, 2007 StatPro Italia srl
// Copyright (C) 2004, 2005 Ferdinando Ametrano
// Copyright (C) 2016, 2019, 2020 Eisuke Tani
// Copyright (C) 2017 Peter Caspers
// Copyright (C) 2017 Oleg Kulkov
// Copyright (C) 2023 Skandinaviska Enskilda Banken AB (publ)
// Copyright (C) 2024 Dirk Eddelbuettel
// Easter is computed with the anonymous Gregorian algorithm, not a table.

//! Holiday rules, for weekdays only.
//!
//! `docs/SOURCES.md` lists the official source of each rule and the years it was
//! checked for. `fixtures/official_calendars.json` holds the days themselves.

use crate::Date;
use crate::date::days_from_civil;

const MON: u32 = 0;
const TUE: u32 = 1;
const WED: u32 = 2;
const THU: u32 = 3;
const FRI: u32 = 4;

/// A date split into the parts that holiday rules use.
#[derive(Clone, Copy)]
pub(crate) struct Day {
    date: Date,
    y: i32,
    m: u32,
    d: u32,
    w: u32,
}

/// Month and day of Easter Sunday.
fn easter_sunday(year: i32) -> (u32, u32) {
    let a = year % 19;
    let (b, c) = (year / 100, year % 100);
    let (d, e) = (b / 4, b % 4);
    let g = (b - (b + 8) / 25 + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let l = (32 + 2 * e + 2 * (c / 4) - h - c % 4) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let n = h + l - 7 * m + 114;
    ((n / 31) as u32, (n % 31 + 1) as u32)
}

impl Day {
    pub(crate) fn new(date: Date) -> Self {
        let (y, m, d) = date.ymd();
        let w = date.weekday();
        Self { date, y, m, d, w }
    }

    /// Whether this is weekday `w`, a number of days after Easter Monday.
    /// Checking the weekday first avoids computing Easter for most dates.
    fn easter(self, w: u32, days: i32) -> bool {
        if self.w != w || !(3..=6).contains(&self.m) {
            return false;
        }
        let (m, d) = easter_sunday(self.y);
        self.date.unix_days() - days_from_civil(self.y, m, d) - 1 == days
    }

    fn on(self, m: u32, d: u32) -> bool {
        self.m == m && self.d == d
    }

    fn is(self, y: i32, m: u32, d: u32) -> bool {
        self.y == y && self.on(m, d)
    }

    /// Weekday `w` between two days of a month.
    fn nth(self, w: u32, m: u32, days: std::ops::RangeInclusive<u32>) -> bool {
        self.w == w && self.m == m && days.contains(&self.d)
    }

    /// A fixed date; a Sunday moves to Monday.
    fn sunday_moves(self, m: u32, d: u32) -> bool {
        self.on(m, d) || (self.w == MON && self.on(m, d + 1))
    }

    /// A fixed date; Sunday moves to Monday and Saturday to Friday.
    fn nearest(self, m: u32, d: u32) -> bool {
        self.sunday_moves(m, d) || (self.w == FRI && self.on(m, d - 1))
    }

    /// A fixed date; a weekend moves to Monday.
    fn weekend_moves(self, m: u32, d: u32) -> bool {
        self.sunday_moves(m, d) || (self.w == MON && self.on(m, d + 2))
    }

    fn good_friday(self) -> bool {
        self.easter(FRI, -3)
    }

    fn easter_monday(self) -> bool {
        self.easter(MON, 0)
    }

    fn ascension(self) -> bool {
        self.easter(THU, 38)
    }

    fn whit_monday(self) -> bool {
        self.easter(MON, 49)
    }

    /// Christmas and Boxing Day, with weekend days moved to Monday or Tuesday.
    fn christmas_pair_moves(self) -> bool {
        self.on(12, 25)
            || self.on(12, 26)
            || (self.w <= TUE && (self.on(12, 27) || self.on(12, 28)))
    }
}

pub(crate) fn target(x: Day) -> bool {
    x.on(1, 1)
        || x.on(12, 25)
        || (x.y >= 2000 && (x.good_friday() || x.easter_monday() || x.on(5, 1) || x.on(12, 26)))
        || (x.on(12, 31) && matches!(x.y, 1998 | 1999 | 2001))
}

/// How a fixed holiday moves when it falls on a weekend.
type Moves = fn(Day, u32, u32) -> bool;

fn veterans(x: Day, moves: Moves) -> bool {
    if (1971..1978).contains(&x.y) {
        x.nth(MON, 10, 22..=28)
    } else {
        moves(x, 11, 11)
    }
}

/// Holidays shared by every US calendar here.
fn us_common(x: Day, moves: Moves) -> bool {
    let mondays = x.y >= 1971;
    let washington = if mondays {
        x.nth(MON, 2, 15..=21)
    } else {
        moves(x, 2, 22)
    };
    let memorial = if mondays {
        x.nth(MON, 5, 25..=31)
    } else {
        moves(x, 5, 30)
    };
    x.sunday_moves(1, 1)
        || washington
        || memorial
        // Juneteenth: declared in 2021, observed by markets since 2022
        || (x.y >= 2022 && moves(x, 6, 19))
        || moves(x, 7, 4)
        || x.nth(MON, 9, 1..=7) // Labor Day
        || x.nth(THU, 11, 22..=28) // Thanksgiving
        || moves(x, 12, 25)
}

/// First observed in 1986 by the federal government; QuantLib starts in 1983.
const KING_DAY: i32 = 1986;

fn martin_luther_king(x: Day, since: i32) -> bool {
    x.y >= since && x.nth(MON, 1, 15..=21)
}

fn columbus(x: Day) -> bool {
    x.y >= 1971 && x.nth(MON, 10, 8..=14)
}

/// Days off for federal employees: a Saturday holiday closes the Friday before.
pub(crate) fn us_settlement(x: Day) -> bool {
    us_common(x, Day::nearest)
        || (x.w == FRI && x.on(12, 31))
        || martin_luther_king(x, KING_DAY)
        || columbus(x)
        || veterans(x, Day::nearest)
        || x.is(2021, 6, 18) // Juneteenth, declared the day before
}

/// Federal Reserve Banks: open on the Friday before a Saturday holiday.
pub(crate) fn us_federal_reserve(x: Day) -> bool {
    us_common(x, Day::sunday_moves)
        || martin_luther_king(x, KING_DAY)
        || columbus(x)
        || veterans(x, Day::sunday_moves)
}

pub(crate) fn us_government_bond(x: Day) -> bool {
    us_common(x, Day::nearest)
        || martin_luther_king(x, KING_DAY)
        // Since 1996 the market opens, for a short day, when Good Friday is
        // also the day of the April employment report.
        || (x.good_friday() && (x.y < 1996 || x.d > 7))
        || columbus(x)
        || veterans(x, Day::sunday_moves)
        || x.is(2018, 12, 5) // President Bush's funeral
        || x.is(2012, 10, 30) // Hurricane Sandy
        || x.is(2004, 6, 11) // President Reagan's funeral
}

pub(crate) fn us_sofr(x: Day) -> bool {
    x.good_friday() || us_government_bond(x)
}

pub(crate) fn nyse(x: Day) -> bool {
    us_common(x, Day::nearest)
        || x.good_friday()
        || martin_luther_king(x, 1998)
        // Presidential elections
        || ((x.y <= 1968 || (x.y <= 1980 && x.y % 4 == 0)) && x.nth(TUE, 11, 1..=7))
        // Closed on Wednesdays from June 1968 to clear paperwork
        || (x.y == 1968 && x.w == WED && (x.m, x.d) >= (6, 11))
        || nyse_special(x)
}

/// One-off closings.
fn nyse_special(x: Day) -> bool {
    matches!(
        (x.y, x.m, x.d),
        (2025, 1, 9) // President Carter's funeral
            | (2018, 12, 5) // President Bush's funeral
            | (2012, 10, 29 | 30) // Hurricane Sandy
            | (2007, 1, 2) // President Ford's funeral
            | (2004, 6, 11) // President Reagan's funeral
            | (2001, 9, 11..=14)
            | (1994, 4, 27) // President Nixon's funeral
            | (1985, 9, 27) // Hurricane Gloria
            | (1977, 7, 14) // Blackout
            | (1973, 1, 25) // President Johnson's funeral
            | (1972, 12, 28) // President Truman's funeral
            | (1969, 7, 21) // Lunar exploration
            | (1969, 3, 31) // President Eisenhower's funeral
            | (1969, 2, 10) // Snow
            | (1968, 7, 5) // Day after Independence Day
            | (1968, 4, 9) // Mourning for Martin Luther King Jr.
            | (1963, 11, 25) // President Kennedy's funeral
            | (1961, 5, 29) // Day before Decoration Day
            | (1958, 12, 26) // Day after Christmas
            | (1954 | 1956 | 1965, 12, 24) // Christmas Eve
    )
}

pub(crate) fn toronto(x: Day) -> bool {
    x.weekend_moves(1, 1)
        || (x.y >= 2008 && x.nth(MON, 2, 15..=21)) // Family Day
        || x.good_friday()
        || x.nth(MON, 5, 18..=24) // Victoria Day
        || x.weekend_moves(7, 1) // Canada Day
        || x.nth(MON, 8, 1..=7) // Provincial Holiday
        || x.nth(MON, 9, 1..=7) // Labour Day
        || x.nth(MON, 10, 8..=14) // Thanksgiving
        || x.christmas_pair_moves()
}

pub(crate) fn canada(x: Day) -> bool {
    toronto(x)
        || x.weekend_moves(11, 11) // Remembrance Day
        // National Day for Truth and Reconciliation
        || (x.y >= 2021 && (x.on(9, 30) || x.nth(MON, 10, 1..=2)))
}

pub(crate) fn uk(x: Day) -> bool {
    // Early May, moved to 8 May for the VE Day anniversaries
    let early_may = match x.y {
        1995 | 2020 => x.on(5, 8),
        _ => x.nth(MON, 5, 1..=7),
    };
    // Spring, moved to June with an extra day for the jubilees
    let spring = match x.y {
        2002 => x.on(6, 3) || x.on(6, 4),
        2012 => x.on(6, 4) || x.on(6, 5),
        2022 => x.on(6, 2) || x.on(6, 3),
        _ => x.nth(MON, 5, 25..=31),
    };
    x.weekend_moves(1, 1)
        || x.good_friday()
        || x.easter_monday()
        || early_may
        || spring
        || x.nth(MON, 8, 25..=31)
        || x.christmas_pair_moves()
        || x.is(1999, 12, 31)
        || x.is(2011, 4, 29) // Royal wedding
        || x.is(2022, 9, 19) // The Queen's funeral
        || x.is(2023, 5, 8) // Coronation of King Charles III
}

/// Days on which every German calendar here is closed.
fn german_core(x: Day) -> bool {
    x.on(1, 1)
        || x.good_friday()
        || x.easter_monday()
        || x.on(5, 1)
        || (x.m == 12 && matches!(x.d, 24..=26 | 31))
}

/// A national holiday in 2017 only, for the 500th anniversary.
fn reformation(x: Day) -> bool {
    x.is(2017, 10, 31)
}

/// National business days as the Bundesbank defines them. Regional holidays such
/// as Corpus Christi, which QuantLib includes, do not count.
pub(crate) fn germany(x: Day) -> bool {
    german_core(x)
        || x.ascension()
        || x.whit_monday()
        || (x.y >= 1990 && x.on(10, 3))
        || reformation(x)
}

/// Frankfurt and Xetra, which for some years also closed on Whit Monday and
/// German Unity Day. QuantLib leaves out both, and New Year's Eve.
pub(crate) fn frankfurt(x: Day) -> bool {
    german_core(x)
        || ((2015..=2021).contains(&x.y) && x.whit_monday())
        || ((2014..=2021).contains(&x.y) && x.on(10, 3))
        || reformation(x)
}

pub(crate) fn eurex(x: Day) -> bool {
    german_core(x) || x.is(2015, 5, 25) // Whit Monday, that year only
}

/// Stuttgart. QuantLib closes it on Whit Monday but not on New Year's Eve.
pub(crate) fn euwax(x: Day) -> bool {
    german_core(x)
}

/// French public holidays, not QuantLib's, which fix Ascension on 10 May and
/// Whit Monday on 21 May. Good Friday is a holiday only in Alsace-Moselle.
pub(crate) fn france(x: Day) -> bool {
    let labour = x.y >= 1947 && x.on(5, 1);
    // Victory in Europe: abolished in 1959 and restored by a law of 1981
    let victory = (matches!(x.y, 1953..=1958) || x.y >= 1982) && x.on(5, 8);
    let armistice = x.y >= 1922 && x.on(11, 11);
    x.easter_monday()
        || x.ascension()
        || x.whit_monday()
        || labour
        || victory
        || armistice
        || matches!((x.m, x.d), (1 | 11, 1) | (7, 14) | (8, 15) | (12, 25))
}

/// Euronext Paris. It trades for half a day on 24 and 31 December, when QuantLib
/// has it closed.
pub(crate) fn paris(x: Day) -> bool {
    x.on(1, 1) || x.good_friday() || x.easter_monday() || x.on(5, 1) || x.on(12, 25) || x.on(12, 26)
}

pub(crate) fn switzerland(x: Day) -> bool {
    x.good_friday()
        || x.easter_monday()
        || x.ascension()
        || x.whit_monday()
        || matches!((x.m, x.d), (1, 1 | 2) | (5 | 8, 1) | (12, 25 | 26))
}

/// Day of the month of an equinox, given its time in 2000.
///
/// QuantLib miscounts leap years before 2000 and after 2100. The government
/// announces each date a year ahead, so later ones are estimates.
fn equinox(year: i32, in_2000: f64) -> u32 {
    let leap_days = |y: i32| y / 4 - y / 100 + y / 400;
    let drift = 0.242194 * f64::from(year - 2000);
    (in_2000 + drift - f64::from(leap_days(year) - leap_days(2000))) as u32
}

/// National holidays and bank holidays.
pub(crate) fn japan(x: Day) -> bool {
    let y = x.y;
    let vernal = equinox(y, 20.686_98);
    let autumnal = equinox(y, 23.092_68);
    // Since 12 April 1973 a Sunday holiday moves to Monday.
    let substitutes = (y, x.m, x.d) >= (1973, 4, 12);
    let day = |m, d| {
        if substitutes {
            x.sunday_moves(m, d)
        } else {
            x.on(m, d)
        }
    };
    // The Tokyo Olympics moved three holidays in 2020 and 2021.
    let olympics = matches!(y, 2020 | 2021);
    match x.m {
        1 => {
            x.d <= 3
                || if y >= 2000 {
                    x.nth(MON, 1, 8..=14) // Coming of Age Day
                } else {
                    day(1, 15)
                }
        }
        // National Foundation Day; Emperor's Birthday (Naruhito)
        2 => (y >= 1967 && day(2, 11)) || (y >= 2020 && day(2, 23)) || x.is(1989, 2, 24),
        3 => day(3, vernal),
        4 => day(4, 29) || x.is(1959, 4, 10) || x.is(2019, 4, 30),
        5 => {
            x.d == 3
                || x.d == 5
                // Between two holidays, a holiday itself since 1986
                || (x.d == 4 && (y >= 1986 || (substitutes && x.w == MON)))
                // For 5 May on a Sunday and, since 2007, 3 or 4 May
                || (x.d == 6 && ((substitutes && x.w == MON) || (y >= 2007 && x.w <= WED)))
                || (y == 2019 && x.d <= 2)
        }
        6 => x.is(1993, 6, 9),
        7 => match y {
            2020 => x.d == 23 || x.d == 24,
            2021 => x.d == 22 || x.d == 23,
            2003.. => x.nth(MON, 7, 15..=21), // Marine Day
            1996.. => day(7, 20),
            _ => false,
        },
        8 => match y {
            2020 => x.d == 10,
            2021 => x.d == 9,
            2016.. => day(8, 11), // Mountain Day
            _ => false,
        },
        9 => {
            let aged = if y >= 2003 {
                // Respect for the Aged Day, and a single day between it and
                // the equinox
                x.nth(MON, 9, 15..=21) || (x.nth(TUE, 9, 16..=22) && x.d + 1 == autumnal)
            } else {
                y >= 1966 && day(9, 15)
            };
            aged || day(9, autumnal)
        }
        10 => {
            let sports = if y >= 2000 {
                !olympics && x.nth(MON, 10, 8..=14)
            } else {
                y >= 1966 && day(10, 10)
            };
            sports || x.is(2019, 10, 22)
        }
        // Culture Day; Labour Thanksgiving Day
        11 => day(11, 3) || day(11, 23) || x.is(1990, 11, 12),
        // Emperor's Birthday (Akihito); bank holiday
        _ => ((1989..2019).contains(&y) && day(12, 23)) || x.d == 31,
    }
}
