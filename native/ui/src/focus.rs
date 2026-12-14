//! Focus engine for grids and lists. Moves inside a grid return None at an edge so the parent screen
//! can hand focus to a neighbour (sidebar on the left, chip row above, and so on).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir { Up, Down, Left, Right }

/// Move in a row-major grid of len items with cols columns. None means "left the grid" in that direction.
pub fn grid(idx: usize, cols: usize, len: usize, d: Dir) -> Option<usize> {
    if len == 0 || cols == 0 { return None; }
    let (r, c) = (idx / cols, idx % cols);
    let rows = (len + cols - 1) / cols;
    match d {
        Dir::Left => if c == 0 { None } else { Some(idx - 1) },
        Dir::Right => if c + 1 >= cols || idx + 1 >= len { None } else { Some(idx + 1) },
        Dir::Up => if r == 0 { None } else { Some(idx - cols) },
        Dir::Down => if r + 1 >= rows { None } else { Some((idx + cols).min(len - 1)) },
    }
}

/// First visible row so that the focused row stays on screen (scrolls one row at a time).
pub fn scroll_row(first: usize, focus_row: usize, visible_rows: usize) -> usize {
    if focus_row < first { focus_row } else if focus_row >= first + visible_rows { focus_row + 1 - visible_rows } else { first }
}

/// Move between items laid out in rows (sections may start new rows). rows[i]/cols[i] give item i's cell.
/// Up/Down pick the item in the adjacent row with the closest column.
pub fn rows_move(rows: &[usize], cols: &[usize], idx: usize, d: Dir) -> Option<usize> {
    let (r, c) = (*rows.get(idx)?, cols[idx]);
    match d {
        Dir::Left => (0..rows.len()).filter(|&i| rows[i] == r && cols[i] + 1 == c).next(),
        Dir::Right => (0..rows.len()).filter(|&i| rows[i] == r && cols[i] == c + 1).next(),
        Dir::Up | Dir::Down => {
            let target = if d == Dir::Up { if r == 0 { return None; } (0..r).rev().find(|t| rows.contains(t))? } else { *rows.iter().filter(|&&x| x > r).min()? };
            (0..rows.len()).filter(|&i| rows[i] == target).min_by_key(|&i| (cols[i] as i64 - c as i64).abs())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grid_edges() {
        // 4 columns, 10 items: rows 0..3 (last row has 2)
        assert_eq!(grid(0, 4, 10, Dir::Left), None);
        assert_eq!(grid(0, 4, 10, Dir::Up), None);
        assert_eq!(grid(3, 4, 10, Dir::Right), None);
        assert_eq!(grid(5, 4, 10, Dir::Down), Some(9));
        assert_eq!(grid(7, 4, 10, Dir::Down), Some(9)); // clamps into the short last row
        assert_eq!(grid(9, 4, 10, Dir::Right), None);
        assert_eq!(grid(9, 4, 10, Dir::Down), None);
    }
    #[test]
    fn sections() {
        // live: 3 items in row 0; offline: 2 items starting row 1
        let rows = [0, 0, 0, 1, 1];
        let cols = [0, 1, 2, 0, 1];
        assert_eq!(rows_move(&rows, &cols, 2, Dir::Down), Some(4));
        assert_eq!(rows_move(&rows, &cols, 3, Dir::Up), Some(0));
        assert_eq!(rows_move(&rows, &cols, 4, Dir::Right), None);
        assert_eq!(rows_move(&rows, &cols, 0, Dir::Left), None);
    }
    #[test]
    fn scrolling() {
        assert_eq!(scroll_row(0, 2, 2), 1);
        assert_eq!(scroll_row(3, 1, 2), 1);
        assert_eq!(scroll_row(1, 2, 2), 1);
    }
}
