// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Correlations between underlyings.

use std::collections::BTreeMap;

use oxi_ito_math::symmetric_eigen;

use crate::{Error, Result};

/// Correlations by both names, stored in both orders.
#[derive(Debug, Clone, Default)]
pub(crate) struct Correlations(BTreeMap<String, BTreeMap<String, f64>>);

/// How far below zero an eigenvalue can be from rounding alone.
const ROUNDING: f64 = 1e-10;

impl Correlations {
    pub(crate) fn get(&self, first: &str, second: &str) -> Option<f64> {
        if first == second {
            return Some(1.0);
        }
        self.0.get(first)?.get(second).copied()
    }

    /// Every pair once, in alphabetical order.
    pub(crate) fn pairs(&self) -> impl Iterator<Item = (&str, &str, f64)> {
        self.0.iter().flat_map(|(first, others)| {
            let later = others.iter().filter(move |(second, _)| *second > first);
            later.map(move |(second, &value)| (first.as_str(), second.as_str(), value))
        })
    }

    /// Adds correlations, replacing any for the same pairs.
    pub(crate) fn with(&self, pairs: &[(&str, &str, f64)]) -> Result<Self> {
        let mut result = self.clone();
        for &(first, second, value) in pairs {
            if first == second {
                return Err(Error::invalid(format!(
                    "the correlation of {first:?} with itself is always 1"
                )));
            }
            if !(-1.0..=1.0).contains(&value) {
                return Err(Error::invalid(format!(
                    "a correlation must be between -1 and 1, got {value} for {first:?} and \
                     {second:?}"
                )));
            }
            for (a, b) in [(first, second), (second, first)] {
                result
                    .0
                    .entry(a.to_owned())
                    .or_default()
                    .insert(b.to_owned(), value);
            }
        }
        result.check()?;
        Ok(result)
    }

    /// Looks at each group of names of which all correlations are known.
    fn check(&self) -> Result<()> {
        let names: Vec<&str> = self.0.keys().map(String::as_str).collect();
        self.visit(&mut Vec::new(), names, Vec::new())
    }

    /// Finds the largest such groups, by the method of Bron and Kerbosch. All names in
    /// `open` and `done` are known with all in `group`.
    fn visit<'a>(
        &'a self,
        group: &mut Vec<&'a str>,
        mut open: Vec<&'a str>,
        mut done: Vec<&'a str>,
    ) -> Result<()> {
        if open.is_empty() && done.is_empty() {
            return self.check_group(group);
        }
        let known = |a: &str, b: &str| a != b && self.get(a, b).is_some();
        let near = |a: &str| open.iter().filter(|b| known(a, b)).count();
        // Groups without the best connected name also show up without this detour.
        let pivot = open.iter().chain(&done).max_by_key(|a| near(a));
        let Some(&pivot) = pivot else { return Ok(()) };
        let next: Vec<&str> = open.iter().copied().filter(|a| !known(pivot, a)).collect();
        for name in next {
            let keep = |from: &[&'a str]| from.iter().copied().filter(|b| known(name, b)).collect();
            let (inner, seen) = (keep(&open), keep(&done));
            group.push(name);
            self.visit(group, inner, seen)?;
            group.pop();
            open.retain(|&b| b != name);
            done.push(name);
        }
        Ok(())
    }

    fn check_group(&self, group: &[&str]) -> Result<()> {
        if group.len() < 3 {
            return Ok(());
        }
        let mut names = group.to_vec();
        names.sort_unstable();
        let get = |a: &str, b: &str| self.get(a, b).unwrap_or_default();
        let matrix: Vec<f64> = names
            .iter()
            .flat_map(|a| names.iter().map(|b| get(a, b)))
            .collect();
        let found = symmetric_eigen(&matrix);
        let Some((least, vector)) = found
            .last()
            .filter(|f| f.0 < -ROUNDING * names.len() as f64)
        else {
            return Ok(());
        };
        // Those that hardly take part would only distract.
        let involved: Vec<&str> = (names.iter().zip(vector))
            .filter(|(_, x)| x.abs() > 0.05)
            .map(|(name, _)| *name)
            .collect();
        Err(Error::invalid(format!(
            "no prices can have these correlations between {}: a mix of them would have a \
             variance of {least:.2e}",
            involved.join(", ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_are_checked_as_soon_as_they_are_known() {
        let start = Correlations::default();
        let two = start.with(&[("A", "B", 0.9), ("B", "C", 0.9)]).unwrap();
        // Nothing is known of A and C yet.
        assert_eq!(two.get("A", "C"), None);
        assert_eq!(two.get("C", "B"), Some(0.9));
        let error = two.with(&[("C", "A", 0.5)]).unwrap_err().to_string();
        assert!(error.contains("A, B, C"), "{error}");
        // The least possible value is 0.62.
        assert!(two.with(&[("A", "C", 0.619)]).is_err());
        let three = two.with(&[("A", "C", 0.62)]).unwrap();
        assert_eq!(three.pairs().count(), 3);
        // Other names that are known with some only do not matter.
        let more = three.with(&[("D", "A", -1.0), ("E", "B", 0.0)]).unwrap();
        assert!(more.with(&[("D", "B", 0.9)]).is_err());
        assert!(more.with(&[("D", "B", -0.9)]).is_ok());
    }

    #[test]
    fn limits_are_allowed() {
        let start = Correlations::default();
        let all = [("A", "B", 1.0), ("B", "C", -1.0), ("A", "C", -1.0)];
        assert!(start.with(&all).is_ok());
        assert!(start.with(&[("A", "A", 1.0)]).is_err());
        assert!(start.with(&[("A", "B", 1.0 + 1e-12)]).is_err());
        assert!(start.with(&[("A", "B", f64::NAN)]).is_err());
    }
}
