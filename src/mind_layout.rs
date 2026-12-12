//! Where memories sit on the mind map, and which lines join them. A port of Lumi's server/process/mind_layout.py:
//! the same method and the same numbers, so Lumi and Lumilite draw a mind the same way (like mind_map.js, keep the
//! two in step). Lumi's version has "regions" (songs) which Lumilite has no use for; they are left out here.
//!
//! What the map says (the client, mind_map.js, draws it):
//!   constellation  a real topic: memories grouped by what they are ABOUT (spherical k-means over their vectors)
//!   direction      which topic: constellations of alike topics sit next to each other
//!   distance       how important it is: a constellation sits as far out as its memories matter little, and inside
//!                  it the more important memories sit nearer the core
//!   lines          a constellation's own figure: a spanning tree (tier 0), a few extra close pairs (tier 1) and at
//!                  most a couple of bridges to neighbouring topics (tier 2). Never a link across the map between
//!                  topics that merely share a word.
//! Similarity is calibrated against the corpus's own background (unrelated ~0, a typical best match ~0.75), so the
//! thresholds mean the same whichever model made the vectors.
//!
//! `build` returns a `State` that goes back in as `prev`: with most of the map already known, positions stay where
//! they were, new memories are placed beside their closest relative, and only the distance from the core follows
//! importance.

use std::collections::{HashMap, HashSet};

const IMPORTANT_R: f64 = 1.45;
const EDGE_R: f64 = 3.1;
const MIN_R: f64 = 1.42; // nothing sits nearer: the shells (standing memories, self-knowledge) fill the middle
const GROUP_MIN: usize = 3;
const SHELL_INSET: f64 = 0.18; // how far in from the inner and outer limit a shell's middle sits
const DEPTH_IN_SHELL: f64 = 0.22; // how far a constellation's memories spread in depth either side of its middle
const DEPTH_STEP: f64 = 0.12; // most a known memory's depth changes in one rebuild
const LAYER_OVERLAP: f64 = 0.5; // how far apart in direction two constellations at different depths need to be, relative to ones at the same depth
const TYPICAL_WEIGHT: f64 = 0.3; // how much 'typical of its constellation' counts against importance in that rank
const SPREAD: f64 = 0.05; // how hard constellations push each other apart over the shell
const TREE_STRONG: f64 = 0.3; // a spanning-tree line weaker than this is drawn only when its constellation is in focus
const REST_LINE_MAX: f64 = 0.5; // longest line a constellation shows at rest
const SHARE_LINK_MIN: f64 = 0.4; // weakest line from a shared memory into its second constellation
const TARGET_PER_GROUP: f64 = 2.0;
const MAX_GROUPS: usize = 40;
const TREE_MIN: f64 = 0.12;
const BRANCH_MIN: f64 = 0.5;
const BRIDGE_MIN: f64 = 0.45;
const EXTRA_PER_MEMORY: usize = 1;
const BRIDGE_REACH: f64 = 1.8; // longest bridge drawn
const BRIDGE_PAIR_MAX: usize = 4; // bridges between any two constellations
const BRIDGE_TOTAL: f64 = 0.12; // bridges in all, as a share of the memories
const SHARE_MARGIN: f64 = 0.04; // a memory this close to a second constellation belongs to both
const SHARE_MAX: f64 = 0.2; // ...for at most this share of the memories
const BRANCH_DEGREE: usize = 3; // most lines one memory takes inside its own constellation
const WARM_START_SHARE: f64 = 0.8;
const SELF_BOND: f64 = 0.6;
const MAX_PATCH: f64 = 0.85; // a small mind's few constellations stay compact, not huge
const COVER: f64 = 0.8; // share of the shell's surface the constellations' patches cover

type V3 = [f64; 3];

/// A small seeded random source: the layout is the same every time for the same memories.
pub struct Rng(u64);
impl Rng {
    pub fn from_ids(ids: &[String], salt: &str) -> Rng {
        let s = sha1_smol::Sha1::from(format!("{salt}{}", ids.join("|"))).digest().to_string();
        Rng(u64::from_str_radix(&s[..8], 16).unwrap_or(1))
    }
    pub fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn below(&mut self, n: usize) -> usize {
        ((self.next() * n as f64) as usize).min(n.saturating_sub(1))
    }
    fn gauss(&mut self) -> f64 {
        let (u, v) = (self.next().max(1e-12), self.next());
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
    /// An index drawn with probability proportional to w.
    fn weighted(&mut self, w: &[f64]) -> usize {
        let total: f64 = w.iter().sum();
        if total <= 0.0 {
            return self.below(w.len());
        }
        let mut t = self.next() * total;
        for (i, x) in w.iter().enumerate() {
            t -= x;
            if t <= 0.0 {
                return i;
            }
        }
        w.len() - 1
    }
}

#[derive(Clone, Default)]
pub struct State {
    pub pos: HashMap<String, V3>,
    pub label: HashMap<String, usize>,
    pub want: HashMap<String, f64>,
    pub tz: HashMap<String, f64>,
}

pub struct Group {
    pub centre: usize,
    pub count: usize,
    pub bonded: bool, // mostly self-knowledge: the client names it
}

pub struct Layout {
    pub pos: Vec<V3>,
    /// [i, j, similarity, tier]
    pub links: Vec<(usize, usize, f64, u8)>,
    pub groups: Vec<Group>,
    pub member: Vec<i64>,
    /// memory -> the other constellations (final numbering) it also belongs to
    pub also: HashMap<usize, Vec<usize>>,
    pub state: State,
}

// ---------------------------------------------------------------- small vector helpers
fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn norm(a: &[f64]) -> f64 {
    dot(a, a).sqrt()
}
fn unit(v: &[f64]) -> Vec<f64> {
    let n = norm(v) + 1e-9;
    v.iter().map(|x| x / n).collect()
}
fn len3(v: V3) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}
fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let m = v.len() / 2;
    if v.len() % 2 == 1 { v[m] } else { (v[m - 1] + v[m]) / 2.0 }
}
fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Raw cosine -> 0..1 relative to this corpus: the background (median pair) is 0, a typical best match ~0.75.
/// The diagonal is ignored.
fn calibrate(s: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let n = s.len();
    if n < 3 {
        return s.iter().map(|r| r.iter().map(|x| x.clamp(0.0, 1.0)).collect()).collect();
    }
    let total = n * (n - 1);
    let stride = (total / 200_000).max(1);
    let mut off = Vec::with_capacity(total / stride + 1);
    let mut c = 0usize;
    for i in 0..n {
        for j in 0..n {
            if i != j {
                if c % stride == 0 {
                    off.push(s[i][j]);
                }
                c += 1;
            }
        }
    }
    let base = median(off);
    let best = median((0..n).map(|i| (0..n).filter(|&j| j != i).map(|j| s[i][j]).fold(f64::MIN, f64::max)).collect());
    let span = (best - base).max(0.05);
    s.iter().map(|r| r.iter().map(|x| (0.75 * (x - base) / span).clamp(0.0, 1.0)).collect()).collect()
}

/// The top three directions of how the rows differ (power iteration on the covariance), and each row projected on them.
fn pca3(rows: &[Vec<f64>], rng: &mut Rng) -> Vec<V3> {
    let m = rows.len();
    if m == 0 {
        return vec![];
    }
    let d = rows[0].len();
    let mean: Vec<f64> = (0..d).map(|k| rows.iter().map(|r| r[k]).sum::<f64>() / m as f64).collect();
    let x: Vec<Vec<f64>> = rows.iter().map(|r| r.iter().zip(&mean).map(|(a, b)| a - b).collect()).collect();
    let mut comps: Vec<Vec<f64>> = vec![];
    for _ in 0..3 {
        let mut v: Vec<f64> = (0..d).map(|_| rng.gauss()).collect();
        v = unit(&v);
        for _ in 0..30 {
            // w = Xt (X v)
            let xv: Vec<f64> = x.iter().map(|r| dot(r, &v)).collect();
            let mut w = vec![0.0; d];
            for (r, c) in x.iter().zip(&xv) {
                for k in 0..d {
                    w[k] += r[k] * c;
                }
            }
            for c in &comps {
                let p = dot(&w, c);
                for k in 0..d {
                    w[k] -= p * c[k];
                }
            }
            if norm(&w) < 1e-12 {
                break;
            }
            v = unit(&w);
        }
        comps.push(v);
    }
    x.iter().map(|r| [dot(r, &comps[0]), dot(r, &comps[1]), dot(r, &comps[2])]).collect()
}

// ---------------------------------------------------------------- clusters
fn kmeans(v: &[Vec<f64>], k: usize, rng: &mut Rng) -> (Vec<usize>, Vec<Vec<f64>>) {
    let n = v.len();
    let d = v[0].len();
    let mut best: Option<(f64, Vec<usize>, Vec<Vec<f64>>)> = None;
    for _ in 0..3 {
        let mut c: Vec<Vec<f64>> = vec![v[rng.below(n)].clone()];
        for _ in 1..k {
            let w: Vec<f64> = v.iter().map(|x| (1.0 - c.iter().map(|ci| dot(x, ci)).fold(f64::MIN, f64::max)).max(0.0).powi(2)).collect();
            c.push(v[rng.weighted(&w)].clone());
        }
        let mut c: Vec<Vec<f64>> = c.iter().map(|x| unit(x)).collect();
        let assign = |c: &Vec<Vec<f64>>| -> Vec<usize> {
            v.iter().map(|x| (0..k).max_by(|&a, &b| dot(x, &c[a]).partial_cmp(&dot(x, &c[b])).unwrap_or(std::cmp::Ordering::Equal)).unwrap()).collect()
        };
        for _ in 0..25 {
            let lab = assign(&c);
            for ci in 0..k {
                let mut m = vec![0.0; d];
                let mut cnt = 0;
                for (x, &l) in v.iter().zip(&lab) {
                    if l == ci {
                        cnt += 1;
                        for q in 0..d {
                            m[q] += x[q];
                        }
                    }
                }
                if cnt > 0 {
                    c[ci] = m;
                }
            }
            c = c.iter().map(|x| unit(x)).collect();
        }
        let lab = assign(&c);
        let score: f64 = v.iter().zip(&lab).map(|(x, &l)| dot(x, &c[l])).sum();
        if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
            best = Some((score, lab, c));
        }
    }
    let b = best.unwrap();
    (b.1, b.2)
}

/// Dissolve clusters under GROUP_MIN into their next-nearest cluster.
fn fix_small(v: &[Vec<f64>], lab: &mut [usize], c: &[Vec<f64>]) {
    for _ in 0..3 {
        let mut sizes = vec![0usize; c.len()];
        for &l in lab.iter() {
            sizes[l] += 1;
        }
        let small: HashSet<usize> = (0..c.len()).filter(|&i| sizes[i] > 0 && sizes[i] < GROUP_MIN).collect();
        if small.is_empty() {
            break;
        }
        for i in 0..lab.len() {
            if small.contains(&lab[i]) {
                lab[i] = (0..c.len()).filter(|ci| !small.contains(ci)).max_by(|&a, &b| dot(&v[i], &c[a]).partial_cmp(&dot(&v[i], &c[b])).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(lab[i]);
            }
        }
    }
}

fn mean_unit(v: &[Vec<f64>], idx: &[usize]) -> Vec<f64> {
    let d = v[0].len();
    let mut m = vec![0.0; d];
    for &i in idx {
        for k in 0..d {
            m[k] += v[i][k];
        }
    }
    unit(&m)
}

/// A label per memory. Self-knowledge is one cluster of its own.
fn cluster(v: &[Vec<f64>], ids: &[String], bonded: &[usize]) -> Vec<usize> {
    let n = v.len();
    let mut lab: Vec<Option<usize>> = vec![None; n];
    let mut nxt = 0;
    let mut taken = HashSet::new();
    if bonded.len() >= GROUP_MIN {
        for &b in bonded {
            lab[b] = Some(nxt);
            taken.insert(b);
        }
        nxt += 1;
    }
    let rest: Vec<usize> = (0..n).filter(|i| !taken.contains(i)).collect();
    if rest.len() >= GROUP_MIN {
        let k = if rest.len() < 2 * GROUP_MIN { 1 } else { ((rest.len() as f64 / TARGET_PER_GROUP).sqrt().round() as usize).clamp(1, MAX_GROUPS) };
        let sub: Vec<usize> = if k > 1 {
            let pv: Vec<Vec<f64>> = rest.iter().map(|&i| v[i].clone()).collect();
            let pid: Vec<String> = rest.iter().map(|&i| ids[i].clone()).collect();
            let (mut sub, c) = kmeans(&pv, k, &mut Rng::from_ids(&pid, "k"));
            fix_small(&pv, &mut sub, &c);
            sub
        } else {
            vec![0; rest.len()]
        };
        let mut used: Vec<usize> = sub.clone();
        used.sort();
        used.dedup();
        for (pos, &i) in rest.iter().enumerate() {
            lab[i] = Some(nxt + used.iter().position(|&u| u == sub[pos]).unwrap());
        }
        nxt += used.len();
    }
    if lab.iter().any(Option::is_none) {
        if nxt == 0 {
            return vec![0; n];
        }
        let cents: Vec<Vec<f64>> = (0..nxt).map(|c| mean_unit(v, &(0..n).filter(|&i| lab[i] == Some(c)).collect::<Vec<_>>())).collect();
        for i in 0..n {
            if lab[i].is_none() {
                lab[i] = Some((0..nxt).max_by(|&a, &b| dot(&cents[a], &v[i]).partial_cmp(&dot(&cents[b], &v[i])).unwrap_or(std::cmp::Ordering::Equal)).unwrap());
            }
        }
    }
    lab.into_iter().map(|l| l.unwrap()).collect()
}

// ---------------------------------------------------------------- positions
/// Angular radius of each constellation's patch of the shell: its area follows how many memories it holds.
fn patch_angle(counts: &[usize]) -> Vec<f64> {
    let w: Vec<f64> = counts.iter().map(|&c| (c as f64).powf(1.2)).collect(); // big constellations take more than their share of room
    let tot: f64 = w.iter().sum();
    w.iter()
        .zip(counts)
        .map(|(x, &c)| {
            let cap = MAX_PATCH.min(0.25 + 0.04 * (c as f64).sqrt()); // a small constellation stays compact
            (1.0 - COVER * 4.0 * std::f64::consts::PI * x / tot / (2.0 * std::f64::consts::PI)).clamp(-1.0, 1.0).acos().min(cap)
        })
        .collect()
}

fn group_means(lab: &[usize], imp: &[f64], k: usize) -> Vec<f64> {
    let mut sum = vec![0.0; k];
    let mut cnt = vec![0usize; k];
    for (i, &l) in lab.iter().enumerate() {
        sum[l] += imp[i];
        cnt[l] += 1;
    }
    (0..k).map(|c| if cnt[c] > 0 { sum[c] / cnt[c] as f64 } else { 0.0 }).collect()
}

/// Distance from the core of each constellation, as a whole: the constellations are ranked by how much their memories
/// matter and spread evenly over the shell (by memory count, so the shell is evenly filled), the most important nearest
/// the core. Each one is a shell of its own, not a cluster.
fn radii(lab: &[usize], imp: &[f64], k: usize) -> Vec<f64> {
    let gm = group_means(lab, imp, k);
    let mut cnt = vec![0.0f64; k];
    for &l in lab {
        cnt[l] += 1.0;
    }
    let total: f64 = cnt.iter().sum::<f64>().max(1.0);
    let mut order: Vec<usize> = (0..k).collect();
    order.sort_by(|&a, &b| gm[b].partial_cmp(&gm[a]).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = vec![0.0; k];
    let mut before = 0.0;
    for &c in &order {
        let share = (before + cnt[c] / 2.0) / total; // where its middle falls, 0..1
        out[c] = IMPORTANT_R + SHELL_INSET + (EDGE_R - IMPORTANT_R - 2.0 * SHELL_INSET) * share;
        before += cnt[c];
    }
    out
}

/// One direction per constellation on the shell round the core. Alike topics start next to each other (the top three
/// directions of the centroids), then the patches push apart over the sphere until none overlaps, so the
/// constellations spread round the whole shell instead of piling up. Returns unit directions, radii, patch angles.
fn place_groups(v: &[Vec<f64>], lab: &[usize], k: usize, imp: &[f64], rng: &mut Rng) -> (Vec<V3>, Vec<f64>, Vec<f64>) {
    let cents: Vec<Vec<f64>> = (0..k).map(|c| mean_unit(v, &(0..v.len()).filter(|&i| lab[i] == c).collect::<Vec<_>>())).collect();
    let mut counts = vec![0usize; k];
    for &l in lab {
        counts[l] += 1;
    }
    let r = radii(lab, imp, k);
    let theta = patch_angle(&counts);
    if k == 1 {
        return (vec![[0.0, 0.0, 1.0]], r, theta);
    }
    let d3 = pca3(&cents, rng);
    let mut u: Vec<V3> = (0..k)
        .map(|c| {
            let q = [d3[c][0] + rng.gauss() * 0.02, d3[c][1] + rng.gauss() * 0.02, d3[c][2] + rng.gauss() * 0.02];
            let l = len3(q) + 1e-9;
            [q[0] / l, q[1] / l, q[2] / l]
        })
        .collect();
    let raw: Vec<Vec<f64>> = (0..k).map(|a| (0..k).map(|b| dot(&cents[a], &cents[b])).collect()).collect();
    let sc = calibrate(&raw);
    for step in 0..400 {
        let cool = 1.0 - step as f64 / 400.0;
        let mut f = vec![[0.0f64; 3]; k];
        for a in 0..k {
            for b in 0..k {
                if a == b {
                    continue;
                }
                let diff = [u[a][0] - u[b][0], u[a][1] - u[b][1], u[a][2] - u[b][2]];
                let dn = len3(diff) + 1e-6;
                let ang = dot(&u[a], &u[b]).clamp(-1.0, 1.0).acos();
                // constellations at clearly different depths may overlap in direction: separate shells, one behind the other
                let layer = 1.0 - LAYER_OVERLAP * ((r[a] - r[b]).abs() / 0.8).min(1.0);
                let gap = (theta[a] + theta[b]) * 1.08 * layer;
                let s = (gap - ang).max(0.0) - sc[a][b] * 0.05 * (ang - gap).max(0.0);
                // an even spread: every constellation pushes on every other (more for the big ones)
                let spread = SPREAD * (counts[b] as f64).sqrt() / (dn * dn * dn);
                for x in 0..3 {
                    f[a][x] += diff[x] / dn * s + diff[x] * spread;
                }
            }
            let along = dot(&f[a], &u[a]);
            for x in 0..3 {
                f[a][x] -= u[a][x] * along; // stay on the sphere: only the sideways part
            }
        }
        for a in 0..k {
            for x in 0..3 {
                u[a][x] += f[a][x] * (0.35 * cool + 0.04);
            }
            let l = len3(u[a]) + 1e-9;
            for x in 0..3 {
                u[a][x] /= l;
            }
        }
    }
    (u, r, theta)
}

/// Where each memory of a constellation sits inside its patch, in -1..1 (two directions of how they differ, so alike
/// memories are near each other) and a third value for a little depth.
fn patch_coords(v: &[Vec<f64>], idx: &[usize], rng: &mut Rng) -> Vec<V3> {
    if idx.len() == 1 {
        return vec![[0.0; 3]];
    }
    let rows: Vec<Vec<f64>> = idx.iter().map(|&i| v[i].clone()).collect();
    let mut d = pca3(&rows, rng);
    let mut norms: Vec<f64> = d.iter().map(|x| (x[0] * x[0] + x[1] * x[1]).sqrt()).collect();
    norms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let scale = norms[(((norms.len() - 1) as f64) * 0.92).round() as usize] + 1e-9;
    for q in d.iter_mut() {
        q[0] /= scale;
        q[1] /= scale;
        let l = (q[0] * q[0] + q[1] * q[1]).sqrt();
        if l > 1.0 {
            q[0] /= l;
            q[1] /= l;
        }
        q[2] = q[2].clamp(-1.0, 1.0);
    }
    d
}

fn group_frame(u: V3) -> (V3, V3) {
    let a = if u[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
    let c = [u[1] * a[2] - u[2] * a[1], u[2] * a[0] - u[0] * a[2], u[0] * a[1] - u[1] * a[0]];
    let l = len3(c);
    let t1 = [c[0] / l, c[1] / l, c[2] / l];
    let t2 = [u[1] * t1[2] - u[2] * t1[1], u[2] * t1[0] - u[0] * t1[2], u[0] * t1[1] - u[1] * t1[0]];
    (t1, t2)
}

/// How typical each memory is of its constellation, as a z-score (high = right at its heart).
fn typical(v: &[Vec<f64>], lab: &[usize], k: usize) -> Vec<f64> {
    let mut z = vec![0.0; v.len()];
    for c in 0..k {
        let idx: Vec<usize> = (0..v.len()).filter(|&i| lab[i] == c).collect();
        if idx.len() < 2 {
            continue;
        }
        let cu = mean_unit(v, &idx);
        let t: Vec<f64> = idx.iter().map(|&i| dot(&v[i], &cu)).collect();
        let mean = t.iter().sum::<f64>() / t.len() as f64;
        let sd = (t.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / t.len() as f64).sqrt() + 1e-9;
        for (q, &i) in idx.iter().enumerate() {
            z[i] = ((t[q] - mean) / sd).clamp(-1.8, 1.8);
        }
    }
    z
}

/// Where each memory wants to sit from the core: its constellation's depth, plus a modest spread inside it (important
/// and typical memories a little nearer the core, the fringe a little farther).
fn want_radii(lab: &[usize], imp: &[f64], r: &[f64], ids: &[String], tz: &[f64]) -> Vec<f64> {
    let n = imp.len();
    let key: Vec<f64> = (0..n)
        .map(|i| {
            let h = sha1_smol::Sha1::from(ids[i].as_str()).digest().to_string();
            let jit = (u64::from_str_radix(&h[..6], 16).unwrap_or(0) as f64 / 16777215.0 - 0.5) * 0.02;
            imp[i] + TYPICAL_WEIGHT * tz[i] + jit
        })
        .collect();
    let mut out = vec![MIN_R; n];
    for c in 0..r.len() {
        let mut idx: Vec<usize> = (0..n).filter(|&i| lab[i] == c).collect();
        if idx.is_empty() {
            continue;
        }
        idx.sort_by(|&a, &b| key[b].partial_cmp(&key[a]).unwrap_or(std::cmp::Ordering::Equal));
        let m = (idx.len().max(2) - 1) as f64;
        for (pos, &i) in idx.iter().enumerate() {
            // 0 = the heart of it, 1 = the fringe
            out[i] = (r[c] + DEPTH_IN_SHELL * (pos as f64 / m - 0.5) * 2.0).max(MIN_R);
        }
    }
    out
}

/// Short relaxation: linked memories come close (short lines), nothing sits on top of anything, each memory stays
/// inside its constellation's reach, and the distance from the core follows importance.
fn settle(p: &mut [V3], lab: &[usize], links: &[(usize, usize, f64, u8)], imp: &[f64], r: &[f64], steps: usize, movable: Option<&[bool]>, anchor: Option<&[V3]>, want: &[f64]) {
    let n = p.len();
    if n < 2 {
        return;
    }
    for step in 0..steps {
        let cool = 1.0 - step as f64 / steps as f64;
        let mut f = vec![[0.0f64; 3]; n];
        for i in 0..n {
            for j in i + 1..n {
                let diff = [p[i][0] - p[j][0], p[i][1] - p[j][1], p[i][2] - p[j][2]];
                let d = len3(diff) + 1e-6;
                let push = 0.16 - d;
                if push > 0.0 {
                    let s = push * 0.6 / d;
                    for x in 0..3 {
                        f[i][x] += diff[x] * s;
                        f[j][x] -= diff[x] * s;
                    }
                }
            }
        }
        for &(a, b, w, _) in links {
            let vec = [p[b][0] - p[a][0], p[b][1] - p[a][1], p[b][2] - p[a][2]];
            let dist = len3(vec) + 1e-6;
            let rest = 0.2 + 0.3 * (1.0 - w);
            let s = (dist - rest) * (0.03 + 0.05 * w) / dist;
            for x in 0..3 {
                f[a][x] += vec[x] * s;
                f[b][x] -= vec[x] * s;
            }
        }
        for i in 0..n {
            let rr = len3(p[i]) + 1e-6;
            for x in 0..3 {
                f[i][x] += p[i][x] / rr * (want[i] - rr) * 0.25;
                if let Some(a) = anchor {
                    f[i][x] += (a[i][x] - p[i][x]) * 0.12; // keeps each memory in its place in the patch
                }
            }
            if movable.map(|m| !m[i]).unwrap_or(false) {
                continue;
            }
            let sl = len3(f[i]);
            let scale = (0.5 * cool + 0.2) / (sl / 0.04).max(1.0);
            for x in 0..3 {
                p[i][x] += f[i][x] * scale;
            }
        }
    }
}

// ---------------------------------------------------------------- lines
/// Prim's spanning tree over idx by similarity: every memory joined to the figure by its strongest link.
fn tree(idx: &[usize], s: &[Vec<f64>]) -> Vec<(usize, usize, f64)> {
    let m = idx.len();
    if m < 2 {
        return vec![];
    }
    let mut inn = vec![false; m];
    inn[0] = true;
    let mut best: Vec<f64> = (0..m).map(|j| s[idx[0]][idx[j]]).collect();
    let mut src = vec![0usize; m];
    let mut edges = vec![];
    for _ in 0..m - 1 {
        let j = (0..m).filter(|&j| !inn[j]).max_by(|&a, &b| best[a].partial_cmp(&best[b]).unwrap_or(std::cmp::Ordering::Equal)).unwrap();
        edges.push((idx[src[j]], idx[j], s[idx[src[j]]][idx[j]]));
        inn[j] = true;
        for q in 0..m {
            if !inn[q] && s[idx[j]][idx[q]] > best[q] {
                best[q] = s[idx[j]][idx[q]];
                src[q] = j;
            }
        }
    }
    edges
}

/// [i, j, similarity, tier]. Tier 0/1 stay inside a constellation. Tier 2 joins constellations: any two memories of
/// different constellations that are alike enough (each memory takes at most one), and every memory that belongs to a
/// second constellation joins the closest of that one's memories.
fn make_links(s: &[Vec<f64>], lab: &[usize], k: usize, also: &HashMap<usize, Vec<usize>>) -> Vec<(usize, usize, f64, u8)> {
    let n = lab.len();
    let mut links = vec![];
    let mut seen = HashSet::new();
    let mut deg = vec![0usize; n];
    let mut add = |i: usize, j: usize, sim: f64, tier: u8, links: &mut Vec<(usize, usize, f64, u8)>, deg: &mut Vec<usize>| -> bool {
        let key = (i.min(j), i.max(j));
        if i == j || !seen.insert(key) {
            return false;
        }
        links.push((key.0, key.1, round3(sim), tier));
        deg[i] += 1;
        deg[j] += 1;
        true
    };
    let members: Vec<Vec<usize>> = (0..k).map(|c| (0..n).filter(|&i| lab[i] == c).collect()).collect();
    for idx in &members {
        if idx.len() < 2 {
            continue;
        }
        for (i, j, sim) in tree(idx, s) {
            if sim >= TREE_MIN {
                add(i, j, sim, if sim >= TREE_STRONG { 0 } else { 1 }, &mut links, &mut deg);
            }
        }
        let mut cand: Vec<(f64, usize, usize)> = vec![];
        for &a in idx {
            let mut order: Vec<usize> = idx.clone();
            order.sort_by(|&x, &y| s[a][y].partial_cmp(&s[a][x]).unwrap_or(std::cmp::Ordering::Equal));
            for &q in order.iter().take(EXTRA_PER_MEMORY + 1) {
                if q != a && s[a][q] >= BRANCH_MIN {
                    cand.push((s[a][q], a, q));
                }
            }
        }
        cand.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal)); // strongest first, nobody takes more than a few
        for (sim, a, q) in cand {
            if deg[a] < BRANCH_DEGREE && deg[q] < BRANCH_DEGREE {
                add(a, q, sim, 1, &mut links, &mut deg);
            }
        }
    }
    let mut shared: Vec<(&usize, &Vec<usize>)> = also.iter().collect();
    shared.sort();
    for (&i, extra) in shared {
        for &g in extra {
            let mut idd = members[g].clone();
            idd.sort_by(|&x, &y| s[i][y].partial_cmp(&s[i][x]).unwrap_or(std::cmp::Ordering::Equal));
            for &j in idd.iter().take(2) {
                if s[i][j] >= SHARE_LINK_MIN {
                    add(i, j, s[i][j], 2, &mut links, &mut deg);
                }
            }
        }
    }
    // the bridges: the most alike pairs across constellations
    let mut cross: Vec<(f64, usize, usize)> = vec![];
    for i in 0..n {
        for j in i + 1..n {
            if lab[i] != lab[j] && s[i][j] >= BRIDGE_MIN {
                cross.push((s[i][j], i, j));
            }
        }
    }
    cross.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
    let budget = k.max((BRIDGE_TOTAL * n as f64) as usize);
    let mut per_pair: HashMap<(usize, usize), usize> = HashMap::new();
    let mut taken = vec![false; n];
    let mut made = 0;
    for (v, i, j) in cross {
        if made >= budget {
            break;
        }
        let pair = (lab[i].min(lab[j]), lab[i].max(lab[j]));
        if taken[i] || taken[j] || per_pair.get(&pair).copied().unwrap_or(0) >= BRIDGE_PAIR_MAX {
            continue;
        }
        if add(i, j, v, 2, &mut links, &mut deg) {
            *per_pair.entry(pair).or_insert(0) += 1;
            taken[i] = true;
            taken[j] = true;
            made += 1;
        }
    }
    links
}

/// The memories that sit about as close to another constellation as to their own: they belong to both.
fn shared_memories(v: &[Vec<f64>], lab: &[usize], k: usize) -> HashMap<usize, Vec<usize>> {
    let cents: Vec<Vec<f64>> = (0..k).map(|c| mean_unit(v, &(0..v.len()).filter(|&i| lab[i] == c).collect::<Vec<_>>())).collect();
    let mut cand: Vec<(f64, usize, usize)> = vec![];
    for i in 0..v.len() {
        let own = dot(&v[i], &cents[lab[i]]);
        let (other, best) = (0..k).filter(|&c| c != lab[i]).map(|c| (c, dot(&v[i], &cents[c]))).fold((0, f64::MIN), |a, b| if b.1 > a.1 { b } else { a });
        cand.push((own - best, i, other));
    }
    cand.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let cap = (SHARE_MAX * v.len() as f64) as usize;
    cand.into_iter().take(cap).filter(|c| c.0 < SHARE_MARGIN).map(|(_, i, o)| (i, vec![o])).collect()
}

// ---------------------------------------------------------------- the whole map
pub fn build(vectors: &[Vec<f32>], ids: &[String], importance: &[f64], bonded: &[usize], prev: Option<&State>) -> Layout {
    let n = ids.len();
    if n == 0 {
        return Layout { pos: vec![], links: vec![], groups: vec![], member: vec![], also: HashMap::new(), state: State::default() };
    }
    let v: Vec<Vec<f64>> = vectors.iter().map(|x| unit(&x.iter().map(|f| *f as f64).collect::<Vec<_>>())).collect();
    let mut raw: Vec<Vec<f64>> = (0..n).map(|i| (0..n).map(|j| if i == j { 0.0 } else { dot(&v[i], &v[j]) }).collect()).collect();
    for i in 0..n {
        raw[i][i] = 0.0;
    }
    let mut s = calibrate(&raw);
    for &a in bonded {
        for &b in bonded {
            if a != b {
                s[a][b] = s[a][b].max(SELF_BOND);
            }
        }
    }
    for i in 0..n {
        s[i][i] = 0.0;
    }
    let imp: Vec<f64> = importance.iter().map(|x| x.clamp(0.0, 1.0)).collect();
    let mut rng = Rng::from_ids(ids, "");

    let known: Vec<usize> = (0..n).filter(|&i| prev.map(|p| p.pos.contains_key(&ids[i]) && p.label.contains_key(&ids[i])).unwrap_or(false)).collect();
    let warm = prev.is_some() && known.len() as f64 >= WARM_START_SHARE * n as f64 && known.len() >= 8;
    let lab: Vec<usize>;
    let k;
    if warm {
        let p = prev.unwrap();
        let k0 = known.iter().map(|&i| p.label[&ids[i]]).max().unwrap_or(0) + 1;
        let mut tmp: Vec<Option<usize>> = vec![None; n];
        for &i in &known {
            tmp[i] = Some(p.label[&ids[i]]);
        }
        let cents: Vec<Option<Vec<f64>>> = (0..k0)
            .map(|c| {
                let m: Vec<usize> = known.iter().copied().filter(|&i| tmp[i] == Some(c)).collect();
                if m.is_empty() { None } else { Some(mean_unit(&v, &m)) }
            })
            .collect();
        for i in 0..n {
            if tmp[i].is_none() {
                tmp[i] = (0..k0).filter(|&c| cents[c].is_some()).max_by(|&a, &b| dot(cents[a].as_ref().unwrap(), &v[i]).partial_cmp(&dot(cents[b].as_ref().unwrap(), &v[i])).unwrap_or(std::cmp::Ordering::Equal));
            }
        }
        let mut used: Vec<usize> = tmp.iter().map(|x| x.unwrap_or(0)).collect();
        used.sort();
        used.dedup();
        lab = tmp.iter().map(|x| used.iter().position(|&u| u == x.unwrap_or(0)).unwrap()).collect();
        k = used.len();
    } else {
        let l = cluster(&v, ids, bonded);
        let mut used = l.clone();
        used.sort();
        used.dedup();
        lab = l.iter().map(|c| used.iter().position(|u| u == c).unwrap()).collect();
        k = used.len();
    }

    let also_raw = if k > 1 { shared_memories(&v, &lab, k) } else { HashMap::new() };
    let mut links = make_links(&s, &lab, k, &also_raw);
    let mut tz = typical(&v, &lab, k);
    if warm {
        // what is already on the map keeps the typicality it had, so adding a memory doesn't reshuffle the depths
        let old = &prev.unwrap().tz;
        for i in 0..n {
            if let Some(t) = old.get(&ids[i]) {
                tz[i] = *t;
            }
        }
    }
    let mut r = radii(&lab, &imp, k);

    let mut p: Vec<V3>;
    let mut applied: Vec<f64> = vec![];
    if warm {
        let prevs = prev.unwrap();
        let known_set: HashSet<usize> = known.iter().copied().collect();
        p = vec![[0.0; 3]; n];
        for &i in &known {
            p[i] = prevs.pos[&ids[i]];
        }
        let newi: Vec<usize> = (0..n).filter(|i| !known_set.contains(i)).collect();
        for &i in &newi {
            // beside the closest relative already on the map
            let j = known.iter().copied().max_by(|&a, &b| s[i][a].partial_cmp(&s[i][b]).unwrap_or(std::cmp::Ordering::Equal)).unwrap();
            p[i] = [p[j][0] + rng.gauss() * 0.05, p[j][1] + rng.gauss() * 0.05, p[j][2] + rng.gauss() * 0.05];
        }
        if !newi.is_empty() {
            let mut movable = vec![false; n];
            for &i in &newi {
                movable[i] = true;
            }
            let ls: Vec<_> = links.iter().copied().filter(|l| movable[l.0] || movable[l.1]).collect();
            let want = want_radii(&lab, &imp, &r, ids, &tz);
            settle(&mut p, &lab, &ls, &imp, &r, 25, Some(&movable), None, &want);
        }
        // the distance from the core follows importance, along each memory's own direction
        let wants = want_radii(&lab, &imp, &r, ids, &tz);
        applied = wants.clone();
        for i in 0..n {
            let want = wants[i];
            let rr = len3(p[i]) + 1e-9;
            // known memories drift toward where they belong by at most DEPTH_STEP a rebuild; new ones go straight there
            let goal = if known_set.contains(&i) {
                let before = prevs.want.get(&ids[i]).copied().unwrap_or(want);
                let step = (want - before).clamp(-DEPTH_STEP, DEPTH_STEP);
                applied[i] = before + step;
                rr + step
            } else {
                applied[i] = want;
                want
            };
            let f = goal.max(MIN_R) / rr;
            for x in 0..3 {
                p[i][x] *= f;
            }
        }
    } else {
        let (dirs, rr, theta) = place_groups(&v, &lab, k, &imp, &mut rng);
        r = rr;
        p = vec![[0.0; 3]; n];
        let want0 = want_radii(&lab, &imp, &r, ids, &tz);
        for c in 0..k {
            let idx: Vec<usize> = (0..n).filter(|&i| lab[i] == c).collect();
            let (t1, t2) = group_frame(dirs[c]);
            let q = patch_coords(&v, &idx, &mut rng);
            let reach = theta[c].tan() * 0.9;
            for (m, &i) in idx.iter().enumerate() {
                let mut d = [0.0; 3];
                for x in 0..3 {
                    d[x] = dirs[c][x] + (q[m][0] * t1[x] + q[m][1] * t2[x]) * reach;
                }
                let l = len3(d) + 1e-9;
                let rad = want0[i];
                for x in 0..3 {
                    p[i][x] = d[x] / l * rad;
                }
            }
        }
        for (&i, extra) in &also_raw {
            // a memory in two constellations sits toward the seam between them
            let l = len3(p[i]) + 1e-9;
            let mut d = [0.0; 3];
            for x in 0..3 {
                d[x] = p[i][x] / l * 0.6 + dirs[extra[0]][x] * 0.4;
            }
            let dl = len3(d) + 1e-9;
            for x in 0..3 {
                p[i][x] = d[x] / dl * l;
            }
        }
        let ls: Vec<_> = links.iter().copied().filter(|l| l.3 < 2).collect();
        let anchor = p.clone();
        settle(&mut p, &lab, &ls, &imp, &r, 30, None, Some(&anchor), &want0);
    }
    for q in p.iter_mut() {
        let l = len3(*q);
        if l < MIN_R {
            let f = MIN_R / l.max(1e-9);
            for x in 0..3 {
                q[x] *= f;
            }
        }
    }

    // a bridge that would run right across the map reads as a tangle: only neighbouring constellations are joined
    links.retain(|l| l.3 < 2 || len3([p[l.0][0] - p[l.1][0], p[l.0][1] - p[l.1][1], p[l.0][2] - p[l.1][2]]) <= BRIDGE_REACH);
    // long lines across a constellation are what makes it look tangled: they appear only when it is in focus
    for l in links.iter_mut() {
        if l.3 == 0 && len3([p[l.0][0] - p[l.1][0], p[l.0][1] - p[l.1][1], p[l.0][2] - p[l.1][2]]) > REST_LINE_MAX {
            l.3 = 1;
        }
    }
    let bonded_set: HashSet<usize> = bonded.iter().copied().collect();
    let mut groups = vec![];
    let mut gnum: HashMap<usize, usize> = HashMap::new();
    let mut member = vec![-1i64; n];
    for c in 0..k {
        let idx: Vec<usize> = (0..n).filter(|&i| lab[i] == c).collect();
        if idx.len() < GROUP_MIN {
            continue;
        }
        let centre = *idx.iter().max_by(|&&a, &&b| {
            let sa: f64 = idx.iter().map(|&q| s[a][q]).sum();
            let sb: f64 = idx.iter().map(|&q| s[b][q]).sum();
            sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
        }).unwrap();
        gnum.insert(c, groups.len());
        for &m in &idx {
            member[m] = groups.len() as i64;
        }
        groups.push(Group { centre, count: idx.len(), bonded: idx.iter().filter(|m| bonded_set.contains(m)).count() * 2 > idx.len() });
    }
    let wants = if warm { applied.clone() } else { want_radii(&lab, &imp, &r, ids, &tz) };
    let mut state = State::default();
    for i in 0..n {
        let want = wants[i];
        state.tz.insert(ids[i].clone(), tz[i]);
        state.pos.insert(ids[i].clone(), p[i]);
        state.label.insert(ids[i].clone(), lab[i]);
        state.want.insert(ids[i].clone(), want);
    }
    let mut also: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, gs) in also_raw {
        if gnum.contains_key(&lab[i]) {
            let f: Vec<usize> = gs.iter().filter_map(|g| gnum.get(g).copied()).collect();
            if !f.is_empty() {
                also.insert(i, f);
            }
        }
    }
    Layout { pos: p.iter().map(|q| [round3(q[0]), round3(q[1]), round3(q[2])]).collect(), links, groups, member, also, state }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three topics, each a handful of memories whose vectors point the same way, plus a little noise.
    fn topics(per: usize) -> (Vec<Vec<f32>>, Vec<String>, Vec<f64>) {
        let mut rng = Rng(7);
        let (mut vs, mut ids, mut imp) = (vec![], vec![], vec![]);
        for t in 0..3 {
            for m in 0..per {
                let mut v = vec![0.0f32; 24];
                v[t * 8] = 1.0;
                v[t * 8 + 1 + m % 5] = 0.5;
                for x in v.iter_mut() {
                    *x += (rng.gauss() * 0.05) as f32;
                }
                vs.push(v);
                ids.push(format!("t{t}-{m}"));
                imp.push(0.3 + 0.1 * (m % 3) as f64);
            }
        }
        (vs, ids, imp)
    }

    #[test]
    fn topics_become_constellations_with_short_lines() {
        let (v, ids, imp) = topics(10);
        let l = build(&v, &ids, &imp, &[], None);
        assert_eq!(l.pos.len(), 30);
        for t in 0..3 {
            let g: HashSet<i64> = (0..10).map(|m| l.member[t * 10 + m]).collect();
            assert_eq!(g.len(), 1, "topic {t} split or merged");
        }
        for &(a, b, _, tier) in &l.links {
            if tier < 2 {
                assert_eq!(l.member[a], l.member[b], "a line crosses constellations");
                let d = len3([l.pos[a][0] - l.pos[b][0], l.pos[a][1] - l.pos[b][1], l.pos[a][2] - l.pos[b][2]]);
                assert!(d < 1.6, "a constellation line is {d} long");
            }
        }
        assert!(l.pos.iter().all(|q| len3(*q) >= MIN_R - 0.01 && len3(*q) < 4.5));
    }

    #[test]
    fn a_known_map_keeps_its_places() {
        let (v, ids, imp) = topics(10);
        let first = build(&v, &ids, &imp, &[], None);
        let (mut v2, mut ids2, mut imp2) = (v.clone(), ids.clone(), imp.clone());
        v2.push(v[0].clone());
        ids2.push("new".into());
        imp2.push(0.5);
        let second = build(&v2, &ids2, &imp2, &[], Some(&first.state));
        for i in 0..30 {
            let d = len3([first.pos[i][0] - second.pos[i][0], first.pos[i][1] - second.pos[i][1], first.pos[i][2] - second.pos[i][2]]);
            assert!(d < 0.2, "memory {i} moved {d}");
        }
    }

    #[test]
    fn small_and_empty_maps_do_not_panic() {
        assert!(build(&[], &[], &[], &[], None).pos.is_empty());
        let l = build(&[vec![1.0, 0.0]], &["a".into()], &[0.5], &[], None);
        assert_eq!(l.pos.len(), 1);
        let l = build(&[vec![1.0, 0.0], vec![0.9, 0.1], vec![0.0, 1.0]], &["a".into(), "b".into(), "c".into()], &[0.5; 3], &[], None);
        assert_eq!(l.pos.len(), 3);
    }

    #[test]
    fn self_knowledge_is_one_constellation() {
        let (v, ids, imp) = topics(8);
        let l = build(&v, &ids, &imp, &[0, 9, 17, 20], None);
        let g = l.member[0];
        assert!(g >= 0 && l.member[9] == g && l.member[17] == g && l.member[20] == g);
        assert!(l.groups[g as usize].bonded);
    }

    #[test]
    fn a_memory_between_two_topics_belongs_to_both() {
        let (mut v, _, _) = topics(10);
        let mut mix = vec![0.0f32; 24];
        for x in 0..24 {
            let m0: f32 = (0..10).map(|q| v[q][x]).sum::<f32>() / 10.0;
            let m1: f32 = (10..20).map(|q| v[q][x]).sum::<f32>() / 10.0;
            mix[x] = 0.85 * m0 + m1; // about as much one topic as the other
        }
        v.push(mix);
        let mut lab: Vec<usize> = (0..30).map(|i| i / 10).collect();
        lab.push(0);
        let dense: Vec<Vec<f64>> = v.iter().map(|x| unit(&x.iter().map(|f| *f as f64).collect::<Vec<_>>())).collect();
        let also = shared_memories(&dense, &lab, 3);
        assert_eq!(also.get(&30), Some(&vec![1usize]), "it belongs to its second topic too");
        assert!(also.len() <= 6, "only the memories between topics are shared");
    }

    /// Lumi's real 1,515-memory corpus (dumped to a scratch folder): `cargo test real_corpus -- --ignored --nocapture`
    /// with LUMI_MIND_DUMP pointing at the folder holding mmdump.json and vecs.json.
    #[test]
    #[ignore]
    fn real_corpus() {
        let dir = std::env::var("LUMI_MIND_DUMP").expect("LUMI_MIND_DUMP");
        let d: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/mmdump.json")).unwrap()).unwrap();
        let vecs: Vec<Vec<f32>> = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/vecs.json")).unwrap()).unwrap();
        let ids: Vec<String> = d["ids"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
        let imp: Vec<f64> = d["importance"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        let bonded: Vec<usize> = d["bonded"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as usize).collect();
        let t = std::time::Instant::now();
        let l = build(&vecs, &ids, &imp, &bonded, None);
        let cold = t.elapsed();
        let mut tiers = [0usize; 3];
        let mut lens: Vec<f64> = vec![];
        for &(a, b, _, tier) in &l.links {
            tiers[tier as usize] += 1;
            if tier < 2 {
                lens.push(len3([l.pos[a][0] - l.pos[b][0], l.pos[a][1] - l.pos[b][1], l.pos[a][2] - l.pos[b][2]]));
            }
        }
        lens.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let t = std::time::Instant::now();
        let again = build(&vecs, &ids, &imp, &bonded, Some(&l.state));
        println!("cold {:?}, warm {:?}; groups {}, links {:?}, tier0/1 length median {:.2} p90 {:.2}", cold, t.elapsed(), l.groups.len(), tiers, lens[lens.len() / 2], lens[lens.len() * 9 / 10]);
        assert_eq!(again.pos.len(), ids.len());
        assert!(lens[lens.len() * 9 / 10] < 1.2);
    }
}
