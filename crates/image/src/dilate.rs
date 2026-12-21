//! UV padding (dilation): extend island texels into the gutter so that filtering and mipmapping
//! never pull in undefined texels.

/// For every texel, the index of the nearest covered texel (jump flooding, O(n log n), rows in
/// parallel); `u32::MAX` everywhere when nothing is covered. Use it to pad several images that share
/// one coverage with [`apply_nearest`].
pub fn nearest_covered(width: usize, height: usize, covered: &[bool]) -> Vec<u32> {
    use rayon::prelude::*;
    let n = width * height;
    assert_eq!(covered.len(), n);
    const NONE: u32 = u32::MAX;
    if !covered.iter().any(|&c| c) {
        return vec![NONE; n];
    }
    if width > 0xffff || height > 0xffff {
        return nearest_covered_reference(width, height, covered);
    }
    // Seeds are stored as packed coordinates (`y << 16 | x`) while flooding, so a distance needs no
    // division by the width (the old index form divided twice per neighbour: most of the time).
    // Same neighbours in the same order with the same strict `<`: the same nearest texel.
    let pack = |i: usize| ((i / width) << 16 | (i % width)) as u32;
    let mut seed: Vec<u32> = (0..n).into_par_iter().map(|i| if covered[i] { pack(i) } else { NONE }).collect();
    let mut next = vec![NONE; n];
    let mut step = (width.max(height).next_power_of_two() / 2).max(1);
    loop {
        let src = &seed;
        next.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
            let (yi, st) = (y as i64, step as i64);
            for (x, out) in row.iter_mut().enumerate() {
                let xi = x as i64;
                let d2 = |s: u32| -> u64 {
                    let (dx, dy) = (xi - (s & 0xffff) as i64, yi - (s >> 16) as i64);
                    (dx * dx + dy * dy) as u64
                };
                let mut best = src[y * width + x];
                let mut best_d = if best == NONE { u64::MAX } else { d2(best) };
                for dy in [-1i64, 0, 1] {
                    let ny = yi + dy * st;
                    if ny < 0 || ny >= height as i64 {
                        continue;
                    }
                    let base = ny as usize * width;
                    for dx in [-1i64, 0, 1] {
                        let nx = xi + dx * st;
                        if nx < 0 || nx >= width as i64 {
                            continue;
                        }
                        let s = src[base + nx as usize];
                        if s != NONE {
                            let d = d2(s);
                            if d < best_d {
                                best_d = d;
                                best = s;
                            }
                        }
                    }
                }
                *out = best;
            }
        });
        std::mem::swap(&mut seed, &mut next);
        if step == 1 {
            break;
        }
        step /= 2;
    }
    seed.par_iter_mut().for_each(|s| {
        if *s != NONE {
            *s = (*s >> 16) * width as u32 + (*s & 0xffff);
        }
    });
    seed
}

/// The original index-based jump flood: images wider or taller than 65535 texels, and the
/// reference the packed version is tested against.
fn nearest_covered_reference(width: usize, height: usize, covered: &[bool]) -> Vec<u32> {
    use rayon::prelude::*;
    let n = width * height;
    const NONE: u32 = u32::MAX;
    let mut seed: Vec<u32> = (0..n).map(|i| if covered[i] { i as u32 } else { NONE }).collect();
    if !covered.iter().any(|&c| c) {
        return seed;
    }
    let mut next = seed.clone();
    let dist2 = |a: usize, b: u32| -> u64 {
        let (ax, ay) = ((a % width) as i64, (a / width) as i64);
        let (bx, by) = ((b as usize % width) as i64, (b as usize / width) as i64);
        ((ax - bx).pow(2) + (ay - by).pow(2)) as u64
    };
    let mut step = (width.max(height).next_power_of_two() / 2).max(1);
    loop {
        let src = &seed;
        next.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
            for (x, out) in row.iter_mut().enumerate() {
                let i = y * width + x;
                let mut best = src[i];
                let mut best_d = if best == NONE { u64::MAX } else { dist2(i, best) };
                for dy in [-1i64, 0, 1] {
                    for dx in [-1i64, 0, 1] {
                        let nx = x as i64 + dx * step as i64;
                        let ny = y as i64 + dy * step as i64;
                        if nx < 0 || ny < 0 || nx >= width as i64 || ny >= height as i64 {
                            continue;
                        }
                        let s = src[ny as usize * width + nx as usize];
                        if s != NONE {
                            let d = dist2(i, s);
                            if d < best_d {
                                best_d = d;
                                best = s;
                            }
                        }
                    }
                }
                *out = best;
            }
        });
        std::mem::swap(&mut seed, &mut next);
        if step == 1 {
            break;
        }
        step /= 2;
    }
    seed
}

/// Copy each uncovered texel's value from its nearest covered texel (see [`nearest_covered`]).
pub fn apply_nearest(comps: usize, data: &mut [f32], covered: &[bool], nearest: &[u32]) {
    use rayon::prelude::*;
    // Covered texels are never written, so reading their values from a snapshot is exact.
    let src = data.to_vec();
    data.par_chunks_mut(comps).enumerate().for_each(|(i, dst)| {
        if !covered[i] && nearest[i] != u32::MAX {
            let s = nearest[i] as usize;
            dst.copy_from_slice(&src[s * comps..(s + 1) * comps]);
        }
    });
}

/// Fill every uncovered texel with the value of the nearest covered texel (jump flooding,
/// O(n log n)). `data` is row-major with `comps` interleaved components.
pub fn dilate_infinite(width: usize, height: usize, comps: usize, data: &mut [f32], covered: &[bool]) {
    assert_eq!(data.len(), width * height * comps);
    let nearest = nearest_covered(width, height, covered);
    apply_nearest(comps, data, covered, &nearest);
}

/// Grow covered regions by `width_px` texels; each new ring averages its covered neighbors.
/// Returns the grown coverage.
pub fn dilate_width(
    width: usize,
    height: usize,
    comps: usize,
    data: &mut [f32],
    covered: &[bool],
    width_px: u32,
) -> Vec<bool> {
    use rayon::prelude::*;
    let mut cov = covered.to_vec();
    let mut new_cov = cov.clone();
    let mut src = data.to_vec();
    for _ in 0..width_px {
        // Each ring reads the previous ring's values and coverage only (`src`, `cov`), so rows are
        // independent: computed in parallel, the same values as the old serial loop.
        let grew: usize = data
            .par_chunks_mut(width * comps)
            .zip(new_cov.par_chunks_mut(width))
            .enumerate()
            .map(|(y, (row, row_cov))| {
                let mut grew = 0;
                for x in 0..width {
                    let i = y * width + x;
                    if cov[i] {
                        continue;
                    }
                    let mut acc = [0.0f32; 4];
                    let mut count = 0;
                    for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                        let nx = x as i32 + dx;
                        let ny = y as i32 + dy;
                        if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                            continue;
                        }
                        let j = ny as usize * width + nx as usize;
                        if cov[j] {
                            for c in 0..comps {
                                acc[c] += src[j * comps + c];
                            }
                            count += 1;
                        }
                    }
                    if count > 0 {
                        for v in acc.iter_mut().take(comps) {
                            *v /= count as f32;
                        }
                        row[x * comps..x * comps + comps].copy_from_slice(&acc[..comps]);
                        row_cov[x] = true;
                        grew += 1;
                    }
                }
                grew
            })
            .sum();
        if grew == 0 {
            break;
        }
        cov.copy_from_slice(&new_cov);
        src.copy_from_slice(data);
    }
    cov
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Padding {
    /// No padding: gutter texels keep their composite values.
    None,
    /// Grow islands by this many texels; the rest of the gutter keeps its composite values.
    Texels(u32),
    /// Fill the whole gutter with the nearest island texel (best for mipmaps).
    Infinite,
    /// Painter's "Dilation + default background color": grow islands by this many texels, then
    /// fill the rest of the gutter with each output's default (the value an empty texture set
    /// exports: flat normal, white occlusion, black base color...).
    Background(u32),
    /// Painter's "Dilation + diffusion": grow islands by this many texels, then fill the rest of
    /// the gutter with a smooth blend of the surrounding islands.
    Diffusion(u32),
    /// Painter's "Dilation + transparent": grow islands by this many texels; the rest of the
    /// gutter is transparent (alpha 0). Outputs without alpha get one; file types that store no
    /// alpha (JPEG, HDR, Netpbm) get dilation only.
    Transparent(u32),
}

impl Padding {
    /// Dilation distance of the modes that have one.
    pub fn distance(self) -> Option<u32> {
        match self {
            Padding::Texels(n) | Padding::Background(n) | Padding::Diffusion(n) | Padding::Transparent(n) => Some(n),
            Padding::None | Padding::Infinite => None,
        }
    }

    /// The same mode with another dilation distance (modes without one are unchanged).
    pub fn with_distance(self, n: u32) -> Padding {
        match self {
            Padding::Texels(_) => Padding::Texels(n),
            Padding::Background(_) => Padding::Background(n),
            Padding::Diffusion(_) => Padding::Diffusion(n),
            Padding::Transparent(_) => Padding::Transparent(n),
            other => other,
        }
    }
}

/// Fill every texel outside `known` with a smooth blend of the known texels around it
/// (push-pull: average the known values down a pyramid, then interpolate back up). Known texels
/// are unchanged. This is Painter's "diffusion" padding: gutters fade between neighbouring
/// islands instead of copying hard island edges outwards.
pub fn diffuse_fill(width: usize, height: usize, comps: usize, data: &mut [f32], known: &[bool]) {
    assert_eq!(data.len(), width * height * comps);
    assert_eq!(known.len(), width * height);
    if !known.iter().any(|&k| k) || known.iter().all(|&k| k) {
        return;
    }
    // levels[i] = (w, h, values, weights); weights in 0..1.
    let mut levels: Vec<(usize, usize, Vec<f32>, Vec<f32>)> =
        vec![(width, height, data.to_vec(), known.iter().map(|&k| if k { 1.0 } else { 0.0 }).collect())];
    while levels.last().is_some_and(|l| l.0 > 1 || l.1 > 1) {
        let (fw, fh, fv, fwt) = levels.last().expect("non-empty");
        let (cw, ch) = (fw.div_ceil(2), fh.div_ceil(2));
        let mut cv = vec![0.0f32; cw * ch * comps];
        let mut cwt = vec![0.0f32; cw * ch];
        for y in 0..ch {
            for x in 0..cw {
                let mut sw = 0.0;
                let mut sv = [0.0f32; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = (2 * x + dx, 2 * y + dy);
                    if sx >= *fw || sy >= *fh {
                        continue;
                    }
                    let j = sy * fw + sx;
                    let w = fwt[j];
                    sw += w;
                    for c in 0..comps {
                        sv[c] += fv[j * comps + c] * w;
                    }
                }
                let i = y * cw + x;
                if sw > 0.0 {
                    for c in 0..comps {
                        cv[i * comps + c] = sv[c] / sw;
                    }
                }
                cwt[i] = sw.min(1.0);
            }
        }
        levels.push((cw, ch, cv, cwt));
    }
    // Pull: from the coarsest level back down, blend each texel with the interpolated level above.
    for li in (0..levels.len() - 1).rev() {
        let (upper, lower) = levels.split_at_mut(li + 1);
        let (fw, fh, fv, fwt) = &mut upper[li];
        let (cw, ch, cv, _) = &lower[0];
        for y in 0..*fh {
            let cy = ((y as f32 + 0.5) * 0.5 - 0.5).clamp(0.0, (*ch - 1) as f32);
            let (y0, ty) = (cy.floor() as usize, cy.fract());
            let y1 = (y0 + 1).min(ch - 1);
            for x in 0..*fw {
                let i = y * *fw + x;
                let w = fwt[i];
                if w >= 1.0 {
                    continue;
                }
                let cx = ((x as f32 + 0.5) * 0.5 - 0.5).clamp(0.0, (*cw - 1) as f32);
                let (x0, tx) = (cx.floor() as usize, cx.fract());
                let x1 = (x0 + 1).min(cw - 1);
                for c in 0..comps {
                    let at = |xx: usize, yy: usize| cv[(yy * cw + xx) * comps + c];
                    let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * tx;
                    let bottom = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * tx;
                    let up = top + (bottom - top) * ty;
                    fv[i * comps + c] = fv[i * comps + c] * w + up * (1.0 - w);
                }
                fwt[i] = 1.0;
            }
        }
    }
    for (i, k) in known.iter().enumerate() {
        if !k {
            data[i * comps..(i + 1) * comps].copy_from_slice(&levels[0].2[i * comps..(i + 1) * comps]);
        }
    }
}

/// One gutter texel of a [`DisplayPadding`]: texel `dst` of its tile shows texel `src` of tile
/// `src_tile` (texel indices within a tile, row-major).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PadTexel {
    pub dst: u16,
    pub src: u16,
    pub src_tile: u32,
}

/// UV padding for display: the gutter texels within `radius` of the covered (UV island) texels,
/// each with the island texel whose value it shows. Uploading textures through it keeps
/// mipmapped and bilinear sampling from mixing what lies outside the islands into their borders
/// (the layers below a stroke, or nothing at all), which drew thin lines along every UV seam.
/// The radius is at most one tile, so a gutter texel's source is in its tile or a neighbour.
#[derive(Clone, Debug, Default)]
pub struct DisplayPadding {
    pub width: u32,
    pub height: u32,
    pub radius: u32,
    tiles_x: u32,
    tiles: Vec<Box<[PadTexel]>>,
}

impl DisplayPadding {
    /// `covered` holds `width × height` texels, row-major. `radius` is clamped to one tile.
    pub fn new(width: u32, height: u32, covered: &[bool], radius: u32) -> Self {
        use crate::tiled::{TILE_SIZE, TILE_TEXELS};
        assert_eq!(covered.len(), width as usize * height as usize);
        let tiles_x = width.div_ceil(TILE_SIZE);
        let tiles_y = height.div_ceil(TILE_SIZE);
        let tiles: Vec<Vec<bool>> = (0..tiles_x * tiles_y)
            .map(|t| {
                let (x0, y0) = ((t % tiles_x) * TILE_SIZE, (t / tiles_x) * TILE_SIZE);
                let mut tile = vec![false; TILE_TEXELS];
                let mut any = false;
                for y in y0..(y0 + TILE_SIZE).min(height) {
                    for x in x0..(x0 + TILE_SIZE).min(width) {
                        let c = covered[(y * width + x) as usize];
                        tile[((y - y0) * TILE_SIZE + x - x0) as usize] = c;
                        any |= c;
                    }
                }
                if any { tile } else { Vec::new() }
            })
            .collect();
        Self::from_tiles(width, height, &tiles, radius)
    }

    /// [`DisplayPadding::new`] from the coverage of each tile (`TILE_SIZE²` texels, row-major
    /// within the tile; an empty `Vec` for a tile with nothing covered), so that no whole-image
    /// buffer is ever allocated: an 8K set used to need about 600 MB while its padding was built.
    /// Each tile finds its gutter's nearest island texels (exact Euclidean distance) in a window
    /// reaching `radius` into its neighbours.
    pub fn from_tiles(width: u32, height: u32, tiles: &[Vec<bool>], radius: u32) -> Self {
        use crate::tiled::{TILE_SIZE, TILE_TEXELS};
        use rayon::prelude::*;
        let radius = radius.clamp(1, TILE_SIZE);
        let tiles_x = width.div_ceil(TILE_SIZE);
        let tiles_y = height.div_ceil(TILE_SIZE);
        assert_eq!(tiles.len(), (tiles_x * tiles_y) as usize);
        assert!(tiles.iter().all(|t| t.is_empty() || t.len() == TILE_TEXELS));
        let covered_at = |x: u32, y: u32| {
            let tile = &tiles[((y / TILE_SIZE) * tiles_x + x / TILE_SIZE) as usize];
            !tile.is_empty() && tile[((y % TILE_SIZE) * TILE_SIZE + x % TILE_SIZE) as usize]
        };
        let r2 = (radius * radius) as i64;
        let out = (0..(tiles_x * tiles_y) as usize)
            .into_par_iter()
            .map(|t| {
                let (tx, ty) = (t as u32 % tiles_x, t as u32 / tiles_x);
                let (x0, y0) = (tx * TILE_SIZE, ty * TILE_SIZE);
                let (x1, y1) = ((x0 + TILE_SIZE).min(width), (y0 + TILE_SIZE).min(height));
                // Nothing to pad: a tile whose texels are all covered, or one with no island near it.
                let own = &tiles[t];
                if !own.is_empty() && (y0..y1).all(|y| (x0..x1).all(|x| own[((y - y0) * TILE_SIZE + x - x0) as usize])) {
                    return Box::default();
                }
                let near = (ty.saturating_sub(1)..=(ty + 1).min(tiles_y - 1))
                    .any(|ny| (tx.saturating_sub(1)..=(tx + 1).min(tiles_x - 1)).any(|nx| !tiles[(ny * tiles_x + nx) as usize].is_empty()));
                if !near {
                    return Box::default();
                }
                // The window: this tile and `radius` texels around it, inside the image.
                let (wx0, wy0) = (x0.saturating_sub(radius), y0.saturating_sub(radius));
                let (wx1, wy1) = ((x1 + radius).min(width), (y1 + radius).min(height));
                let (ww, wh) = ((wx1 - wx0) as usize, (wy1 - wy0) as usize);
                // Column pass: the nearest covered row in each window column, for the tile's rows.
                const NONE: i32 = i32::MIN;
                let rows = (y1 - y0) as usize;
                let mut col = vec![NONE; rows * ww];
                let mut down = Vec::with_capacity(wh);
                for cx in 0..ww {
                    let x = wx0 + cx as u32;
                    let mut last = NONE;
                    down.clear();
                    down.resize(wh, NONE);
                    for cy in 0..wh {
                        if covered_at(x, wy0 + cy as u32) { last = cy as i32; }
                        down[cy] = last;
                    }
                    last = NONE;
                    for cy in (0..wh).rev() {
                        if covered_at(x, wy0 + cy as u32) { last = cy as i32; }
                        let y = wy0 + cy as u32;
                        if y >= y0 && y < y1 {
                            let (a, b) = (down[cy], last);
                            let best = match (a, b) {
                                (NONE, b) => b,
                                (a, NONE) => a,
                                (a, b) => if cy as i32 - a <= b - cy as i32 { a } else { b },
                            };
                            col[(y - y0) as usize * ww + cx] = best;
                        }
                    }
                }
                // Row pass: lower envelope of the columns' parabolas (Felzenszwalb).
                let mut pads = Vec::new();
                let mut v: Vec<usize> = Vec::with_capacity(ww);
                let mut z: Vec<f64> = Vec::with_capacity(ww + 1);
                for y in y0..y1 {
                    let row = &col[(y - y0) as usize * ww..][..ww];
                    let cy = (y - wy0) as i64;
                    let f = |q: usize| { let d = cy - row[q] as i64; (d * d) as f64 };
                    v.clear();
                    z.clear();
                    for q in 0..ww {
                        if row[q] == NONE { continue; }
                        loop {
                            let Some(&p) = v.last() else { z.push(f64::NEG_INFINITY); v.push(q); break };
                            let s = ((f(q) + (q * q) as f64) - (f(p) + (p * p) as f64)) / (2.0 * (q as f64 - p as f64));
                            if s <= *z.last().unwrap() {
                                v.pop();
                                z.pop();
                            } else {
                                z.push(s);
                                v.push(q);
                                break;
                            }
                        }
                    }
                    if v.is_empty() { continue; }
                    let mut k = 0;
                    for x in x0..x1 {
                        let cx = (x - wx0) as usize;
                        while k + 1 < v.len() && z[k + 1] < cx as f64 { k += 1; }
                        let i = ((y - y0) * TILE_SIZE + x - x0) as usize;
                        if !own.is_empty() && own[i] { continue; }
                        let q = v[k];
                        let (sx, sy) = (wx0 + q as u32, wy0 + row[q] as u32);
                        let (dx, dy) = (sx as i64 - x as i64, sy as i64 - y as i64);
                        if dx * dx + dy * dy > r2 { continue; }
                        pads.push(PadTexel {
                            dst: i as u16,
                            src: ((sy % TILE_SIZE) * TILE_SIZE + sx % TILE_SIZE) as u16,
                            src_tile: (sy / TILE_SIZE) * tiles_x + sx / TILE_SIZE,
                        });
                    }
                }
                pads.into_boxed_slice()
            })
            .collect();
        Self { width, height, radius, tiles_x, tiles: out }
    }

    /// The padded texels of tile `index` (empty for tiles without gutter near an island).
    pub fn tile(&self, index: usize) -> &[PadTexel] {
        self.tiles.get(index).map_or(&[], |t| t)
    }

    /// `tiles` plus every neighbouring tile whose padding reads from one of them: the tiles to
    /// upload again when `tiles` changed. Sorted, without duplicates.
    pub fn affected(&self, tiles: &[usize]) -> Vec<usize> {
        let mut out: Vec<usize> = tiles.to_vec();
        let tiles_y = self.tiles.len() as u32 / self.tiles_x.max(1);
        for &t in tiles {
            let (tx, ty) = (t as u32 % self.tiles_x.max(1), t as u32 / self.tiles_x.max(1));
            for ny in ty.saturating_sub(1)..=(ty + 1).min(tiles_y.saturating_sub(1)) {
                for nx in tx.saturating_sub(1)..=(tx + 1).min(self.tiles_x.saturating_sub(1)) {
                    let n = (ny * self.tiles_x + nx) as usize;
                    if n != t && self.tile(n).iter().any(|p| p.src_tile as usize == t) {
                        out.push(n);
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Tiles that hold padded texels.
    pub fn padded_tiles(&self) -> impl Iterator<Item = usize> + '_ {
        self.tiles.iter().enumerate().filter(|(_, t)| !t.is_empty()).map(|(i, _)| i)
    }

    pub fn memory_bytes(&self) -> usize {
        self.tiles.iter().map(|t| t.len() * std::mem::size_of::<PadTexel>()).sum::<usize>() + self.tiles.len() * std::mem::size_of::<Box<[PadTexel]>>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffusion_blends_between_islands_and_keeps_known_texels() {
        // 9x1: 0 on the left edge, 1 on the right edge; the gap fades monotonically.
        let mut data = vec![0.0f32; 9];
        data[8] = 1.0;
        let mut known = vec![false; 9];
        known[0] = true;
        known[8] = true;
        diffuse_fill(9, 1, 1, &mut data, &known);
        assert_eq!((data[0], data[8]), (0.0, 1.0), "known texels unchanged");
        for w in data.windows(2) {
            assert!(w[1] >= w[0] - 1e-6, "monotonic: {data:?}");
        }
        assert!(data[1] < 0.5 && data[7] > 0.5 && data[1] > 0.0 && data[7] < 1.0, "a gradient, not a copy: {data:?}");
        // 2D, 3 components: every gap texel stays within the range of the known values.
        let (w, h) = (16, 16);
        let mut img = vec![0.0f32; w * h * 3];
        let mut k = vec![false; w * h];
        for (i, v) in [(17usize, [1.0, 0.0, 0.0]), (230, [0.0, 0.0, 1.0])] {
            img[i * 3..i * 3 + 3].copy_from_slice(&v);
            k[i] = true;
        }
        diffuse_fill(w, h, 3, &mut img, &k);
        assert!(img.iter().all(|v| (-1e-6..=1.0 + 1e-6).contains(v)));
        assert!(img.chunks_exact(3).all(|p| (p[0] + p[2] - 1.0).abs() < 1e-4 && p[1].abs() < 1e-6), "a blend of the two");
        // Nothing known, or everything known: untouched.
        let mut same = vec![0.3f32; 4];
        diffuse_fill(2, 2, 1, &mut same, &[false; 4]);
        assert_eq!(same, vec![0.3; 4]);
    }

    #[test]
    fn infinite_fills_from_nearest() {
        // 5x1: covered at 0 (value 1) and 4 (value 9).
        let mut data = vec![1.0, 0.0, 0.0, 0.0, 9.0];
        let cov = vec![true, false, false, false, true];
        dilate_infinite(5, 1, 1, &mut data, &cov);
        assert_eq!(data, vec![1.0, 1.0, 1.0, 9.0, 9.0]);
    }

    #[test]
    fn width_limited() {
        let mut data = vec![0.0, 0.0, 0.0, 5.0, 0.0, 0.0, 0.0];
        let cov = vec![false, false, false, true, false, false, false];
        let grown = dilate_width(7, 1, 1, &mut data, &cov, 2);
        assert_eq!(data, vec![0.0, 5.0, 5.0, 5.0, 5.0, 5.0, 0.0]);
        assert_eq!(grown, vec![false, true, true, true, true, true, false]);
    }

    /// A deterministic pseudo-random coverage with islands of different sizes.
    fn random_coverage(w: usize, h: usize, seed: u32, density: u32) -> Vec<bool> {
        let mut x = seed.wrapping_mul(2_654_435_761) | 1;
        (0..w * h)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x % 1000 < density
            })
            .collect()
    }

    #[test]
    fn packed_nearest_matches_the_index_reference() {
        for (w, h, density) in [(1, 1, 500), (7, 1, 200), (1, 9, 200), (37, 23, 5), (64, 64, 1), (128, 96, 30), (300, 17, 2), (256, 256, 0)] {
            for seed in 1..4 {
                let cov = random_coverage(w, h, seed, density);
                assert_eq!(nearest_covered(w, h, &cov), nearest_covered_reference(w, h, &cov), "{w}x{h} density {density} seed {seed}");
            }
        }
    }

    /// The serial loop `dilate_width` had before it ran rows in parallel.
    fn dilate_width_serial(width: usize, height: usize, comps: usize, data: &mut [f32], covered: &[bool], width_px: u32) -> Vec<bool> {
        let mut cov = covered.to_vec();
        for _ in 0..width_px {
            let mut new_cov = cov.clone();
            let mut writes: Vec<(usize, [f32; 4])> = Vec::new();
            for y in 0..height {
                for x in 0..width {
                    let i = y * width + x;
                    if cov[i] {
                        continue;
                    }
                    let mut acc = [0.0f32; 4];
                    let mut count = 0;
                    for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                        let nx = x as i32 + dx;
                        let ny = y as i32 + dy;
                        if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                            continue;
                        }
                        let j = ny as usize * width + nx as usize;
                        if cov[j] {
                            for c in 0..comps {
                                acc[c] += data[j * comps + c];
                            }
                            count += 1;
                        }
                    }
                    if count > 0 {
                        for v in acc.iter_mut().take(comps) {
                            *v /= count as f32;
                        }
                        writes.push((i, acc));
                        new_cov[i] = true;
                    }
                }
            }
            if writes.is_empty() {
                break;
            }
            for (i, v) in writes {
                data[i * comps..i * comps + comps].copy_from_slice(&v[..comps]);
            }
            cov = new_cov;
        }
        cov
    }

    #[test]
    fn parallel_dilate_width_matches_the_serial_loop_bit_for_bit() {
        for (w, h, comps, density, px) in [(53, 41, 1, 10, 3), (64, 64, 3, 2, 8), (90, 30, 4, 20, 2), (16, 16, 2, 0, 4), (33, 33, 4, 3, 40)] {
            let cov = random_coverage(w, h, 7, density);
            let data: Vec<f32> = (0..w * h * comps).map(|i| ((i * 2_654_435_761) % 1013) as f32 / 1013.0).collect();
            let (mut a, mut b) = (data.clone(), data);
            let ga = dilate_width(w, h, comps, &mut a, &cov, px);
            let gb = dilate_width_serial(w, h, comps, &mut b, &cov, px);
            assert_eq!(ga, gb, "{w}x{h}x{comps}");
            assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()), "{w}x{h}x{comps}");
        }
    }

    #[test]
    fn display_padding_maps_the_band_around_islands_to_their_nearest_texels() {
        use crate::tiled::TILE_SIZE;
        let (w, h) = (200usize, 136usize);
        // Two islands: a square in tile (0, 0) ending 2 texels before tile (1, 0), and a sliver.
        let covered: Vec<bool> = (0..w * h).map(|i| {
            let (x, y) = (i % w, i / w);
            (20..62).contains(&x) && (10..40).contains(&y) || (x + y == 150 && x > 100)
        }).collect();
        let radius = 6;
        let pad = DisplayPadding::new(w as u32, h as u32, &covered, radius);
        let mut padded = vec![false; w * h];
        let tiles_x = (w as u32).div_ceil(TILE_SIZE);
        for t in 0..(tiles_x * (h as u32).div_ceil(TILE_SIZE)) as usize {
            let (x0, y0) = ((t as u32 % tiles_x) * TILE_SIZE, (t as u32 / tiles_x) * TILE_SIZE);
            for p in pad.tile(t) {
                let (x, y) = (x0 + p.dst as u32 % TILE_SIZE, y0 + p.dst as u32 / TILE_SIZE);
                let (sx0, sy0) = ((p.src_tile % tiles_x) * TILE_SIZE, (p.src_tile / tiles_x) * TILE_SIZE);
                let (sx, sy) = (sx0 + p.src as u32 % TILE_SIZE, sy0 + p.src as u32 / TILE_SIZE);
                let i = y as usize * w + x as usize;
                assert!(!covered[i], "covered texels keep their own value");
                assert!(covered[sy as usize * w + sx as usize], "the source is an island texel");
                let d2 = |a: (i64, i64), b: (i64, i64)| (a.0 - b.0).pow(2) + (a.1 - b.1).pow(2);
                let best = (0..w * h).filter(|&k| covered[k]).map(|k| d2((x as i64, y as i64), ((k % w) as i64, (k / w) as i64))).min().unwrap();
                assert_eq!(d2((x as i64, y as i64), (sx as i64, sy as i64)), best, "nearest island texel for ({x}, {y})");
                padded[i] = true;
            }
        }
        // Every gutter texel within the radius is padded, none beyond it.
        for i in 0..w * h {
            if covered[i] { continue; }
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            let best = (0..w * h).filter(|&k| covered[k]).map(|k| ((k % w) as i64 - x).pow(2) + ((k / w) as i64 - y).pow(2)).min().unwrap();
            assert_eq!(padded[i], best <= (radius * radius) as i64, "texel ({x}, {y}) at squared distance {best}");
        }
        // The square's padding reaches into tile 1: a change in tile 0 uploads tile 1 again, but
        // not the other way round (tile 1 holds the sliver, whose padding spills into tile 2).
        assert_eq!(pad.affected(&[0]), vec![0, 1]);
        assert_eq!(pad.affected(&[1]), vec![1, 2]);
        assert!(pad.padded_tiles().count() >= 2);
    }

    /// Random islands at sizes that are not whole tiles, radii up to a tile: every gutter texel
    /// within the radius is padded from an island texel at the exact nearest distance, the rest
    /// are left alone (the padding is built tile by tile, never over the whole image).
    #[test]
    fn display_padding_is_exact_on_random_islands() {
        use crate::tiled::TILE_SIZE;
        let mut seed = 0x2545_f491_u32;
        let mut rand = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        for (w, h, radius) in [(150usize, 97usize, 3u32), (130, 130, 32), (64, 200, 17), (257, 66, 64)] {
            let blobs: Vec<(i64, i64, i64)> = (0..6).map(|_| ((rand() % w as u32) as i64, (rand() % h as u32) as i64, 1 + (rand() % 12) as i64)).collect();
            let covered: Vec<bool> = (0..w * h).map(|i| {
                let (x, y) = ((i % w) as i64, (i / w) as i64);
                blobs.iter().any(|&(bx, by, r)| (x - bx).pow(2) + (y - by).pow(2) <= r * r) || (x * 7 + y * 3) % 211 == 0
            }).collect();
            let sites: Vec<(i64, i64)> = (0..w * h).filter(|&k| covered[k]).map(|k| ((k % w) as i64, (k / w) as i64)).collect();
            let best = |x: i64, y: i64| sites.iter().map(|&(sx, sy)| (sx - x).pow(2) + (sy - y).pow(2)).min().unwrap();
            let pad = DisplayPadding::new(w as u32, h as u32, &covered, radius);
            let tiles_x = (w as u32).div_ceil(TILE_SIZE);
            let mut padded = vec![false; w * h];
            for t in 0..(tiles_x * (h as u32).div_ceil(TILE_SIZE)) as usize {
                let (x0, y0) = ((t as u32 % tiles_x) * TILE_SIZE, (t as u32 / tiles_x) * TILE_SIZE);
                for p in pad.tile(t) {
                    let (x, y) = (x0 + p.dst as u32 % TILE_SIZE, y0 + p.dst as u32 / TILE_SIZE);
                    let (sx, sy) = ((p.src_tile % tiles_x) * TILE_SIZE + p.src as u32 % TILE_SIZE, (p.src_tile / tiles_x) * TILE_SIZE + p.src as u32 / TILE_SIZE);
                    assert!((x as usize) < w && (y as usize) < h && !covered[y as usize * w + x as usize]);
                    assert!(covered[sy as usize * w + sx as usize], "the source is an island texel");
                    let d = (sx as i64 - x as i64).pow(2) + (sy as i64 - y as i64).pow(2);
                    assert_eq!(d, best(x as i64, y as i64), "{w}x{h} r{radius}: nearest island texel for ({x}, {y})");
                    padded[y as usize * w + x as usize] = true;
                }
            }
            let r2 = (radius.min(TILE_SIZE) as i64).pow(2);
            for i in 0..w * h {
                if !covered[i] {
                    assert_eq!(padded[i], best((i % w) as i64, (i / w) as i64) <= r2, "{w}x{h} r{radius}: texel {i}");
                }
            }
        }
    }

}
