use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use crate::price::cal_single_price;
use crate::qty_bb::{best_assign_9_to_3_chefs, fast_can_beat_target, optimize_quantities, PARTITIONS_280};
use crate::types::SolverState;

#[derive(Default)]
struct FxHasher {
    hash: u64,
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x517cc1b727220a95;
        let mut h = self.hash;
        let mut i = 0;
        while i + 8 <= bytes.len() {
            let v = u64::from_ne_bytes([
                bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3],
                bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7],
            ]);
            h = (h.rotate_left(5) ^ v).wrapping_mul(K);
            i += 8;
        }
        while i < bytes.len() {
            h = (h.rotate_left(5) ^ (bytes[i] as u64)).wrapping_mul(K);
            i += 1;
        }
        self.hash = h;
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.hash = (self.hash.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517cc1b727220a95);
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.hash = (self.hash.rotate_left(5) ^ i).wrapping_mul(0x517cc1b727220a95);
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.hash = (self.hash.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517cc1b727220a95);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

type FxHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;
type FxHashSet<K> = HashSet<K, BuildHasherDefault<FxHasher>>;

#[derive(Clone, Debug)]
pub struct EliteEntry {
    pub score: i32,
    pub chefs: [usize; 3],
    pub recipes: [usize; 9],
    pub qty: [i32; 9],
}

#[derive(Clone, Debug)]
pub struct Stage01Result {
    pub score: i32,
    pub chefs: [usize; 3],
    pub recipes: [usize; 9],
    pub qty: [i32; 9],
    pub elites: Vec<EliteEntry>,
}

#[inline(always)]
fn eval_base_price(state: &SolverState, c: usize, r: usize, q: i32) -> i32 {
    let ch = &state.chefs[c];
    if !ch.count_dep {
        unsafe { *state.base_p.get_unchecked(c * state.recipes.r_count + r) }
    } else {
        cal_single_price(ch, &ch.base_se, &state.recipes, r, q)
    }
}

pub fn run_stage0_and_1(state: &SolverState) -> Option<Stage01Result> {
    let max_s = state.cfg.max_search_mode;
    let bw = if max_s { state.cfg.beam_width.max(480) } else { state.cfg.beam_width };
    let mg = if max_s { state.cfg.max_groups_keep.max(1400) } else { state.cfg.max_groups_keep };
    let lns = if max_s { state.cfg.lns_rounds.max(8) } else { state.cfg.lns_rounds };
    let elite_keep = if max_s { 32 } else { 16 };
    let elites = run_stage0_beam(state, bw, mg, elite_keep);
    if elites.is_empty() {
        return None;
    }
    Some(run_stage1_lns(state, &elites, state.cfg.allow_partial_qty, lns))
}

fn run_stage0_beam(
    state: &SolverState,
    beam_width: usize,
    max_groups_keep: usize,
    elite_keep: usize,
) -> Vec<EliteEntry> {
    let c_cnt = state.chefs.len();
    let r_cnt = state.recipes.r_count;
    let p_mat = &state.base_p;
    let recipes = &state.recipes;
    let mats = &state.materials;

    let mut rec_max_single = vec![0i32; r_cnt];
    let mut rec_max_total = vec![0i32; r_cnt];
    let mut rec_scarce_eff = vec![0.0f64; r_cnt];

    for r in 0..r_cnt {
        let mut best_sp = 0i32;
        for c in 0..c_cnt {
            let sp = p_mat[c * r_cnt + r];
            if sp > best_sp {
                best_sp = sp;
            }
        }
        rec_max_single[r] = best_sp;
        rec_max_total[r] = best_sp * recipes.max_limit[r];
        let mut sc = 0.0f64;
        let ml = recipes.mat_len[r] as usize;
        for j in 0..ml {
            let mid = recipes.mat_ids[r][j] as usize;
            sc += (recipes.mat_qtys[r][j] as f64) / (mats[mid].max(1) as f64);
        }
        rec_scarce_eff[r] = if sc > 0.0 { (best_sp as f64) / sc } else { best_sp as f64 };
    }

    let max_s = state.cfg.max_search_mode;
    let mut cand_set = FxHashSet::with_capacity_and_hasher(320, Default::default());
    let mut by_total: Vec<usize> = (0..r_cnt).collect();
    by_total.sort_unstable_by(|&a, &b| rec_max_total[b].cmp(&rec_max_total[a]));
    for &r in by_total.iter().take(if max_s { 200 } else { 150 }) {
        cand_set.insert(r);
    }

    let mut by_scarce: Vec<usize> = (0..r_cnt).collect();
    by_scarce.sort_unstable_by(|&a, &b| {
        rec_scarce_eff[b]
            .partial_cmp(&rec_scarce_eff[a])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for &r in by_scarce.iter().take(if max_s { 70 } else { 50 }) {
        cand_set.insert(r);
    }

    let mut chef_best: Vec<(usize, i32)> = (0..c_cnt)
        .map(|c| {
            let mut t0 = 0i32;
            let mut t1 = 0i32;
            let mut t2 = 0i32;
            let base = c * r_cnt;
            for r in 0..r_cnt {
                let v = p_mat[base + r] * recipes.max_limit[r];
                if v > t0 {
                    t2 = t1;
                    t1 = t0;
                    t0 = v;
                } else if v > t1 {
                    t2 = t1;
                    t1 = v;
                } else if v > t2 {
                    t2 = v;
                }
            }
            (c, t0 + t1 + t2)
        })
        .collect();
    chef_best.sort_unstable_by(|a, b| b.1.cmp(&a.1));

    let top_chef_take = if max_s { 36 } else { 28 };
    let top_rec_per_chef = if max_s { 15 } else { 12 };
    for &(c, _) in chef_best.iter().take(top_chef_take.min(c_cnt)) {
        let base = c * r_cnt;
        let mut top_r: Vec<usize> = (0..r_cnt).filter(|&r| p_mat[base + r] > 0).collect();
        top_r.sort_unstable_by(|&a, &b| {
            (p_mat[base + b] * recipes.max_limit[b]).cmp(&(p_mat[base + a] * recipes.max_limit[a]))
        });
        for &r in top_r.iter().take(top_rec_per_chef) {
            cand_set.insert(r);
        }
    }

    let mut cand_recipes: Vec<usize> = cand_set.into_iter().collect();
    cand_recipes.sort_unstable_by(|&a, &b| rec_max_total[b].cmp(&rec_max_total[a]));
    let cr = cand_recipes.len();

    let mut cr_mat_len = vec![0u8; cr];
    let mut cr_mat_ids = vec![[0u8; 6]; cr];
    let mut cr_mat_qtys = vec![[0i16; 6]; cr];
    let mut cr_max_single = vec![0i32; cr];
    let mut cr_max_lim = vec![0i32; cr];
    for i in 0..cr {
        let r = cand_recipes[i];
        cr_max_single[i] = rec_max_single[r];
        cr_max_lim[i] = recipes.max_limit[r];
        cr_mat_len[i] = recipes.mat_len[r];
        cr_mat_ids[i] = recipes.mat_ids[r];
        cr_mat_qtys[i] = recipes.mat_qtys[r];
    }

    struct BeamState {
        score: i32,
        rank_score: f64,
        picks: [u32; 9],
        used_ci: [u16; 9],
        len: usize,
        rem_mat: [i32; 47],
    }

    struct FinalGroup {
        score: i32,
        pairs: [u32; 9],
    }

    let mut all_final_keys: FxHashSet<[u32; 9]> = FxHashSet::with_capacity_and_hasher(4096, Default::default());
    let mut beam_final_lists: Vec<Vec<FinalGroup>> = Vec::with_capacity(3);

    let bk = if max_s { 7usize } else { 6usize };
    let beam_specs = [
        (beam_width, bk, 0.0f64),
        ((beam_width * 55) / 100, bk, 0.35f64),
        ((beam_width * 40) / 100, bk, 0.90f64),
    ];

    for &(width, branch_k, scarce_w) in &beam_specs {
        let mut local_final: Vec<FinalGroup> = Vec::new();
        let mut beam: Vec<BeamState> = vec![BeamState {
            score: 0,
            rank_score: 0.0,
            picks: [0; 9],
            used_ci: [0; 9],
            len: 0,
            rem_mat: *mats,
        }];

        for depth in 0..9usize {
            let mut next_map: FxHashMap<[u32; 9], usize> = FxHashMap::with_capacity_and_hasher(width * 4, Default::default());
            let mut next_vec: Vec<BeamState> = Vec::with_capacity(width * 4);

            let k_exp = if depth == 0 {
                20.min(cr)
            } else if depth <= 2 {
                branch_k + 2
            } else {
                branch_k
            };

            let mut top_c = [0usize; 24];
            let mut top_qv = [0i32; 24];
            let mut top_rv = [0i32; 24];
            let mut top_rk = [0.0f64; 24];

            for st in &beam {
                let rem = &st.rem_mat;
                let u_len = st.len;
                let mut t_len = 0usize;
                let mut min_rk = -1e18f64;

                for ci in 0..cr {
                    let ci16 = ci as u16;
                    let mut dup = false;
                    for u in 0..u_len {
                        if st.used_ci[u] == ci16 {
                            dup = true;
                            break;
                        }
                    }
                    if dup {
                        continue;
                    }
                    let mut q = cr_max_lim[ci];
                    let ml = cr_mat_len[ci] as usize;
                    let mids = &cr_mat_ids[ci];
                    let mqs = &cr_mat_qtys[ci];
                    for j in 0..ml {
                        let av = rem[mids[j] as usize] / (mqs[j] as i32);
                        if av < q {
                            q = av;
                            if q == 0 {
                                break;
                            }
                        }
                    }
                    if q <= 0 {
                        continue;
                    }
                    let raw_val = cr_max_single[ci] * q;
                    let rk_val = if scarce_w > 0.0 {
                        let mut dyn_cost = 0.0f64;
                        for j in 0..ml {
                            dyn_cost += ((mqs[j] as i32 * q) as f64)
                                / (rem[mids[j] as usize].max(1) as f64);
                        }
                        (raw_val as f64) / (1.0 + scarce_w * dyn_cost)
                    } else {
                        raw_val as f64
                    };

                    if t_len < k_exp {
                        let mut p = t_len;
                        t_len += 1;
                        while p > 0 && rk_val > top_rk[p - 1] {
                            top_rk[p] = top_rk[p - 1];
                            top_rv[p] = top_rv[p - 1];
                            top_qv[p] = top_qv[p - 1];
                            top_c[p] = top_c[p - 1];
                            p -= 1;
                        }
                        top_rk[p] = rk_val;
                        top_rv[p] = raw_val;
                        top_qv[p] = q;
                        top_c[p] = ci;
                        if t_len == k_exp {
                            min_rk = top_rk[k_exp - 1];
                        }
                    } else if rk_val > min_rk {
                        let mut p = k_exp - 1;
                        while p > 0 && rk_val > top_rk[p - 1] {
                            top_rk[p] = top_rk[p - 1];
                            top_rv[p] = top_rv[p - 1];
                            top_qv[p] = top_qv[p - 1];
                            top_c[p] = top_c[p - 1];
                            p -= 1;
                        }
                        top_rk[p] = rk_val;
                        top_rv[p] = raw_val;
                        top_qv[p] = q;
                        top_c[p] = ci;
                        min_rk = top_rk[k_exp - 1];
                    }
                }

                for t in 0..t_len {
                    let ci = top_c[t];
                    let q = top_qv[t];
                    let new_score = st.score + top_rv[t];
                    let new_rank = st.rank_score + top_rk[t];
                    let code = ((cand_recipes[ci] as u32) << 10) | (q as u32);
                    let mut new_picks = st.picks;
                    let mut pos = u_len;
                    while pos > 0 && new_picks[pos - 1] > code {
                        new_picks[pos] = new_picks[pos - 1];
                        pos -= 1;
                    }
                    new_picks[pos] = code;

                    if depth == 8 {
                        if all_final_keys.insert(new_picks) {
                            local_final.push(FinalGroup { score: new_score, pairs: new_picks });
                        }
                        continue;
                    }

                    if let Some(&ex_idx) = next_map.get(&new_picks) {
                        if new_rank > next_vec[ex_idx].rank_score {
                            next_vec[ex_idx].rank_score = new_rank;
                            next_vec[ex_idx].score = new_score;
                        }
                        continue;
                    }

                    let mut new_rem = st.rem_mat;
                    let ml = cr_mat_len[ci] as usize;
                    for j in 0..ml {
                        new_rem[cr_mat_ids[ci][j] as usize] -= (cr_mat_qtys[ci][j] as i32) * q;
                    }
                    let mut new_used = st.used_ci;
                    new_used[u_len] = ci as u16;
                    let idx = next_vec.len();
                    next_map.insert(new_picks, idx);
                    next_vec.push(BeamState {
                        score: new_score,
                        rank_score: new_rank,
                        picks: new_picks,
                        used_ci: new_used,
                        len: u_len + 1,
                        rem_mat: new_rem,
                    });
                }
            }

            if depth < 8 {
                next_vec.sort_unstable_by(|a, b| {
                    b.rank_score
                        .partial_cmp(&a.rank_score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| b.score.cmp(&a.score))
                });
                if next_vec.len() > width {
                    next_vec.truncate(width);
                }
                beam = next_vec;
            }
        }

        local_final.sort_unstable_by(|a, b| b.score.cmp(&a.score));
        beam_final_lists.push(local_final);
    }

    let quotas = [
        (max_groups_keep * 65) / 100,
        (max_groups_keep * 20) / 100,
        (max_groups_keep * 15) / 100,
    ];
    let mut kept_groups: Vec<FinalGroup> = Vec::with_capacity(max_groups_keep);
    for (b, list) in beam_final_lists.into_iter().enumerate() {
        for fg in list.into_iter().take(quotas[b]) {
            kept_groups.push(fg);
        }
    }
    let keep_n = kept_groups.len();
    if keep_n == 0 {
        return Vec::new();
    }

    // Compact items & sparse active triples
    let mut item_map: FxHashMap<u32, u32> = FxHashMap::with_capacity_and_hasher(512, Default::default());
    let mut item_r: Vec<usize> = Vec::new();
    let mut item_q: Vec<i32> = Vec::new();
    let mut group_compact = vec![0u32; keep_n * 9];

    for g in 0..keep_n {
        let base = g * 9;
        for j in 0..9 {
            let code = kept_groups[g].pairs[j];
            let id = *item_map.entry(code).or_insert_with(|| {
                let nid = item_r.len() as u32;
                item_r.push((code >> 10) as usize);
                item_q.push((code & 1023) as i32);
                nid
            });
            group_compact[base + j] = id;
        }
        group_compact[base..base + 9].sort_unstable();
    }

    let m_cnt = item_r.len();
    let mut item_score = vec![0i32; c_cnt * m_cnt];
    for c in 0..c_cnt {
        let base = c * m_cnt;
        for id in 0..m_cnt {
            let sp = eval_base_price(state, c, item_r[id], item_q[id]);
            item_score[base + id] = if sp > 0 { sp * item_q[id] } else { 0 };
        }
    }

    let mut triple_map: FxHashMap<u64, u32> = FxHashMap::with_capacity_and_hasher(keep_n * 16, Default::default());
    let mut t_a: Vec<usize> = Vec::new();
    let mut t_b: Vec<usize> = Vec::new();
    let mut t_c: Vec<usize> = Vec::new();
    let mut group_part_triples = vec![0u32; keep_n * 280 * 3];

    for g in 0..keep_n {
        let g_base = g * 9;
        for p in 0..280 {
            let pt = &PARTITIONS_280[p];
            let out_base = (g * 280 + p) * 3;
            for b in 0..3 {
                let a = group_compact[g_base + pt[b * 3] as usize] as u64;
                let b1 = group_compact[g_base + pt[b * 3 + 1] as usize] as u64;
                let c1 = group_compact[g_base + pt[b * 3 + 2] as usize] as u64;
                let key = (a << 40) | (b1 << 20) | c1;
                let tid = *triple_map.entry(key).or_insert_with(|| {
                    let nid = t_a.len() as u32;
                    t_a.push(a as usize);
                    t_b.push(b1 as usize);
                    t_c.push(c1 as usize);
                    nid
                });
                group_part_triples[out_base + b] = tid;
            }
        }
    }

    let t_cnt = t_a.len();
    let mut t_score = vec![[0i32; 3]; t_cnt];
    let mut t_chef = vec![[-1i32; 3]; t_cnt];

    for t in 0..t_cnt {
        let i0 = t_a[t];
        let i1 = t_b[t];
        let i2 = t_c[t];
        let mut s0 = 0i32;
        let mut s1 = 0i32;
        let mut s2 = 0i32;
        let mut c0 = -1i32;
        let mut c1 = -1i32;
        let mut c2 = -1i32;
        for c in 0..c_cnt {
            let base = c * m_cnt;
            let v0 = unsafe { *item_score.get_unchecked(base + i0) };
            if v0 == 0 { continue; }
            let v1 = unsafe { *item_score.get_unchecked(base + i1) };
            if v1 == 0 { continue; }
            let v2 = unsafe { *item_score.get_unchecked(base + i2) };
            if v2 == 0 { continue; }
            let tot = v0 + v1 + v2;
            if tot > s0 {
                s2 = s1; c2 = c1; s1 = s0; c1 = c0; s0 = tot; c0 = c as i32;
            } else if tot > s1 {
                s2 = s1; c2 = c1; s1 = tot; c1 = c as i32;
            } else if tot > s2 {
                s2 = tot; c2 = c as i32;
            }
        }
        t_score[t] = [s0, s1, s2];
        t_chef[t] = [c0, c1, c2];
    }

    let mut global_max = 0i32;
    let mut min_elite = 0i32;
    let mut elites: FxHashMap<[usize; 3], EliteEntry> = FxHashMap::with_capacity_and_hasher(elite_keep + 2, Default::default());

    for g in 0..keep_n {
        let g_base = g * 9;
        let p_start = g * 280;
        for p in 0..280 {
            let o_base = (p_start + p) * 3;
            let t0 = group_part_triples[o_base] as usize;
            let t1 = group_part_triples[o_base + 1] as usize;
            let t2 = group_part_triples[o_base + 2] as usize;
            let b0 = t_score[t0][0];
            let b1 = t_score[t1][0];
            let b2 = t_score[t2][0];
            if b0 == 0 || b1 == 0 || b2 == 0 {
                continue;
            }
            let threshold = if elites.len() < elite_keep {
                min_elite
            } else {
                min_elite.max(((global_max as f64) * 0.98) as i32)
            };
            if b0 + b1 + b2 <= threshold {
                continue;
            }

            let mut best_match = threshold;
            let mut bc0 = -1i32;
            let mut bc1 = -1i32;
            let mut bc2 = -1i32;

            for i in 0..3 {
                let s0 = t_score[t0][i];
                if s0 == 0 || s0 + b1 + b2 <= best_match { break; }
                let ch0 = t_chef[t0][i];
                for j in 0..3 {
                    let s1 = t_score[t1][j];
                    if s1 == 0 || s0 + s1 + b2 <= best_match { break; }
                    let ch1 = t_chef[t1][j];
                    if ch1 == ch0 { continue; }
                    let s01 = s0 + s1;
                    for k in 0..3 {
                        let s2 = t_score[t2][k];
                        if s2 == 0 || s01 + s2 <= best_match { break; }
                        let ch2 = t_chef[t2][k];
                        if ch2 == ch0 || ch2 == ch1 { continue; }
                        best_match = s01 + s2;
                        bc0 = ch0;
                        bc1 = ch1;
                        bc2 = ch2;
                        break;
                    }
                }
            }

            if bc0 >= 0 {
                if best_match > global_max {
                    global_max = best_match;
                }
                let mut key = [bc0 as usize, bc1 as usize, bc2 as usize];
                key.sort_unstable();
                let replace = elites.get(&key).map_or(true, |prev| best_match > prev.score);
                if replace {
                    let pt = &PARTITIONS_280[p];
                    let mut recs = [0usize; 9];
                    let mut qtys = [0i32; 9];
                    for idx in 0..9 {
                        let item_id = group_compact[g_base + pt[idx] as usize] as usize;
                        recs[idx] = item_r[item_id];
                        qtys[idx] = item_q[item_id];
                    }
                    elites.insert(
                        key,
                        EliteEntry {
                            score: best_match,
                            chefs: [bc0 as usize, bc1 as usize, bc2 as usize],
                            recipes: recs,
                            qty: qtys,
                        },
                    );
                    if elites.len() > elite_keep {
                        let mut wk = [0usize; 3];
                        let mut ws = i32::MAX;
                        for (&ek, ev) in &elites {
                            if ev.score < ws {
                                ws = ev.score;
                                wk = ek;
                            }
                        }
                        elites.remove(&wk);
                        min_elite = ws;
                    }
                }
            }
        }
    }

    let mut res: Vec<EliteEntry> = elites.into_values().collect();
    res.sort_unstable_by(|a, b| b.score.cmp(&a.score));
    res
}

fn run_stage1_lns(
    state: &SolverState,
    elites: &[EliteEntry],
    allow_partial: bool,
    lns_rounds: usize,
) -> Stage01Result {
    let c_cnt = state.chefs.len();
    let r_cnt = state.recipes.r_count;
    let p_mat = &state.base_p;
    let recipes = &state.recipes;
    let mats = &state.materials;
    let chef_count_dep: Vec<bool> = state.chefs.iter().map(|c| c.count_dep).collect();

    let chef_ranked: Vec<Vec<(usize, i32, i32)>> = (0..c_cnt)
        .map(|c| {
            let base = c * r_cnt;
            let mut list: Vec<(usize, i32, i32)> = Vec::new();
            for r in 0..r_cnt {
                let sp = p_mat[base + r];
                if sp > 0 {
                    list.push((r, sp * recipes.max_limit[r], sp));
                }
            }
            list.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
            list
        })
        .collect();

    let mut best_score = 0i32;
    let mut best_chefs = [0usize; 3];
    let mut best_recipes = [0usize; 9];
    let mut best_qty = [0i32; 9];

    let mut record = |c0: usize, c1: usize, c2: usize, rec9: &[usize; 9], qty9: &[i32; 9], sc: i32| {
        if sc > best_score {
            best_score = sc;
            best_chefs = [c0, c1, c2];
            best_recipes = *rec9;
            best_qty = *qty9;
        }
    };

    let eval_exact = |c0: usize, c1: usize, c2: usize, rec9: &[usize; 9], max_nodes: i32| -> Option<(i32, [usize; 9], [i32; 9])> {
        let chefs9 = [c0, c0, c0, c1, c1, c1, c2, c2, c2];
        let mut qty9 = [0i32; 9];
        let sc = optimize_quantities(
            recipes,
            mats,
            p_mat,
            &chef_count_dep,
            &chefs9,
            rec9,
            &mut qty9,
            max_nodes,
            allow_partial,
            None,
            None,
            |c, r, q| eval_base_price(state, c, r, q),
        );
        if sc <= 0 {
            return None;
        }
        if let Some((re_sc, re_rec, re_qty)) =
            best_assign_9_to_3_chefs(c0, c1, c2, rec9, &qty9, |c, r, q| eval_base_price(state, c, r, q))
        {
            if re_sc > sc {
                let mut qty2 = [0i32; 9];
                let sc2 = optimize_quantities(
                    recipes,
                    mats,
                    p_mat,
                    &chef_count_dep,
                    &chefs9,
                    &re_rec,
                    &mut qty2,
                    max_nodes,
                    allow_partial,
                    None,
                    None,
                    |c, r, q| eval_base_price(state, c, r, q),
                );
                if sc2 > re_sc {
                    return Some((sc2, re_rec, qty2));
                }
                return Some((re_sc, re_rec, re_qty));
            }
        }
        Some((sc, *rec9, qty9))
    };

    let mut polished_seeds: Vec<EliteEntry> = Vec::with_capacity(elites.len());
    for e in elites {
        record(e.chefs[0], e.chefs[1], e.chefs[2], &e.recipes, &e.qty, e.score);
        if let Some((ps, pr, pq)) = eval_exact(e.chefs[0], e.chefs[1], e.chefs[2], &e.recipes, 3500) {
            record(e.chefs[0], e.chefs[1], e.chefs[2], &pr, &pq, ps);
            if ps >= e.score {
                polished_seeds.push(EliteEntry { score: ps, chefs: e.chefs, recipes: pr, qty: pq });
                continue;
            }
        }
        polished_seeds.push(e.clone());
    }

    let max_s = state.cfg.max_search_mode;
    polished_seeds.sort_unstable_by(|a, b| b.score.cmp(&a.score));
    let top_n = polished_seeds.len().min(if max_s { 12 } else { 5 });
    let mut top_seeds: Vec<EliteEntry> = polished_seeds[..top_n].to_vec();

    let mut in_set = vec![false; r_cnt];
    let mut other_used = vec![false; r_cnt];
    let mut tmp_qty9 = [0i32; 9];

    for seed in &mut top_seeds {
        let mut cur_chefs = seed.chefs;
        let mut cur_recs = seed.recipes;
        let mut cur_qty = seed.qty;
        let mut cur_score = seed.score;

        for _round in 0..lns_rounds {
            let mut improved = false;
            in_set.fill(false);
            for &r in &cur_recs {
                in_set[r] = true;
            }

            // 1-Recipe Swap
            for slot in 0..9 {
                let list = &chef_ranked[cur_chefs[slot / 3]];
                let old_r = cur_recs[slot];
                let lim = list.len().min(if max_s { 130 } else { 100 });
                let mut best_r: Option<usize> = None;
                let mut best_sc = cur_score;
                let chefs9 = [
                    cur_chefs[0], cur_chefs[0], cur_chefs[0],
                    cur_chefs[1], cur_chefs[1], cur_chefs[1],
                    cur_chefs[2], cur_chefs[2], cur_chefs[2],
                ];
                in_set[old_r] = false;
                for &(cr, _, _) in &list[..lim] {
                    if in_set[cr] { continue; }
                    cur_recs[slot] = cr;
                    if !fast_can_beat_target(recipes, mats, p_mat, &chefs9, &cur_recs, best_sc) {
                        continue;
                    }
                    let sc = optimize_quantities(
                        recipes,
                        mats,
                        p_mat,
                        &chef_count_dep,
                        &chefs9,
                        &cur_recs,
                        &mut tmp_qty9,
                        2500,
                        allow_partial,
                        None,
                        None,
                        |c, r, q| eval_base_price(state, c, r, q),
                    );
                    if sc > best_sc {
                        best_sc = sc;
                        best_r = Some(cr);
                    }
                }
                if let Some(br) = best_r {
                    cur_recs[slot] = br;
                    in_set[br] = true;
                    if let Some((ps, pr, pq)) = eval_exact(cur_chefs[0], cur_chefs[1], cur_chefs[2], &cur_recs, 4500) {
                        record(cur_chefs[0], cur_chefs[1], cur_chefs[2], &pr, &pq, ps);
                        if ps > cur_score {
                            cur_score = ps;
                            cur_recs = pr;
                            cur_qty = pq;
                        }
                    }
                    improved = true;
                } else {
                    cur_recs[slot] = old_r;
                    in_set[old_r] = true;
                }
            }

            // 1-Chef Swap
            for pos in 0..3 {
                let mut best_c: Option<usize> = None;
                let mut best_r9 = cur_recs;
                let mut best_q9 = cur_qty;
                let mut best_sc = cur_score;

                other_used.fill(false);
                for i in 0..9 {
                    if i / 3 != pos {
                        other_used[cur_recs[i]] = true;
                    }
                }

                for cand_chef in 0..c_cnt {
                    if cand_chef == cur_chefs[0] || cand_chef == cur_chefs[1] || cand_chef == cur_chefs[2] {
                        continue;
                    }
                    let c_a = if pos == 0 { cand_chef } else { cur_chefs[0] };
                    let c_b = if pos == 1 { cand_chef } else { cur_chefs[1] };
                    let c_c = if pos == 2 { cand_chef } else { cur_chefs[2] };

                    let mut cookable = 0;
                    for &r in &cur_recs {
                        if p_mat[cand_chef * r_cnt + r] > 0 {
                            cookable += 1;
                        }
                    }
                    if cookable >= 3 {
                        if let Some((ps, pr, pq)) = eval_exact(c_a, c_b, c_c, &cur_recs, 1500) {
                            record(c_a, c_b, c_c, &pr, &pq, ps);
                            if ps > best_sc {
                                best_sc = ps;
                                best_c = Some(cand_chef);
                                best_r9 = pr;
                                best_q9 = pq;
                            }
                        }
                    }

                    let list = &chef_ranked[cand_chef];
                    if list.len() < 3 {
                        continue;
                    }
                    let mut try_recs = cur_recs;
                    let mut picked = 0usize;
                    for &(r, _, _) in list {
                        if other_used[r] { continue; }
                        try_recs[pos * 3 + picked] = r;
                        picked += 1;
                        if picked == 3 { break; }
                    }
                    if picked == 3 {
                        let chefs9 = [c_a, c_a, c_a, c_b, c_b, c_b, c_c, c_c, c_c];
                        if fast_can_beat_target(recipes, mats, p_mat, &chefs9, &try_recs, best_sc) {
                            if let Some((ps, pr, pq)) = eval_exact(c_a, c_b, c_c, &try_recs, 2000) {
                                record(c_a, c_b, c_c, &pr, &pq, ps);
                                if ps > best_sc {
                                    best_sc = ps;
                                    best_c = Some(cand_chef);
                                    best_r9 = pr;
                                    best_q9 = pq;
                                }
                            }
                        }
                    }
                }

                if let Some(bc) = best_c {
                    cur_chefs[pos] = bc;
                    cur_recs = best_r9;
                    cur_qty = best_q9;
                    cur_score = best_sc;
                    improved = true;
                }
            }

            if !improved {
                break;
            }
        }
        seed.chefs = cur_chefs;
        seed.recipes = cur_recs;
        seed.qty = cur_qty;
        seed.score = cur_score;
    }

    // Final exact polish
    if best_score > 0 {
        let chefs9 = [
            best_chefs[0], best_chefs[0], best_chefs[0],
            best_chefs[1], best_chefs[1], best_chefs[1],
            best_chefs[2], best_chefs[2], best_chefs[2],
        ];
        let f_sc = optimize_quantities(
            recipes,
            mats,
            p_mat,
            &chef_count_dep,
            &chefs9,
            &best_recipes,
            &mut tmp_qty9,
            if max_s { 50000 } else { 30000 },
            allow_partial,
            None,
            None,
            |c, r, q| eval_base_price(state, c, r, q),
        );
        if f_sc >= best_score {
            best_score = f_sc;
            best_qty = tmp_qty9;
        }
    }

    top_seeds.sort_unstable_by(|a, b| b.score.cmp(&a.score));
    Stage01Result {
        score: best_score,
        chefs: best_chefs,
        recipes: best_recipes,
        qty: best_qty,
        elites: top_seeds,
    }
}
