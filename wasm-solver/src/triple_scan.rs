use crate::price::{cal_full_proxy_single_price_fast, EffectiveChefTech};
use crate::stage2::{apply_equip_ops, build_coupled_ses};
use crate::types::{SkillEffect, SolverState};

const TOP_R: usize = 64;

#[inline(always)]
fn cand_better(a: (i32, usize, usize, usize), b: (i32, usize, usize, usize)) -> bool {
    a.0 > b.0 || (a.0 == b.0 && (a.1, a.2, a.3) < (b.1, b.2, b.3))
}

#[inline(always)]
fn cand_cmp(a: &(i32, usize, usize, usize), b: &(i32, usize, usize, usize)) -> std::cmp::Ordering {
    b.0.cmp(&a.0)
        .then_with(|| a.1.cmp(&b.1))
        .then_with(|| a.2.cmp(&b.2))
        .then_with(|| a.3.cmp(&b.3))
}

#[derive(Copy, Clone)]
pub struct TopRecEntry {
    pub r: usize,
    pub skill_mask: u8,
    pub rarity: u8,
    pub base_cap: i32,
    pub mat_len: u8,
    pub mat_ids: [u8; 6],
    pub mat_qtys: [i16; 6],
}

pub struct ScanCacheCh1 {
    pub chef_list: Vec<usize>,
    pub kr: usize,
    pub top_recs: [TopRecEntry; TOP_R],
    pub best_eq_idx: Vec<usize>,
    pub has_outgoing: Vec<bool>,
    pub disk_lv: Vec<i16>,
    pub x_hint_bon: Vec<i32>,
    pub solo_se: Vec<SkillEffect>,
    pub solo_top6: Vec<[(u8, i32, i32); 6]>,
    pub solo_len: Vec<usize>,
}

pub struct ScanCacheCh2 {
    pub chef_list: Vec<usize>,
    pub kr: usize,
    pub top_recs: [TopRecEntry; TOP_R_WIDE],
    pub best_eq_idx: Vec<usize>,
    pub has_outgoing: Vec<bool>,
    pub disk_lv: Vec<i16>,
    pub x_hint_bon: Vec<i32>,
    pub solo_se: Vec<SkillEffect>,
    pub solo_top8: Vec<[(u8, i32, i32); 8]>,
    pub solo_len: Vec<usize>,
}

#[inline(always)]
fn top6_for_chef(
    state: &SolverState,
    top_recs: &[TopRecEntry; TOP_R],
    kr: usize,
    c: usize,
    se: &SkillEffect,
    d_lv: i16,
    x_bon: i32,
    mat_red: &[i8; 47],
    any_red: bool,
    per_skill_mask: u8,
    out: &mut [(u8, i32, i32); 6],
) -> usize {
    let ch = &state.chefs[c];
    let recipes = &state.recipes;
    let mats = &state.materials;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment;
    let et = EffectiveChefTech::from(ch, se);
    let mut len = 0usize;
    let mut min_v = 0i32;

    for ri in 0..kr {
        let tr = unsafe { top_recs.get_unchecked(ri) };
        let r = tr.r;
        let sp0 = cal_full_proxy_single_price_fast(
            ch,
            se,
            &et,
            recipes,
            r,
            recipes.max_limit[r],
            enable_disk,
            enable_cond,
            &state.best_cond_bonus,
            d_lv,
        );
        if sp0 <= 0 {
            continue;
        }
        let sp = if per_skill_mask != 0 && (tr.skill_mask & per_skill_mask) != 0 {
            sp0 + (sp0 >> 3)
        } else {
            sp0
        };
        let mut cap = tr.base_cap + x_bon + se.self_max_limit[tr.rarity as usize] as i32;
        let ml = tr.mat_len as usize;
        for j in 0..ml {
            let mid = tr.mat_ids[j] as usize;
            let mq = if any_red && mat_red[mid] > 0 {
                (tr.mat_qtys[j] as i32 - mat_red[mid] as i32).max(1)
            } else {
                tr.mat_qtys[j] as i32
            };
            let av = mats[mid] / mq;
            if av < cap {
                cap = av;
                if cap == 0 { break; }
            }
        }
        if cap <= 0 {
            continue;
        }
        let v = sp * cap;
        if len < 6 {
            let mut pos = len;
            len += 1;
            while pos > 0 && v > out[pos - 1].2 {
                out[pos] = out[pos - 1];
                pos -= 1;
            }
            out[pos] = (ri as u8, sp0, v);
            if len == 6 {
                min_v = out[5].2;
            }
        } else if v > min_v {
            let mut pos = 5;
            while pos > 0 && v > out[pos - 1].2 {
                out[pos] = out[pos - 1];
                pos -= 1;
            }
            out[pos] = (ri as u8, sp0, v);
            min_v = out[5].2;
        }
    }
    len
}

fn build_scan_cache_ch1(state: &SolverState, chef_list: &[usize]) -> Option<ScanCacheCh1> {
    let n = chef_list.len();
    let r_cnt = state.recipes.r_count;
    if n < 3 || r_cnt < 9 {
        return None;
    }

    let recipes = &state.recipes;
    let mats = &state.materials;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment;
    let enable_equip = state.cfg.enable_equip;
    let enable_full_auras = state.cfg.enable_full_auras;

    // 1. Select Top-64 contest recipes packed into L1-cache-friendly contiguous array!
    let mut rec_max_tot = vec![0i32; r_cnt];
    let mut rec_scarce = vec![0.0f64; r_cnt];
    let mut rec_steam_tot = vec![0i32; r_cnt];
    for r in 0..r_cnt {
        let mut best_sp = 0i32;
        for &c in &chef_list[..n] {
            let sp = state.base_p[c * r_cnt + r];
            if sp > best_sp {
                best_sp = sp;
            }
        }
        let tot = best_sp * recipes.max_limit[r];
        rec_max_tot[r] = tot;
        if (recipes.skill_mask[r] & 32) != 0 {
            rec_steam_tot[r] = tot;
        }
        let mut sc = 0.0f64;
        let ml = recipes.mat_len[r] as usize;
        for j in 0..ml {
            let mid = recipes.mat_ids[r][j] as usize;
            sc += (recipes.mat_qtys[r][j] as f64) / (mats[mid].max(1) as f64);
        }
        rec_scarce[r] = if sc > 0.0 { (best_sp as f64) / sc } else { best_sp as f64 };
    }

    let mut picked_r = Vec::with_capacity(TOP_R);
    let mut seen_r = vec![false; r_cnt];

    let mut by_tot: Vec<usize> = (0..r_cnt).collect();
    by_tot.sort_unstable_by(|&a, &b| rec_max_tot[b].cmp(&rec_max_tot[a]));
    for &r in by_tot.iter().take(44) {
        if rec_max_tot[r] > 0 && !seen_r[r] {
            seen_r[r] = true;
            picked_r.push(r);
        }
    }

    let mut by_sc: Vec<usize> = (0..r_cnt).collect();
    by_sc.sort_unstable_by(|&a, &b| {
        rec_scarce[b]
            .partial_cmp(&rec_scarce[a])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for &r in by_sc.iter().take(12) {
        if rec_max_tot[r] > 0 && !seen_r[r] && picked_r.len() < TOP_R {
            seen_r[r] = true;
            picked_r.push(r);
        }
    }

    let mut by_st: Vec<usize> = (0..r_cnt).filter(|&r| rec_steam_tot[r] > 0).collect();
    by_st.sort_unstable_by(|&a, &b| rec_steam_tot[b].cmp(&rec_steam_tot[a]));
    for &r in by_st.iter().take(8) {
        if !seen_r[r] && picked_r.len() < TOP_R {
            seen_r[r] = true;
            picked_r.push(r);
        }
    }
    for &r in &by_tot {
        if picked_r.len() >= TOP_R {
            break;
        }
        if rec_max_tot[r] > 0 && !seen_r[r] {
            seen_r[r] = true;
            picked_r.push(r);
        }
    }

    let kr = picked_r.len();
    if kr < 9 {
        return None;
    }
    let mut top_recs = [TopRecEntry {
        r: 0,
        skill_mask: 0,
        rarity: 1,
        base_cap: 1,
        mat_len: 0,
        mat_ids: [0; 6],
        mat_qtys: [0; 6],
    }; TOP_R];
    for idx in 0..kr {
        let r = picked_r[idx];
        top_recs[idx] = TopRecEntry {
            r,
            skill_mask: recipes.skill_mask[r],
            rarity: recipes.rarity[r],
            base_cap: recipes.base_cap[r],
            mat_len: recipes.mat_len[r],
            mat_ids: recipes.mat_ids[r],
            mat_qtys: recipes.mat_qtys[r],
        };
    }

    // 2. Precompute per-chef best representative 3★ equip index + outgoing-aura flag + disk/xifeng hints
    let mut best_eq_idx = vec![usize::MAX; n];
    let mut has_outgoing = vec![false; n];
    let mut disk_lv = vec![0i16; n];
    let mut x_hint_bon = vec![0i32; n];

    for i in 0..n {
        let c = chef_list[i];
        let ch = &state.chefs[c];
        disk_lv[i] = ch.disk_max_level + ch.amber_level_bonus;
        x_hint_bon[i] = if enable_disk && ch.disk_green_cnt > 0 {
            (ch.disk_green_cnt as i32) * (disk_lv[i] as i32)
        } else {
            0
        };
        has_outgoing[i] = enable_full_auras
            && (ch.partial_len > 0
                || ch.next_len > 0
                || ch.partial_per_rank_len > 0
                || ch.same_skill_len > 0
                || ch.per_skill_len > 0
                || ch.partial_mat_red.iter().any(|&v| v > 0));

        if enable_equip && !state.fast_equip_indices.is_empty() {
            let base_se = ch.naked_se;
            let eval_top3 = |se: &SkillEffect| -> i32 {
                let et = EffectiveChefTech::from(ch, se);
                let mut t0 = 0i32;
                let mut t1 = 0i32;
                let mut t2 = 0i32;
                for ri in 0..kr {
                    let tr = &top_recs[ri];
                    let sp = cal_full_proxy_single_price_fast(
                        ch,
                        se,
                        &et,
                        recipes,
                        tr.r,
                        recipes.max_limit[tr.r],
                        enable_disk,
                        enable_cond,
                        &state.best_cond_bonus,
                        disk_lv[i],
                    );
                    if sp <= 0 { continue; }
                    let cap = (tr.base_cap + x_hint_bon[i] + se.self_max_limit[tr.rarity as usize] as i32).min(60);
                    let v = sp * cap.min(recipes.max_limit[tr.r] + x_hint_bon[i]);
                    if v > t0 { t2 = t1; t1 = t0; t0 = v; }
                    else if v > t1 { t2 = t1; t1 = v; }
                    else if v > t2 { t2 = v; }
                }
                t0 + t1 + t2
            };
            let mut best_s = eval_top3(&base_se);
            let mut b_eq = usize::MAX;
            for &eidx in &state.fast_equip_indices {
                let se = apply_equip_ops(state, &base_se, ch, eidx);
                let s = eval_top3(&se);
                if s > best_s {
                    best_s = s;
                    b_eq = eidx;
                }
            }
            best_eq_idx[i] = b_eq;
        }
    }

    let mut solo_se = Vec::with_capacity(n);
    let mut solo_top6 = vec![[(0u8, 0i32, i32::default()); 6]; n];
    let mut solo_len = vec![0usize; n];
    for i in 0..n {
        let c = chef_list[i];
        let ch = &state.chefs[c];
        let mut se = if enable_equip { ch.naked_se } else { ch.base_se };
        if ch.self_per_rank_len > 0 {
            let s = ch.self_per_rank_start as usize;
            let e = s + ch.self_per_rank_len as usize;
            for op in &state.aura_ops[s..e] {
                se.apply_op(op, ch.tag_mask, 3);
            }
        }
        if enable_equip && best_eq_idx[i] != usize::MAX {
            se = apply_equip_ops(state, &se, ch, best_eq_idx[i]);
        }
        let any_self_red = ch.self_mat_red.iter().any(|&v| v > 0);
        solo_len[i] = top6_for_chef(
            state,
            &top_recs,
            kr,
            c,
            &se,
            disk_lv[i],
            x_hint_bon[i],
            &ch.self_mat_red,
            any_self_red,
            0u8,
            &mut solo_top6[i],
        );
        solo_se.push(se);
    }

    Some(ScanCacheCh1 {
        chef_list: chef_list[..n].to_vec(),
        kr,
        top_recs,
        best_eq_idx,
        has_outgoing,
        disk_lv,
        x_hint_bon,
        solo_se,
        solo_top6,
        solo_len,
    })
}

pub fn ensure_scan_cache_ch1<'a>(
    state: &'a mut SolverState,
    chef_list: &[usize],
) -> bool {
    let n = chef_list.len();
    let hit = state
        .scan_cache_ch1
        .as_ref()
        .map_or(false, |c| c.chef_list.as_slice() == &chef_list[..n]);
    if !hit {
        state.scan_cache_ch1 = build_scan_cache_ch1(state, &chef_list[..n]);
    }
    state.scan_cache_ch1.is_some()
}

/// Exhaustive C(N, 3) 3-Chef Synergy Scanner (Rust WASM SIMD128, zero heap alloc in inner loop!).
/// Uses cached preprocessing from `SolverState::scan_cache_ch1` (100% bit-identical across shards).
pub fn scan_triples_range(
    state: &mut SolverState,
    chef_list: &[usize],
    start_i0: usize,
    end_i0: usize,
    max_out: usize,
) -> Vec<(i32, usize, usize, usize)> {
    let n = chef_list.len();
    let r_cnt = state.recipes.r_count;
    if n < 3 || r_cnt < 9 || start_i0 >= n || max_out == 0 {
        return Vec::new();
    }
    let end_i0 = end_i0.min(n.saturating_sub(2));
    if start_i0 >= end_i0 {
        return Vec::new();
    }
    if !ensure_scan_cache_ch1(state, &chef_list[..n]) {
        return Vec::new();
    }
    let cache = state.scan_cache_ch1.as_ref().unwrap();
    let kr = cache.kr;
    let top_recs = &cache.top_recs;
    let best_eq_idx = &cache.best_eq_idx;
    let has_outgoing = &cache.has_outgoing;
    let disk_lv = &cache.disk_lv;
    let x_hint_bon = &cache.x_hint_bon;
    let solo_se = &cache.solo_se;
    let solo_top6 = &cache.solo_top6;
    let solo_len = &cache.solo_len;

    let mats = &state.materials;
    let enable_equip = state.cfg.enable_equip;
    let enable_full_auras = state.cfg.enable_full_auras;

    // Fast greedy 9-dish material-aware score from 3 chefs' Top-6 lists (L1 stack-only, ~0.2us!)
    #[inline(always)]
    fn greedy_score_3x6(
        top_recs: &[TopRecEntry; TOP_R],
        mats: &[i32; 47],
        top6: &[[(u8, i32, i32); 6]; 3],
        lens: [usize; 3],
        ses: &[SkillEffect; 3],
        x_bon: [i32; 3],
        chef_mat_red: &[[i8; 47]; 3],
        any_red: bool,
    ) -> i32 {
        if lens[0] < 3 || lens[1] < 3 || lens[2] < 3 {
            return 0;
        }
        // Quick upper bound check? Not needed, loop is at most 9 * 18 = 162 tiny ops
        let mut rem_mat = *mats;
        let mut used_mask: u64 = 0; // bitmask over 0..64 packed recipes!
        let mut slot_cnt = [0u8; 3];
        let mut total = 0i32;

        for _step in 0..9 {
            let mut best_v = -1i32;
            let mut b_k = 0usize;
            let mut b_ri = 0usize;
            let mut b_q = 0i32;

            for k in 0..3 {
                if slot_cnt[k] >= 3 {
                    continue;
                }
                let red = &chef_mat_red[k];
                let xb = x_bon[k];
                for j in 0..lens[k] {
                    let (ri_u8, sp, _) = top6[k][j];
                    let ri = ri_u8 as usize;
                    if (used_mask & (1u64 << ri)) != 0 {
                        continue;
                    }
                    let tr = unsafe { top_recs.get_unchecked(ri) };
                    let mut q = tr.base_cap + xb + ses[k].self_max_limit[tr.rarity as usize] as i32;
                    let ml = tr.mat_len as usize;
                    for m in 0..ml {
                        let mid = tr.mat_ids[m] as usize;
                        let mq = if any_red && red[mid] > 0 {
                            (tr.mat_qtys[m] as i32 - red[mid] as i32).max(1)
                        } else {
                            tr.mat_qtys[m] as i32
                        };
                        let av = rem_mat[mid] / mq;
                        if av < q {
                            q = av;
                            if q == 0 { break; }
                        }
                    }
                    if q <= 0 {
                        continue;
                    }
                    let v = sp * q;
                    if v > best_v {
                        best_v = v;
                        b_k = k;
                        b_ri = ri;
                        b_q = q;
                    }
                }
            }
            if best_v <= 0 {
                return 0;
            }
            used_mask |= 1u64 << b_ri;
            slot_cnt[b_k] += 1;
            total += best_v;
            let tr = unsafe { top_recs.get_unchecked(b_ri) };
            let red = &chef_mat_red[b_k];
            let ml = tr.mat_len as usize;
            for m in 0..ml {
                let mid = tr.mat_ids[m] as usize;
                let mq = if any_red && red[mid] > 0 {
                    (tr.mat_qtys[m] as i32 - red[mid] as i32).max(1)
                } else {
                    tr.mat_qtys[m] as i32
                };
                rem_mat[mid] -= mq * b_q;
            }
        }
        total
    }

    // Track top `max_out` globally in this shard using a deterministic total-order Vec
    let mut best_heap: Vec<(i32, usize, usize, usize)> = Vec::with_capacity(max_out + 64);

    // Also track best triplet per anchor chef i0..n for diversity guarantee!
    let mut per_chef_best: Vec<(i32, usize, usize, usize)> = vec![(0, 0, 0, 0); n];

    let mut push_cand = |sc: i32, t0: usize, t1: usize, t2: usize, i0: usize, i1: usize, i2: usize| {
        if sc <= 0 {
            return;
        }
        let cand = (sc, t0, t1, t2);
        if cand_better(cand, per_chef_best[i0]) {
            per_chef_best[i0] = cand;
        }
        if cand_better(cand, per_chef_best[i1]) {
            per_chef_best[i1] = cand;
        }
        if cand_better(cand, per_chef_best[i2]) {
            per_chef_best[i2] = cand;
        }
        if best_heap.len() < max_out {
            best_heap.push(cand);
            if best_heap.len() == max_out {
                best_heap.sort_unstable_by(cand_cmp);
            }
        } else if cand_better(cand, best_heap[max_out - 1]) {
            // Insert into sorted descending top list
            best_heap[max_out - 1] = cand;
            let mut p = max_out - 1;
            while p > 0 && cand_better(best_heap[p], best_heap[p - 1]) {
                best_heap.swap(p, p - 1);
                p -= 1;
            }
        }
    };

    // Main exhaustive C(N, 3) loop for i0 in start_i0..end_i0!
    for i0 in start_i0..end_i0 {
        let c0 = chef_list[i0];
        let ch0 = &state.chefs[c0];
        let out0 = has_outgoing[i0];

        for i1 in (i0 + 1)..(n - 1) {
            let c1 = chef_list[i1];
            let ch1 = &state.chefs[c1];
            let out1 = has_outgoing[i1];
            let pair_has_out = out0 || out1;
            let pair_has_next = ch0.next_len > 0 || ch1.next_len > 0;
            let pair_ps_mask = ch0.per_skill_mask | ch1.per_skill_mask;
            let pair_has_ps = pair_ps_mask != 0;

            // Precompute pair-only coupled state (for c0 & c1 when c2 has NO outgoing aura!)
            let mut pair_ses = [solo_se[i0], solo_se[i1]];
            let mut pair_top6 = [solo_top6[i0], solo_top6[i1]];
            let mut pair_lens = [solo_len[i0], solo_len[i1]];
            let mut pair_mat_red = [0i8; 47];
            let mut pair_any_red = ch0.has_mat_red || ch1.has_mat_red;

            if pair_has_out {
                let mut pmr = [0i8; 47];
                for m in 1..47 {
                    let v = ch0.partial_mat_red[m] + ch1.partial_mat_red[m];
                    pmr[m] = v;
                    if v > 0 {
                        pair_any_red = true;
                    }
                }
                pair_mat_red = pmr;
                // Compute clean 2-chef mutual SEs directly (c0 & c1 mutually buffing each other)
                for slot in 0..2 {
                    let ci = if slot == 0 { c0 } else { c1 };
                    let oi = if slot == 0 { c1 } else { c0 };
                    let bc = &state.chefs[ci];
                    let oc = &state.chefs[oi];
                    let mut se = if enable_equip { bc.naked_se } else { bc.base_se };
                    if bc.self_per_rank_len > 0 {
                        let s = bc.self_per_rank_start as usize;
                        let e = s + bc.self_per_rank_len as usize;
                        for op in &state.aura_ops[s..e] { se.apply_op(op, bc.tag_mask, 3); }
                    }
                    // Static partial from teammate oi
                    for op in &state.aura_ops[oc.partial_start as usize..(oc.partial_start as usize + oc.partial_len as usize)] {
                        se.apply_op(op, bc.tag_mask, 1);
                    }
                    // Next from slot 0 -> slot 1
                    if slot == 1 && oc.next_len > 0 {
                        for op in &state.aura_ops[oc.next_start as usize..(oc.next_start as usize + oc.next_len as usize)] {
                            se.apply_op(op, bc.tag_mask, 1);
                        }
                    }
                    // Conditional partial auras from both c0 & c1
                    for &src_c in &[c0, c1] {
                        let sc = &state.chefs[src_c];
                        if sc.partial_per_rank_len > 0 {
                            let s = sc.partial_per_rank_start as usize;
                            let e = s + sc.partial_per_rank_len as usize;
                            for op in &state.aura_ops[s..e] { se.apply_op(op, bc.tag_mask, 3); }
                        }
                        if sc.same_skill_len > 0 {
                            let s = sc.same_skill_start as usize;
                            let e = s + sc.same_skill_len as usize;
                            for op in &state.aura_ops[s..e] { se.apply_op(op, bc.tag_mask, 1); }
                        }
                        if pair_has_ps && sc.per_skill_len > 0 {
                            let s = sc.per_skill_start as usize;
                            let e = s + sc.per_skill_len as usize;
                            for op in &state.aura_ops[s..e] { se.apply_op(op, bc.tag_mask, 5); }
                        }
                    }
                    let eq_i = if slot == 0 { best_eq_idx[i0] } else { best_eq_idx[i1] };
                    if enable_equip && eq_i != usize::MAX {
                        se = apply_equip_ops(state, &se, bc, eq_i);
                    }
                    pair_ses[slot] = se;
                    let mut cmr = pair_mat_red;
                    for m in 1..47 { cmr[m] += bc.self_mat_red[m]; }
                    let idx_i = if slot == 0 { i0 } else { i1 };
                    pair_lens[slot] = top6_for_chef(
                        state,
                        &top_recs,
                        kr,
                        ci,
                        &se,
                        disk_lv[idx_i],
                        x_hint_bon[idx_i],
                        &cmr,
                        pair_any_red,
                        pair_ps_mask,
                        &mut pair_top6[slot],
                    );
                }
            }

            for i2 in (i1 + 1)..n {
                let c2 = chef_list[i2];
                let ch2 = &state.chefs[c2];
                let out2 = has_outgoing[i2];
                let has_next = pair_has_next || ch2.next_len > 0;
                let ps_mask = pair_ps_mask | ch2.per_skill_mask;
                let has_ps = ps_mask != 0;

                // Fast path 1: NO outgoing auras on any of the 3 chefs! (~0.25us!)
                if !pair_has_out && !out2 {
                    let any_red = ch0.has_mat_red || ch1.has_mat_red || ch2.has_mat_red;
                    let cmr = [ch0.self_mat_red, ch1.self_mat_red, ch2.self_mat_red];
                    let top6 = [solo_top6[i0], solo_top6[i1], solo_top6[i2]];
                    let lens = [solo_len[i0], solo_len[i1], solo_len[i2]];
                    let ses = [solo_se[i0], solo_se[i1], solo_se[i2]];
                    let xb = [x_hint_bon[i0], x_hint_bon[i1], x_hint_bon[i2]];
                    let sc = greedy_score_3x6(&top_recs, mats, &top6, lens, &ses, xb, &cmr, any_red);
                    push_cand(sc, c0, c1, c2, i0, i1, i2);
                    continue;
                }

                // Fast path 2: c2 has NO outgoing aura AND no Next-aura reordering needed!
                // Reuse precomputed pair_top6 for c0 & c1, only compute top6 for c2 (3x faster!)
                if !out2 && !has_next {
                    let mut se2 = if enable_equip { ch2.naked_se } else { ch2.base_se };
                    if ch2.self_per_rank_len > 0 {
                        let s = ch2.self_per_rank_start as usize;
                        let e = s + ch2.self_per_rank_len as usize;
                        for op in &state.aura_ops[s..e] { se2.apply_op(op, ch2.tag_mask, 3); }
                    }
                    for &src_c in &[c0, c1] {
                        let sc = &state.chefs[src_c];
                        for op in &state.aura_ops[sc.partial_start as usize..(sc.partial_start as usize + sc.partial_len as usize)] {
                            se2.apply_op(op, ch2.tag_mask, 1);
                        }
                        if sc.partial_per_rank_len > 0 {
                            let s = sc.partial_per_rank_start as usize;
                            let e = s + sc.partial_per_rank_len as usize;
                            for op in &state.aura_ops[s..e] { se2.apply_op(op, ch2.tag_mask, 3); }
                        }
                        if sc.same_skill_len > 0 {
                            let s = sc.same_skill_start as usize;
                            let e = s + sc.same_skill_len as usize;
                            for op in &state.aura_ops[s..e] { se2.apply_op(op, ch2.tag_mask, 1); }
                        }
                        if has_ps && sc.per_skill_len > 0 {
                            let s = sc.per_skill_start as usize;
                            let e = s + sc.per_skill_len as usize;
                            for op in &state.aura_ops[s..e] { se2.apply_op(op, ch2.tag_mask, 5); }
                        }
                    }
                    if enable_equip && best_eq_idx[i2] != usize::MAX {
                        se2 = apply_equip_ops(state, &se2, ch2, best_eq_idx[i2]);
                    }
                    let any_red = pair_any_red || ch2.has_mat_red;
                    let mut cmr = [pair_mat_red; 3];
                    if any_red {
                        for m in 1..47 {
                            cmr[0][m] += ch0.self_mat_red[m];
                            cmr[1][m] += ch1.self_mat_red[m];
                            cmr[2][m] += ch2.self_mat_red[m];
                        }
                    }
                    let mut t6_2 = [(0u8, 0i32, 0i32); 6];
                    let len2 = top6_for_chef(
                        state,
                        &top_recs,
                        kr,
                        c2,
                        &se2,
                        disk_lv[i2],
                        x_hint_bon[i2],
                        &cmr[2],
                        any_red,
                        ps_mask,
                        &mut t6_2,
                    );
                    let top6 = [pair_top6[0], pair_top6[1], t6_2];
                    let lens = [pair_lens[0], pair_lens[1], len2];
                    let ses = [pair_ses[0], pair_ses[1], se2];
                    let xb = [x_hint_bon[i0], x_hint_bon[i1], x_hint_bon[i2]];
                    let sc = greedy_score_3x6(&top_recs, mats, &top6, lens, &ses, xb, &cmr, any_red);
                    push_cand(sc, c0, c1, c2, i0, i1, i2);
                    continue;
                }

                // General path: all 3 chefs interact (or Next aura present -> test optimal seatings!)
                // If >= 2 chefs have Next auras, test ALL 6 permutations; if 1 has Next, test the 2 optimal seatings!
                let cnt_next = (ch0.next_len > 0) as u8
                    + (ch1.next_len > 0) as u8
                    + (ch2.next_len > 0) as u8;
                let mut orders = [([c0, c1, c2], [i0, i1, i2]); 6];
                let ord_len = if cnt_next == 0 {
                    1
                } else if cnt_next == 1 {
                    if ch0.next_len > 0 {
                        orders[0] = ([c0, c1, c2], [i0, i1, i2]);
                        orders[1] = ([c0, c2, c1], [i0, i2, i1]);
                    } else if ch1.next_len > 0 {
                        orders[0] = ([c1, c0, c2], [i1, i0, i2]);
                        orders[1] = ([c1, c2, c0], [i1, i2, i0]);
                    } else {
                        orders[0] = ([c2, c0, c1], [i2, i0, i1]);
                        orders[1] = ([c2, c1, c0], [i2, i1, i0]);
                    }
                    2
                } else {
                    orders[0] = ([c0, c1, c2], [i0, i1, i2]);
                    orders[1] = ([c0, c2, c1], [i0, i2, i1]);
                    orders[2] = ([c1, c0, c2], [i1, i0, i2]);
                    orders[3] = ([c1, c2, c0], [i1, i2, i0]);
                    orders[4] = ([c2, c0, c1], [i2, i0, i1]);
                    orders[5] = ([c2, c1, c0], [i2, i1, i0]);
                    6
                };

                let mut ps_cnt = [0i32; 6];
                if has_ps {
                    for a in 0..6 {
                        if (ps_mask & (1u8 << a)) != 0 {
                            ps_cnt[a] = 5;
                        }
                    }
                }

                let mut best_ord_sc = 0i32;
                let mut best_ord_team = [c0, c1, c2];
                for oi in 0..ord_len {
                    let (tm, idxs) = orders[oi];
                    let mut ses = build_coupled_ses(state, tm, [[3; 6]; 3], [1, 1, 1], ps_cnt);
                    if enable_equip {
                        for k in 0..3 {
                            let eqi = best_eq_idx[idxs[k]];
                            if eqi != usize::MAX {
                                ses[k] = apply_equip_ops(state, &ses[k], &state.chefs[tm[k]], eqi);
                            }
                        }
                    }
                    let mut any_red = state.chefs[tm[0]].has_mat_red
                        || state.chefs[tm[1]].has_mat_red
                        || state.chefs[tm[2]].has_mat_red;
                    let mut pmr = [0i8; 47];
                    if enable_full_auras && any_red {
                        for &ci in &tm {
                            let p = &state.chefs[ci].partial_mat_red;
                            for m in 1..47 {
                                if p[m] > 0 { pmr[m] += p[m]; }
                            }
                        }
                    }
                    let mut cmr = [pmr; 3];
                    if any_red {
                        for k in 0..3 {
                            let sm = &state.chefs[tm[k]].self_mat_red;
                            for m in 1..47 {
                                if sm[m] > 0 { cmr[k][m] += sm[m]; }
                            }
                        }
                    } else {
                        any_red = false;
                    }
                    let mut top6 = [[(0u8, 0i32, 0i32); 6]; 3];
                    let mut lens = [0usize; 3];
                    let xb = [x_hint_bon[idxs[0]], x_hint_bon[idxs[1]], x_hint_bon[idxs[2]]];
                    for k in 0..3 {
                        lens[k] = top6_for_chef(
                            state,
                            &top_recs,
                            kr,
                            tm[k],
                            &ses[k],
                            disk_lv[idxs[k]],
                            xb[k],
                            &cmr[k],
                            any_red,
                            ps_mask,
                            &mut top6[k],
                        );
                    }
                    let sc = greedy_score_3x6(&top_recs, mats, &top6, lens, &ses, xb, &cmr, any_red);
                    if sc > best_ord_sc {
                        best_ord_sc = sc;
                        best_ord_team = tm;
                    }
                }
                push_cand(best_ord_sc, best_ord_team[0], best_ord_team[1], best_ord_team[2], i0, i1, i2);
            }
        }
    }

    // Merge global top heap + per-chef best diversity entries (deduplicated)
    for &(sc, t0, t1, t2) in &per_chef_best {
        if sc > 0 {
            best_heap.push((sc, t0, t1, t2));
        }
    }
    best_heap.sort_unstable_by(cand_cmp);
    best_heap
}

const TOP_R_WIDE: usize = 128;

#[inline(always)]
fn top8_for_chef(
    state: &SolverState,
    top_recs: &[TopRecEntry; TOP_R_WIDE],
    kr: usize,
    c: usize,
    se: &SkillEffect,
    d_lv: i16,
    x_bon: i32,
    mat_red: &[i8; 47],
    any_red: bool,
    per_skill_mask: u8,
    out: &mut [(u8, i32, i32); 8],
) -> usize {
    let ch = &state.chefs[c];
    let recipes = &state.recipes;
    let mats = &state.materials;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment;
    let et = EffectiveChefTech::from(ch, se);
    let mut len = 0usize;
    let mut min_v = 0i32;

    for ri in 0..kr {
        let tr = unsafe { top_recs.get_unchecked(ri) };
        let r = tr.r;
        let sp0 = cal_full_proxy_single_price_fast(
            ch,
            se,
            &et,
            recipes,
            r,
            recipes.max_limit[r],
            enable_disk,
            enable_cond,
            &state.best_cond_bonus,
            d_lv,
        );
        if sp0 <= 0 {
            continue;
        }
        let sp = if per_skill_mask != 0 && (tr.skill_mask & per_skill_mask) != 0 {
            sp0 + (sp0 >> 3) + (sp0 >> 5)
        } else {
            sp0
        };
        let mut cap = tr.base_cap + x_bon + se.self_max_limit[tr.rarity as usize] as i32;
        let ml = tr.mat_len as usize;
        for j in 0..ml {
            let mid = tr.mat_ids[j] as usize;
            let mq = if any_red && mat_red[mid] > 0 {
                (tr.mat_qtys[j] as i32 - mat_red[mid] as i32).max(1)
            } else {
                tr.mat_qtys[j] as i32
            };
            let av = mats[mid] / mq;
            if av < cap {
                cap = av;
                if cap == 0 { break; }
            }
        }
        if cap <= 0 {
            continue;
        }
        let v = sp * cap;
        if len < 8 {
            let mut pos = len;
            len += 1;
            while pos > 0 && v > out[pos - 1].2 {
                out[pos] = out[pos - 1];
                pos -= 1;
            }
            out[pos] = (ri as u8, sp0, v);
            if len == 8 {
                min_v = out[7].2;
            }
        } else if v > min_v {
            let mut pos = 7;
            while pos > 0 && v > out[pos - 1].2 {
                out[pos] = out[pos - 1];
                pos -= 1;
            }
            out[pos] = (ri as u8, sp0, v);
            min_v = out[7].2;
        }
    }
    len
}

fn build_scan_cache_ch2(state: &SolverState, chef_list: &[usize]) -> Option<ScanCacheCh2> {
    let n = chef_list.len();
    let r_cnt = state.recipes.r_count;
    if n < 3 || r_cnt < 9 {
        return None;
    }

    let recipes = &state.recipes;
    let mats = &state.materials;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment;
    let enable_equip = state.cfg.enable_equip;
    let enable_full_auras = state.cfg.enable_full_auras;

    let mut disk_lv = vec![0i16; n];
    let mut x_hint_bon = vec![0i32; n];
    let mut has_outgoing = vec![false; n];
    let mut chef_eff_naked = Vec::with_capacity(n);
    for i in 0..n {
        let c = chef_list[i];
        let ch = &state.chefs[c];
        disk_lv[i] = ch.disk_max_level + ch.amber_level_bonus;
        x_hint_bon[i] = if enable_disk {
            let max_x = (ch.disk_green_cnt as i32) + 1;
            let eff_lv = (disk_lv[i] as i32) + if ch.disk_green_cnt >= 2 { 2 } else { 0 };
            max_x * eff_lv
        } else {
            0
        };
        has_outgoing[i] = enable_full_auras
            && (ch.partial_len > 0
                || ch.next_len > 0
                || ch.partial_per_rank_len > 0
                || ch.same_skill_len > 0
                || ch.per_skill_len > 0
                || ch.partial_mat_red.iter().any(|&v| v > 0));
        chef_eff_naked.push(EffectiveChefTech::from(ch, &ch.naked_se));
    }

    let mut rec_max_tot = vec![0i32; r_cnt];
    let mut rec_scarce = vec![0.0f64; r_cnt];
    let mut rec_abund_tot = vec![0i32; r_cnt];
    let mut rec_steam_tot = vec![0i32; r_cnt];
    let mut rec_best_sp = vec![0i32; r_cnt];

    for r in 0..r_cnt {
        let lim = recipes.max_limit[r];
        if lim <= 0 {
            continue;
        }
        let mut best_sp = 0i32;
        for i in 0..n {
            let c = chef_list[i];
            if state.base_p[c * r_cnt + r] <= 0 {
                continue;
            }
            let ch = &state.chefs[c];
            let sp = cal_full_proxy_single_price_fast(
                ch,
                &ch.naked_se,
                &chef_eff_naked[i],
                recipes,
                r,
                lim,
                enable_disk,
                enable_cond,
                &state.best_cond_bonus,
                disk_lv[i],
            );
            if sp > best_sp {
                best_sp = sp;
            }
        }
        if best_sp <= 0 {
            continue;
        }
        rec_best_sp[r] = best_sp;
        let tot = best_sp * (lim + 15).min(60);
        rec_max_tot[r] = tot;
        if lim >= 25 {
            rec_abund_tot[r] = best_sp * (recipes.base_cap[r] + 15).min(60);
        }
        if (recipes.skill_mask[r] & 32) != 0 {
            rec_steam_tot[r] = best_sp * (lim + 10).min(60);
        }
        let mut sc = 0.0f64;
        let ml = recipes.mat_len[r] as usize;
        for j in 0..ml {
            let mid = recipes.mat_ids[r][j] as usize;
            sc += (recipes.mat_qtys[r][j] as f64) / (mats[mid].max(1) as f64);
        }
        rec_scarce[r] = if sc > 0.0 { (best_sp as f64) / sc } else { best_sp as f64 };
    }

    let mut picked_r = Vec::with_capacity(TOP_R_WIDE);
    let mut seen_r = vec![false; r_cnt];

    let mut by_tot: Vec<usize> = (0..r_cnt).collect();
    by_tot.sort_unstable_by(|&a, &b| rec_max_tot[b].cmp(&rec_max_tot[a]));
    for &r in by_tot.iter().take(64) {
        if rec_max_tot[r] > 0 && !seen_r[r] {
            seen_r[r] = true;
            picked_r.push(r);
        }
    }

    let mut by_sc: Vec<usize> = (0..r_cnt).collect();
    by_sc.sort_unstable_by(|&a, &b| {
        rec_scarce[b]
            .partial_cmp(&rec_scarce[a])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut added_sc = 0usize;
    for &r in &by_sc {
        if added_sc >= 24 || picked_r.len() >= TOP_R_WIDE { break; }
        if rec_max_tot[r] > 0 && !seen_r[r] {
            seen_r[r] = true;
            picked_r.push(r);
            added_sc += 1;
        }
    }

    let mut by_ab: Vec<usize> = (0..r_cnt).filter(|&r| rec_abund_tot[r] > 0).collect();
    by_ab.sort_unstable_by(|&a, &b| rec_abund_tot[b].cmp(&rec_abund_tot[a]));
    let mut added_ab = 0usize;
    for &r in &by_ab {
        if added_ab >= 16 || picked_r.len() >= TOP_R_WIDE { break; }
        if !seen_r[r] {
            seen_r[r] = true;
            picked_r.push(r);
            added_ab += 1;
        }
    }

    let mut by_st: Vec<usize> = (0..r_cnt).filter(|&r| rec_steam_tot[r] > 0).collect();
    by_st.sort_unstable_by(|&a, &b| rec_steam_tot[b].cmp(&rec_steam_tot[a]));
    let mut added_st = 0usize;
    for &r in &by_st {
        if added_st >= 12 || picked_r.len() >= TOP_R_WIDE { break; }
        if !seen_r[r] {
            seen_r[r] = true;
            picked_r.push(r);
            added_st += 1;
        }
    }

    for t in 0..6u8 {
        let mask = 1u8 << t;
        let mut added_t = 0usize;
        for &r in &by_tot {
            if added_t >= 2 || picked_r.len() >= TOP_R_WIDE { break; }
            if rec_best_sp[r] > 0 && !seen_r[r] && (recipes.skill_mask[r] & mask) != 0 {
                seen_r[r] = true;
                picked_r.push(r);
                added_t += 1;
            }
        }
    }

    for &r in &by_tot {
        if picked_r.len() >= TOP_R_WIDE { break; }
        if rec_max_tot[r] > 0 && !seen_r[r] {
            seen_r[r] = true;
            picked_r.push(r);
        }
    }

    let kr = picked_r.len();
    if kr < 9 {
        return None;
    }
    let mut top_recs = [TopRecEntry {
        r: 0,
        skill_mask: 0,
        rarity: 1,
        base_cap: 1,
        mat_len: 0,
        mat_ids: [0; 6],
        mat_qtys: [0; 6],
    }; TOP_R_WIDE];
    for idx in 0..kr {
        let r = picked_r[idx];
        top_recs[idx] = TopRecEntry {
            r,
            skill_mask: recipes.skill_mask[r],
            rarity: recipes.rarity[r],
            base_cap: recipes.base_cap[r],
            mat_len: recipes.mat_len[r],
            mat_ids: recipes.mat_ids[r],
            mat_qtys: recipes.mat_qtys[r],
        };
    }

    let mut best_eq_idx = vec![usize::MAX; n];
    for i in 0..n {
        if !enable_equip || state.fast_equip_indices.is_empty() {
            continue;
        }
        let c = chef_list[i];
        let ch = &state.chefs[c];
        let base_se = ch.naked_se;
        let eval_top3 = |se: &SkillEffect| -> i32 {
            let et = EffectiveChefTech::from(ch, se);
            let mut t0 = 0i32;
            let mut t1 = 0i32;
            let mut t2 = 0i32;
            for ri in 0..kr {
                let tr = &top_recs[ri];
                let sp = cal_full_proxy_single_price_fast(
                    ch,
                    se,
                    &et,
                    recipes,
                    tr.r,
                    recipes.max_limit[tr.r],
                    enable_disk,
                    enable_cond,
                    &state.best_cond_bonus,
                    disk_lv[i],
                );
                if sp <= 0 { continue; }
                let cap = (tr.base_cap + x_hint_bon[i] + se.self_max_limit[tr.rarity as usize] as i32).min(60);
                let v = sp * cap.min(recipes.max_limit[tr.r] + x_hint_bon[i]);
                if v > t0 { t2 = t1; t1 = t0; t0 = v; }
                else if v > t1 { t2 = t1; t1 = v; }
                else if v > t2 { t2 = v; }
            }
            t0 + t1 + t2
        };
        let mut best_s = eval_top3(&base_se);
        let mut b_eq = usize::MAX;
        for &eidx in &state.fast_equip_indices {
            let se = apply_equip_ops(state, &base_se, ch, eidx);
            let s = eval_top3(&se);
            if s > best_s {
                best_s = s;
                b_eq = eidx;
            }
        }
        best_eq_idx[i] = b_eq;
    }

    let mut solo_se = Vec::with_capacity(n);
    let mut solo_top8 = vec![[(0u8, 0i32, 0i32); 8]; n];
    let mut solo_len = vec![0usize; n];
    for i in 0..n {
        let c = chef_list[i];
        let ch = &state.chefs[c];
        let mut se = if enable_equip { ch.naked_se } else { ch.base_se };
        if ch.self_per_rank_len > 0 {
            let s = ch.self_per_rank_start as usize;
            let e = s + ch.self_per_rank_len as usize;
            for op in &state.aura_ops[s..e] { se.apply_op(op, ch.tag_mask, 3); }
        }
        if enable_equip && best_eq_idx[i] != usize::MAX {
            se = apply_equip_ops(state, &se, ch, best_eq_idx[i]);
        }
        let any_self_red = ch.self_mat_red.iter().any(|&v| v > 0);
        solo_len[i] = top8_for_chef(
            state, &top_recs, kr, c, &se, disk_lv[i], x_hint_bon[i],
            &ch.self_mat_red, any_self_red, 0u8, &mut solo_top8[i],
        );
        solo_se.push(se);
    }

    Some(ScanCacheCh2 {
        chef_list: chef_list[..n].to_vec(),
        kr,
        top_recs,
        best_eq_idx,
        has_outgoing,
        disk_lv,
        x_hint_bon,
        solo_se,
        solo_top8,
        solo_len,
    })
}

pub fn ensure_scan_cache_ch2(state: &mut SolverState, chef_list: &[usize]) -> bool {
    let n = chef_list.len();
    let hit = state
        .scan_cache_ch2
        .as_ref()
        .map_or(false, |c| c.chef_list.as_slice() == &chef_list[..n]);
    if !hit {
        state.scan_cache_ch2 = build_scan_cache_ch2(state, &chef_list[..n]);
    }
    state.scan_cache_ch2.is_some()
}

/// Channel-2 Wide & Synergy-Aware Exhaustive C(N, 3) Rescue Scanner (strict-superset companion to `scan_triples_range`).
/// Uses cached preprocessing from `SolverState::scan_cache_ch2` (100% bit-identical across shards).
pub fn scan_triples_wide_range(
    state: &mut SolverState,
    chef_list: &[usize],
    start_i0: usize,
    end_i0: usize,
    max_out: usize,
) -> Vec<(i32, usize, usize, usize)> {
    let n = chef_list.len();
    let r_cnt = state.recipes.r_count;
    if n < 3 || r_cnt < 9 || start_i0 >= n || max_out == 0 {
        return Vec::new();
    }
    let end_i0 = end_i0.min(n.saturating_sub(2));
    if start_i0 >= end_i0 {
        return Vec::new();
    }
    if !ensure_scan_cache_ch2(state, &chef_list[..n]) {
        return Vec::new();
    }
    let cache = state.scan_cache_ch2.as_ref().unwrap();
    let kr = cache.kr;
    let top_recs = &cache.top_recs;
    let best_eq_idx = &cache.best_eq_idx;
    let has_outgoing = &cache.has_outgoing;
    let disk_lv = &cache.disk_lv;
    let x_hint_bon = &cache.x_hint_bon;
    let solo_se = &cache.solo_se;
    let solo_top8 = &cache.solo_top8;
    let solo_len = &cache.solo_len;

    let mats = &state.materials;
    let enable_equip = state.cfg.enable_equip;
    let enable_full_auras = state.cfg.enable_full_auras;

    // Fast greedy 9-dish material-aware score from 3 chefs' Top-8 lists (u128 bitmask over 128 recipes)
    #[inline(always)]
    fn greedy_score_3x8(
        top_recs: &[TopRecEntry; TOP_R_WIDE],
        mats: &[i32; 47],
        top8: &[[(u8, i32, i32); 8]; 3],
        lens: [usize; 3],
        ses: &[SkillEffect; 3],
        x_bon: [i32; 3],
        chef_mat_red: &[[i8; 47]; 3],
        any_red: bool,
    ) -> i32 {
        if lens[0] < 3 || lens[1] < 3 || lens[2] < 3 {
            return 0;
        }
        let mut rem_mat = *mats;
        let mut used_mask: u128 = 0;
        let mut slot_cnt = [0u8; 3];
        let mut total = 0i32;

        for _step in 0..9 {
            let mut best_v = -1i32;
            let mut b_k = 0usize;
            let mut b_ri = 0usize;
            let mut b_q = 0i32;

            for k in 0..3 {
                if slot_cnt[k] >= 3 {
                    continue;
                }
                let red = &chef_mat_red[k];
                let xb = x_bon[k];
                for j in 0..lens[k] {
                    let (ri_u8, sp, _) = top8[k][j];
                    let ri = ri_u8 as usize;
                    if (used_mask & (1u128 << ri)) != 0 {
                        continue;
                    }
                    let tr = unsafe { top_recs.get_unchecked(ri) };
                    let mut q = tr.base_cap + xb + ses[k].self_max_limit[tr.rarity as usize] as i32;
                    let ml = tr.mat_len as usize;
                    for m in 0..ml {
                        let mid = tr.mat_ids[m] as usize;
                        let mq = if any_red && red[mid] > 0 {
                            (tr.mat_qtys[m] as i32 - red[mid] as i32).max(1)
                        } else {
                            tr.mat_qtys[m] as i32
                        };
                        let av = rem_mat[mid] / mq;
                        if av < q {
                            q = av;
                            if q == 0 { break; }
                        }
                    }
                    if q <= 0 {
                        continue;
                    }
                    let v = sp * q;
                    if v > best_v {
                        best_v = v;
                        b_k = k;
                        b_ri = ri;
                        b_q = q;
                    }
                }
            }
            if best_v <= 0 {
                return 0;
            }
            used_mask |= 1u128 << b_ri;
            slot_cnt[b_k] += 1;
            total += best_v;
            let tr = unsafe { top_recs.get_unchecked(b_ri) };
            let red = &chef_mat_red[b_k];
            let ml = tr.mat_len as usize;
            for m in 0..ml {
                let mid = tr.mat_ids[m] as usize;
                let mq = if any_red && red[mid] > 0 {
                    (tr.mat_qtys[m] as i32 - red[mid] as i32).max(1)
                } else {
                    tr.mat_qtys[m] as i32
                };
                rem_mat[mid] -= mq * b_q;
            }
        }
        total
    }

    let mut best_heap: Vec<(i32, usize, usize, usize)> = Vec::with_capacity(max_out + 64);
    let mut per_chef_best: Vec<(i32, usize, usize, usize)> = vec![(0, 0, 0, 0); n];

    let mut push_cand = |sc: i32, t0: usize, t1: usize, t2: usize, i0: usize, i1: usize, i2: usize| {
        if sc <= 0 {
            return;
        }
        let cand = (sc, t0, t1, t2);
        if cand_better(cand, per_chef_best[i0]) { per_chef_best[i0] = cand; }
        if cand_better(cand, per_chef_best[i1]) { per_chef_best[i1] = cand; }
        if cand_better(cand, per_chef_best[i2]) { per_chef_best[i2] = cand; }
        if best_heap.len() < max_out {
            best_heap.push(cand);
            if best_heap.len() == max_out {
                best_heap.sort_unstable_by(cand_cmp);
            }
        } else if cand_better(cand, best_heap[max_out - 1]) {
            best_heap[max_out - 1] = cand;
            let mut p = max_out - 1;
            while p > 0 && cand_better(best_heap[p], best_heap[p - 1]) {
                best_heap.swap(p, p - 1);
                p -= 1;
            }
        }
    };

    for i0 in start_i0..end_i0 {
        let c0 = chef_list[i0];
        let ch0 = &state.chefs[c0];
        let out0 = has_outgoing[i0];

        for i1 in (i0 + 1)..(n - 1) {
            let c1 = chef_list[i1];
            let ch1 = &state.chefs[c1];
            let out1 = has_outgoing[i1];
            let pair_has_out = out0 || out1;
            let pair_has_next = ch0.next_len > 0 || ch1.next_len > 0;
            let pair_ps_mask = ch0.per_skill_mask | ch1.per_skill_mask;
            let pair_has_ps = pair_ps_mask != 0;

            let mut pair_ses = [solo_se[i0], solo_se[i1]];
            let mut pair_top8 = [solo_top8[i0], solo_top8[i1]];
            let mut pair_lens = [solo_len[i0], solo_len[i1]];
            let mut pair_mat_red = [0i8; 47];
            let mut pair_any_red = ch0.has_mat_red || ch1.has_mat_red;

            if pair_has_out {
                let mut pmr = [0i8; 47];
                for m in 1..47 {
                    let v = ch0.partial_mat_red[m] + ch1.partial_mat_red[m];
                    pmr[m] = v;
                    if v > 0 { pair_any_red = true; }
                }
                pair_mat_red = pmr;
                for slot in 0..2 {
                    let ci = if slot == 0 { c0 } else { c1 };
                    let oi = if slot == 0 { c1 } else { c0 };
                    let bc = &state.chefs[ci];
                    let oc = &state.chefs[oi];
                    let mut se = if enable_equip { bc.naked_se } else { bc.base_se };
                    if bc.self_per_rank_len > 0 {
                        let s = bc.self_per_rank_start as usize;
                        let e = s + bc.self_per_rank_len as usize;
                        for op in &state.aura_ops[s..e] { se.apply_op(op, bc.tag_mask, 3); }
                    }
                    for op in &state.aura_ops[oc.partial_start as usize..(oc.partial_start as usize + oc.partial_len as usize)] {
                        se.apply_op(op, bc.tag_mask, 1);
                    }
                    if slot == 1 && oc.next_len > 0 {
                        for op in &state.aura_ops[oc.next_start as usize..(oc.next_start as usize + oc.next_len as usize)] {
                            se.apply_op(op, bc.tag_mask, 1);
                        }
                    }
                    for &src_c in &[c0, c1] {
                        let sc = &state.chefs[src_c];
                        if sc.partial_per_rank_len > 0 {
                            let s = sc.partial_per_rank_start as usize;
                            let e = s + sc.partial_per_rank_len as usize;
                            for op in &state.aura_ops[s..e] { se.apply_op(op, bc.tag_mask, 3); }
                        }
                        if sc.same_skill_len > 0 {
                            let s = sc.same_skill_start as usize;
                            let e = s + sc.same_skill_len as usize;
                            for op in &state.aura_ops[s..e] { se.apply_op(op, bc.tag_mask, 1); }
                        }
                        if pair_has_ps && sc.per_skill_len > 0 {
                            let s = sc.per_skill_start as usize;
                            let e = s + sc.per_skill_len as usize;
                            for op in &state.aura_ops[s..e] { se.apply_op(op, bc.tag_mask, 6); }
                        }
                    }
                    let eq_i = if slot == 0 { best_eq_idx[i0] } else { best_eq_idx[i1] };
                    if enable_equip && eq_i != usize::MAX {
                        se = apply_equip_ops(state, &se, bc, eq_i);
                    }
                    pair_ses[slot] = se;
                    let mut cmr = pair_mat_red;
                    for m in 1..47 { cmr[m] += bc.self_mat_red[m]; }
                    let idx_i = if slot == 0 { i0 } else { i1 };
                    pair_lens[slot] = top8_for_chef(
                        state, &top_recs, kr, ci, &se, disk_lv[idx_i], x_hint_bon[idx_i],
                        &cmr, pair_any_red, pair_ps_mask, &mut pair_top8[slot],
                    );
                }
            }

            for i2 in (i1 + 1)..n {
                let c2 = chef_list[i2];
                let ch2 = &state.chefs[c2];
                let out2 = has_outgoing[i2];
                let has_next = pair_has_next || ch2.next_len > 0;
                let ps_mask = pair_ps_mask | ch2.per_skill_mask;
                let has_ps = ps_mask != 0;

                if !pair_has_out && !out2 {
                    let any_red = ch0.has_mat_red || ch1.has_mat_red || ch2.has_mat_red;
                    let cmr = [ch0.self_mat_red, ch1.self_mat_red, ch2.self_mat_red];
                    let top8 = [solo_top8[i0], solo_top8[i1], solo_top8[i2]];
                    let lens = [solo_len[i0], solo_len[i1], solo_len[i2]];
                    let ses = [solo_se[i0], solo_se[i1], solo_se[i2]];
                    let xb = [x_hint_bon[i0], x_hint_bon[i1], x_hint_bon[i2]];
                    let sc = greedy_score_3x8(&top_recs, mats, &top8, lens, &ses, xb, &cmr, any_red);
                    push_cand(sc, c0, c1, c2, i0, i1, i2);
                    continue;
                }

                if !out2 && !has_next {
                    let mut se2 = if enable_equip { ch2.naked_se } else { ch2.base_se };
                    if ch2.self_per_rank_len > 0 {
                        let s = ch2.self_per_rank_start as usize;
                        let e = s + ch2.self_per_rank_len as usize;
                        for op in &state.aura_ops[s..e] { se2.apply_op(op, ch2.tag_mask, 3); }
                    }
                    for &src_c in &[c0, c1] {
                        let sc = &state.chefs[src_c];
                        for op in &state.aura_ops[sc.partial_start as usize..(sc.partial_start as usize + sc.partial_len as usize)] {
                            se2.apply_op(op, ch2.tag_mask, 1);
                        }
                        if sc.partial_per_rank_len > 0 {
                            let s = sc.partial_per_rank_start as usize;
                            let e = s + sc.partial_per_rank_len as usize;
                            for op in &state.aura_ops[s..e] { se2.apply_op(op, ch2.tag_mask, 3); }
                        }
                        if sc.same_skill_len > 0 {
                            let s = sc.same_skill_start as usize;
                            let e = s + sc.same_skill_len as usize;
                            for op in &state.aura_ops[s..e] { se2.apply_op(op, ch2.tag_mask, 1); }
                        }
                        if has_ps && sc.per_skill_len > 0 {
                            let s = sc.per_skill_start as usize;
                            let e = s + sc.per_skill_len as usize;
                            for op in &state.aura_ops[s..e] { se2.apply_op(op, ch2.tag_mask, 6); }
                        }
                    }
                    if enable_equip && best_eq_idx[i2] != usize::MAX {
                        se2 = apply_equip_ops(state, &se2, ch2, best_eq_idx[i2]);
                    }
                    let any_red = pair_any_red || ch2.has_mat_red;
                    let mut cmr = [pair_mat_red; 3];
                    if any_red {
                        for m in 1..47 {
                            cmr[0][m] += ch0.self_mat_red[m];
                            cmr[1][m] += ch1.self_mat_red[m];
                            cmr[2][m] += ch2.self_mat_red[m];
                        }
                    }
                    let mut t8_2 = [(0u8, 0i32, 0i32); 8];
                    let len2 = top8_for_chef(
                        state, &top_recs, kr, c2, &se2, disk_lv[i2], x_hint_bon[i2],
                        &cmr[2], any_red, ps_mask, &mut t8_2,
                    );
                    let top8 = [pair_top8[0], pair_top8[1], t8_2];
                    let lens = [pair_lens[0], pair_lens[1], len2];
                    let ses = [pair_ses[0], pair_ses[1], se2];
                    let xb = [x_hint_bon[i0], x_hint_bon[i1], x_hint_bon[i2]];
                    let sc = greedy_score_3x8(&top_recs, mats, &top8, lens, &ses, xb, &cmr, any_red);
                    push_cand(sc, c0, c1, c2, i0, i1, i2);
                    continue;
                }

                let cnt_next = (ch0.next_len > 0) as u8
                    + (ch1.next_len > 0) as u8
                    + (ch2.next_len > 0) as u8;
                let mut orders = [([c0, c1, c2], [i0, i1, i2]); 6];
                let ord_len = if cnt_next == 0 {
                    1
                } else if cnt_next == 1 {
                    if ch0.next_len > 0 {
                        orders[0] = ([c0, c1, c2], [i0, i1, i2]);
                        orders[1] = ([c0, c2, c1], [i0, i2, i1]);
                    } else if ch1.next_len > 0 {
                        orders[0] = ([c1, c0, c2], [i1, i0, i2]);
                        orders[1] = ([c1, c2, c0], [i1, i2, i0]);
                    } else {
                        orders[0] = ([c2, c0, c1], [i2, i0, i1]);
                        orders[1] = ([c2, c1, c0], [i2, i1, i0]);
                    }
                    2
                } else {
                    orders[0] = ([c0, c1, c2], [i0, i1, i2]);
                    orders[1] = ([c0, c2, c1], [i0, i2, i1]);
                    orders[2] = ([c1, c0, c2], [i1, i0, i2]);
                    orders[3] = ([c1, c2, c0], [i1, i2, i0]);
                    orders[4] = ([c2, c0, c1], [i2, i0, i1]);
                    orders[5] = ([c2, c1, c0], [i2, i1, i0]);
                    6
                };

                let mut ps_cnt = [0i32; 6];
                if has_ps {
                    for a in 0..6 {
                        if (ps_mask & (1u8 << a)) != 0 {
                            ps_cnt[a] = 6;
                        }
                    }
                }

                let mut best_ord_sc = 0i32;
                let mut best_ord_team = [c0, c1, c2];
                for oi in 0..ord_len {
                    let (tm, idxs) = orders[oi];
                    let mut ses = build_coupled_ses(state, tm, [[3; 6]; 3], [1, 1, 1], ps_cnt);
                    if enable_equip {
                        for k in 0..3 {
                            let eqi = best_eq_idx[idxs[k]];
                            if eqi != usize::MAX {
                                ses[k] = apply_equip_ops(state, &ses[k], &state.chefs[tm[k]], eqi);
                            }
                        }
                    }
                    let mut any_red = state.chefs[tm[0]].has_mat_red
                        || state.chefs[tm[1]].has_mat_red
                        || state.chefs[tm[2]].has_mat_red;
                    let mut pmr = [0i8; 47];
                    if enable_full_auras && any_red {
                        for &ci in &tm {
                            let p = &state.chefs[ci].partial_mat_red;
                            for m in 1..47 {
                                if p[m] > 0 { pmr[m] += p[m]; }
                            }
                        }
                    }
                    let mut cmr = [pmr; 3];
                    if any_red {
                        for k in 0..3 {
                            let sm = &state.chefs[tm[k]].self_mat_red;
                            for m in 1..47 {
                                if sm[m] > 0 { cmr[k][m] += sm[m]; }
                            }
                        }
                    } else {
                        any_red = false;
                    }
                    let mut top8 = [[(0u8, 0i32, 0i32); 8]; 3];
                    let mut lens = [0usize; 3];
                    let xb = [x_hint_bon[idxs[0]], x_hint_bon[idxs[1]], x_hint_bon[idxs[2]]];
                    for k in 0..3 {
                        lens[k] = top8_for_chef(
                            state, &top_recs, kr, tm[k], &ses[k], disk_lv[idxs[k]], xb[k],
                            &cmr[k], any_red, ps_mask, &mut top8[k],
                        );
                    }
                    let sc = greedy_score_3x8(&top_recs, mats, &top8, lens, &ses, xb, &cmr, any_red);
                    if sc > best_ord_sc {
                        best_ord_sc = sc;
                        best_ord_team = tm;
                    }
                }
                push_cand(best_ord_sc, best_ord_team[0], best_ord_team[1], best_ord_team[2], i0, i1, i2);
            }
        }
    }

    for &(sc, t0, t1, t2) in &per_chef_best {
        if sc > 0 {
            best_heap.push((sc, t0, t1, t2));
        }
    }
    best_heap.sort_unstable_by(cand_cmp);
    best_heap
}

#[inline(always)]
fn f64_to_df_bits(x: f64) -> (u32, u32) {
    let hi = x as f32;
    let lo = (x - (hi as f64)) as f32;
    (hi.to_bits(), lo.to_bits())
}

#[inline(always)]
fn push_u32(out: &mut Vec<u32>, v: u32) {
    out.push(v);
}

#[inline(always)]
fn push_i32(out: &mut Vec<u32>, v: i32) {
    out.push(v as u32);
}

#[inline(always)]
fn push_df(out: &mut Vec<u32>, x: f64) {
    let (hi, lo) = f64_to_df_bits(x);
    out.push(hi);
    out.push(lo);
}

#[inline(always)]
fn push_mat_red_48(out: &mut Vec<u32>, arr: &[i8; 47]) {
    for g in 0..12 {
        let mut word = 0u32;
        for b in 0..4 {
            let idx = g * 4 + b;
            let val = if idx < 47 { (arr[idx] as u8) as u32 } else { 0u32 };
            word |= val << (b * 8);
        }
        out.push(word);
    }
}

/// Export bit-exact, 4-byte-aligned GPU buffers for Stage 2 Channel 1 (`channel == 0`, TOP_R=64, top6)
/// or Channel 2 (`channel == 1`, TOP_R=128, top8), sharing the exact cached `ScanCacheCh1/Ch2` tables!
pub fn export_scan_gpu_payload(
    state: &mut SolverState,
    channel: u32,
    chef_list: &[usize],
) -> Vec<u32> {
    let n = chef_list.len();
    if n < 3 || state.recipes.r_count < 9 {
        return Vec::new();
    }
    let is_wide = channel != 0;
    if is_wide {
        if !ensure_scan_cache_ch2(state, &chef_list[..n]) {
            return Vec::new();
        }
    } else {
        if !ensure_scan_cache_ch1(state, &chef_list[..n]) {
            return Vec::new();
        }
    }

    let (kr, top_k, top_recs_slice, has_outgoing, disk_lv, x_hint_bon, solo_se, solo_len): (
        usize,
        usize,
        &[TopRecEntry],
        &[bool],
        &[i16],
        &[i32],
        &[SkillEffect],
        &[usize],
    ) = if is_wide {
        let c = state.scan_cache_ch2.as_ref().unwrap();
        (
            c.kr,
            8,
            &c.top_recs[..c.kr],
            &c.has_outgoing,
            &c.disk_lv,
            &c.x_hint_bon,
            &c.solo_se,
            &c.solo_len,
        )
    } else {
        let c = state.scan_cache_ch1.as_ref().unwrap();
        (
            c.kr,
            6,
            &c.top_recs[..c.kr],
            &c.has_outgoing,
            &c.disk_lv,
            &c.x_hint_bon,
            &c.solo_se,
            &c.solo_len,
        )
    };

    let recipes = &state.recipes;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment;
    let enable_full_auras = state.cfg.enable_full_auras;
    let flags: u32 = (if enable_disk { 1 } else { 0 })
        | (if enable_cond { 2 } else { 0 })
        | (if enable_full_auras { 4 } else { 0 });

    let mut out: Vec<u32> = Vec::with_capacity(96 * 1024);
    // Reserve 16-u32 header
    for _ in 0..16 {
        out.push(0);
    }

    // 1. Materials (48 i32s)
    let materials_off = (out.len() * 4) as u32;
    for m in 0..47 {
        push_i32(&mut out, state.materials[m]);
    }
    push_i32(&mut out, 0);

    // 2. Recipes (kr * 32 u32s)
    let recipes_off = (out.len() * 4) as u32;
    for ri in 0..kr {
        let tr = &top_recs_slice[ri];
        let r = tr.r;
        let r_tech = recipes.tech[r];
        for a in 0..6 {
            push_i32(&mut out, r_tech[a]);
        }
        let meta = (tr.skill_mask as u32)
            | ((tr.rarity as u32) << 8)
            | ((recipes.flavor_idx[r] as u32) << 16)
            | ((recipes.tag_mask[r] as u32) << 24);
        push_u32(&mut out, meta);
        push_i32(&mut out, tr.base_cap);
        push_i32(&mut out, recipes.max_limit[r]);
        push_u32(&mut out, tr.mat_len as u32);
        for j in 0..6 {
            push_u32(&mut out, tr.mat_ids[j] as u32);
        }
        for j in 0..6 {
            push_i32(&mut out, tr.mat_qtys[j] as i32);
        }
        push_df(&mut out, recipes.price[r]);
        let rar = tr.rarity as usize;
        push_df(&mut out, recipes.base_plus_reward[r] + recipes.use_all_by_rarity[rar]);
        let cb = if enable_cond && !state.best_cond_bonus.is_empty() {
            state.best_cond_bonus[r]
        } else {
            0.0
        };
        push_df(&mut out, cb);
        for _ in 0..4 {
            push_u32(&mut out, 0);
        }
    }

    // Collect unique disk_lv values so GPU can look up exact 64-bit IEEE-754 `extra = approx_post_mult(...)`
    let mut unique_dlvs: Vec<i16> = Vec::new();
    let mut chef_dlv_idx = vec![0u32; n];
    for i in 0..n {
        let dlv = disk_lv[i];
        let pos = match unique_dlvs.iter().position(|&v| v == dlv) {
            Some(p) => p,
            None => {
                unique_dlvs.push(dlv);
                unique_dlvs.len() - 1
            }
        };
        chef_dlv_idx[i] = pos as u32;
    }

    // 3. Chefs (n * 40 u32s)
    let chefs_off = (out.len() * 4) as u32;
    for i in 0..n {
        let c = chef_list[i];
        let ch = &state.chefs[c];
        push_u32(&mut out, c as u32);
        for a in 0..6 {
            push_df(&mut out, ch.tech[a]);
        }
        push_u32(&mut out, ch.tag_mask as u32);
        push_u32(&mut out, (ch.tag_mask >> 32) as u32);
        push_df(&mut out, ch.sex_add);
        push_i32(&mut out, disk_lv[i] as i32);
        push_i32(&mut out, x_hint_bon[i]);
        let cflags: u32 = (if has_outgoing[i] { 1 } else { 0 })
            | (if ch.has_mat_red { 2 } else { 0 })
            | (if ch.next_len > 0 { 4 } else { 0 })
            | (if ch.per_skill_len > 0 { 8 } else { 0 })
            | ((ch.per_skill_mask as u32) << 8);
        push_u32(&mut out, cflags);
        push_u32(&mut out, solo_len[i] as u32);
        push_u32(&mut out, ch.partial_start);
        push_u32(&mut out, ch.partial_len as u32);
        push_u32(&mut out, ch.next_start);
        push_u32(&mut out, ch.next_len as u32);
        push_u32(&mut out, ch.partial_per_rank_start);
        push_u32(&mut out, ch.partial_per_rank_len as u32);
        push_u32(&mut out, ch.same_skill_start);
        push_u32(&mut out, ch.same_skill_len as u32);
        push_u32(&mut out, ch.per_skill_start);
        push_u32(&mut out, ch.per_skill_len as u32);
        let disk_amber_extra = if enable_disk {
            0.03 * (3.0 + 3.0 * ((disk_lv[i] - 1) as f64)) * 3.0
        } else {
            0.0
        };
        push_df(&mut out, disk_amber_extra);
        for r in 0..6 {
            push_i32(&mut out, solo_se[i].self_max_limit[r] as i32);
        }
        push_u32(&mut out, chef_dlv_idx[i]);
    }

    // 4. Solo Top (n * top_k * 2 u32s)
    let solo_top_off = (out.len() * 4) as u32;
    if is_wide {
        let st8 = &state.scan_cache_ch2.as_ref().unwrap().solo_top8;
        for i in 0..n {
            for j in 0..8 {
                push_u32(&mut out, st8[i][j].0 as u32);
                push_i32(&mut out, st8[i][j].1);
            }
        }
    } else {
        let st6 = &state.scan_cache_ch1.as_ref().unwrap().solo_top6;
        for i in 0..n {
            for j in 0..6 {
                push_u32(&mut out, st6[i][j].0 as u32);
                push_i32(&mut out, st6[i][j].1);
            }
        }
    }

    // 5. Solo SE (n * 196 u32s)
    let solo_se_off = (out.len() * 4) as u32;
    for i in 0..n {
        let se = &solo_se[i];
        for a in 0..6 { push_df(&mut out, se.tech_add[a]); }
        for a in 0..6 { push_df(&mut out, se.tech_pct[a]); }
        for a in 0..6 { push_df(&mut out, se.use_tech[a]); }
        for a in 0..6 { push_df(&mut out, se.use_flavor[a]); }
        for a in 0..4 { push_df(&mut out, se.use_tag[a]); }
        push_df(&mut out, se.base_price);
        push_df(&mut out, se.base_price_abs);
        for a in 0..6 { push_df(&mut out, se.base_tech[a]); }
        for a in 0..6 { push_df(&mut out, se.base_flavor[a]); }
        for a in 0..4 { push_df(&mut out, se.base_tag[a]); }
        for r in 0..6 { push_df(&mut out, se.rarity[r]); }
        for r in 0..6 { push_df(&mut out, se.base_rarity[r]); }
        for r in 0..6 { push_df(&mut out, se.base_rarity_abs[r]); }
        for r in 0..6 { push_df(&mut out, se.excess_rank[r]); }
        for r in 0..6 { push_df(&mut out, se.base_excess_rank[r]); }
        for r in 0..6 { push_i32(&mut out, se.self_max_limit[r] as i32); }
        let lens_pack = (se.excess_num_len as u32)
            | ((se.fewer_num_len as u32) << 8)
            | ((se.base_fewer_num_len as u32) << 16);
        push_u32(&mut out, lens_pack);
        push_u32(&mut out, 0);
        for j in 0..4 {
            push_i32(&mut out, se.excess_num[j].0 as i32);
            push_df(&mut out, se.excess_num[j].1);
        }
        for j in 0..4 {
            push_i32(&mut out, se.fewer_num[j].0 as i32);
            push_df(&mut out, se.fewer_num[j].1);
        }
        for j in 0..4 {
            push_i32(&mut out, se.base_fewer_num[j].0 as i32);
            push_df(&mut out, se.base_fewer_num[j].1);
        }
    }

    // 6. Mat Red (n * 24 u32s)
    let mat_red_off = (out.len() * 4) as u32;
    for i in 0..n {
        let ch = &state.chefs[chef_list[i]];
        push_mat_red_48(&mut out, &ch.self_mat_red);
        push_mat_red_48(&mut out, &ch.partial_mat_red);
    }

    // 7. Aura Ops (aura_ops.len() * 6 u32s)
    let aura_ops_off = (out.len() * 4) as u32;
    let op_cnt = state.aura_ops.len();
    for op in &state.aura_ops {
        let k_pack = (op.kind as u32)
            | ((op.is_pct as u32) << 8)
            | ((op.cond_val as u32) << 16);
        push_u32(&mut out, k_pack);
        push_i32(&mut out, op.param as i32);
        push_u32(&mut out, op.tag_mask as u32);
        push_u32(&mut out, (op.tag_mask >> 32) as u32);
        push_df(&mut out, op.raw_val);
    }

    // 8. Exact IEEE-754 f64 `approx_post_mult` bits for every (dlv_idx, ri, ratio in 0..6)
    let extra_f64_off = (out.len() * 4) as u32;
    for &dlv in &unique_dlvs {
        for ri in 0..kr {
            let r = top_recs_slice[ri].r;
            for ratio in 0..6usize {
                let ex = crate::price::approx_post_mult(
                    enable_disk,
                    enable_cond,
                    &state.best_cond_bonus,
                    r,
                    ratio,
                    dlv,
                );
                let bits = ex.to_bits();
                push_u32(&mut out, bits as u32);
                push_u32(&mut out, (bits >> 32) as u32);
            }
        }
    }

    let total_bytes = (out.len() * 4) as u32;
    out[0] = 0x47505532; // "GPU2"
    out[1] = if is_wide { 1 } else { 0 };
    out[2] = n as u32;
    out[3] = kr as u32;
    out[4] = top_k as u32;
    out[5] = flags;
    out[6] = op_cnt as u32;
    out[7] = materials_off;
    out[8] = recipes_off;
    out[9] = chefs_off;
    out[10] = solo_top_off;
    out[11] = solo_se_off;
    out[12] = mat_red_off;
    out[13] = aura_ops_off;
    out[14] = total_bytes;
    out[15] = extra_f64_off;

    out
}
