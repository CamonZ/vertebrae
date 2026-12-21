pub fn page_bounds(end: usize, limit: usize) -> (usize, bool) {
    let start = end.saturating_sub(limit);
    (start, start > 0)
}
