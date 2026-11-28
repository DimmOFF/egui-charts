//! A line diff for the version history window: which lines of an older and a newer source stand
//! on one row of the side-by-side view, and which of the two a row belongs to.
//!
//! This file depends on `std` only, so it is tested without egui.

/// How a row of the side-by-side view reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The same line in both sources.
    Same,
    /// A line the newer source replaced.
    Changed,
    /// A line only the older source has.
    Removed,
    /// A line only the newer source has.
    Added,
}

/// One row: the 0-based line of the older source on the left, of the newer one on the right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub kind: Kind,
}

/// The rows that align the two sources, line for line.
///
/// The lines the two ends share are matched first, then the middle by a longest common
/// subsequence, so an edited line shows as one changed row rather than a removed block followed
/// by an added one.
pub fn rows(old: &str, new: &str) -> Vec<Row> {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let prefix = old
        .iter()
        .zip(&new)
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut rows = Vec::with_capacity(old.len().max(new.len()));
    for at in 0..prefix {
        rows.push(Row {
            left: Some(at),
            right: Some(at),
            kind: Kind::Same,
        });
    }
    push_changes(
        &mut rows,
        &old[prefix..old.len() - suffix],
        &new[prefix..new.len() - suffix],
        prefix,
        prefix,
    );
    for at in 0..suffix {
        rows.push(Row {
            left: Some(old.len() - suffix + at),
            right: Some(new.len() - suffix + at),
            kind: Kind::Same,
        });
    }
    rows
}

/// Rows of a million cells keep the table under a few megabytes; past that a rewritten block is
/// paired line by line, which is what a reader sees anyway.
const CELLS: usize = 4_000_000;

fn push_changes(rows: &mut Vec<Row>, old: &[&str], new: &[&str], old_at: usize, new_at: usize) {
    let mut pairs = matches(old, new);
    pairs.push((old.len(), new.len()));
    let (mut i, mut j) = (0, 0);
    for (oi, nj) in pairs {
        let removed = oi - i;
        let added = nj - j;
        let paired = removed.min(added);
        for at in 0..paired {
            rows.push(Row {
                left: Some(old_at + i + at),
                right: Some(new_at + j + at),
                kind: Kind::Changed,
            });
        }
        for at in paired..removed {
            rows.push(Row {
                left: Some(old_at + i + at),
                right: None,
                kind: Kind::Removed,
            });
        }
        for at in paired..added {
            rows.push(Row {
                left: None,
                right: Some(new_at + j + at),
                kind: Kind::Added,
            });
        }
        if oi < old.len() {
            rows.push(Row {
                left: Some(old_at + oi),
                right: Some(new_at + nj),
                kind: Kind::Same,
            });
        }
        i = oi + 1;
        j = nj + 1;
    }
}

/// The line pairs a longest common subsequence keeps, oldest first.
fn matches(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    let (n, m) = (old.len(), new.len());
    if n.saturating_mul(m) > CELLS {
        return Vec::new();
    }
    let width = m + 1;
    let mut table = vec![0u32; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i * width + j] = if old[i] == new[j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if old[i] == new[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::{Kind, Row, rows};

    fn kinds(rows: &[Row]) -> Vec<Kind> {
        rows.iter().map(|row| row.kind).collect()
    }

    #[test]
    fn identical_sources_are_all_the_same() {
        let rows = rows("a\nb\nc", "a\nb\nc");
        assert_eq!(kinds(&rows), vec![Kind::Same; 3]);
        assert_eq!(rows[2].left, Some(2));
        assert_eq!(rows[2].right, Some(2));
    }

    /// The everyday case: a save that edits one line of a long script.
    #[test]
    fn an_edited_line_is_one_changed_row() {
        let old = "//@version=6\nindicator(\"A\")\nplot(close)";
        let new = "//@version=6\nindicator(\"B\")\nplot(close)";
        let rows = rows(old, new);
        assert_eq!(
            kinds(&rows),
            vec![Kind::Same, Kind::Changed, Kind::Same]
        );
        assert_eq!((rows[1].left, rows[1].right), (Some(1), Some(1)));
    }

    #[test]
    fn an_added_line_takes_the_right_side_only() {
        let rows = rows("a\nb", "a\nb\nc");
        assert_eq!(kinds(&rows), vec![Kind::Same, Kind::Same, Kind::Added]);
        assert_eq!(rows[2].left, None);
        assert_eq!(rows[2].right, Some(2));
    }

    #[test]
    fn a_removed_line_takes_the_left_side_only() {
        let rows = rows("a\nb\nc", "a\nc");
        assert_eq!(
            kinds(&rows),
            vec![Kind::Same, Kind::Removed, Kind::Same]
        );
        assert_eq!(rows[1].left, Some(1));
        assert_eq!(rows[1].right, None);
    }

    #[test]
    fn a_grown_block_pairs_its_lines_and_keeps_the_extra() {
        let rows = rows("x\na\nb\ny", "x\na\nb\nc\ny");
        assert_eq!(
            kinds(&rows),
            vec![
                Kind::Same,
                Kind::Same,
                Kind::Same,
                Kind::Added,
                Kind::Same
            ]
        );
    }

    #[test]
    fn an_empty_older_source_is_all_added() {
        let rows = rows("", "a\nb");
        assert_eq!(kinds(&rows), vec![Kind::Added, Kind::Added]);
        assert!(rows.iter().all(|row| row.left.is_none()));
    }

    #[test]
    fn a_rewritten_block_that_exceeds_the_table_is_paired_by_line() {
        let old: String = (0..3000).map(|at| format!("old {at}\n")).collect();
        let new: String = (0..3000).map(|at| format!("new {at}\n")).collect();
        let rows = rows(&old, &new);
        assert_eq!(rows.len(), 3000);
        assert!(rows.iter().all(|row| row.kind == Kind::Changed));
        assert_eq!((rows[2999].left, rows[2999].right), (Some(2999), Some(2999)));
    }

    #[test]
    fn the_rows_cover_every_line_of_both_sources() {
        let old = "a\nb\nc\nd\ne\nf";
        let new = "a\nc\nB\ne\nf\ng";
        let rows = rows(old, new);
        let left: Vec<usize> = rows.iter().filter_map(|row| row.left).collect();
        let right: Vec<usize> = rows.iter().filter_map(|row| row.right).collect();
        assert_eq!(left, (0..6).collect::<Vec<_>>());
        assert_eq!(right, (0..6).collect::<Vec<_>>());
    }
}
