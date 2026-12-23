//! A three-way merge by lines for the tests that merge two clones. Taken from the helper US-L1-17
//! wrote in `adopt.rs` (branch `feat/l1-17-adopt`), moved here so that there is one copy.

/// A three-way merge by lines, as a line-based `git merge` does it: each side is its changes to
/// `base`, and two changes that overlap or touch and differ are a conflict.
pub fn merge3(base: &str, ours: &str, theirs: &str) -> Result<String, String> {
    let lines = |s: &str| s.split_inclusive('\n').map(str::to_string).collect::<Vec<_>>();
    let base = lines(base);
    // Changes as (start, end, replacement) over `base`, from a longest common subsequence.
    let changes = |side: Vec<String>| {
        let (n, m) = (base.len(), side.len());
        let mut len = vec![vec![0usize; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                len[i][j] = if base[i] == side[j] { len[i + 1][j + 1] + 1 } else { len[i + 1][j].max(len[i][j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        let mut out: Vec<(usize, usize, Vec<String>)> = Vec::new();
        let mut open: Option<(usize, Vec<String>)> = None;
        while i < n || j < m {
            if i < n && j < m && base[i] == side[j] {
                if let Some((s, r)) = open.take() {
                    out.push((s, i, r));
                }
                i += 1;
                j += 1;
            } else if j < m && (i == n || len[i][j + 1] >= len[i + 1][j]) {
                open.get_or_insert((i, Vec::new())).1.push(side[j].clone());
                j += 1;
            } else {
                open.get_or_insert((i, Vec::new()));
                i += 1;
            }
        }
        if let Some((s, r)) = open {
            out.push((s, i, r));
        }
        out
    };
    let mut all = changes(lines(ours));
    for t in changes(lines(theirs)) {
        if all.contains(&t) {
            continue;
        }
        if all.iter().any(|a| a.0 <= t.1 && t.0 <= a.1) {
            return Err(format!("conflict at base lines {}..{}", t.0, t.1));
        }
        all.push(t);
    }
    all.sort();
    let mut out = String::new();
    let mut at = 0;
    for (start, end, repl) in all {
        base[at..start].iter().for_each(|l| out.push_str(l));
        repl.iter().for_each(|l| out.push_str(l));
        at = end;
    }
    base[at..].iter().for_each(|l| out.push_str(l));
    Ok(out)
}
