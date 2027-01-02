use crate::disk_cond::{
    apply_disk_tech_to_se, eval_disk_price_amber_pct, DiskResult, SUIT_ENHANCE,
};
use crate::price::{
    cal_price_base_mult_with_ratio_extra, quality_ratio_fast, EffectiveChefTech,
};
use crate::qty_bb::{best_assign_9_to_3_chefs, optimize_quantities, PARTITIONS_280, PERMS_6};
use crate::stage2::fill_self_lim;
use crate::types::{ChefData, RecipeSoA, SkillEffect, SolverState};

/// Exact O(1) admissible upper bound on single price for `count_dep` chefs over `q in 1..=cap`.
/// Prevents `qty_bb::optimize_quantities` from wrongly pruning reduced-quantity optima (e.g. 天女/阎明)!
#[inline]
pub fn max_price_over_qty(
    chef: &ChefData,
    se: &SkillEffect,
    eff_t: &EffectiveChefTech,
    recipes: &RecipeSoA,
    r: usize,
    cap: i32,
    extra_buff: f64,
) -> i32 {
    let ratio = quality_ratio_fast(eff_t, recipes, r);
    if ratio == 0 || cap <= 0 {
        return 0;
    }
    let mut best = cal_price_base_mult_with_ratio_extra(chef, se, recipes, r, cap, ratio, extra_buff).0;
    if !chef.count_dep && !se.has_count_dep() {
        return best;
    }
    let mut test_q = |q: i32| {
        if q >= 1 && q <= cap {
            let sp = cal_price_base_mult_with_ratio_extra(chef, se, recipes, r, q, ratio, extra_buff).0;
            if sp > best {
                best = sp;
            }
        }
    };
    test_q(1);
    for j in 0..(se.fewer_num_len as usize) {
        let thr = se.fewer_num[j].0 as i32;
        test_q(thr);
        test_q(thr - 1);
    }
    for j in 0..(se.base_fewer_num_len as usize) {
        let thr = se.base_fewer_num[j].0 as i32;
        test_q(thr);
        test_q(thr - 1);
    }
    for j in 0..(se.excess_num_len as usize) {
        let thr = se.excess_num[j].0 as i32;
        test_q(thr);
        test_q(thr + 1);
    }
    best
}

/// Re-optimize `qty9` under TRUE post-disk + post-condiment exact single prices whenever any dish is
/// scarce-material constrained (`qty9[i] < cap[i]`).
/// Returns `Some(new_qty9)` only if quantities strictly changed and improved final-price objective!
pub fn reopt_qty_under_final_prices(
    state: &SolverState,
    ch3: [&ChefData; 3],
    f_ses: &[SkillEffect; 3],
    d_res: &[Option<DiskResult>; 3],
    chef_cond_ids: &[i16; 3],
    ux: &[u8; 3],
    usuit: &[Option<u8>; 3],
    rec9: &[usize; 9],
    cur_qty9: &[i32; 9],
    mat_red_opt: Option<&[[i8; 47]; 3]>,
    q_nodes: i32,
    p_scratch: &mut [i32],
) -> Option<[i32; 9]> {
    if !state.cfg.allow_partial_qty || (!state.cfg.enable_disk_amber && !state.cfg.enable_condiment) {
        return None;
    }
    let recipes = &state.recipes;
    let r_cnt = recipes.r_count;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment && state.cond_k > 0;

    let mut bon = [0i32; 3];
    if enable_disk {
        for k in 0..3 {
            let elv = ch3[k].disk_max_level
                + ch3[k].amber_level_bonus
                + if usuit[k] == Some(SUIT_ENHANCE) { 2 } else { 0 };
            bon[k] = (ux[k] as i32) * (elv as i32);
        }
    }
    let mut sl_bon = [0i32; 9];
    fill_self_lim(
        recipes,
        f_ses,
        rec9,
        if enable_disk { Some(bon) } else { None },
        &mut sl_bon,
    );

    // Quick O(9) check: if all 9 dishes are already at full effective cap (or no bottleneck material), skip!
    let mut any_scarce = false;
    for i in 0..9 {
        let r = rec9[i];
        let cap = recipes.base_cap[r] + sl_bon[i];
        if cur_qty9[i] < cap {
            any_scarce = true;
            break;
        }
    }
    if !any_scarce {
        return None;
    }

    // Build effective post-disk SkillEffects (suit + skill% ambers) and per-dish extra_buff (price ambers + condiment)
    let mut post_ses = *f_ses;
    let mut post_eff_t = [
        EffectiveChefTech::from(ch3[0], &f_ses[0]),
        EffectiveChefTech::from(ch3[1], &f_ses[1]),
        EffectiveChefTech::from(ch3[2], &f_ses[2]),
    ];
    let mut extra_buff9 = [0.0f64; 9];
    let mut cur_final_obj = 0i32;

    for k in 0..3 {
        if let Some(ref dr) = d_res[k] {
            post_ses[k] = apply_disk_tech_to_se(&f_ses[k], dr, &state.skill_ambers);
            post_eff_t[k] = dr.final_eff_tech;
        }
        let cid = chef_cond_ids[k];
        for j in 0..3 {
            let idx = k * 3 + j;
            let r = rec9[idx];
            let mut eb = 0.0f64;
            if let Some(ref dr) = d_res[k] {
                eb += eval_disk_price_amber_pct(dr, recipes, &state.price_ambers, r);
            }
            if enable_cond && cid >= 0 {
                eb += state.cond_bonus[(cid as usize) * r_cnt + r];
            }
            extra_buff9[idx] = eb;
            let cap = (recipes.base_cap[r] + sl_bon[idx]).max(1);
            let max_sp = max_price_over_qty(ch3[k], &post_ses[k], &post_eff_t[k], recipes, r, cap, eb);
            p_scratch[k * r_cnt + r] = max_sp;

            let ratio = quality_ratio_fast(&post_eff_t[k], recipes, r);
            let cur_sp = cal_price_base_mult_with_ratio_extra(
                ch3[k], &post_ses[k], recipes, r, cur_qty9[idx], ratio, eb,
            ).0;
            cur_final_obj += cur_sp * cur_qty9[idx];
        }
    }

    let cd3 = [
        ch3[0].count_dep || post_ses[0].has_count_dep(),
        ch3[1].count_dep || post_ses[1].has_count_dep(),
        ch3[2].count_dep || post_ses[2].has_count_dep(),
    ];
    let chefs9 = [0usize, 0, 0, 1, 1, 1, 2, 2, 2];

    // Map (k, r) -> slot extra_buff9
    let eval_final = |k: usize, r: usize, q: i32| -> i32 {
        let mut eb = 0.0f64;
        for j in 0..3 {
            if rec9[k * 3 + j] == r {
                eb = extra_buff9[k * 3 + j];
                break;
            }
        }
        let ratio = quality_ratio_fast(&post_eff_t[k], recipes, r);
        cal_price_base_mult_with_ratio_extra(ch3[k], &post_ses[k], recipes, r, q, ratio, eb).0
    };

    let mut new_qty9 = [0i32; 9];
    let new_obj = optimize_quantities(
        recipes,
        &state.materials,
        p_scratch,
        &cd3,
        &chefs9,
        rec9,
        &mut new_qty9,
        q_nodes,
        true,
        mat_red_opt,
        Some(&sl_bon),
        eval_final,
    );

    if new_obj > cur_final_obj && new_qty9 != *cur_qty9 {
        Some(new_qty9)
    } else {
        None
    }
}

/// Exact post-equip + post-disk (suit + ambers) + post-condiment `3 x R` single-price & cap matrices!
pub fn build_exact_final_price_matrix(
    state: &SolverState,
    ch3: [&ChefData; 3],
    f_ses: &[SkillEffect; 3],
    d_res: &[Option<DiskResult>; 3],
    chef_cond_ids: &[i16; 3],
    ux: &[u8; 3],
    usuit: &[Option<u8>; 3],
    chef_mat_red: &[[i8; 47]; 3],
    any_mat_red: bool,
    out_p: &mut [i32],
    out_cap: &mut [i32],
) {
    let recipes = &state.recipes;
    let r_cnt = recipes.r_count;
    let mats = &state.materials;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment && state.cond_k > 0;

    for k in 0..3 {
        let row_off = k * r_cnt;
        let red = &chef_mat_red[k];
        let (post_se, post_eff_t) = if let Some(ref dr) = d_res[k] {
            (apply_disk_tech_to_se(&f_ses[k], dr, &state.skill_ambers), dr.final_eff_tech)
        } else {
            (f_ses[k], EffectiveChefTech::from(ch3[k], &f_ses[k]))
        };
        let xb = if enable_disk {
            let elv = ch3[k].disk_max_level
                + ch3[k].amber_level_bonus
                + if usuit[k] == Some(SUIT_ENHANCE) { 2 } else { 0 };
            (ux[k] as i32) * (elv as i32)
        } else {
            0
        };
        let cid = chef_cond_ids[k];

        for r in 0..r_cnt {
            let ratio = quality_ratio_fast(&post_eff_t, recipes, r);
            if ratio == 0 {
                out_p[row_off + r] = 0;
                out_cap[row_off + r] = 0;
                continue;
            }
            let rar = recipes.rarity[r] as usize;
            let mut cap = recipes.base_cap[r] + xb + post_se.self_max_limit[rar] as i32;
            let ml = recipes.mat_len[r] as usize;
            let mids = &recipes.mat_ids[r];
            let mqs = &recipes.mat_qtys[r];
            for j in 0..ml {
                let mid = mids[j] as usize;
                let mq = if any_mat_red && red[mid] > 0 {
                    (mqs[j] as i32 - red[mid] as i32).max(1)
                } else {
                    mqs[j] as i32
                };
                let av = mats[mid] / mq;
                if av < cap {
                    cap = av;
                    if cap == 0 {
                        break;
                    }
                }
            }
            if cap <= 0 {
                out_p[row_off + r] = 0;
                out_cap[row_off + r] = 0;
                continue;
            }
            let mut eb = 0.0f64;
            if let Some(ref dr) = d_res[k] {
                eb += eval_disk_price_amber_pct(dr, recipes, &state.price_ambers, r);
            }
            if enable_cond && cid >= 0 {
                eb += state.cond_bonus[(cid as usize) * r_cnt + r];
            }
            let sp = if ch3[k].count_dep || post_se.has_count_dep() {
                max_price_over_qty(ch3[k], &post_se, &post_eff_t, recipes, r, cap, eb)
            } else {
                cal_price_base_mult_with_ratio_extra(ch3[k], &post_se, recipes, r, cap, ratio, eb).0
            };
            out_p[row_off + r] = sp;
            out_cap[row_off + r] = cap;
        }
    }
}

/// Pure-Rust Lagrangian Dual (material shadow prices λ) + 9-Dish Multi-Dimensional Knapsack Beam Search!
/// Discovers globally superior 3~6-dish simultaneous swaps under exact post-disk+condiment unit prices!
/// Returns up to `max_out` distinct candidate `([usize; 9], i32)` sorted descending by exact-price score,
/// plus the learned shadow prices `lambda[0..47]` for ranking exact 1-opt/2-opt candidates!
pub fn solve_lagrangian_beam_9(
    state: &SolverState,
    ch3: [&ChefData; 3],
    f_ses: &[SkillEffect; 3],
    d_res: &[Option<DiskResult>; 3],
    chef_cond_ids: &[i16; 3],
    ux: &[u8; 3],
    usuit: &[Option<u8>; 3],
    chef_mat_red: &[[i8; 47]; 3],
    any_mat_red: bool,
    cur_rec9: &[usize; 9],
    beam_width: usize,
    max_out: usize,
) -> (Vec<([usize; 9], i32)>, [f64; 47]) {
    let recipes = &state.recipes;
    let r_cnt = recipes.r_count;
    let mats = &state.materials;
    let mat_red_opt = if any_mat_red { Some(chef_mat_red) } else { None };

    let mut final_p = vec![0i32; 3 * r_cnt];
    let mut eff_cap = vec![0i32; 3 * r_cnt];
    build_exact_final_price_matrix(
        state,
        ch3,
        f_ses,
        d_res,
        chef_cond_ids,
        ux,
        usuit,
        chef_mat_red,
        any_mat_red,
        &mut final_p,
        &mut eff_cap,
    );

    // Select compact union candidate list per chef: Top-55 by gross + Top-20 by scarcity efficiency + cur_rec9
    let mut chef_cands: [Vec<usize>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut in_pool = vec![0u8; r_cnt];
    for k in 0..3 {
        let row_off = k * r_cnt;
        let red = &chef_mat_red[k];
        let mut by_gross: Vec<(usize, i32)> = Vec::with_capacity(256);
        let mut by_eff: Vec<(usize, f64)> = Vec::with_capacity(256);
        for r in 0..r_cnt {
            let sp = final_p[row_off + r];
            let cap = eff_cap[row_off + r];
            if sp <= 0 || cap <= 0 {
                continue;
            }
            by_gross.push((r, sp * cap));
            let ml = recipes.mat_len[r] as usize;
            let mut sc = 0.0f64;
            for j in 0..ml {
                let mid = recipes.mat_ids[r][j] as usize;
                let mq = if any_mat_red && red[mid] > 0 {
                    (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                } else {
                    recipes.mat_qtys[r][j] as i32
                };
                sc += (mq as f64) / (mats[mid].max(1) as f64);
            }
            by_eff.push((r, (sp as f64) / sc.max(1e-9)));
        }
        if by_gross.len() > 60 {
            by_gross.select_nth_unstable_by(60, |a, b| b.1.cmp(&a.1));
            by_gross.truncate(60);
        }
        if by_eff.len() > 25 {
            by_eff.select_nth_unstable_by(25, |a, b| {
                b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal)
            });
            by_eff.truncate(25);
        }
        in_pool.fill(0);
        let mut pool = Vec::with_capacity(90);
        for &r in cur_rec9 {
            if final_p[row_off + r] > 0 && eff_cap[row_off + r] > 0 && in_pool[r] == 0 {
                in_pool[r] = 1;
                pool.push(r);
            }
        }
        for &(r, _) in &by_gross {
            if in_pool[r] == 0 {
                in_pool[r] = 1;
                pool.push(r);
            }
        }
        for &(r, _) in &by_eff {
            if in_pool[r] == 0 {
                in_pool[r] = 1;
                pool.push(r);
            }
        }
        pool.sort_unstable_by(|&a, &b| {
            (final_p[row_off + b] * eff_cap[row_off + b])
                .cmp(&(final_p[row_off + a] * eff_cap[row_off + a]))
        });
        chef_cands[k] = pool;
    }

    if chef_cands[0].len() < 3 || chef_cands[1].len() < 3 || chef_cands[2].len() < 3 {
        return (Vec::new(), [0.0; 47]);
    }

    // Prepare optimize_quantities parameters
    let mut bon = [0i32; 3];
    if state.cfg.enable_disk_amber {
        for k in 0..3 {
            let elv = ch3[k].disk_max_level
                + ch3[k].amber_level_bonus
                + if usuit[k] == Some(SUIT_ENHANCE) { 2 } else { 0 };
            bon[k] = (ux[k] as i32) * (elv as i32);
        }
    }
    let chefs9 = [0usize, 0, 0, 1, 1, 1, 2, 2, 2];
    let cd3 = [false, false, false];
    let mut sl_bon = [0i32; 9];
    let mut q_tmp = [0i32; 9];

    let mut eval_rec9_exact_p = |rec9: &mut [usize; 9], nodes: i32| -> i32 {
        fill_self_lim(
            recipes,
            f_ses,
            rec9,
            if state.cfg.enable_disk_amber { Some(bon) } else { None },
            &mut sl_bon,
        );
        let sc = optimize_quantities(
            recipes,
            mats,
            &final_p,
            &cd3,
            &chefs9,
            rec9,
            &mut q_tmp,
            nodes,
            state.cfg.allow_partial_qty,
            mat_red_opt,
            Some(&sl_bon),
            |k, r, _| unsafe { *final_p.get_unchecked(k * r_cnt + r) },
        );
        if sc <= 0 {
            return -1;
        }
        if let Some((re_sc, re_rec, _)) = best_assign_9_to_3_chefs(0, 1, 2, rec9, &q_tmp, |k, r, _| {
            unsafe { *final_p.get_unchecked(k * r_cnt + r) }
        }) {
            if re_sc > sc {
                *rec9 = re_rec;
                fill_self_lim(
                    recipes,
                    f_ses,
                    rec9,
                    if state.cfg.enable_disk_amber { Some(bon) } else { None },
                    &mut sl_bon,
                );
                let sc2 = optimize_quantities(
                    recipes,
                    mats,
                    &final_p,
                    &cd3,
                    &chefs9,
                    rec9,
                    &mut q_tmp,
                    nodes,
                    state.cfg.allow_partial_qty,
                    mat_red_opt,
                    Some(&sl_bon),
                    |k, r, _| unsafe { *final_p.get_unchecked(k * r_cnt + r) },
                );
                return sc2.max(re_sc);
            }
        }
        sc
    };

    // Baseline score of current rec9 under final_p
    let mut cur_copy = *cur_rec9;
    let base_sc = eval_rec9_exact_p(&mut cur_copy, 1200).max(1);

    // 1. Subgradient Lagrangian Relaxation (26 iterations) to discover exact material shadow prices λ[1..47]
    //    AND collect primal 9-dish portfolios at each dual iterate!
    let mut lambda = [0.0f64; 47];
    let mut best_lambda = [0.0f64; 47];
    let mut best_dual_ub = f64::INFINITY;
    let mut top_cands: Vec<([usize; 9], i32)> = Vec::with_capacity(max_out + 8);
    let mut used_r_flag = vec![0u8; r_cnt];

    let push_unique = |list: &mut Vec<([usize; 9], i32)>, r9: [usize; 9], sc: i32| {
        if sc <= base_sc {
            return;
        }
        // Canonical key: sort each chef's 3 recipes
        let mut canon = r9;
        for k in 0..3 {
            canon[k * 3..k * 3 + 3].sort_unstable();
        }
        if let Some(ex) = list.iter_mut().find(|(er, _)| *er == canon) {
            if sc > ex.1 {
                ex.1 = sc;
            }
            return;
        }
        list.push((canon, sc));
        list.sort_unstable_by(|a, b| b.1.cmp(&a.1));
        if list.len() > max_out + 4 {
            list.truncate(max_out + 4);
        }
    };

    // Helper: solve Lagrangian subproblem for fixed λ -> 3 distinct recipes per chef + dual UB + subgradient
    let mut scored_k: [Vec<(usize, f64, i32)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut step_alpha = 1.4f64;

    for iter in 0..26usize {
        let mut dual_sum = 0.0f64;
        for m in 1..47 {
            if lambda[m] > 0.0 {
                dual_sum += lambda[m] * (mats[m] as f64);
            }
        }

        for k in 0..3 {
            scored_k[k].clear();
            let row_off = k * r_cnt;
            let red = &chef_mat_red[k];
            for &r in &chef_cands[k] {
                let sp = final_p[row_off + r] as f64;
                let cap = eff_cap[row_off + r];
                let ml = recipes.mat_len[r] as usize;
                let mut mat_cost = 0.0f64;
                for j in 0..ml {
                    let mid = recipes.mat_ids[r][j] as usize;
                    let mq = if any_mat_red && red[mid] > 0 {
                        (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                    } else {
                        recipes.mat_qtys[r][j] as i32
                    };
                    mat_cost += lambda[mid] * (mq as f64);
                }
                let unit_net = sp - mat_cost;
                let (opt_q, val) = if unit_net >= 0.0 {
                    (cap, unit_net * (cap as f64))
                } else {
                    (1, unit_net)
                };
                scored_k[k].push((r, val, opt_q));
            }
            scored_k[k].sort_unstable_by(|a, b| {
                b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal)
            });
        }

        // Greedy distinct assignment from top-12 of each chef (pick highest marginal profit slot-by-slot)
        used_r_flag.fill(0);
        let mut picked_r9 = [0usize; 9];
        let mut picked_q9 = [0i32; 9];
        let mut slot_cnt = [0usize; 3];
        let mut sub_val = 0.0f64;
        let mut ok = true;

        for _step in 0..9 {
            let mut best_v = -1e18f64;
            let mut bk = 0usize;
            let mut br = 0usize;
            let mut bq = 1i32;
            for k in 0..3 {
                if slot_cnt[k] >= 3 {
                    continue;
                }
                for &(r, val, q) in scored_k[k].iter().take(18) {
                    if used_r_flag[r] != 0 {
                        continue;
                    }
                    if val > best_v {
                        best_v = val;
                        bk = k;
                        br = r;
                        bq = q;
                    }
                    break; // sorted descending -> first unused is best for chef k!
                }
            }
            if best_v <= -1e17 {
                ok = false;
                break;
            }
            used_r_flag[br] = 1;
            picked_r9[bk * 3 + slot_cnt[bk]] = br;
            picked_q9[bk * 3 + slot_cnt[bk]] = bq;
            slot_cnt[bk] += 1;
            sub_val += best_v;
        }
        if !ok {
            break;
        }

        let dual_ub = dual_sum + sub_val;
        if dual_ub < best_dual_ub {
            best_dual_ub = dual_ub;
            best_lambda = lambda;
        }

        // Evaluate primal feasibility & exact-price score of this dual-selected 9-dish set!
        let mut cand_r9 = picked_r9;
        let sc = eval_rec9_exact_p(&mut cand_r9, 1200);
        if sc > base_sc {
            push_unique(&mut top_cands, cand_r9, sc);
        }

        // Subgradient g[m] = used[m] - B[m]
        let mut used_m = [0i32; 47];
        let mut any_viol = false;
        for i in 0..9 {
            let r = picked_r9[i];
            let q = picked_q9[i];
            let red = &chef_mat_red[i / 3];
            let ml = recipes.mat_len[r] as usize;
            for j in 0..ml {
                let mid = recipes.mat_ids[r][j] as usize;
                let mq = if any_mat_red && red[mid] > 0 {
                    (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                } else {
                    recipes.mat_qtys[r][j] as i32
                };
                used_m[mid] += mq * q;
            }
        }
        let mut norm2 = 0.0f64;
        for m in 1..47 {
            if mats[m] <= 0 && used_m[m] == 0 {
                continue;
            }
            let g = (used_m[m] - mats[m]) as f64;
            if g > 0.0 {
                any_viol = true;
            }
            if g > 0.0 || lambda[m] > 0.0 {
                norm2 += g * g;
            }
        }
        if !any_viol && iter == 0 {
            // Unconstrained optimum is already feasible -> no scarce-material bottleneck!
            break;
        }
        if norm2 < 1e-6 {
            break;
        }
        let gap = (dual_ub - (base_sc as f64)).max((base_sc as f64) * 0.015);
        let step = (step_alpha * gap) / norm2;
        for m in 1..47 {
            let g = (used_m[m] - mats[m]) as f64;
            if g > 0.0 || lambda[m] > 0.0 {
                lambda[m] = (lambda[m] + step * g).max(0.0);
            }
        }
        if (iter + 1) % 6 == 0 {
            step_alpha *= 0.62;
        }
    }

    // 2. Multi-Material Shadow-Price Beam Search (depth 9, 3 per chef, distinct recipes, exact material tracking!)
    //    Runs 2 beams: (a) guided by learned best_lambda shadow prices, (b) guided by dynamic scarcity + 0.5*best_lambda!
    #[derive(Clone)]
    struct LagBeamState {
        raw_score: i32,
        rank_score: f64,
        rec9: [usize; 9],
        slot_cnt: [u8; 3],
        used_r: [u16; 9],
        len: usize,
        rem_mat: [i32; 47],
    }

    let beam_configs = [(beam_width, 1.0f64, 0.0f64), ((beam_width * 2) / 3, 0.45f64, 0.45f64)];
    for &(bw, lam_w, dyn_w) in &beam_configs {
        if bw == 0 {
            continue;
        }
        let mut beam: Vec<LagBeamState> = vec![LagBeamState {
            raw_score: 0,
            rank_score: 0.0,
            rec9: [0; 9],
            slot_cnt: [0; 3],
            used_r: [0; 9],
            len: 0,
            rem_mat: *mats,
        }];

        let branch_k = 6usize;
        for depth in 0..9usize {
            let k_exp = if depth == 0 { 12usize } else if depth <= 2 { branch_k + 2 } else { branch_k };
            let mut next_vec: Vec<LagBeamState> = Vec::with_capacity(bw * k_exp);

            let mut top_k = [0usize; 16];
            let mut top_r = [0usize; 16];
            let mut top_q = [0i32; 16];
            let mut top_raw = [0i32; 16];
            let mut top_rk = [0.0f64; 16];

            for st in &beam {
                let mut t_len = 0usize;
                let mut min_rk = -1e18f64;

                for k in 0..3 {
                    if st.slot_cnt[k] >= 3 {
                        continue;
                    }
                    let row_off = k * r_cnt;
                    let red = &chef_mat_red[k];
                    for &r in &chef_cands[k] {
                        let r16 = r as u16;
                        let mut dup = false;
                        for u in 0..st.len {
                            if st.used_r[u] == r16 {
                                dup = true;
                                break;
                            }
                        }
                        if dup {
                            continue;
                        }
                        let mut q = eff_cap[row_off + r];
                        let ml = recipes.mat_len[r] as usize;
                        let mids = &recipes.mat_ids[r];
                        let mqs = &recipes.mat_qtys[r];
                        for j in 0..ml {
                            let mid = mids[j] as usize;
                            let mq = if any_mat_red && red[mid] > 0 {
                                (mqs[j] as i32 - red[mid] as i32).max(1)
                            } else {
                                mqs[j] as i32
                            };
                            let av = st.rem_mat[mid] / mq;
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
                        let sp = final_p[row_off + r];
                        let raw_v = sp * q;
                        let mut lam_cost = 0.0f64;
                        let mut dyn_cost = 0.0f64;
                        for j in 0..ml {
                            let mid = mids[j] as usize;
                            let mq = if any_mat_red && red[mid] > 0 {
                                (mqs[j] as i32 - red[mid] as i32).max(1)
                            } else {
                                mqs[j] as i32
                            };
                            if lam_w > 0.0 {
                                lam_cost += best_lambda[mid] * ((mq * q) as f64);
                            }
                            if dyn_w > 0.0 {
                                dyn_cost += ((mq * q) as f64) / (st.rem_mat[mid].max(1) as f64);
                            }
                        }
                        let mut rk = (raw_v as f64) - lam_w * lam_cost;
                        if dyn_w > 0.0 {
                            rk /= 1.0 + dyn_w * dyn_cost;
                        }
                        if t_len < k_exp {
                            let mut p = t_len;
                            t_len += 1;
                            while p > 0 && rk > top_rk[p - 1] {
                                top_rk[p] = top_rk[p - 1];
                                top_raw[p] = top_raw[p - 1];
                                top_q[p] = top_q[p - 1];
                                top_r[p] = top_r[p - 1];
                                top_k[p] = top_k[p - 1];
                                p -= 1;
                            }
                            top_rk[p] = rk;
                            top_raw[p] = raw_v;
                            top_q[p] = q;
                            top_r[p] = r;
                            top_k[p] = k;
                            if t_len == k_exp {
                                min_rk = top_rk[k_exp - 1];
                            }
                        } else if rk > min_rk {
                            let mut p = k_exp - 1;
                            while p > 0 && rk > top_rk[p - 1] {
                                top_rk[p] = top_rk[p - 1];
                                top_raw[p] = top_raw[p - 1];
                                top_q[p] = top_q[p - 1];
                                top_r[p] = top_r[p - 1];
                                top_k[p] = top_k[p - 1];
                                p -= 1;
                            }
                            top_rk[p] = rk;
                            top_raw[p] = raw_v;
                            top_q[p] = q;
                            top_r[p] = r;
                            top_k[p] = k;
                            min_rk = top_rk[k_exp - 1];
                        }
                    }
                }

                for t in 0..t_len {
                    let k = top_k[t];
                    let r = top_r[t];
                    let q = top_q[t];
                    let mut n_rec9 = st.rec9;
                    let slot = k * 3 + (st.slot_cnt[k] as usize);
                    n_rec9[slot] = r;
                    let mut n_scnt = st.slot_cnt;
                    n_scnt[k] += 1;
                    let mut n_used = st.used_r;
                    n_used[st.len] = r as u16;
                    let mut n_rem = st.rem_mat;
                    let red = &chef_mat_red[k];
                    let ml = recipes.mat_len[r] as usize;
                    for j in 0..ml {
                        let mid = recipes.mat_ids[r][j] as usize;
                        let mq = if any_mat_red && red[mid] > 0 {
                            (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                        } else {
                            recipes.mat_qtys[r][j] as i32
                        };
                        n_rem[mid] -= mq * q;
                    }
                    next_vec.push(LagBeamState {
                        raw_score: st.raw_score + top_raw[t],
                        rank_score: st.rank_score + top_rk[t],
                        rec9: n_rec9,
                        slot_cnt: n_scnt,
                        used_r: n_used,
                        len: st.len + 1,
                        rem_mat: n_rem,
                    });
                }
            }

            if next_vec.is_empty() {
                break;
            }
            // Deduplicate identical (sorted-per-chef rec9) states at each depth
            if depth < 8 {
                next_vec.sort_unstable_by(|a, b| {
                    b.rank_score
                        .partial_cmp(&a.rank_score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| b.raw_score.cmp(&a.raw_score))
                });
                let mut kept: Vec<LagBeamState> = Vec::with_capacity(bw);
                let mut seen_keys: Vec<[u16; 9]> = Vec::with_capacity(bw);
                for st in next_vec {
                    if kept.len() >= bw {
                        break;
                    }
                    let mut key = st.used_r;
                    key[..st.len].sort_unstable();
                    if !seen_keys.contains(&key) {
                        seen_keys.push(key);
                        kept.push(st);
                    }
                }
                beam = kept;
            } else {
                next_vec.sort_unstable_by(|a, b| b.raw_score.cmp(&a.raw_score));
                let mut evaluated = 0usize;
                let mut seen_fin: Vec<[usize; 9]> = Vec::with_capacity(16);
                for st in next_vec {
                    if evaluated >= 12 {
                        break;
                    }
                    let mut canon = st.rec9;
                    for k in 0..3 {
                        canon[k * 3..k * 3 + 3].sort_unstable();
                    }
                    if seen_fin.contains(&canon) {
                        continue;
                    }
                    seen_fin.push(canon);
                    evaluated += 1;
                    let mut r9 = st.rec9;
                    let sc = eval_rec9_exact_p(&mut r9, 1500);
                    if sc > base_sc {
                        push_unique(&mut top_cands, r9, sc);
                    }
                }
                beam.clear();
            }
        }
    }

    top_cands.truncate(max_out);
    (top_cands, best_lambda)
}

/// Cap-Aware 280-Partition 9-Dish Reassignment Candidates (strictly additive mechanism from #17/+271k & #08/+7k!).
/// Unlike fixed-qty `best_assign_9_to_3_chefs` / `exact_280_partition`, this evaluates EVERY `(chef k, dish i)`
/// at chef `k`'s OWN effective portion cap (reflecting chef `k`'s 席丰陨 capacity, `self_max_limit`, and `self_mat_red`!)
/// under BOTH current `used_x` AND potential `max_x = disk_green_cnt + 1`, discovering moves that place
/// abundant-ingredient high-price dishes onto multi-green-slot 席丰陨 chefs (e.g. 小乔/绛/卫青)!
pub fn cap_aware_280_candidates(
    state: &SolverState,
    ch3: [&ChefData; 3],
    f_ses: &[SkillEffect; 3],
    d_res: &[Option<DiskResult>; 3],
    chef_cond_ids: &[i16; 3],
    ux: &[u8; 3],
    usuit: &[Option<u8>; 3],
    chef_mat_red: &[[i8; 47]; 3],
    any_mat_red: bool,
    rec9: &[usize; 9],
) -> Vec<[usize; 9]> {
    let recipes = &state.recipes;
    let r_cnt = recipes.r_count;
    let mats = &state.materials;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment && state.cond_k > 0;

    // Precompute post-disk SkillEffect & EffectiveChefTech for each chef k
    let mut post_ses = *f_ses;
    let mut post_eff_t = [
        EffectiveChefTech::from(ch3[0], &f_ses[0]),
        EffectiveChefTech::from(ch3[1], &f_ses[1]),
        EffectiveChefTech::from(ch3[2], &f_ses[2]),
    ];
    for k in 0..3 {
        if let Some(ref dr) = d_res[k] {
            post_ses[k] = apply_disk_tech_to_se(&f_ses[k], dr, &state.skill_ambers);
            post_eff_t[k] = dr.final_eff_tech;
        }
    }

    // Two cap modes:
    // Mode 0: current `ux[k]` (exact current 席丰陨 bonus)
    // Mode 1: potential `max_x[k] = disk_green_cnt[k] + 1` (discovers unlocking multi-席丰陨 on abundant dishes!)
    let mut cur_x_bon = [0i32; 3];
    let mut max_x_bon = [0i32; 3];
    if enable_disk {
        for k in 0..3 {
            let elv = ch3[k].disk_max_level
                + ch3[k].amber_level_bonus
                + if usuit[k] == Some(SUIT_ENHANCE) { 2 } else { 0 };
            cur_x_bon[k] = (ux[k] as i32) * (elv as i32);
            let mx = (ch3[k].disk_green_cnt as i32) + 1;
            max_x_bon[k] = mx * (elv as i32);
        }
    }

    let modes: &[[i32; 3]] = if enable_disk && max_x_bon != cur_x_bon {
        &[cur_x_bon, max_x_bon]
    } else {
        &[cur_x_bon]
    };

    let mut cur_canon = *rec9;
    for k in 0..3 {
        cur_canon[k * 3..k * 3 + 3].sort_unstable();
    }

    let mut out: Vec<[usize; 9]> = Vec::with_capacity(6);
    let mut seen: Vec<[usize; 9]> = Vec::with_capacity(8);
    seen.push(cur_canon);

    for &x_bon in modes {
        let mut s_mat = [[-1_000_000_000i64; 9]; 3];
        for k in 0..3 {
            let red = &chef_mat_red[k];
            let cid = chef_cond_ids[k];
            for i in 0..9 {
                let r = rec9[i];
                let ratio = quality_ratio_fast(&post_eff_t[k], recipes, r);
                if ratio == 0 {
                    continue;
                }
                let rar = recipes.rarity[r] as usize;
                let mut cap = recipes.base_cap[r] + x_bon[k] + post_ses[k].self_max_limit[rar] as i32;
                let ml = recipes.mat_len[r] as usize;
                for j in 0..ml {
                    let mid = recipes.mat_ids[r][j] as usize;
                    let mq = if any_mat_red && red[mid] > 0 {
                        (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                    } else {
                        recipes.mat_qtys[r][j] as i32
                    };
                    let av = mats[mid] / mq;
                    if av < cap {
                        cap = av;
                        if cap == 0 {
                            break;
                        }
                    }
                }
                if cap <= 0 {
                    continue;
                }
                let mut eb = 0.0f64;
                if let Some(ref dr) = d_res[k] {
                    eb += eval_disk_price_amber_pct(dr, recipes, &state.price_ambers, r);
                }
                if enable_cond && cid >= 0 {
                    eb += state.cond_bonus[(cid as usize) * r_cnt + r];
                }
                let sp = cal_price_base_mult_with_ratio_extra(
                    ch3[k], &post_ses[k], recipes, r, cap, ratio, eb,
                ).0;
                if sp > 0 {
                    s_mat[k][i] = (sp as i64) * (cap as i64);
                }
            }
        }

        // Scan all 280 * 6 = 1680 assignments and keep Top-3 distinct reassignments
        let mut top3: [(i64, usize, usize); 3] = [(0, 0, 0); 3];
        let mut t_len = 0usize;
        for p in 0..280 {
            let pt = &PARTITIONS_280[p];
            let p0 = pt[0] as usize; let p1 = pt[1] as usize; let p2 = pt[2] as usize;
            let p3 = pt[3] as usize; let p4 = pt[4] as usize; let p5 = pt[5] as usize;
            let p6 = pt[6] as usize; let p7 = pt[7] as usize; let p8 = pt[8] as usize;

            let g = [
                [
                    s_mat[0][p0] + s_mat[0][p1] + s_mat[0][p2],
                    s_mat[0][p3] + s_mat[0][p4] + s_mat[0][p5],
                    s_mat[0][p6] + s_mat[0][p7] + s_mat[0][p8],
                ],
                [
                    s_mat[1][p0] + s_mat[1][p1] + s_mat[1][p2],
                    s_mat[1][p3] + s_mat[1][p4] + s_mat[1][p5],
                    s_mat[1][p6] + s_mat[1][p7] + s_mat[1][p8],
                ],
                [
                    s_mat[2][p0] + s_mat[2][p1] + s_mat[2][p2],
                    s_mat[2][p3] + s_mat[2][p4] + s_mat[2][p5],
                    s_mat[2][p6] + s_mat[2][p7] + s_mat[2][p8],
                ],
            ];
            for pm in 0..6 {
                let perm = PERMS_6[pm];
                let s = g[0][perm[0]] + g[1][perm[1]] + g[2][perm[2]];
                if s <= 0 {
                    continue;
                }
                if t_len < 3 || s > top3[t_len - 1].0 {
                    let mut pos = if t_len < 3 { t_len += 1; t_len - 1 } else { 2 };
                    while pos > 0 && s > top3[pos - 1].0 {
                        top3[pos] = top3[pos - 1];
                        pos -= 1;
                    }
                    top3[pos] = (s, p, pm);
                }
            }
        }

        for ti in 0..t_len {
            let (_, p, pm) = top3[ti];
            let pt = &PARTITIONS_280[p];
            let perm = PERMS_6[pm];
            let mut new_r9 = [0usize; 9];
            for k in 0..3 {
                let b = perm[k] * 3;
                for j in 0..3 {
                    new_r9[k * 3 + j] = rec9[pt[b + j] as usize];
                }
            }
            let mut canon = new_r9;
            for k in 0..3 {
                canon[k * 3..k * 3 + 3].sort_unstable();
            }
            if !seen.contains(&canon) {
                seen.push(canon);
                out.push(new_r9);
            }
        }
    }

    out
}
