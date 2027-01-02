use crate::types::RecipeSoA;

pub const PERMS_6: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

/// Generate all 280 unordered 3x3 partitions of 0..9 at compile time.
const fn gen_partitions_280() -> [[u8; 9]; 280] {
    let mut out = [[0u8; 9]; 280];
    let mut count = 0usize;
    let mut b0 = [0u8; 3];
    let mut b1 = [0u8; 3];
    let mut b2 = [0u8; 3];

    // Iterative / recursive const-compatible DFS via explicit stack of size 9
    // Since b0[0] is always 0 (symmetry breaking), iterate cleanly:
    // Actually simple nested loops over combinations are trivial in const fn!
    // Bucket 0 always starts with 0; choose 2 more from 1..9 (C(8,2) = 28).
    // Bucket 1 always starts with smallest remaining; choose 2 more from remaining 5 (C(5,2) = 10).
    // Bucket 2 gets the remaining 3. 28 * 10 = 280!
    b0[0] = 0;
    let mut i1 = 1u8;
    while i1 < 9 {
        b0[1] = i1;
        let mut i2 = i1 + 1;
        while i2 < 9 {
            b0[2] = i2;
            // Collect remaining 6 items
            let mut rem6 = [0u8; 6];
            let mut r_len = 0usize;
            let mut x = 1u8;
            while x < 9 {
                if x != i1 && x != i2 {
                    rem6[r_len] = x;
                    r_len += 1;
                }
                x += 1;
            }
            b1[0] = rem6[0];
            let mut j1 = 1usize;
            while j1 < 6 {
                b1[1] = rem6[j1];
                let mut j2 = j1 + 1;
                while j2 < 6 {
                    b1[2] = rem6[j2];
                    let mut k_len = 0usize;
                    let mut y = 1usize;
                    while y < 6 {
                        if y != j1 && y != j2 {
                            b2[k_len] = rem6[y];
                            k_len += 1;
                        }
                        y += 1;
                    }
                    out[count] = [b0[0], b0[1], b0[2], b1[0], b1[1], b1[2], b2[0], b2[1], b2[2]];
                    count += 1;
                    j2 += 1;
                }
                j1 += 1;
            }
            i2 += 1;
        }
        i1 += 1;
    }
    out
}

pub static PARTITIONS_280: [[u8; 9]; 280] = gen_partitions_280();

/// Zero-allocation stack-only Exact Quantity Optimizer (Branch & Bound).
/// `eval_price(chef_idx, rec_idx, qty) -> i32` returns exact single price.
/// `p_mat` is `C * R` flat matrix (used when `!chef_count_dep[c]` and for UB heuristic).
pub fn optimize_quantities<F>(
    recipes: &RecipeSoA,
    materials: &[i32; 47],
    p_mat: &[i32],
    chef_count_dep: &[bool],
    chefs9: &[usize; 9],
    recipes9: &[usize; 9],
    out_qty: &mut [i32; 9],
    max_nodes: i32,
    allow_partial: bool,
    mat_reduce_by_slot: Option<&[[i8; 47]; 3]>,
    limit_bonus_by_slot: Option<&[i32; 9]>,
    eval_price: F,
) -> i32
where
    F: Fn(usize, usize, i32) -> i32,
{
    let r_cnt = recipes.r_count;
    let mut need = [0i32; 47];
    let mut unit_p = [0i32; 9];
    let mut lim = [0i32; 9];
    let mut eff_a = [[0i16; 6]; 9];
    let mut has_count_dep = false;

    for i in 0..9 {
        let r = recipes9[i];
        let c = chefs9[i];
        let ml = recipes.mat_len[r] as usize;
        let mids = &recipes.mat_ids[r];
        let mqs = &recipes.mat_qtys[r];
        let l_bonus = match limit_bonus_by_slot {
            Some(lb) => lb[i],
            None => 0,
        };
        let raw_cap = recipes.base_cap[r] + l_bonus;
        let mut l = raw_cap;
        let slot_k = i / 3;
        for j in 0..ml {
            let mid = mids[j] as usize;
            let mut mq = mqs[j];
            if let Some(reds) = mat_reduce_by_slot {
                let rd = reds[slot_k][mid] as i16;
                if rd > 0 {
                    mq = (mq - rd).max(1);
                }
            }
            eff_a[i][j] = mq;
            let avail = materials[mid] / (mq as i32);
            if avail < l {
                l = avail;
            }
        }
        if l <= 0 {
            return -1;
        }
        lim[i] = l;
        if chef_count_dep[c] {
            has_count_dep = true;
        }
        let sp = eval_price(c, r, l);
        if sp <= 0 && !chef_count_dep[c] {
            return -1;
        }
        unit_p[i] = sp;
        for j in 0..ml {
            let mid = mids[j] as usize;
            need[mid] += (eff_a[i][j] as i32) * l;
        }
    }

    const MAX_MB: usize = 16;
    let mut bottle_mats = [0usize; MAX_MB];
    let mut mb = 0usize;
    let mut is_bottle = [false; 47];
    // Bitmask of touched materials avoids scanning unused materials
    let mut touched_mask = 0u64;
    for i in 0..9 {
        let r = recipes9[i];
        let ml = recipes.mat_len[r] as usize;
        let mids = &recipes.mat_ids[r];
        for j in 0..ml {
            touched_mask |= 1u64 << (mids[j] as usize);
        }
    }
    let mut tm = touched_mask;
    while tm != 0 {
        let m = tm.trailing_zeros() as usize;
        tm &= tm - 1;
        if m >= 1 && m < 47 && need[m] > materials[m] {
            if mb < MAX_MB {
                bottle_mats[mb] = m;
                mb += 1;
            }
            is_bottle[m] = true;
        }
    }

    if mb == 0 {
        let mut total = 0i32;
        for i in 0..9 {
            let c = chefs9[i];
            let r = recipes9[i];
            let l = lim[i];
            if !chef_count_dep[c] {
                out_qty[i] = l;
                total += unit_p[i] * l;
            } else {
                let mut best_q = l;
                let mut best_s = 0i32;
                for q in 1..=l {
                    let s = eval_price(c, r, q) * q;
                    if s > best_s {
                        best_s = s;
                        best_q = q;
                    }
                }
                if best_s <= 0 {
                    return -1;
                }
                out_qty[i] = best_q;
                total += best_s;
            }
        }
        return total;
    }

    let mut coupled = [0usize; 9];
    let mut k_cnt = 0usize;
    let mut fixed_score = 0i32;
    let mut rem_b = *materials;

    for i in 0..9 {
        let r = recipes9[i];
        let ml = recipes.mat_len[r] as usize;
        let mids = &recipes.mat_ids[r];
        let mut touches = false;
        for j in 0..ml {
            if is_bottle[mids[j] as usize] {
                touches = true;
                break;
            }
        }
        if !touches {
            let c = chefs9[i];
            let l = lim[i];
            let (best_q, best_s) = if !chef_count_dep[c] {
                (l, unit_p[i] * l)
            } else {
                let mut bq = l;
                let mut bs = 0i32;
                for q in 1..=l {
                    let s = eval_price(c, r, q) * q;
                    if s > bs {
                        bs = s;
                        bq = q;
                    }
                }
                (bq, bs)
            };
            if best_s <= 0 {
                return -1;
            }
            out_qty[i] = best_q;
            fixed_score += best_s;
            for j in 0..ml {
                rem_b[mids[j] as usize] -= (eff_a[i][j] as i32) * best_q;
            }
        } else {
            coupled[k_cnt] = i;
            k_cnt += 1;
        }
    }

    let mut min_need = [0i32; 47];
    for idx in 0..k_cnt {
        let slot = coupled[idx];
        let r = recipes9[slot];
        let ml = recipes.mat_len[r] as usize;
        let mids = &recipes.mat_ids[r];
        for j in 0..ml {
            min_need[mids[j] as usize] += eff_a[slot][j] as i32;
        }
    }
    for m_idx in 0..mb {
        let bm = bottle_mats[m_idx];
        if min_need[bm] > rem_b[bm] {
            return -1;
        }
    }

    // Stack arrays: max K=9, max Mb=16 (fits in L1 cache!)
    let mut a_mat = [[0i32; MAX_MB]; 9];
    let mut cap = [0i32; MAX_MB];
    for m_idx in 0..mb {
        cap[m_idx] = rem_b[bottle_mats[m_idx]];
    }

    let mut c_lim = [0i32; 9];
    let mut c_price = [0i32; 9];
    let mut c_metric = [0.0f64; 9];

    for idx in 0..k_cnt {
        let slot = coupled[idx];
        let r = recipes9[slot];
        c_lim[idx] = lim[slot];
        c_price[idx] = p_mat[chefs9[slot] * r_cnt + r];
        let ml = recipes.mat_len[r] as usize;
        let mids = &recipes.mat_ids[r];
        let mut sc = 0.0f64;
        for j in 0..ml {
            let mid = mids[j] as usize;
            let q = eff_a[slot][j] as i32;
            for m_idx in 0..mb {
                if bottle_mats[m_idx] == mid {
                    a_mat[idx][m_idx] = q;
                    sc += (q as f64) / (cap[m_idx].max(1) as f64);
                    break;
                }
            }
        }
        c_metric[idx] = (c_price[idx] as f64) / sc.max(1e-9);
    }

    // Insertion sort order[0..k_cnt] descending by c_metric (K <= 9!)
    let mut order = [0usize; 9];
    for i in 0..k_cnt {
        order[i] = i;
    }
    for i in 1..k_cnt {
        let key = order[i];
        let key_m = c_metric[key];
        let mut j = i;
        while j > 0 && c_metric[order[j - 1]] < key_m {
            order[j] = order[j - 1];
            j -= 1;
        }
        order[j] = key;
    }

    let mut o_a = [[0i32; MAX_MB]; 9];
    let mut o_lim = [0i32; 9];
    let mut o_price = [0i32; 9];
    let mut o_slot = [0usize; 9];
    let mut suffix_min = [[0i32; MAX_MB]; 10];

    for i in 0..k_cnt {
        let src = order[i];
        o_lim[i] = c_lim[src];
        o_price[i] = c_price[src];
        o_slot[i] = coupled[src];
        for m in 0..mb {
            o_a[i][m] = a_mat[src][m];
        }
    }
    for i in (0..k_cnt).rev() {
        for m in 0..mb {
            suffix_min[i][m] = suffix_min[i + 1][m] + o_a[i][m];
        }
    }

    if !allow_partial {
        let mut tc = cap;
        for m in 0..mb {
            tc[m] -= suffix_min[0][m];
        }
        let mut sc = 0i32;
        for i in 0..k_cnt {
            let mut add_max = o_lim[i] - 1;
            for m in 0..mb {
                let w = o_a[i][m];
                if w > 0 {
                    let av = tc[m] / w;
                    if av < add_max {
                        add_max = av;
                    }
                }
            }
            let q = 1 + add_max.max(0);
            out_qty[o_slot[i]] = q;
            sc += if !has_count_dep {
                o_price[i] * q
            } else {
                let sl = o_slot[i];
                eval_price(chefs9[sl], recipes9[sl], q) * q
            };
            for m in 0..mb {
                tc[m] -= o_a[i][m] * (q - 1);
            }
        }
        return fixed_score + sc;
    }

    // Precompute ratio_order per bottleneck material (stack arrays!)
    let mut ratio_order = [[0usize; 9]; MAX_MB];
    let mut ratio_len = [0usize; MAX_MB];
    for m in 0..mb {
        let mut len = 0usize;
        for i in 0..k_cnt {
            if o_a[i][m] > 0 {
                ratio_order[m][len] = i;
                len += 1;
            }
        }
        // Sort descending by o_price[i] / o_a[i][m]
        for a in 1..len {
            let key = ratio_order[m][a];
            let kr = (o_price[key] as f64) / (o_a[key][m] as f64);
            let mut b = a;
            while b > 0 {
                let prev = ratio_order[m][b - 1];
                if (o_price[prev] as f64) / (o_a[prev][m] as f64) < kr {
                    ratio_order[m][b] = prev;
                    b -= 1;
                } else {
                    break;
                }
            }
            ratio_order[m][b] = key;
        }
        ratio_len[m] = len;
    }

    struct BbCtx<'a, F> {
        k_cnt: usize,
        mb: usize,
        max_nodes: i32,
        nodes: i32,
        has_count_dep: bool,
        chefs9: &'a [usize; 9],
        recipes9: &'a [usize; 9],
        o_a: &'a [[i32; 16]; 9],
        o_lim: &'a [i32; 9],
        o_price: &'a [i32; 9],
        o_slot: &'a [usize; 9],
        suffix_min: &'a [[i32; 16]; 10],
        ratio_order: &'a [[usize; 9]; 16],
        ratio_len: &'a [usize; 16],
        eval_price: F,
        best_coupled: i32,
        best_q: [i32; 9],
        cur_q: [i32; 9],
        cur_cap: [i32; 16],
    }

    impl<'a, F: Fn(usize, usize, i32) -> i32> BbCtx<'a, F> {
        fn dfs(&mut self, d: usize, cur_score: i32) {
            if d == self.k_cnt {
                if cur_score > self.best_coupled {
                    self.best_coupled = cur_score;
                    for i in 0..self.k_cnt {
                        self.best_q[i] = self.cur_q[i];
                    }
                }
                return;
            }
            self.nodes += 1;
            if self.nodes > self.max_nodes {
                return;
            }

            let mut sum_max_feas = 0i32;
            let mut item_max = [0i32; 9];
            for i in d..self.k_cnt {
                let mut q_max = self.o_lim[i];
                for m in 0..self.mb {
                    let w = self.o_a[i][m];
                    if w > 0 {
                        let reserve = self.suffix_min[d][m] - w;
                        let av = (self.cur_cap[m] - reserve) / w;
                        if av < q_max {
                            q_max = av;
                        }
                    }
                }
                if q_max < 1 {
                    return;
                }
                item_max[i] = q_max;
                sum_max_feas += self.o_price[i] * q_max;
            }
            if cur_score + sum_max_feas <= self.best_coupled {
                return;
            }

            let mut min_ub = sum_max_feas;
            for m in 0..self.mb {
                let mut rem = self.cur_cap[m];
                let mut ub = 0i32;
                for i in d..self.k_cnt {
                    let w = self.o_a[i][m];
                    if w == 0 {
                        ub += self.o_price[i] * item_max[i];
                    } else {
                        rem -= w;
                        ub += self.o_price[i];
                    }
                }
                if rem < 0 {
                    return;
                }
                let r_len = self.ratio_len[m];
                for p in 0..r_len {
                    if rem <= 0 {
                        break;
                    }
                    let i = self.ratio_order[m][p];
                    if i < d {
                        continue;
                    }
                    let w = self.o_a[i][m];
                    let extra_max = item_max[i] - 1;
                    if extra_max <= 0 {
                        continue;
                    }
                    let max_c = w * extra_max;
                    if rem >= max_c {
                        rem -= max_c;
                        ub += self.o_price[i] * extra_max;
                    } else {
                        ub += ((rem as i64 * self.o_price[i] as i64) / (w as i64)) as i32;
                        break;
                    }
                }
                if ub < min_ub {
                    min_ub = ub;
                    if cur_score + min_ub <= self.best_coupled {
                        return;
                    }
                }
            }

            let mut q = item_max[d];
            while q >= 1 {
                self.cur_q[d] = q;
                for m in 0..self.mb {
                    self.cur_cap[m] -= self.o_a[d][m] * q;
                }
                let item_sc = if !self.has_count_dep {
                    self.o_price[d] * q
                } else {
                    let sl = self.o_slot[d];
                    (self.eval_price)(self.chefs9[sl], self.recipes9[sl], q) * q
                };
                self.dfs(d + 1, cur_score + item_sc);
                for m in 0..self.mb {
                    self.cur_cap[m] += self.o_a[d][m] * q;
                }
                if self.nodes > self.max_nodes {
                    return;
                }
                q -= 1;
            }
        }
    }

    let mut ctx = BbCtx {
        k_cnt,
        mb,
        max_nodes,
        nodes: 0,
        has_count_dep,
        chefs9,
        recipes9,
        o_a: &o_a,
        o_lim: &o_lim,
        o_price: &o_price,
        o_slot: &o_slot,
        suffix_min: &suffix_min,
        ratio_order: &ratio_order,
        ratio_len: &ratio_len,
        eval_price,
        best_coupled: -1,
        best_q: [0; 9],
        cur_q: [0; 9],
        cur_cap: cap,
    };
    ctx.dfs(0, 0);
    if ctx.best_coupled < 0 {
        return -1;
    }
    for i in 0..k_cnt {
        out_qty[o_slot[i]] = ctx.best_q[i];
    }
    fixed_score + ctx.best_coupled
}

/// Zero-allocation fast LP upper-bound pruning test (supports MaterialReduce & 席丰陨/selfMaxLimit!).
#[inline]
pub fn fast_can_beat_target_ex(
    recipes: &RecipeSoA,
    materials: &[i32; 47],
    p_mat: &[i32],
    chefs9: &[usize; 9],
    recipes9: &[usize; 9],
    target_score: i32,
    mat_reduce_by_slot: Option<&[[i8; 47]; 3]>,
    limit_bonus_by_slot: Option<&[i32; 9]>,
) -> bool {
    let r_cnt = recipes.r_count;
    let mut sum_max = 0i32;
    let mut sp9 = [0i32; 9];
    let mut lim9 = [0i32; 9];
    let mut eff_a = [[0i16; 6]; 9];
    let has_red = mat_reduce_by_slot.is_some();

    for i in 0..9 {
        let r = recipes9[i];
        let sp = unsafe { *p_mat.get_unchecked(chefs9[i] * r_cnt + r) };
        if sp <= 0 {
            return false;
        }
        let ml = recipes.mat_len[r] as usize;
        let mids = &recipes.mat_ids[r];
        let mqs = &recipes.mat_qtys[r];
        let l = if !has_red && limit_bonus_by_slot.is_none() {
            for j in 0..ml {
                eff_a[i][j] = mqs[j];
            }
            unsafe { *recipes.max_limit.get_unchecked(r) }
        } else {
            let lb = match limit_bonus_by_slot {
                Some(b) => b[i],
                None => 0,
            };
            let mut cap = recipes.base_cap[r] + lb;
            let slot_k = i / 3;
            for j in 0..ml {
                let mid = mids[j] as usize;
                let mut mq = mqs[j];
                if let Some(reds) = mat_reduce_by_slot {
                    let rd = reds[slot_k][mid] as i16;
                    if rd > 0 {
                        mq = (mq - rd).max(1);
                    }
                }
                eff_a[i][j] = mq;
                let av = materials[mid] / (mq as i32);
                if av < cap {
                    cap = av;
                }
            }
            if cap <= 0 {
                return false;
            }
            cap
        };
        sp9[i] = sp;
        lim9[i] = l;
        sum_max += sp * l;
    }
    if sum_max <= target_score {
        return false;
    }

    let mut need = [0i32; 47];
    let mut min_need = [0i32; 47];
    let mut touched_mask = 0u64;
    for i in 0..9 {
        let r = recipes9[i];
        let l = lim9[i];
        let ml = recipes.mat_len[r] as usize;
        let mids = &recipes.mat_ids[r];
        for j in 0..ml {
            let m = mids[j] as usize;
            let q = eff_a[i][j] as i32;
            touched_mask |= 1u64 << m;
            need[m] += q * l;
            min_need[m] += q;
        }
    }

    // Stack-only fractional knapsack bound per congested material (only touched materials!)
    // Also record bottleneck materials for joint Lagrangian dual UB when >= 2 materials are congested!
    let mut bm_ids = [0usize; 8];
    let mut bm_caps = [0.0f64; 8];
    let mut mb = 0usize;
    let mut tm = touched_mask;
    while tm != 0 {
        let m = tm.trailing_zeros() as usize;
        tm &= tm - 1;
        if m == 0 || m >= 47 { continue; }
        if min_need[m] > materials[m] {
            return false;
        }
        if need[m] > materials[m] {
            if mb < 8 {
                bm_ids[mb] = m;
                bm_caps[mb] = materials[m] as f64;
                mb += 1;
            }
            let mut rem = materials[m] - min_need[m];
            let mut ub = 0i32;
            let mut items = [(0.0f64, 0i32, 0i32, 0i32); 9]; // (ratio, sp, w, extra)
            let mut n_it = 0usize;
            for i in 0..9 {
                let r = recipes9[i];
                let sp = sp9[i];
                let l = lim9[i];
                let ml = recipes.mat_len[r] as usize;
                let mids = &recipes.mat_ids[r];
                let mut w = 0i32;
                for j in 0..ml {
                    if mids[j] as usize == m {
                        w = eff_a[i][j] as i32;
                        break;
                    }
                }
                if w == 0 {
                    ub += sp * l;
                } else {
                    ub += sp;
                    if l > 1 {
                        items[n_it] = ((sp as f64) / (w as f64), sp, w, l - 1);
                        n_it += 1;
                    }
                }
            }
            for a in 1..n_it {
                let key = items[a];
                let mut b = a;
                while b > 0 && items[b - 1].0 < key.0 {
                    items[b] = items[b - 1];
                    b -= 1;
                }
                items[b] = key;
            }
            for k in 0..n_it {
                if rem <= 0 {
                    break;
                }
                let (_, sp, w, extra) = items[k];
                let max_u = w * extra;
                if rem >= max_u {
                    rem -= max_u;
                    ub += sp * extra;
                } else {
                    ub += ((rem as i64 * sp as i64) / (w as i64)) as i32;
                    break;
                }
            }
            if ub <= target_score {
                return false;
            }
        }
    }

    // Joint Multi-Material Lagrangian Dual Upper Bound (10-step subgradient, zero-false-pruning mathematical UB!)
    // Triggers ONLY when >= 2 bottleneck materials interact simultaneously (the exact case that blows up B&B!)
    if mb >= 2 {
        let mut a_mat = [[0.0f64; 8]; 9];
        let mut p_f = [0.0f64; 9];
        let mut c_f = [0.0f64; 9];
        for i in 0..9 {
            p_f[i] = sp9[i] as f64;
            c_f[i] = lim9[i] as f64;
            let r = recipes9[i];
            let ml = recipes.mat_len[r] as usize;
            let mids = &recipes.mat_ids[r];
            for j in 0..ml {
                let mid = mids[j] as usize;
                for b in 0..mb {
                    if bm_ids[b] == mid {
                        a_mat[i][b] = eff_a[i][j] as f64;
                        break;
                    }
                }
            }
        }
        let mut lam = [0.0f64; 8];
        let tgt_f = target_score as f64;
        let mut step_scale = 0.45f64;
        for _it in 0..10 {
            let mut dual = 0.0f64;
            let mut subg = [0.0f64; 8];
            for b in 0..mb {
                dual += lam[b] * bm_caps[b];
                subg[b] = -bm_caps[b];
            }
            for i in 0..9 {
                let mut cost = 0.0f64;
                for b in 0..mb {
                    cost += lam[b] * a_mat[i][b];
                }
                let rc = p_f[i] - cost;
                let q_opt = if rc > 0.0 { c_f[i] } else { 1.0 };
                dual += rc * q_opt;
                for b in 0..mb {
                    subg[b] += a_mat[i][b] * q_opt;
                }
            }
            // Mathematical guarantee: ANY lambda >= 0 yields a valid LP upper bound; +2.0 guards f64 rounding.
            if dual + 2.0 <= tgt_f {
                return false;
            }
            let mut norm2 = 0.0f64;
            for b in 0..mb {
                norm2 += subg[b] * subg[b];
            }
            if norm2 < 1e-9 {
                break;
            }
            let gap = (dual - tgt_f * 0.96).max(500.0);
            let alpha = step_scale * gap / norm2;
            for b in 0..mb {
                let nv = lam[b] + alpha * subg[b];
                lam[b] = if nv > 0.0 { nv } else { 0.0 };
            }
            step_scale *= 0.86;
        }
    }
    true
}

#[inline]
pub fn fast_can_beat_target(
    recipes: &RecipeSoA,
    materials: &[i32; 47],
    p_mat: &[i32],
    chefs9: &[usize; 9],
    recipes9: &[usize; 9],
    target_score: i32,
) -> bool {
    fast_can_beat_target_ex(recipes, materials, p_mat, chefs9, recipes9, target_score, None, None)
}

/// Optimal assignment of 9 recipes (with fixed quantities) to 3 chefs using 280 unordered partitions * 6 perms.
pub fn best_assign_9_to_3_chefs<F>(
    c0: usize,
    c1: usize,
    c2: usize,
    recipes9: &[usize; 9],
    qty9: &[i32; 9],
    eval_price: F,
) -> Option<(i32, [usize; 9], [i32; 9])>
where
    F: Fn(usize, usize, i32) -> i32,
{
    let chefs = [c0, c1, c2];
    let mut s_mat = [[0i64; 9]; 3];
    for k in 0..3 {
        let c = chefs[k];
        for i in 0..9 {
            let sp = eval_price(c, recipes9[i], qty9[i]);
            s_mat[k][i] = if sp > 0 { (sp as i64) * (qty9[i] as i64) } else { -1_000_000_000_i64 };
        }
    }

    let mut best_score = -1i64;
    let mut best_p_idx = 0usize;
    let mut best_perm = 0usize;

    for p in 0..280 {
        let pt = &PARTITIONS_280[p];
        let p0 = pt[0] as usize;
        let p1 = pt[1] as usize;
        let p2 = pt[2] as usize;
        let p3 = pt[3] as usize;
        let p4 = pt[4] as usize;
        let p5 = pt[5] as usize;
        let p6 = pt[6] as usize;
        let p7 = pt[7] as usize;
        let p8 = pt[8] as usize;

        let g00 = s_mat[0][p0] + s_mat[0][p1] + s_mat[0][p2];
        let g01 = s_mat[0][p3] + s_mat[0][p4] + s_mat[0][p5];
        let g02 = s_mat[0][p6] + s_mat[0][p7] + s_mat[0][p8];

        let g10 = s_mat[1][p0] + s_mat[1][p1] + s_mat[1][p2];
        let g11 = s_mat[1][p3] + s_mat[1][p4] + s_mat[1][p5];
        let g12 = s_mat[1][p6] + s_mat[1][p7] + s_mat[1][p8];

        let g20 = s_mat[2][p0] + s_mat[2][p1] + s_mat[2][p2];
        let g21 = s_mat[2][p3] + s_mat[2][p4] + s_mat[2][p5];
        let g22 = s_mat[2][p6] + s_mat[2][p7] + s_mat[2][p8];

        let s = g00 + g11 + g22;
        if s > best_score { best_score = s; best_p_idx = p; best_perm = 0; }
        let s = g00 + g12 + g21;
        if s > best_score { best_score = s; best_p_idx = p; best_perm = 1; }
        let s = g01 + g10 + g22;
        if s > best_score { best_score = s; best_p_idx = p; best_perm = 2; }
        let s = g01 + g12 + g20;
        if s > best_score { best_score = s; best_p_idx = p; best_perm = 3; }
        let s = g02 + g10 + g21;
        if s > best_score { best_score = s; best_p_idx = p; best_perm = 4; }
        let s = g02 + g11 + g20;
        if s > best_score { best_score = s; best_p_idx = p; best_perm = 5; }
    }

    if best_score <= 0 {
        return None;
    }
    let pt = &PARTITIONS_280[best_p_idx];
    let perm = PERMS_6[best_perm];
    let mut out_rec = [0usize; 9];
    let mut out_qty = [0i32; 9];
    for k in 0..3 {
        let b = perm[k];
        for j in 0..3 {
            let idx = pt[b * 3 + j] as usize;
            out_rec[k * 3 + j] = recipes9[idx];
            out_qty[k * 3 + j] = qty9[idx];
        }
    }
    Some((best_score as i32, out_rec, out_qty))
}
