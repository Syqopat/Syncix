//! Where a mesh is cut.
//!
//! Every face counts as the triangles it becomes. The faces are sorted along the longest
//! side of their bounds and cut where the running count reaches the right share, then each
//! half is cut again until every piece fits: 100,000 triangles under a 20,000 limit become
//! five pieces, not eight. The same plan Poligoneer makes.

/// The faces of each piece, as indices into `centroids` and `weights`.
pub fn plan_pieces(centroids: &[[f32; 3]], weights: &[u32], limit: u32) -> Result<Vec<Vec<usize>>, String> {
    if limit < 1 {
        return Err("The triangle limit must be at least 1.".to_string());
    }
    if centroids.len() != weights.len() {
        return Err("Every face needs a centroid and a weight.".to_string());
    }
    if let Some(weight) = weights.iter().find(|w| **w > limit) {
        return Err(format!(
            "A single face has {} triangles, more than the limit of {}.",
            weight, limit
        ));
    }
    if weights.is_empty() {
        return Ok(Vec::new());
    }

    let mut pieces = Vec::new();
    let mut pending = vec![(0..weights.len()).collect::<Vec<_>>()];
    while let Some(indices) = pending.pop() {
        let total: u64 = indices.iter().map(|i| weights[*i] as u64).sum();
        if total <= limit as u64 {
            pieces.push(indices);
            continue;
        }
        let count = total.div_ceil(limit as u64);
        let axis = longest_axis(centroids, &indices);
        let mut ordered = indices;
        ordered.sort_by(|a, b| {
            centroids[*a][axis]
                .total_cmp(&centroids[*b][axis])
                .then(a.cmp(b))
        });
        let target = total as f64 * (count / 2) as f64 / count as f64;
        let cut = cut_position(&ordered, weights, target);
        let upper = ordered.split_off(cut);
        pending.push(upper);
        pending.push(ordered);
    }
    Ok(pieces)
}

pub fn triangles_in(pieces: &[Vec<usize>], weights: &[u32]) -> Vec<u64> {
    pieces
        .iter()
        .map(|piece| piece.iter().map(|i| weights[*i] as u64).sum())
        .collect()
}

fn longest_axis(centroids: &[[f32; 3]], indices: &[usize]) -> usize {
    let mut lows = [f32::INFINITY; 3];
    let mut highs = [f32::NEG_INFINITY; 3];
    for index in indices {
        for axis in 0..3 {
            lows[axis] = lows[axis].min(centroids[*index][axis]);
            highs[axis] = highs[axis].max(centroids[*index][axis]);
        }
    }
    let spans = [highs[0] - lows[0], highs[1] - lows[1], highs[2] - lows[2]];
    let mut best = 0;
    for axis in 1..3 {
        if spans[axis] > spans[best] {
            best = axis;
        }
    }
    best
}

fn cut_position(ordered: &[usize], weights: &[u32], target: f64) -> usize {
    let mut running = 0u64;
    for (position, index) in ordered.iter().enumerate() {
        if position > 0 && (running + weights[*index] as u64) as f64 > target {
            return position;
        }
        running += weights[*index] as u64;
    }
    ordered.len() - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(count: usize) -> Vec<[f32; 3]> {
        (0..count).map(|i| [i as f32, 0.0, 0.0]).collect()
    }

    #[test]
    fn a_mesh_under_the_limit_stays_whole() {
        let pieces = plan_pieces(&line(10), &[1; 10], 10).unwrap();
        assert_eq!(pieces.len(), 1);
    }

    #[test]
    fn as_few_pieces_as_the_limit_allows() {
        let weights = vec![1; 100_000];
        let pieces = plan_pieces(&line(100_000), &weights, 20_000).unwrap();
        assert_eq!(pieces.len(), 5);
        assert!(triangles_in(&pieces, &weights).iter().all(|t| *t <= 20_000));
        assert_eq!(triangles_in(&pieces, &weights).iter().sum::<u64>(), 100_000);
    }

    #[test]
    fn the_same_shares_as_poligoneer() {
        let weights = vec![1; 100_488];
        let pieces = plan_pieces(&line(100_488), &weights, 20_000).unwrap();
        assert_eq!(triangles_in(&pieces, &weights), vec![16_748; 6]);
    }

    #[test]
    fn pieces_follow_the_longest_side() {
        let centroids: Vec<[f32; 3]> = (0..40).map(|i| [0.0, i as f32, 0.0]).collect();
        let pieces = plan_pieces(&centroids, &[1; 40], 20).unwrap();
        let mut low = pieces.iter().find(|p| p.contains(&0)).unwrap().clone();
        low.sort();
        assert_eq!(low, (0..20).collect::<Vec<_>>());
    }

    #[test]
    fn a_face_over_the_limit_is_refused() {
        assert!(plan_pieces(&line(2), &[1, 30], 20).is_err());
    }
}
