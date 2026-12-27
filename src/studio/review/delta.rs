//! Build unified hunks from the two verified images without invoking Git
//! or saving plaintext copies of the user's files in a temporary directory.
use super::{Diff, Kind};
use crate::rewind::files::Pair;

const CONTEXT: usize = 3;

// Bounded Myers edit search. The trace grows with the number of edits,
// independent of the file length. A very large rewrite gets a limited preview.
fn matches(a: &[&str], b: &[&str]) -> Option<Vec<(usize, usize)>> {
    if a.is_empty() || b.is_empty() {
        return Some(Vec::new());
    }
    let mut trace = Vec::<Vec<usize>>::new();
    let mut comparisons = 2_000_000usize;
    for d in 0..=(a.len() + b.len()).min(1024) {
        let mut next = Vec::with_capacity(d + 1);
        for slot in 0..=d {
            let mut x = if d == 0 {
                0
            } else {
                let prev = &trace[d - 1];
                if slot == 0 || (slot < d && prev[slot - 1] < prev[slot]) {
                    prev[slot]
                } else {
                    prev[slot - 1] + 1
                }
            };
            let mut y = x + d - 2 * slot;
            while x < a.len() && y < b.len() && a[x] == b[y] {
                comparisons = comparisons.checked_sub(1)?;
                x += 1;
                y += 1;
            }
            if x == a.len() && y == b.len() {
                let mut pairs = Vec::new();
                let mut k = slot;
                for depth in (1..=d).rev() {
                    let prev = &trace[depth - 1];
                    let deletion = k > 0 && (k == depth || prev[k - 1] >= prev[k]);
                    k -= usize::from(deletion);
                    let px = prev[k];
                    let py = px + (depth - 1) - 2 * k;
                    while x > px && y > py {
                        x -= 1;
                        y -= 1;
                        pairs.push((x, y));
                    }
                    x = px;
                    y = py;
                }
                while x > 0 && y > 0 {
                    x -= 1;
                    y -= 1;
                    pairs.push((x, y));
                }
                pairs.reverse();
                return Some(pairs);
            }
            next.push(x);
        }
        trace.push(next);
    }
    None
}

#[derive(Clone, Copy)]
struct Line {
    old: usize,
    new: usize,
    mark: char,
}

pub(super) fn build(pair: Pair) -> Diff {
    let mut file = Diff::new(pair.path.to_string_lossy().replace('\\', "/"));
    file.kind = match (&pair.before, &pair.after) {
        (None, Some(_)) => Kind::Added,
        (Some(_), None) => Kind::Deleted,
        _ => Kind::Modified,
    };
    let a = pair
        .before
        .as_deref()
        .unwrap_or_default()
        .split_inclusive('\n')
        .collect::<Vec<_>>();
    let b = pair
        .after
        .as_deref()
        .unwrap_or_default()
        .split_inclusive('\n')
        .collect::<Vec<_>>();
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a_end, b_end) = (a.len() - end, b.len() - end);
    if start == a_end && start == b_end {
        return file;
    }
    let Some(pairs) = matches(&a[start..a_end], &b[start..b_end]) else {
        // Do not claim the entire middle as changed if we cannot prove it.
        file.trimmed = true;
        file.unknown = true;
        return file;
    };
    file.added = b_end - start - pairs.len();
    file.removed = a_end - start - pairs.len();
    let mut changes = Vec::new();
    let (mut x, mut y) = (start.saturating_sub(CONTEXT), start.saturating_sub(CONTEXT));
    let mut emit = |old: usize, new: usize, mark: char| {
        if changes.len() < 100_000 {
            changes.push(Line { old, new, mark })
        }
    };
    while x < start {
        emit(x, y, ' ');
        x += 1;
        y += 1;
    }
    for (nx, ny) in pairs
        .into_iter()
        .map(|(i, j)| (start + i, start + j))
        .chain([(a_end, b_end)])
    {
        while x < nx {
            emit(x, y, '-');
            x += 1;
        }
        while y < ny {
            emit(x, y, '+');
            y += 1;
        }
        if x < a_end && y < b_end {
            emit(x, y, ' ');
            x += 1;
            y += 1;
        }
    }
    for _ in 0..end.min(CONTEXT) {
        emit(x, y, ' ');
        x += 1;
        y += 1;
    }
    let totals = (file.added, file.removed);
    file.added = 0;
    file.removed = 0;
    let mut pos = 0;
    while pos < changes.len() {
        let Some(first) = changes[pos..].iter().position(|r| r.mark != ' ') else {
            break;
        };
        let begin = (first + pos).saturating_sub(CONTEXT);
        let mut last = first + pos;
        let mut cursor = last + 1;
        while cursor < changes.len() && cursor <= last + 1 + 2 * CONTEXT {
            if changes[cursor].mark != ' ' {
                last = cursor
            }
            cursor += 1;
        }
        pos = (last + 1 + CONTEXT).min(changes.len());
        let lines = &changes[begin..pos];
        let (old, new) = (lines[0].old, lines[0].new);
        let n_old = lines.iter().filter(|r| r.mark != '+').count();
        let n_new = lines.iter().filter(|r| r.mark != '-').count();
        file.push(
            0,
            &format!(
                "@@ -{},{n_old} +{},{n_new} @@",
                old + usize::from(n_old > 0),
                new + usize::from(n_new > 0)
            ),
        );
        for r in lines {
            let raw = if r.mark == '-' { a[r.old] } else { b[r.new] };
            let text = raw.strip_suffix('\n').unwrap_or(raw);
            let text = text.strip_suffix('\r').unwrap_or(text);
            file.push_line(r.old + 1, r.new + 1, &format!("{}{text}", r.mark));
            if !raw.ends_with('\n') {
                file.push(0, "∅ ↵");
            }
            if file.trimmed {
                break;
            }
        }
        if file.trimmed {
            break;
        }
    }
    file.trimmed |= totals != (file.added, file.removed);
    (file.added, file.removed) = totals;
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(old: Option<&str>, new: Option<&str>) -> Diff {
        build(Pair {
            path: "source.rs".into(),
            before: old.map(Into::into),
            after: new.map(Into::into),
        })
    }

    #[test]
    fn separate_hunks_do_not_claim_unchanged_intervening_lines() {
        let before = (0..30).map(|n| format!("line {n}\n")).collect::<String>();
        let after = before
            .replace("line 2\n", "replaced\n")
            .replace("line 20\n", "inserted\nline 20\n");
        let f = diff(Some(&before), Some(&after));
        assert_eq!((f.added, f.removed), (2, 1));
        assert_eq!(
            f.lines.iter().filter(|r| r.body.starts_with("@@")).count(),
            2
        );
        assert!(!f.lines.iter().any(|r| r.body.contains("line 12")));
        let r = f.lines.iter().find(|r| r.body == "+inserted").unwrap();
        assert_eq!((r.old, r.new), (None, Some(21)));
        assert_eq!(diff(None, Some("")).kind, Kind::Added);
        assert_eq!(diff(Some(""), None).kind, Kind::Deleted);
        assert_eq!(diff(Some("no LF"), Some("no LF\n")).added, 1);
    }

    #[test]
    fn bounded_diff_handles_repeated_lines_and_one_sided_changes() {
        for bits_a in 1..64usize {
            let sequence = |mut bits: usize| {
                let mut s = vec![];
                while bits > 1 {
                    s.push(if bits & 1 == 0 { "a" } else { "b" });
                    bits >>= 1
                }
                s
            };
            let a = sequence(bits_a);
            for bits_b in 1..64usize {
                let b = sequence(bits_b);
                let pairs = matches(&a, &b).unwrap();
                let mut lengths = vec![vec![0; b.len() + 1]; a.len() + 1];
                for i in 0..a.len() {
                    for j in 0..b.len() {
                        lengths[i + 1][j + 1] = if a[i] == b[j] {
                            1 + lengths[i][j]
                        } else {
                            lengths[i + 1][j].max(lengths[i][j + 1])
                        };
                    }
                }
                assert_eq!(pairs.len(), lengths[a.len()][b.len()]);
                assert!(pairs.iter().all(|&(i, j)| a[i] == b[j]));
                assert!(pairs.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
            }
        }
    }
}
