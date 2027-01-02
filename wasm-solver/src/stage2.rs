use crate::disk_cond::{
    optimize_disk_for_single_chef, solve_condiments_1_per_chef_exact, DiskResult, AMBER_ID_XIFENG,
    SUIT_ALL_SKILL, SUIT_ENHANCE, SUIT_RANK,
};
use crate::lagrangian::{
    cap_aware_280_candidates, max_price_over_qty, reopt_qty_under_final_prices,
    solve_lagrangian_beam_9,
};
use crate::price::{
    cal_full_proxy_single_price_fast, cal_full_proxy_with_ratio, cal_price_and_base_fast,
    fill_team_price_matrix, quality_ratio_fast, EffectiveChefTech,
};
use crate::qty_bb::{best_assign_9_to_3_chefs, fast_can_beat_target_ex, optimize_quantities};
use crate::types::{ChefData, RecipeSoA, SkillEffect, SolverState};

#[derive(Clone, Debug)]
pub struct FullTeamEval {
    pub grand_total: i32,
    pub score_after_disk: i32,
    pub score_after_equip: i32,
    pub condiment_gain: i32,
    pub team: [usize; 3],
    pub rec9: [usize; 9],
    pub qty9: [i32; 9],
    pub equip_ids: [i32; 3], // -1 = none
    pub disk_results: [Option<DiskResult>; 3],
    pub dish_pre_cond9: [i32; 9],
    pub chef_cond_ids: [i16; 3], // -1 = none
    pub cond_gains9: [i32; 9],
    pub used_x: [u8; 3],
    pub used_suit: [Option<u8>; 3],
}

#[derive(Copy, Clone)]
pub(crate) struct EquipPick {
    pub(crate) id: i32,
    pub(crate) copies: i16,
    pub(crate) score: i32,
    pub(crate) se: SkillEffect,
}

#[inline]
pub(crate) fn compute_rec9_skill_counts_and_same(
    recipes: &RecipeSoA,
    rec9: &[usize; 9],
) -> ([i32; 6], [i32; 3]) {
    let mut skill_cnt = [0i32; 6];
    let mut same_skill = [0i32; 3];
    for k in 0..3 {
        let mut common_mask = 0b111111u8;
        for j in 0..3 {
            let r = rec9[k * 3 + j];
            let sm = recipes.skill_mask[r];
            for a in 0..6 {
                if (sm & (1u8 << a)) != 0 {
                    skill_cnt[a] += 1;
                }
            }
            common_mask &= sm;
        }
        same_skill[k] = common_mask.count_ones() as i32;
    }
    (skill_cnt, same_skill)
}

#[inline]
pub(crate) fn count_ranks_from_tech(
    recipes: &RecipeSoA,
    eff_t: &EffectiveChefTech,
    recs3: &[usize; 3],
) -> [i32; 6] {
    let mut cnt = [0i32; 6];
    for &r in recs3 {
        let ratio = quality_ratio_fast(eff_t, recipes, r);
        for t in 1..=ratio {
            cnt[t] += 1;
        }
    }
    cnt
}

pub(crate) fn build_coupled_ses(
    state: &SolverState,
    team: [usize; 3],
    per_rank_stacks: [[i32; 6]; 3],
    same_skill_cnt: [i32; 3],
    skill_dish_cnt: [i32; 6],
) -> [SkillEffect; 3] {
    let mut out = [SkillEffect::zero(); 3];
    let ops = &state.aura_ops;
    let enable_equip = state.cfg.enable_equip;
    let enable_full_auras = state.cfg.enable_full_auras;

    for slot in 0..3 {
        let ci = team[slot];
        let base_chef = &state.chefs[ci];
        let mut se = if enable_equip {
            base_chef.naked_se
        } else {
            base_chef.base_se
        };

        // Self PerRank (respects op.cond_val rank threshold!)
        let pr_s = base_chef.self_per_rank_start as usize;
        let pr_e = pr_s + base_chef.self_per_rank_len as usize;
        if pr_s < pr_e {
            for op in &ops[pr_s..pr_e] {
                let tier = (op.cond_val as usize).clamp(1, 5);
                let stk = per_rank_stacks[slot][tier];
                if stk > 0 {
                    se.apply_op(op, base_chef.tag_mask, stk);
                }
            }
        }

        if enable_full_auras {
            for other in 0..3 {
                let oc = &state.chefs[team[other]];
                if other != slot {
                    // Static Partial
                    let s = oc.partial_start as usize;
                    let e = s + oc.partial_len as usize;
                    for op in &ops[s..e] {
                        se.apply_op(op, base_chef.tag_mask, 1);
                    }
                    // Next
                    if slot == other + 1 {
                        let ns = oc.next_start as usize;
                        let ne = ns + oc.next_len as usize;
                        for op in &ops[ns..ne] {
                            se.apply_op(op, base_chef.tag_mask, 1);
                        }
                    }
                }
                // Conditional Partial PerRank (applies to ALL 3 chefs, respects op.cond_val!)
                if oc.partial_per_rank_len > 0 {
                    let s = oc.partial_per_rank_start as usize;
                    let e = s + oc.partial_per_rank_len as usize;
                    for op in &ops[s..e] {
                        let tier = (op.cond_val as usize).clamp(1, 5);
                        let ostk = per_rank_stacks[other][tier];
                        if ostk > 0 {
                            se.apply_op(op, base_chef.tag_mask, ostk);
                        }
                    }
                }
                // Conditional Partial SameSkill (stacks per shared technique!)
                if same_skill_cnt[other] > 0 && oc.same_skill_len > 0 {
                    let s = oc.same_skill_start as usize;
                    let e = s + oc.same_skill_len as usize;
                    for op in &ops[s..e] {
                        se.apply_op(op, base_chef.tag_mask, same_skill_cnt[other]);
                    }
                }
                // Conditional Partial PerSkill (dynamic by op.cond_val axis across all 9 dishes!)
                if oc.per_skill_len > 0 {
                    let s = oc.per_skill_start as usize;
                    let e = s + oc.per_skill_len as usize;
                    for op in &ops[s..e] {
                        let axis = (op.cond_val as usize).min(5);
                        let cnt = skill_dish_cnt[axis];
                        if cnt > 0 {
                            se.apply_op(op, base_chef.tag_mask, cnt);
                        }
                    }
                }
            }
        }
        out[slot] = se;
    }
    out
}

#[inline(always)]
pub(crate) fn apply_equip_ops(state: &SolverState, base_se: &SkillEffect, chef: &ChefData, eq_idx: usize) -> SkillEffect {
    let mut se = *base_se;
    let eq = &state.equips[eq_idx];
    let s = eq.ops_start as usize;
    let e = s + eq.ops_len as usize;
    let ops = &state.equip_ops[s..e];
    let mult = chef.equip_mult;
    for op in ops {
        se.apply_op_f64(op, chef.tag_mask, mult);
    }
    se
}

pub(crate) fn pick_equips(
    state: &SolverState,
    chefs3: [&ChefData; 3],
    coupled_ses: &[SkillEffect; 3],
    disk_lvs: [i16; 3],
    cur_rec9: &[usize; 9],
    cur_qty9: &[i32; 9],
    exhaustive: bool,
    base_sc: i32,
) -> Option<([EquipPick; 3], i32)> {
    if !state.cfg.enable_equip {
        let picks = [
            EquipPick { id: -1, copies: 99, score: 0, se: coupled_ses[0] },
            EquipPick { id: -1, copies: 99, score: 0, se: coupled_ses[1] },
            EquipPick { id: -1, copies: 99, score: 0, se: coupled_ses[2] },
        ];
        return Some((picks, base_sc));
    }

    let recipes = &state.recipes;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment;
    let unique_equip = state.cfg.unique_equip;
    let best_cond = &state.best_cond_bonus;
    let use_compact_in_fast = state.cfg.deep_search_mode;

    let mut top3 = [[EquipPick { id: -1, copies: 99, score: -1, se: SkillEffect::zero() }; 3]; 3];
    let mut top_len = [0usize; 3];

    for k in 0..3 {
        let base_c = chefs3[k];
        let base_se = &coupled_ses[k];
        let d_lv = disk_lvs[k];
        let r0 = cur_rec9[k * 3];
        let r1 = cur_rec9[k * 3 + 1];
        let r2 = cur_rec9[k * 3 + 2];
        let q0 = cur_qty9[k * 3];
        let q1 = cur_qty9[k * 3 + 1];
        let q2 = cur_qty9[k * 3 + 2];

        let base_tech = EffectiveChefTech::from(base_c, base_se);
        let base_ratio0 = quality_ratio_fast(&base_tech, recipes, r0);
        let base_ratio1 = quality_ratio_fast(&base_tech, recipes, r1);
        let base_ratio2 = quality_ratio_fast(&base_tech, recipes, r2);
        let bp0 = cal_full_proxy_with_ratio(
            base_c, base_se, recipes, r0, q0, base_ratio0, enable_disk, enable_cond, best_cond, d_lv,
        );
        let bp1 = cal_full_proxy_with_ratio(
            base_c, base_se, recipes, r1, q1, base_ratio1, enable_disk, enable_cond, best_cond, d_lv,
        );
        let bp2 = cal_full_proxy_with_ratio(
            base_c, base_se, recipes, r2, q2, base_ratio2, enable_disk, enable_cond, best_cond, d_lv,
        );
        let base_s = bp0 * q0 + bp1 * q1 + bp2 * q2;

        top3[k][0] = EquipPick { id: -1, copies: 99, score: base_s, se: *base_se };
        top_len[k] = 1;

        let mut try_eq = |eq_idx: usize| {
            let eq = &state.equips[eq_idx];
            if !eq.modifies_tech && (base_ratio0 == 0 || base_ratio1 == 0 || base_ratio2 == 0) {
                return;
            }
            let se = apply_equip_ops(state, base_se, base_c, eq_idx);
            let (p0, p1, p2) = if !eq.modifies_tech {
                let p0 = cal_full_proxy_with_ratio(
                    base_c, &se, recipes, r0, q0, base_ratio0, enable_disk, enable_cond, best_cond, d_lv,
                );
                if p0 <= 0 { return; }
                let p1 = cal_full_proxy_with_ratio(
                    base_c, &se, recipes, r1, q1, base_ratio1, enable_disk, enable_cond, best_cond, d_lv,
                );
                if p1 <= 0 { return; }
                let p2 = cal_full_proxy_with_ratio(
                    base_c, &se, recipes, r2, q2, base_ratio2, enable_disk, enable_cond, best_cond, d_lv,
                );
                if p2 <= 0 { return; }
                (p0, p1, p2)
            } else {
                let eff_tech = EffectiveChefTech::from(base_c, &se);
                let p0 = cal_full_proxy_single_price_fast(
                    base_c, &se, &eff_tech, recipes, r0, q0, enable_disk, enable_cond, best_cond, d_lv,
                );
                if p0 <= 0 { return; }
                let p1 = cal_full_proxy_single_price_fast(
                    base_c, &se, &eff_tech, recipes, r1, q1, enable_disk, enable_cond, best_cond, d_lv,
                );
                if p1 <= 0 { return; }
                let p2 = cal_full_proxy_single_price_fast(
                    base_c, &se, &eff_tech, recipes, r2, q2, enable_disk, enable_cond, best_cond, d_lv,
                );
                if p2 <= 0 { return; }
                (p0, p1, p2)
            };
            let s = p0 * q0 + p1 * q1 + p2 * q2;
            let len = top_len[k];
            if len < 3 || s > top3[k][len - 1].score {
                let copies = if unique_equip { eq.copies } else { 99 };
                let mut pos = if len < 3 {
                    top_len[k] = len + 1;
                    len
                } else {
                    2
                };
                while pos > 0 && s > top3[k][pos - 1].score {
                    top3[k][pos] = top3[k][pos - 1];
                    pos -= 1;
                }
                top3[k][pos] = EquipPick { id: eq.id, copies, score: s, se };
            }
        };

        if exhaustive {
            for eq_idx in 0..state.equips.len() {
                try_eq(eq_idx);
            }
        } else if use_compact_in_fast {
            for &eq_idx in &state.compact_equip_indices {
                try_eq(eq_idx);
            }
        } else {
            for &eq_idx in &state.fast_equip_indices {
                try_eq(eq_idx);
            }
        }
    }

    let mut best_tot = -1i32;
    let mut best_ch: Option<[EquipPick; 3]> = None;

    for ia in 0..top_len[0] {
        let a = top3[0][ia];
        for ib in 0..top_len[1] {
            let b = top3[1][ib];
            if unique_equip && a.id >= 0 && b.id == a.id && a.copies < 2 {
                continue;
            }
            for ic in 0..top_len[2] {
                let c = top3[2][ic];
                if unique_equip && c.id >= 0 {
                    let used = (if c.id == a.id { 1 } else { 0 }) + (if c.id == b.id { 1 } else { 0 }) + 1;
                    if used > c.copies {
                        continue;
                    }
                }
                let tot = a.score + b.score + c.score;
                if tot > best_tot {
                    best_tot = tot;
                    best_ch = Some([a, b, c]);
                }
            }
        }
    }

    best_ch.map(|ch| (ch, best_tot))
}

#[inline(always)]
pub(crate) fn fill_self_lim(
    recipes: &RecipeSoA,
    coupled_ses: &[SkillEffect; 3],
    rec9: &[usize; 9],
    extra_per_chef: Option<[i32; 3]>,
    out_lim: &mut [i32; 9],
) {
    for i in 0..9 {
        let k = i / 3;
        let rar = recipes.rarity[rec9[i]] as usize;
        let base_b = coupled_ses[k].self_max_limit[rar] as i32;
        let ext = match extra_per_chef {
            Some(ep) => ep[k],
            None => 0,
        };
        out_lim[i] = base_b + ext;
    }
}

pub fn evaluate_full_team(
    state: &mut SolverState,
    c0: usize,
    c1: usize,
    c2: usize,
    init_rec9: [usize; 9],
    fast_mode: bool,
) -> Option<FullTeamEval> {
    evaluate_full_team_ex(state, c0, c1, c2, init_rec9, fast_mode, false)
}

pub fn evaluate_full_team_ex(
    state: &mut SolverState,
    c0: usize,
    c1: usize,
    c2: usize,
    init_rec9: [usize; 9],
    fast_mode: bool,
    run_exact_polish: bool,
) -> Option<FullTeamEval> {
    evaluate_full_team_impl(state, c0, c1, c2, init_rec9, fast_mode, run_exact_polish, true, None).1
}

/// Exact-polish pass with optional GPU-screened equip whitelist per chef (100% zero-loss when force-keep included!).
pub fn evaluate_full_team_polish_wl(
    state: &mut SolverState,
    c0: usize,
    c1: usize,
    c2: usize,
    init_rec9: [usize; 9],
    run_additive_upgrades: bool,
    whitelist: Option<&[Vec<i32>; 3]>,
) -> Option<FullTeamEval> {
    let (h, u) = evaluate_full_team_impl(state, c0, c1, c2, init_rec9, false, true, run_additive_upgrades, whitelist);
    if run_additive_upgrades { u } else { h }
}

/// Returns `(head_ev, upgraded_ev)` from a single run so `eval_team_deep` can apply post-polish
/// (`optimize_equips_exact_joint` / `run_exact_polish`) to BOTH the exact HEAD winner and the
/// additive upgraded winner, guaranteeing `eval_team_deep >= HEAD` mathematically!
pub(crate) fn evaluate_full_team_pair(
    state: &mut SolverState,
    c0: usize,
    c1: usize,
    c2: usize,
    init_rec9: [usize; 9],
    fast_mode: bool,
    run_exact_polish: bool,
) -> (Option<FullTeamEval>, Option<FullTeamEval>) {
    evaluate_full_team_impl(state, c0, c1, c2, init_rec9, fast_mode, run_exact_polish, true, None)
}

/// Exact HEAD-identical baseline evaluation (no additive post-branches) for Ultra Phase A monotonicity!
pub(crate) fn evaluate_full_team_base(
    state: &mut SolverState,
    c0: usize,
    c1: usize,
    c2: usize,
    init_rec9: [usize; 9],
    fast_mode: bool,
    run_exact_polish: bool,
) -> Option<FullTeamEval> {
    evaluate_full_team_impl(state, c0, c1, c2, init_rec9, fast_mode, run_exact_polish, false, None).0
}

fn evaluate_full_team_impl(
    state: &mut SolverState,
    c0: usize,
    c1: usize,
    c2: usize,
    init_rec9: [usize; 9],
    fast_mode: bool,
    run_exact_polish: bool,
    run_additive_upgrades: bool,
    equip_whitelist: Option<&[Vec<i32>; 3]>,
) -> (Option<FullTeamEval>, Option<FullTeamEval>) {
    let team = [c0, c1, c2];
    let r_cnt = state.recipes.r_count;
    let enable_full_auras = state.cfg.enable_full_auras;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment;
    let allow_partial = state.cfg.allow_partial_qty;
    let deep_search = state.cfg.deep_search_mode;
    let max_search = state.cfg.max_search_mode;

    let has_any_cond_aura =
        state.chefs[c0].has_cond_aura || state.chefs[c1].has_cond_aura || state.chefs[c2].has_cond_aura;
    let has_any_per_rank =
        state.chefs[c0].has_per_rank || state.chefs[c1].has_per_rank || state.chefs[c2].has_per_rank;

    let mut coupled_ses = build_coupled_ses(state, team, [[3; 6]; 3], [1, 1, 1], [4; 6]);

    // MaterialReduce per chef
    let mut team_mat_red = [0i8; 47];
    let mut any_mat_red = false;
    if enable_full_auras {
        for &ci in &team {
            let pmr = &state.chefs[ci].partial_mat_red;
            for m in 1..47 {
                if pmr[m] > 0 {
                    team_mat_red[m] += pmr[m];
                    any_mat_red = true;
                }
            }
        }
    }
    let mut chef_mat_red = [team_mat_red; 3];
    for k in 0..3 {
        let smr = &state.chefs[team[k]].self_mat_red;
        for m in 1..47 {
            if smr[m] > 0 {
                chef_mat_red[k][m] += smr[m];
                any_mat_red = true;
            }
        }
    }
    let mat_red_opt = if any_mat_red { Some(&chef_mat_red) } else { None };

    // Disk metadata
    let disk_max_lv = [
        state.chefs[c0].disk_max_level,
        state.chefs[c1].disk_max_level,
        state.chefs[c2].disk_max_level,
    ];
    let disk_extra_lv = [
        state.chefs[c0].amber_level_bonus,
        state.chefs[c1].amber_level_bonus,
        state.chefs[c2].amber_level_bonus,
    ];
    let disk_green_cnt = [
        state.chefs[c0].disk_green_cnt,
        state.chefs[c1].disk_green_cnt,
        state.chefs[c2].disk_green_cnt,
    ];
    let disk_slots3 = [
        state.chefs[c0].disk_slots,
        state.chefs[c1].disk_slots,
        state.chefs[c2].disk_slots,
    ];
    let disk_lvs = [
        disk_max_lv[0] + disk_extra_lv[0],
        disk_max_lv[1] + disk_extra_lv[1],
        disk_max_lv[2] + disk_extra_lv[2],
    ];
    let count_dep3 = [
        state.chefs[c0].count_dep || coupled_ses[0].has_count_dep(),
        state.chefs[c1].count_dep || coupled_ses[1].has_count_dep(),
        state.chefs[c2].count_dep || coupled_ses[2].has_count_dep(),
    ];

    // 2. Build 3xR price matrix under team auras into reusable scratch buffer
    {
        let chefs3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let ses3 = [&coupled_ses[0], &coupled_ses[1], &coupled_ses[2]];
        fill_team_price_matrix(
            chefs3,
            ses3,
            &state.recipes,
            false,
            false,
            false,
            &state.best_cond_bonus,
            disk_lvs,
            &mut state.scratch_team_p,
        );
    }

    let chefs9 = [0usize, 0, 0, 1, 1, 1, 2, 2, 2];
    let mut rec9 = init_rec9;
    let mut qty9 = [0i32; 9];
    let mut self_lim_bonus9 = [0i32; 9];

    // Helper: construct fresh 9 recipes tailored to teamP (optionally scarcity-weighted!)
    let construct_9 = |p_mat: &[i32],
                       ses: &[SkillEffect; 3],
                       x_bon: Option<[i32; 3]>,
                       scarce_w: f64,
                       used_r: &mut [u8]|
     -> Option<[usize; 9]> {
        let recipes = &state.recipes;
        let mut rem_mat = state.materials;
        used_r.fill(0);
        let mut slot_cnt = [0usize; 3];
        let mut out = [0usize; 9];

        let top_cap = if max_search { 90usize } else { 70usize };
        let mut top_lists: [Vec<(usize, i32)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for k in 0..3 {
            let xb = x_bon.map_or(0, |x| x[k]);
            let mut arr: Vec<(usize, i32)> = Vec::with_capacity(128);
            let row_off = k * r_cnt;
            for r in 0..r_cnt {
                let sp = p_mat[row_off + r];
                if sp <= 0 { continue; }
                let rar = recipes.rarity[r] as usize;
                let est_lim = (recipes.base_cap[r] + xb + ses[k].self_max_limit[rar] as i32).min(60);
                arr.push((r, sp * est_lim));
            }
            if arr.len() > top_cap {
                arr.select_nth_unstable_by(top_cap, |a, b| b.1.cmp(&a.1));
                arr.truncate(top_cap);
            }
            arr.sort_unstable_by(|a, b| b.1.cmp(&a.1));
            top_lists[k] = arr;
        }

        for _step in 0..9 {
            let mut best_rank = -1.0f64;
            let mut b_k = 0usize;
            let mut b_r: Option<usize> = None;
            let mut b_q = 0i32;

            for k in 0..3 {
                if slot_cnt[k] >= 3 { continue; }
                let red = &chef_mat_red[k];
                let xb = x_bon.map_or(0, |x| x[k]);
                let row_off = k * r_cnt;
                for &(r, _) in &top_lists[k] {
                    if used_r[r] != 0 { continue; }
                    let rar = recipes.rarity[r] as usize;
                    let mut q = recipes.base_cap[r] + xb + ses[k].self_max_limit[rar] as i32;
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
                        let av = rem_mat[mid] / mq;
                        if av < q {
                            q = av;
                            if q == 0 { break; }
                        }
                    }
                    if q <= 0 { continue; }
                    let v = (p_mat[row_off + r] * q) as f64;
                    let rk = if scarce_w > 0.0 {
                        let mut dyn_cost = 0.0f64;
                        for j in 0..ml {
                            let mid = mids[j] as usize;
                            let mq = if any_mat_red && red[mid] > 0 {
                                (mqs[j] as i32 - red[mid] as i32).max(1)
                            } else {
                                mqs[j] as i32
                            };
                            dyn_cost += ((mq * q) as f64) / (rem_mat[mid].max(1) as f64);
                        }
                        v / (1.0 + scarce_w * dyn_cost)
                    } else {
                        v
                    };
                    if rk > best_rank {
                        best_rank = rk;
                        b_k = k;
                        b_r = Some(r);
                        b_q = q;
                    }
                }
            }

            let br = b_r?;
            used_r[br] = 1;
            out[b_k * 3 + slot_cnt[b_k]] = br;
            slot_cnt[b_k] += 1;
            let red = &chef_mat_red[b_k];
            let ml = recipes.mat_len[br] as usize;
            for j in 0..ml {
                let mid = recipes.mat_ids[br][j] as usize;
                let mq = if any_mat_red && red[mid] > 0 {
                    (recipes.mat_qtys[br][j] as i32 - red[mid] as i32).max(1)
                } else {
                    recipes.mat_qtys[br][j] as i32
                };
                rem_mat[mid] -= mq * b_q;
            }
        }
        Some(out)
    };

    let q_nodes = if fast_mode {
        if max_search { 750 } else { 450 }
    } else if max_search {
        3500
    } else {
        2000
    };
    let eff_tech_coupled = [
        EffectiveChefTech::from(&state.chefs[c0], &coupled_ses[0]),
        EffectiveChefTech::from(&state.chefs[c1], &coupled_ses[1]),
        EffectiveChefTech::from(&state.chefs[c2], &coupled_ses[2]),
    ];
    let eval_team_p = |k: usize, r: usize, q: i32, p_buf: &[i32]| -> i32 {
        if !count_dep3[k] {
            unsafe { *p_buf.get_unchecked(k * r_cnt + r) }
        } else {
            cal_price_and_base_fast(
                &state.chefs[team[k]],
                &coupled_ses[k],
                &eff_tech_coupled[k],
                &state.recipes,
                r,
                q,
            )
            .0
        }
    };

    fill_self_lim(&state.recipes, &coupled_ses, &rec9, None, &mut self_lim_bonus9);
    let mut sc = optimize_quantities(
        &state.recipes,
        &state.materials,
        &state.scratch_team_p,
        &count_dep3,
        &chefs9,
        &rec9,
        &mut qty9,
        q_nodes,
        allow_partial,
        mat_red_opt,
        Some(&self_lim_bonus9),
        |k, r, q| eval_team_p(k, r, q, &state.scratch_team_p),
    );
    if sc > 0 {
        if let Some((re_sc, re_rec, _)) = best_assign_9_to_3_chefs(0, 1, 2, &rec9, &qty9, |k, r, q| {
            eval_team_p(k, r, q, &state.scratch_team_p)
        }) {
            if re_sc > sc {
                rec9 = re_rec;
                fill_self_lim(&state.recipes, &coupled_ses, &rec9, None, &mut self_lim_bonus9);
                sc = optimize_quantities(
                    &state.recipes,
                    &state.materials,
                    &state.scratch_team_p,
                    &count_dep3,
                    &chefs9,
                    &rec9,
                    &mut qty9,
                    q_nodes,
                    allow_partial,
                    mat_red_opt,
                    Some(&self_lim_bonus9),
                    |k, r, q| eval_team_p(k, r, q, &state.scratch_team_p),
                );
            }
        }
    }

    // Borrow split: use a temporary used_r
    let mut used_r_tmp = vec![0u8; r_cnt];
    let mut alt_scarce_start: Option<([usize; 9], [i32; 9])> = None;
    if !run_exact_polish {
        if let Some(fresh_rec) = construct_9(&state.scratch_team_p, &coupled_ses, None, 0.0, &mut used_r_tmp) {
            let mut q_fresh = [0i32; 9];
            fill_self_lim(&state.recipes, &coupled_ses, &fresh_rec, None, &mut self_lim_bonus9);
            let sc_fresh = optimize_quantities(
                &state.recipes,
                &state.materials,
                &state.scratch_team_p,
                &count_dep3,
                &chefs9,
                &fresh_rec,
                &mut q_fresh,
                q_nodes,
                allow_partial,
                mat_red_opt,
                Some(&self_lim_bonus9),
                |k, r, q| eval_team_p(k, r, q, &state.scratch_team_p),
            );
            if sc_fresh > sc {
                sc = sc_fresh;
                rec9 = fresh_rec;
                qty9 = q_fresh;
            }
        }

        // In max mode, also construct scarcity-aware initial 9-dish portfolios!
        if max_search {
            let sw_list: &[f64] = if fast_mode { &[0.55] } else { &[0.45, 1.0] };
            let mut best_sw_sc = 0i32;
            for &sw in sw_list {
                if let Some(sw_rec) = construct_9(&state.scratch_team_p, &coupled_ses, None, sw, &mut used_r_tmp) {
                    let mut q_sw = [0i32; 9];
                    fill_self_lim(&state.recipes, &coupled_ses, &sw_rec, None, &mut self_lim_bonus9);
                    let sc_sw = optimize_quantities(
                        &state.recipes,
                        &state.materials,
                        &state.scratch_team_p,
                        &count_dep3,
                        &chefs9,
                        &sw_rec,
                        &mut q_sw,
                        q_nodes,
                        allow_partial,
                        mat_red_opt,
                        Some(&self_lim_bonus9),
                        |k, r, q| eval_team_p(k, r, q, &state.scratch_team_p),
                    );
                    if sc_sw > sc {
                        if !fast_mode && sc > 0 && rec9 != sw_rec {
                            alt_scarce_start = Some((rec9, qty9));
                            best_sw_sc = sc;
                        }
                        sc = sc_sw;
                        rec9 = sw_rec;
                        qty9 = q_sw;
                    } else if !fast_mode && sc_sw > best_sw_sc && sw_rec != rec9 && (sc_sw as f64) >= (sc as f64) * 0.94 {
                        best_sw_sc = sc_sw;
                        alt_scarce_start = Some((sw_rec, q_sw));
                    }
                }
            }
        }

        if enable_disk && (!fast_mode || max_search) {
            let x_hint = [
                if disk_green_cnt[0] > 0 { disk_green_cnt[0] as i32 * disk_max_lv[0] as i32 } else { 0 },
                if disk_green_cnt[1] > 0 { disk_green_cnt[1] as i32 * disk_max_lv[1] as i32 } else { 0 },
                if disk_green_cnt[2] > 0 { disk_green_cnt[2] as i32 * disk_max_lv[2] as i32 } else { 0 },
            ];
            if x_hint[0] + x_hint[1] + x_hint[2] > 0 {
                if let Some(fresh_x) = construct_9(&state.scratch_team_p, &coupled_ses, Some(x_hint), 0.0, &mut used_r_tmp) {
                    let mut q_fx = [0i32; 9];
                    fill_self_lim(&state.recipes, &coupled_ses, &fresh_x, Some(x_hint), &mut self_lim_bonus9);
                    let sc_fx = optimize_quantities(
                        &state.recipes,
                        &state.materials,
                        &state.scratch_team_p,
                        &count_dep3,
                        &chefs9,
                        &fresh_x,
                        &mut q_fx,
                        if fast_mode { 650 } else { 1800 },
                        allow_partial,
                        mat_red_opt,
                        Some(&self_lim_bonus9),
                        |k, r, q| eval_team_p(k, r, q, &state.scratch_team_p),
                    );
                    if (sc_fx as f64) > (sc as f64) * 1.03 {
                        sc = sc_fx;
                        rec9 = fresh_x;
                        qty9 = q_fx;
                    }
                }
            }
        }
    }
    if sc <= 0 {
        return (None, None);
    }

    // 3. Optimize 3-Star Equips
    let chefs3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
    let (mut eq_picks, _) = match pick_equips(state, chefs3, &coupled_ses, disk_lvs, &rec9, &qty9, !fast_mode, sc) {
        Some(v) => v,
        None => return (None, None),
    };

    // Helper: Full-system-aware 1-recipe swap + 9-dish re-assignment + Enhanced Bottleneck / All-Pair 2-Opt!
    let run_full_recipe_swap = |cur_ses: &[SkillEffect; 3],
                                cur_rec9: &mut [usize; 9],
                                cur_qty9: &mut [i32; 9],
                                extra_lim: Option<[i32; 3]>,
                                max_passes: usize,
                                override_cand_lim: Option<usize>,
                                enable_two_opt: bool,
                                use_cond_guidance: bool,
                                eq_p_buf: &mut [i32],
                                in_set_buf: &mut [u8]|
     -> i32 {
        let recipes = &state.recipes;
        let mats = &state.materials;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let ses_ref = [&cur_ses[0], &cur_ses[1], &cur_ses[2]];
        let eff_t3 = [
            EffectiveChefTech::from(ch3[0], &cur_ses[0]),
            EffectiveChefTech::from(ch3[1], &cur_ses[1]),
            EffectiveChefTech::from(ch3[2], &cur_ses[2]),
        ];
        fill_team_price_matrix(
            ch3,
            ses_ref,
            recipes,
            true,
            enable_disk,
            enable_cond,
            &state.best_cond_bonus,
            disk_lvs,
            eq_p_buf,
        );
        // Conditional Aura Marginal Guidance (PerSkill Steam stacking + PerRank 神/传 stacking)
        if use_cond_guidance && enable_full_auras && has_any_cond_aura {
            let mut steam_marginal_pct = 0.0f64;
            for &ci in &team {
                let oc = &state.chefs[ci];
                if oc.per_skill_len > 0 {
                    let s = oc.per_skill_start as usize;
                    let e = s + oc.per_skill_len as usize;
                    for op in &state.aura_ops[s..e] {
                        let w = if op.is_pct != 0 { op.raw_val / 100.0 } else { op.raw_val / 500.0 };
                        steam_marginal_pct += w.abs();
                    }
                }
            }
            // Also check PerRank aura strength per chef (big net win for 寻岚/黑小虎/黛马 teams across balanced & max!)
            let mut per_rank_w = [0.0f64; 3];
            for k in 0..3 {
                let oc = &state.chefs[team[k]];
                if oc.partial_per_rank_len > 0 {
                    let s = oc.partial_per_rank_start as usize;
                    let e = s + oc.partial_per_rank_len as usize;
                    for op in &state.aura_ops[s..e] {
                        per_rank_w[k] += (op.raw_val / 100.0).abs() * 2.5;
                    }
                }
                if oc.self_per_rank_len > 0 {
                    let s = oc.self_per_rank_start as usize;
                    let e = s + oc.self_per_rank_len as usize;
                    for op in &state.aura_ops[s..e] {
                        per_rank_w[k] += (op.raw_val / 100.0).abs() * 1.2;
                    }
                }
            }
            if steam_marginal_pct > 0.0 || per_rank_w[0] > 0.0 || per_rank_w[1] > 0.0 || per_rank_w[2] > 0.0 {
                // Estimate typical single-dish total to convert team-wide % gain into per-portion bonus
                let mut ref_total = 0i32;
                for i in 0..9 {
                    let kk = i / 3;
                    let rr = cur_rec9[i];
                    ref_total += eq_p_buf[kk * r_cnt + rr] * cur_qty9[i].max(1);
                }
                let steam_team_bonus = (ref_total as f64) * (steam_marginal_pct * 0.35).min(0.18);
                for k in 0..3 {
                    let row_off = k * r_cnt;
                    let pr_bonus_tot = (ref_total as f64) * (per_rank_w[k] * 0.25).min(0.20);
                    for r in 0..r_cnt {
                        let sp = eq_p_buf[row_off + r];
                        if sp <= 0 { continue; }
                        let mut add_sp = 0i32;
                        let cap_est = recipes.max_limit[r].max(1);
                        if steam_team_bonus > 0.0 && (recipes.skill_mask[r] & 32) != 0 {
                            add_sp += (steam_team_bonus / (cap_est as f64)) as i32;
                        }
                        if pr_bonus_tot > 0.0 && quality_ratio_fast(&eff_t3[k], recipes, r) >= 4 {
                            add_sp += (pr_bonus_tot / (cap_est as f64)) as i32;
                        }
                        if add_sp > 0 {
                            eq_p_buf[row_off + r] = sp + add_sp;
                        }
                    }
                }
            }
        }
        let cd3 = [
            ch3[0].count_dep || cur_ses[0].has_count_dep(),
            ch3[1].count_dep || cur_ses[1].has_count_dep(),
            ch3[2].count_dep || cur_ses[2].has_count_dep(),
        ];
        let eval_eq = |k: usize, r: usize, q: i32| -> i32 {
            if !cd3[k] {
                unsafe { *eq_p_buf.get_unchecked(k * r_cnt + r) }
            } else {
                cal_full_proxy_single_price_fast(
                    ch3[k],
                    &cur_ses[k],
                    &eff_t3[k],
                    recipes,
                    r,
                    q,
                    enable_disk,
                    enable_cond,
                    &state.best_cond_bonus,
                    disk_lvs[k],
                )
            }
        };

        let probe_nodes = if override_cand_lim.is_some() {
            550
        } else if max_search {
            2000
        } else {
            1500
        };
        let accept_nodes = if override_cand_lim.is_some() {
            900
        } else if max_search {
            3500
        } else {
            2500
        };

        let mut sl_bon = [0i32; 9];
        fill_self_lim(recipes, cur_ses, cur_rec9, extra_lim, &mut sl_bon);
        let mut eq_score = optimize_quantities(
            recipes,
            mats,
            eq_p_buf,
            &cd3,
            &chefs9,
            cur_rec9,
            cur_qty9,
            accept_nodes,
            allow_partial,
            mat_red_opt,
            Some(&sl_bon),
            eval_eq,
        );
        if eq_score <= 0 {
            return eq_score;
        }

        in_set_buf.fill(0);
        for &r in cur_rec9.iter() {
            in_set_buf[r] = 1;
        }

        // Precompute exact per-(chef, recipe) effective max cap (including MaterialReduce + 席丰陨 + selfMaxLimit!)
        // so both 1-opt and 2-opt have exact O(1) admissible upper-bound pruning even for 冬花/席丰陨!
        let swap_cand_lim = override_cand_lim.unwrap_or(if max_search {
            120usize
        } else if deep_search {
            90usize
        } else {
            75usize
        });
        let mut eff_cap_mat = vec![0i32; 3 * r_cnt];
        let mut eq_ranked: [Vec<(usize, i32)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for k in 0..3 {
            let xb = extra_lim.map_or(0, |x| x[k]);
            let red = &chef_mat_red[k];
            let mut list: Vec<(usize, i32)> = Vec::with_capacity(256);
            let row_off = k * r_cnt;
            for r in 0..r_cnt {
                let sp = eq_p_buf[row_off + r];
                if sp <= 0 { continue; }
                let rar = recipes.rarity[r] as usize;
                let mut cap = recipes.base_cap[r] + xb + cur_ses[k].self_max_limit[rar] as i32;
                let ml = recipes.mat_len[r] as usize;
                for j in 0..ml {
                    let mid = recipes.mat_ids[r][j] as usize;
                    let mq = if any_mat_red && red[mid] > 0 {
                        (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                    } else {
                        recipes.mat_qtys[r][j] as i32
                    };
                    let av = mats[mid] / mq;
                    if av < cap { cap = av; }
                }
                if cap <= 0 { continue; }
                eff_cap_mat[row_off + r] = cap;
                list.push((r, sp * cap));
            }
            if list.len() > swap_cand_lim {
                list.select_nth_unstable_by(swap_cand_lim, |a, b| b.1.cmp(&a.1));
                list.truncate(swap_cand_lim);
            }
            list.sort_unstable_by(|a, b| b.1.cmp(&a.1));
            eq_ranked[k] = list;
        }

        let mut q_tmp = [0i32; 9];
        let outer_cycles = if max_search && enable_two_opt { 2usize } else { 1usize };

        for _cycle in 0..outer_cycles {
            for _pass in 0..max_passes {
                let mut imp = false;
                for slot in 0..9 {
                    let k = slot / 3;
                    let list = &eq_ranked[k];
                    let old_r = cur_rec9[slot];
                    let lim = list.len().min(swap_cand_lim);
                    let mut best_r: Option<usize> = None;
                    let mut best_sc = eq_score;
                    let mut other8_max = 0i32;
                    for s in 0..9 {
                        if s == slot { continue; }
                        let sk = s / 3;
                        let sr = cur_rec9[s];
                        other8_max += eq_p_buf[sk * r_cnt + sr] * eff_cap_mat[sk * r_cnt + sr];
                    }
                    in_set_buf[old_r] = 0;

                    for &(cr, cg) in &list[..lim] {
                        if in_set_buf[cr] != 0 { continue; }
                        if !cd3[k] && other8_max + cg <= best_sc {
                            break; // list is sorted descending by true upper bound cg!
                        }
                        cur_rec9[slot] = cr;
                        fill_self_lim(recipes, cur_ses, cur_rec9, extra_lim, &mut sl_bon);
                        if !cd3[0] && !cd3[1] && !cd3[2]
                            && !fast_can_beat_target_ex(
                                recipes,
                                mats,
                                eq_p_buf,
                                &chefs9,
                                cur_rec9,
                                best_sc,
                                mat_red_opt,
                                Some(&sl_bon),
                            )
                        {
                            continue;
                        }
                        let s = optimize_quantities(
                            recipes,
                            mats,
                            eq_p_buf,
                            &cd3,
                            &chefs9,
                            cur_rec9,
                            &mut q_tmp,
                            probe_nodes,
                            allow_partial,
                            mat_red_opt,
                            Some(&sl_bon),
                            eval_eq,
                        );
                        if s > best_sc {
                            best_sc = s;
                            best_r = Some(cr);
                        }
                    }
                    if let Some(br) = best_r {
                        cur_rec9[slot] = br;
                        in_set_buf[br] = 1;
                        fill_self_lim(recipes, cur_ses, cur_rec9, extra_lim, &mut sl_bon);
                        eq_score = optimize_quantities(
                            recipes,
                            mats,
                            eq_p_buf,
                            &cd3,
                            &chefs9,
                            cur_rec9,
                            cur_qty9,
                            accept_nodes,
                            allow_partial,
                            mat_red_opt,
                            Some(&sl_bon),
                            eval_eq,
                        );
                        imp = true;
                    } else {
                        cur_rec9[slot] = old_r;
                        in_set_buf[old_r] = 1;
                    }
                }

                if let Some((re_sc, re_rec, _)) = best_assign_9_to_3_chefs(0, 1, 2, cur_rec9, cur_qty9, eval_eq) {
                    if re_sc > eq_score {
                        *cur_rec9 = re_rec;
                        fill_self_lim(recipes, cur_ses, cur_rec9, extra_lim, &mut sl_bon);
                        let s2 = optimize_quantities(
                            recipes,
                            mats,
                            eq_p_buf,
                            &cd3,
                            &chefs9,
                            cur_rec9,
                            cur_qty9,
                            accept_nodes,
                            allow_partial,
                            mat_red_opt,
                            Some(&sl_bon),
                            eval_eq,
                        );
                        if s2 > eq_score {
                            eq_score = s2;
                            imp = true;
                        }
                    }
                }
                if !imp {
                    break;
                }
            }

            if !enable_two_opt {
                break;
            }

            // Enhanced Bottleneck (or All-36-Pair in max mode) 2-Opt Swap!
            let mut used_mat = [0i32; 47];
            for i in 0..9 {
                let r = cur_rec9[i];
                let ml = recipes.mat_len[r] as usize;
                let red = &chef_mat_red[i / 3];
                for j in 0..ml {
                    let mid = recipes.mat_ids[r][j] as usize;
                    let mq = if any_mat_red && red[mid] > 0 {
                        (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                    } else {
                        recipes.mat_qtys[r][j] as i32
                    };
                    used_mat[mid] += mq * cur_qty9[i];
                }
            }
            let mut scarce_mat = [false; 47];
            let scarce_thresh = if max_search { 0.55 } else if deep_search { 0.65 } else { 0.72 };
            for m in 1..47 {
                if mats[m] > 0 && (used_mat[m] as f64) >= (mats[m] as f64) * scarce_thresh {
                    scarce_mat[m] = true;
                }
            }
            let mut slot_scarce_mask = [0u64; 9];
            let mut slot_all_mask = [0u64; 9];
            let mut bottleneck_slots = [0usize; 9];
            let mut b_len = 0usize;
            for i in 0..9 {
                let r = cur_rec9[i];
                let ml = recipes.mat_len[r] as usize;
                let mut mask = 0u64;
                let mut amask = 0u64;
                for j in 0..ml {
                    let mid = recipes.mat_ids[r][j] as usize;
                    amask |= 1u64 << mid;
                    if scarce_mat[mid] {
                        mask |= 1u64 << mid;
                    }
                }
                slot_scarce_mask[i] = mask;
                slot_all_mask[i] = amask;
                if mask != 0 {
                    bottleneck_slots[b_len] = i;
                    b_len += 1;
                }
            }

            let mut pairs = [(0usize, 0usize); 36];
            let mut p_len = 0usize;
            let mut pair_seen = [[false; 9]; 9];
            if b_len >= 2 {
                for a in 0..b_len {
                    for b in (a + 1)..b_len {
                        let s1 = bottleneck_slots[a];
                        let s2 = bottleneck_slots[b];
                        if (slot_scarce_mask[s1] & slot_scarce_mask[s2]) != 0 {
                            pairs[p_len] = (s1, s2);
                            pair_seen[s1][s2] = true;
                            p_len += 1;
                        }
                    }
                }
            }
            let pair_cap = if max_search { 24usize } else if deep_search { 14usize } else { 8usize };
            // In deep_search / max_search mode, add pairs involving any slot cooked below its effective cap!
            if deep_search && p_len < pair_cap {
                for s1 in 0..9 {
                    let r1 = cur_rec9[s1];
                    let cap1 = if max_search { eff_cap_mat[(s1 / 3) * r_cnt + r1] } else { recipes.max_limit[r1] };
                    if cur_qty9[s1] < cap1 {
                        for s2 in (s1 + 1)..9 {
                            if p_len >= pair_cap { break; }
                            if !pair_seen[s1][s2] && (max_search || slot_scarce_mask[s1] != 0 || slot_scarce_mask[s2] != 0) {
                                pairs[p_len] = (s1, s2);
                                pair_seen[s1][s2] = true;
                                p_len += 1;
                            }
                        }
                    }
                }
            }
            // In max_search mode, also add any pair sharing a material (mathematically non-separable);
            // pairs with zero shared materials & both at full cap are mathematically separable and already optimal under 1-opt!
            if max_search && p_len < pair_cap {
                for s1 in 0..9 {
                    for s2 in (s1 + 1)..9 {
                        if p_len >= pair_cap { break; }
                        if !pair_seen[s1][s2] && (slot_all_mask[s1] & slot_all_mask[s2]) != 0 {
                            pairs[p_len] = (s1, s2);
                            pair_seen[s1][s2] = true;
                            p_len += 1;
                        }
                    }
                }
            }

            let max_pairs = p_len.min(pair_cap);
            let two_opt_w = if max_search { 28usize } else if deep_search { 24usize } else { 15usize };
            let two_opt_nodes = if max_search { 1200 } else { 900 };
            let mut two_opt_improved = false;

            for pi in 0..max_pairs {
                let (s1, s2) = pairs[pi];
                let k1 = s1 / 3;
                let k2 = s2 / 3;
                let list1 = &eq_ranked[k1];
                let list2 = &eq_ranked[k2];
                let lim1 = list1.len().min(two_opt_w);
                let lim2 = list2.len().min(two_opt_w);
                let old1 = cur_rec9[s1];
                let old2 = cur_rec9[s2];
                in_set_buf[old1] = 0;
                in_set_buf[old2] = 0;
                let mut best_r1: Option<usize> = None;
                let mut best_r2: Option<usize> = None;
                let mut best_sc = eq_score;

                let no_cd = !cd3[0] && !cd3[1] && !cd3[2];
                let mut other7_max = 0i32;
                if no_cd {
                    for s in 0..9 {
                        if s == s1 || s == s2 { continue; }
                        let sk = s / 3;
                        let rs = cur_rec9[s];
                        other7_max += eq_p_buf[sk * r_cnt + rs] * eff_cap_mat[sk * r_cnt + rs];
                    }
                }

                for i1 in 0..lim1 {
                    let (r1, g1) = list1[i1];
                    if in_set_buf[r1] != 0 { continue; }
                    if no_cd && lim2 > 0 && other7_max + g1 + list2[0].1 <= best_sc {
                        break;
                    }
                    cur_rec9[s1] = r1;
                    for i2 in 0..lim2 {
                        let (r2, g2) = list2[i2];
                        if r2 == r1 || in_set_buf[r2] != 0 { continue; }
                        if no_cd && other7_max + g1 + g2 <= best_sc {
                            break;
                        }
                        cur_rec9[s2] = r2;
                        fill_self_lim(recipes, cur_ses, cur_rec9, extra_lim, &mut sl_bon);
                        if no_cd
                            && !fast_can_beat_target_ex(
                                recipes,
                                mats,
                                eq_p_buf,
                                &chefs9,
                                cur_rec9,
                                best_sc,
                                mat_red_opt,
                                Some(&sl_bon),
                            )
                        {
                            continue;
                        }
                        let sc2 = optimize_quantities(
                            recipes,
                            mats,
                            eq_p_buf,
                            &cd3,
                            &chefs9,
                            cur_rec9,
                            &mut q_tmp,
                            two_opt_nodes,
                            allow_partial,
                            mat_red_opt,
                            Some(&sl_bon),
                            eval_eq,
                        );
                        if sc2 > best_sc {
                            best_sc = sc2;
                            best_r1 = Some(r1);
                            best_r2 = Some(r2);
                        }
                    }
                }

                if let (Some(br1), Some(br2)) = (best_r1, best_r2) {
                    cur_rec9[s1] = br1;
                    cur_rec9[s2] = br2;
                    in_set_buf[br1] = 1;
                    in_set_buf[br2] = 1;
                    fill_self_lim(recipes, cur_ses, cur_rec9, extra_lim, &mut sl_bon);
                    eq_score = optimize_quantities(
                        recipes,
                        mats,
                        eq_p_buf,
                        &cd3,
                        &chefs9,
                        cur_rec9,
                        cur_qty9,
                        accept_nodes,
                        allow_partial,
                        mat_red_opt,
                        Some(&sl_bon),
                        eval_eq,
                    );
                    if let Some((re_sc, re_rec, _)) =
                        best_assign_9_to_3_chefs(0, 1, 2, cur_rec9, cur_qty9, eval_eq)
                    {
                        if re_sc > eq_score {
                            *cur_rec9 = re_rec;
                            fill_self_lim(recipes, cur_ses, cur_rec9, extra_lim, &mut sl_bon);
                            let s_re = optimize_quantities(
                                recipes,
                                mats,
                                eq_p_buf,
                                &cd3,
                                &chefs9,
                                cur_rec9,
                                cur_qty9,
                                accept_nodes,
                                allow_partial,
                                mat_red_opt,
                                Some(&sl_bon),
                                eval_eq,
                            );
                            if s_re > eq_score {
                                eq_score = s_re;
                            }
                        }
                    }
                    two_opt_improved = true;
                } else {
                    cur_rec9[s1] = old1;
                    cur_rec9[s2] = old2;
                    in_set_buf[old1] = 1;
                    in_set_buf[old2] = 1;
                }
            }
            if !two_opt_improved {
                break;
            }
        }
        eq_score
    };

    // Separate local buffers so borrow checker is happy & zero extra overhead
    let mut eq_p_buf = vec![0i32; 3 * r_cnt];
    let mut in_set_buf = vec![0u8; r_cnt];

    // Snapshot pre-Step-4 state so additive balanced branches can start cleanly without altering original trajectory!
    let snap_rec9 = rec9;
    let snap_qty9 = qty9;
    let snap_eq_picks = eq_picks;
    let snap_coupled = coupled_ses;

    // 4. Full-system-aware 1-recipe swap + 2-opt before 席丰陨 (100% HEAD-identical original trajectory!)
    let mut alt_rec9_cands: Vec<([usize; 9], [i32; 9])> = Vec::new();
    if fast_mode && max_search {
        // Max mode fast-screen: 1 lightweight pass of 1-opt under equips to drastically reduce screening misranking!
        let eq_ses = [eq_picks[0].se, eq_picks[1].se, eq_picks[2].se];
        run_full_recipe_swap(&eq_ses, &mut rec9, &mut qty9, None, 1, Some(36), false, max_search, &mut eq_p_buf, &mut in_set_buf);
        if let Some((new_eq, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &rec9, &qty9, false, sc) {
            eq_picks = new_eq;
        }
    } else if !fast_mode && !run_exact_polish {
        let x_hint_swap = if enable_disk {
            Some([
                (if disk_green_cnt[0] > 0 { disk_green_cnt[0] as i32 } else { 1 }) * disk_lvs[0] as i32,
                (if disk_green_cnt[1] > 0 { disk_green_cnt[1] as i32 } else { 1 }) * disk_lvs[1] as i32,
                (if disk_green_cnt[2] > 0 { disk_green_cnt[2] as i32 } else { 1 }) * disk_lvs[2] as i32,
            ])
        } else {
            None
        };
        let mut rec_with_hint = rec9;
        let mut qty_with_hint = qty9;

        if !max_search {
            // Preserve exact Tier 0/1 ordering: swap both normal & x_hint under initial equips, then re-pick equips!
            let eq_ses = [eq_picks[0].se, eq_picks[1].se, eq_picks[2].se];
            run_full_recipe_swap(&eq_ses, &mut rec9, &mut qty9, None, 2, None, true, false, &mut eq_p_buf, &mut in_set_buf);
            if let Some(xh) = x_hint_swap {
                let sc_hint = run_full_recipe_swap(
                    &eq_ses,
                    &mut rec_with_hint,
                    &mut qty_with_hint,
                    Some(xh),
                    2,
                    None,
                    true,
                    false,
                    &mut eq_p_buf,
                    &mut in_set_buf,
                );
                if sc_hint > 0 && rec_with_hint != rec9 {
                    alt_rec9_cands.push((rec_with_hint, qty_with_hint));
                }
            }
            if let Some((new_eq, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &rec9, &qty9, true, sc) {
                eq_picks = new_eq;
            }
        } else {
            // Max mode: iterative Equip <-> Recipe convergence (up to 2 rounds) + x_hint + scarcity start!
            for iter in 0..2 {
                let prev_rec9 = rec9;
                let prev_eq_ids = [eq_picks[0].id, eq_picks[1].id, eq_picks[2].id];
                let eq_ses = [eq_picks[0].se, eq_picks[1].se, eq_picks[2].se];
                run_full_recipe_swap(&eq_ses, &mut rec9, &mut qty9, None, 3, None, true, true, &mut eq_p_buf, &mut in_set_buf);
                if let Some((new_eq, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &rec9, &qty9, true, sc) {
                    eq_picks = new_eq;
                }
                if iter > 0 && rec9 == prev_rec9 && [eq_picks[0].id, eq_picks[1].id, eq_picks[2].id] == prev_eq_ids {
                    break;
                }
            }

            if let Some(xh) = x_hint_swap {
                let eq_ses = [eq_picks[0].se, eq_picks[1].se, eq_picks[2].se];
                let sc_hint = run_full_recipe_swap(
                    &eq_ses,
                    &mut rec_with_hint,
                    &mut qty_with_hint,
                    Some(xh),
                    2,
                    None,
                    true,
                    true,
                    &mut eq_p_buf,
                    &mut in_set_buf,
                );
                if sc_hint > 0 && rec_with_hint != rec9 {
                    alt_rec9_cands.push((rec_with_hint, qty_with_hint));
                }
            }

            if let Some((mut s_rec, mut s_qty)) = alt_scarce_start {
                if let Some((s_eq, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &s_rec, &s_qty, true, sc) {
                    let s_ses = [s_eq[0].se, s_eq[1].se, s_eq[2].se];
                    let sc_s = run_full_recipe_swap(
                        &s_ses,
                        &mut s_rec,
                        &mut s_qty,
                        None,
                        2,
                        None,
                        true,
                        true,
                        &mut eq_p_buf,
                        &mut in_set_buf,
                    );
                    if sc_s > 0 && s_rec != rec9 && !alt_rec9_cands.iter().any(|(r, _)| *r == s_rec) {
                        alt_rec9_cands.push((s_rec, s_qty));
                    }
                }
            }
        }
    }

    let has_any_same_skill = state.chefs[c0].same_skill_len > 0
        || state.chefs[c1].same_skill_len > 0
        || state.chefs[c2].same_skill_len > 0;

    // Strict verification of conditional auras (PerRank by threshold, SameSkill popcount, PerSkill 6-axis)
    let verify_and_rebuild_auras = |cur_rec9: &[usize; 9],
                                    cur_qty9: &[i32; 9],
                                    cur_coupled: &[SkillEffect; 3],
                                    cur_eq: &[EquipPick; 3]|
     -> Option<([SkillEffect; 3], [EquipPick; 3])> {
        if !has_any_cond_aura {
            return Some((*cur_coupled, *cur_eq));
        }
        let (actual_skill_cnt, actual_same_skill) =
            compute_rec9_skill_counts_and_same(&state.recipes, cur_rec9);
        let mut actual_per_rank = [[0i32; 6]; 3];
        for k in 0..3 {
            let ch = &state.chefs[team[k]];
            let eff_t = EffectiveChefTech::from(ch, &cur_eq[k].se);
            let recs3 = [cur_rec9[k * 3], cur_rec9[k * 3 + 1], cur_rec9[k * 3 + 2]];
            actual_per_rank[k] = count_ranks_from_tech(&state.recipes, &eff_t, &recs3);
        }
        let new_coupled = build_coupled_ses(state, team, actual_per_rank, actual_same_skill, actual_skill_cnt);
        let (new_eq, _) = pick_equips(state, chefs3, &new_coupled, disk_lvs, cur_rec9, cur_qty9, !fast_mode, sc)?;
        Some((new_coupled, new_eq))
    };

    let (v_coupled, v_eq) = match verify_and_rebuild_auras(&rec9, &qty9, &coupled_ses, &eq_picks) {
        Some(v) => v,
        None => return (None, None),
    };
    coupled_ses = v_coupled;
    eq_picks = v_eq;

    // 5 & 6. Final evaluation (exact quantities + Heart Disk + Multi-席丰陨 + 1-condiment-per-chef)
    let eval_final_from_recipes = |target_rec9: &[usize; 9],
                                   target_eq: &[EquipPick; 3],
                                   p_scratch: &mut [i32]|
     -> Option<(FullTeamEval, [SkillEffect; 3], [EquipPick; 3])> {
        let mut f_ses = [target_eq[0].se, target_eq[1].se, target_eq[2].se];
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let eff_t3 = [
            EffectiveChefTech::from(ch3[0], &f_ses[0]),
            EffectiveChefTech::from(ch3[1], &f_ses[1]),
            EffectiveChefTech::from(ch3[2], &f_ses[2]),
        ];
        let cd3 = [
            ch3[0].count_dep || f_ses[0].has_count_dep(),
            ch3[1].count_dep || f_ses[1].has_count_dep(),
            ch3[2].count_dep || f_ses[2].has_count_dep(),
        ];
        // Build exact price matrix for f_ses on used 9 recipes (exact max over qty for count_dep!)
        for k in 0..3 {
            for j in 0..3 {
                let r = target_rec9[k * 3 + j];
                let lim = state.recipes.max_limit[r];
                p_scratch[k * r_cnt + r] = if cd3[k] {
                    max_price_over_qty(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, lim + 30, 0.0)
                } else {
                    cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, lim).0
                };
            }
        }
        let eval_f = |k: usize, r: usize, q: i32| -> i32 {
            cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, q).0
        };

        let mut sl_bon = [0i32; 9];
        let mut t_qty9 = [0i32; 9];
        fill_self_lim(&state.recipes, &f_ses, target_rec9, None, &mut sl_bon);
        let base_q_sc = optimize_quantities(
            &state.recipes,
            &state.materials,
            p_scratch,
            &cd3,
            &chefs9,
            target_rec9,
            &mut t_qty9,
            if fast_mode { 1200 } else if max_search { 5000 } else { 3000 },
            allow_partial,
            mat_red_opt,
            Some(&sl_bon),
            eval_f,
        );
        if base_q_sc <= 0 {
            return None;
        }

        let mut d_res_out: [Option<DiskResult>; 3] = [None, None, None];
        let mut s_after_disk = base_q_sc;
        let mut bs9_out = [0.0f64; 9];
        let mut used_x = [0u8; 3];
        let mut used_suit: [Option<u8>; 3] = [None, None, None];

        if enable_disk {
            let eval_disk_cfg = |test_q: &[i32; 9],
                                 x_by_c: [u8; 3],
                                 s_by_c: [Option<u8>; 3]|
             -> Option<(i32, [Option<DiskResult>; 3], [f64; 9], [i32; 9])> {
                let mut tot = 0i32;
                let mut d_res: [Option<DiskResult>; 3] = [None, None, None];
                let mut bs9 = [0.0f64; 9];

                for k in 0..3 {
                    let max_lv = disk_max_lv[k];
                    let extra_lv = disk_extra_lv[k];
                    let orig_slots = disk_slots3[k];
                    let recs3 = [target_rec9[k * 3], target_rec9[k * 3 + 1], target_rec9[k * 3 + 2]];
                    let q3 = [test_q[k * 3], test_q[k * 3 + 1], test_q[k * 3 + 2]];
                    let x_cnt = x_by_c[k];

                    let mut adj_slots = [0u8; 4];
                    let mut adj_len = 0usize;
                    let mut rem = x_cnt;
                    for &col in &orig_slots {
                        if col == 2 && rem > 0 {
                            rem -= 1;
                            continue;
                        }
                        adj_slots[adj_len] = col;
                        adj_len += 1;
                    }
                    if rem == 0 {
                        // include wild slot (0)
                        adj_slots[adj_len] = 0;
                        adj_len += 1;
                    }

                    let mut dr = optimize_disk_for_single_chef(
                        ch3[k],
                        &f_ses[k],
                        &adj_slots[..adj_len],
                        max_lv,
                        &state.recipes,
                        &recs3,
                        &q3,
                        &state.price_ambers,
                        &state.skill_ambers,
                        s_by_c[k],
                        extra_lv,
                        max_search && !fast_mode,
                    )?;

                    // Append 席丰陨 slots
                    if x_cnt > 0 {
                        for x in 0..x_cnt {
                            let idx = dr.slot_len as usize;
                            if idx < 4 {
                                dr.amber_ids[idx] = AMBER_ID_XIFENG;
                                dr.slot_colors[idx] = if x < disk_green_cnt[k] { 2 } else { 0 };
                                dr.slot_len += 1;
                            }
                        }
                    }

                    tot += dr.total_score;
                    bs9[k * 3] = dr.base_scores3[0];
                    bs9[k * 3 + 1] = dr.base_scores3[1];
                    bs9[k * 3 + 2] = dr.base_scores3[2];
                    d_res[k] = Some(dr);
                }
                Some((tot, d_res, bs9, *test_q))
            };

            let mut best_pack = eval_disk_cfg(&t_qty9, [0, 0, 0], [None, None, None]);
            let mut cur_x = [0u8; 3];
            let mut cur_suit: [Option<u8>; 3] = [None, None, None];
            let rounds = if fast_mode { 1 } else if max_search { 3 } else { 2 };
            let disk_q_nodes = if fast_mode { 400 } else if max_search { 4000 } else { 2500 };

            for _r in 0..rounds {
                let mut changed = false;
                for k in 0..3 {
                    let max_x = disk_green_cnt[k] + 1;
                    let mut x_vals = [0u8; 5];
                    let mut x_len = 0usize;
                    if fast_mode && !deep_search {
                        x_vals[0] = 0;
                        x_vals[1] = if disk_green_cnt[k] > 0 { disk_green_cnt[k] } else { 1 };
                        x_len = 2;
                    } else {
                        for xi in 0..=max_x {
                            x_vals[x_len] = xi;
                            x_len += 1;
                        }
                    }

                    for xi in 0..x_len {
                        let x = x_vals[xi];
                        let suit_opts: &[Option<u8>] = if x == 0 {
                            &[None]
                        } else if fast_mode && !deep_search && disk_green_cnt[k] == 0 {
                            &[Some(SUIT_RANK)]
                        } else if max_search && !fast_mode {
                            &[Some(SUIT_RANK), Some(SUIT_ALL_SKILL), Some(SUIT_ENHANCE)]
                        } else {
                            &[Some(SUIT_RANK), Some(SUIT_ENHANCE)]
                        };

                        for &s_choice in suit_opts {
                            if x == cur_x[k] && s_choice == cur_suit[k] {
                                continue;
                            }
                            let mut test_x = cur_x;
                            test_x[k] = x;
                            let mut test_suit = cur_suit;
                            test_suit[k] = s_choice;

                            let mut bon = [0i32; 3];
                            for kk in 0..3 {
                                let elv = disk_max_lv[kk]
                                    + disk_extra_lv[kk]
                                    + if test_suit[kk] == Some(SUIT_ENHANCE) { 2 } else { 0 };
                                bon[kk] = (test_x[kk] as i32) * (elv as i32);
                            }
                            fill_self_lim(&state.recipes, &f_ses, target_rec9, Some(bon), &mut sl_bon);
                            let mut q_test = [0i32; 9];
                            let q_sc = optimize_quantities(
                                &state.recipes,
                                &state.materials,
                                p_scratch,
                                &cd3,
                                &chefs9,
                                target_rec9,
                                &mut q_test,
                                disk_q_nodes,
                                allow_partial,
                                mat_red_opt,
                                Some(&sl_bon),
                                eval_f,
                            );
                            if q_sc > 0 {
                                if let Some(pack) = eval_disk_cfg(&q_test, test_x, test_suit) {
                                    if best_pack.as_ref().map_or(true, |bp| pack.0 > bp.0) {
                                        best_pack = Some(pack);
                                        cur_x[k] = x;
                                        cur_suit[k] = s_choice;
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                }
                if !changed {
                    break;
                }
            }

            // In max mode, run 1 pairwise 2-chef 席丰陨 transfer pass AFTER coordinate descent converges!
            if max_search && !fast_mode {
                let chef_pairs = [(0usize, 1usize), (0, 2), (1, 2)];
                for &(a, b) in &chef_pairs {
                    let max_a = disk_green_cnt[a] + 1;
                    let max_b = disk_green_cnt[b] + 1;
                    let dirs = [(1i8, -1i8), (-1i8, 1i8)];
                    for &(da, db) in &dirs {
                        let na = cur_x[a] as i8 + da;
                        let nb = cur_x[b] as i8 + db;
                        if na < 0 || nb < 0 || na > max_a as i8 || nb > max_b as i8 {
                            continue;
                        }
                        let mut test_x = cur_x;
                        test_x[a] = na as u8;
                        test_x[b] = nb as u8;
                        let sa_opts: &[Option<u8>] = if test_x[a] == 0 { &[None] } else { &[Some(SUIT_RANK), Some(SUIT_ENHANCE), Some(SUIT_ALL_SKILL)] };
                        let sb_opts: &[Option<u8>] = if test_x[b] == 0 { &[None] } else { &[Some(SUIT_RANK), Some(SUIT_ENHANCE), Some(SUIT_ALL_SKILL)] };
                        for &sa in sa_opts {
                            for &sb in sb_opts {
                                let mut test_suit = cur_suit;
                                test_suit[a] = sa;
                                test_suit[b] = sb;
                                let mut bon = [0i32; 3];
                                for kk in 0..3 {
                                    let elv = disk_max_lv[kk]
                                        + disk_extra_lv[kk]
                                        + if test_suit[kk] == Some(SUIT_ENHANCE) { 2 } else { 0 };
                                    bon[kk] = (test_x[kk] as i32) * (elv as i32);
                                }
                                fill_self_lim(&state.recipes, &f_ses, target_rec9, Some(bon), &mut sl_bon);
                                let mut q_test = [0i32; 9];
                                let q_sc = optimize_quantities(
                                    &state.recipes,
                                    &state.materials,
                                    p_scratch,
                                    &cd3,
                                    &chefs9,
                                    target_rec9,
                                    &mut q_test,
                                    2500,
                                    allow_partial,
                                    mat_red_opt,
                                    Some(&sl_bon),
                                    eval_f,
                                );
                                if q_sc > 0 {
                                    if let Some(pack) = eval_disk_cfg(&q_test, test_x, test_suit) {
                                        if best_pack.as_ref().map_or(true, |bp| pack.0 > bp.0) {
                                            best_pack = Some(pack);
                                            cur_x = test_x;
                                            cur_suit = test_suit;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if let Some((tot, d_res, bs9, q9)) = best_pack {
                s_after_disk = tot;
                d_res_out = d_res;
                bs9_out = bs9;
                t_qty9 = q9;
                used_x = cur_x;
                used_suit = cur_suit;
            }

            // PerRank post-disk fixed-point closure (includes 全技法 suit & red skill% ambers!)
            if has_any_per_rank && d_res_out[0].is_some() && d_res_out[1].is_some() && d_res_out[2].is_some() {
                let (skill_cnt, same_skill) =
                    compute_rec9_skill_counts_and_same(&state.recipes, target_rec9);
                let mut cur_pr = [[0i32; 6]; 3];
                for k in 0..3 {
                    let recs3 = [target_rec9[k * 3], target_rec9[k * 3 + 1], target_rec9[k * 3 + 2]];
                    cur_pr[k] = count_ranks_from_tech(&state.recipes, &eff_t3[k], &recs3);
                }
                for _fp in 0..2 {
                    let mut post_pr = [[0i32; 6]; 3];
                    for k in 0..3 {
                        let recs3 = [target_rec9[k * 3], target_rec9[k * 3 + 1], target_rec9[k * 3 + 2]];
                        let dr = d_res_out[k].as_ref().unwrap();
                        post_pr[k] = count_ranks_from_tech(&state.recipes, &dr.final_eff_tech, &recs3);
                    }
                    if post_pr == cur_pr {
                        break;
                    }
                    cur_pr = post_pr;
                    let rebuilt_c = build_coupled_ses(state, team, cur_pr, same_skill, skill_cnt);
                    let mut new_f = rebuilt_c;
                    if state.cfg.enable_equip {
                        for k in 0..3 {
                            let eid = target_eq[k].id;
                            if eid >= 0 {
                                if let Some(eidx) = state.equips.iter().position(|e| e.id == eid) {
                                    new_f[k] = apply_equip_ops(state, &rebuilt_c[k], ch3[k], eidx);
                                }
                            }
                        }
                    }
                    f_ses = new_f;
                    let mut tot = 0i32;
                    for k in 0..3 {
                        let max_lv = disk_max_lv[k];
                        let extra_lv = disk_extra_lv[k];
                        let orig_slots = disk_slots3[k];
                        let recs3 = [target_rec9[k * 3], target_rec9[k * 3 + 1], target_rec9[k * 3 + 2]];
                        let q3 = [t_qty9[k * 3], t_qty9[k * 3 + 1], t_qty9[k * 3 + 2]];
                        let x_cnt = used_x[k];
                        let mut adj_slots = [0u8; 4];
                        let mut adj_len = 0usize;
                        let mut rem = x_cnt;
                        for &col in &orig_slots {
                            if col == 2 && rem > 0 { rem -= 1; continue; }
                            adj_slots[adj_len] = col;
                            adj_len += 1;
                        }
                        if rem == 0 {
                            adj_slots[adj_len] = 0;
                            adj_len += 1;
                        }
                        let mut dr = optimize_disk_for_single_chef(
                            ch3[k],
                            &f_ses[k],
                            &adj_slots[..adj_len],
                            max_lv,
                            &state.recipes,
                            &recs3,
                            &q3,
                            &state.price_ambers,
                            &state.skill_ambers,
                            used_suit[k],
                            extra_lv,
                            max_search && !fast_mode,
                        )?;
                        if x_cnt > 0 {
                            for x in 0..x_cnt {
                                let idx = dr.slot_len as usize;
                                if idx < 4 {
                                    dr.amber_ids[idx] = AMBER_ID_XIFENG;
                                    dr.slot_colors[idx] = if x < disk_green_cnt[k] { 2 } else { 0 };
                                    dr.slot_len += 1;
                                }
                            }
                        }
                        tot += dr.total_score;
                        bs9_out[k * 3] = dr.base_scores3[0];
                        bs9_out[k * 3 + 1] = dr.base_scores3[1];
                        bs9_out[k * 3 + 2] = dr.base_scores3[2];
                        d_res_out[k] = Some(dr);
                    }
                    s_after_disk = tot;
                }
            }
        } else {
            for i in 0..9 {
                let k = i / 3;
                let r = target_rec9[i];
                let (_, eff_base, _) =
                    cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, t_qty9[i]);
                bs9_out[i] = eff_base * (t_qty9[i] as f64);
            }
        }

        // Dish pre-condiment totals (matching grandTotal - cGainTot strictly!)
        let mut dish_pre_cond9 = [0i32; 9];
        for k in 0..3 {
            if let Some(ref dr) = d_res_out[k] {
                dish_pre_cond9[k * 3] = dr.dish_totals3[0];
                dish_pre_cond9[k * 3 + 1] = dr.dish_totals3[1];
                dish_pre_cond9[k * 3 + 2] = dr.dish_totals3[2];
            } else {
                for j in 0..3 {
                    let idx = k * 3 + j;
                    let r = target_rec9[idx];
                    let q = t_qty9[idx];
                    let sp = cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, q).0;
                    dish_pre_cond9[idx] = sp * q;
                }
            }
        }

        // 6. Strictly 1 condiment per chef (exact buff-layer ceil scoring!)
        let (c_gain_tot, chef_cond_ids, cond_gains9) = if enable_cond && state.cond_k > 0 {
            solve_condiments_1_per_chef_exact(
                state.cond_k,
                &state.recipes,
                &state.cond_bonus,
                ch3,
                &f_ses,
                &d_res_out,
                target_rec9,
                &t_qty9,
                &bs9_out,
                state.cfg.unique_condiment,
            )
        } else {
            (0, [-1; 3], [0; 9])
        };

        let eval = FullTeamEval {
            grand_total: s_after_disk + c_gain_tot,
            score_after_disk: s_after_disk,
            score_after_equip: base_q_sc,
            condiment_gain: c_gain_tot,
            team,
            rec9: *target_rec9,
            qty9: t_qty9,
            equip_ids: [target_eq[0].id, target_eq[1].id, target_eq[2].id],
            disk_results: d_res_out,
            dish_pre_cond9,
            chef_cond_ids,
            cond_gains9,
            used_x,
            used_suit,
        };
        Some((eval, f_ses, *target_eq))
    };

    let mut best_pair = eval_final_from_recipes(&rec9, &eq_picks, &mut eq_p_buf);

    if !fast_mode {
        for (alt_rec9, alt_qty9) in &alt_rec9_cands {
            if let Some((alt_eq0, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, alt_rec9, alt_qty9, true, sc) {
                if let Some((va_c, va_e)) = verify_and_rebuild_auras(alt_rec9, alt_qty9, &coupled_ses, &alt_eq0) {
                    if let Some((alt_eval, alt_fses, alt_eq_out)) = eval_final_from_recipes(alt_rec9, &va_e, &mut eq_p_buf) {
                        if best_pair.as_ref().map_or(true, |bp| alt_eval.grand_total > bp.0.grand_total) {
                            best_pair = Some((alt_eval, alt_fses, alt_eq_out));
                            coupled_ses = va_c;
                        }
                    }
                }
            }
        }
    }

    // Second-pass joint polish in !fast_mode after discovering 席丰陨 counts! (100% HEAD-identical!)
    if !fast_mode && !run_exact_polish && enable_disk {
        let post_x_rounds = if max_search { 2usize } else { 1usize };
        for _pr in 0..post_x_rounds {
            let mut improved_x = false;
            if let Some((ref cur_best, cur_fses, _)) = best_pair {
                let ux = cur_best.used_x;
                if ux[0] + ux[1] + ux[2] > 0 {
                    let mut active_bon = [0i32; 3];
                    for kk in 0..3 {
                        let elv = disk_max_lv[kk]
                            + disk_extra_lv[kk]
                            + if cur_best.used_suit[kk] == Some(SUIT_ENHANCE) { 2 } else { 0 };
                        active_bon[kk] = (ux[kk] as i32) * (elv as i32);
                    }
                    let mut rec_p2 = cur_best.rec9;
                    let mut qty_p2 = cur_best.qty9;
                    run_full_recipe_swap(
                        &cur_fses,
                        &mut rec_p2,
                        &mut qty_p2,
                        Some(active_bon),
                        if max_search { 3 } else { 2 },
                        None,
                        true,
                        max_search,
                        &mut eq_p_buf,
                        &mut in_set_buf,
                    );
                    if let Some((eq_p2, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &rec_p2, &qty_p2, true, sc) {
                        if let Some((vp2_c, vp2_e)) = verify_and_rebuild_auras(&rec_p2, &qty_p2, &coupled_ses, &eq_p2) {
                            if let Some((eval_p2, fses_p2, eq_p2_out)) = eval_final_from_recipes(&rec_p2, &vp2_e, &mut eq_p_buf) {
                                if eval_p2.grand_total > cur_best.grand_total {
                                    best_pair = Some((eval_p2, fses_p2, eq_p2_out));
                                    coupled_ses = vp2_c;
                                    improved_x = true;
                                }
                            }
                        }
                    }
                }
            }
            if !improved_x {
                break;
            }
        }
    }

    // Snapshot exact HEAD convergence result before additive branches so caller can post-polish BOTH!
    let head_ev_snap: Option<FullTeamEval> = best_pair.as_ref().map(|(ev, _, _)| ev.clone());

    // =========================================================================
    // STRICT SUPERSET EXPANSION (S_new = S_old ∪ S_extra -> mathematically >= HEAD!)
    // Runs ONLY AFTER the complete untouched HEAD trajectory has converged above!
    // Every branch below ONLY updates `best_pair` if `cand.grand_total > best_pair.grand_total`.
    // =========================================================================
    if run_additive_upgrades && !fast_mode && deep_search && !run_exact_polish {
        // Additive Branch 1 (balanced): Conditional-Aura-Guided Trajectory (PerSkill/PerRank) as an EXTRA candidate!
        if !max_search && enable_full_auras && has_any_cond_aura {
            let mut g_rec9 = snap_rec9;
            let mut g_qty9 = snap_qty9;
            let g_eq_ses = [snap_eq_picks[0].se, snap_eq_picks[1].se, snap_eq_picks[2].se];
            let g_sc = run_full_recipe_swap(
                &g_eq_ses,
                &mut g_rec9,
                &mut g_qty9,
                None,
                2,
                None,
                true,
                true,
                &mut eq_p_buf,
                &mut in_set_buf,
            );
            if g_sc > 0 {
                if let Some((g_eq0, _)) = pick_equips(state, chefs3, &snap_coupled, disk_lvs, &g_rec9, &g_qty9, true, sc) {
                    if let Some((vg_c, vg_e)) = verify_and_rebuild_auras(&g_rec9, &g_qty9, &snap_coupled, &g_eq0) {
                        if let Some((mut g_ev, mut g_fses, mut g_eq_out)) = eval_final_from_recipes(&g_rec9, &vg_e, &mut eq_p_buf) {
                            // Also run 1 post-x polish on this guided branch independently
                            let ux = g_ev.used_x;
                            if enable_disk && ux[0] + ux[1] + ux[2] > 0 {
                                let mut active_bon = [0i32; 3];
                                for kk in 0..3 {
                                    let elv = disk_max_lv[kk]
                                        + disk_extra_lv[kk]
                                        + if g_ev.used_suit[kk] == Some(SUIT_ENHANCE) { 2 } else { 0 };
                                    active_bon[kk] = (ux[kk] as i32) * (elv as i32);
                                }
                                let mut rp = g_ev.rec9;
                                let mut qp = g_ev.qty9;
                                run_full_recipe_swap(
                                    &g_fses, &mut rp, &mut qp, Some(active_bon), 2, None, true, true,
                                    &mut eq_p_buf, &mut in_set_buf,
                                );
                                if let Some((eqp, _)) = pick_equips(state, chefs3, &vg_c, disk_lvs, &rp, &qp, true, sc) {
                                    if let Some((_, vpe)) = verify_and_rebuild_auras(&rp, &qp, &vg_c, &eqp) {
                                        if let Some((evp, fsp, eqo)) = eval_final_from_recipes(&rp, &vpe, &mut eq_p_buf) {
                                            if evp.grand_total > g_ev.grand_total {
                                                g_ev = evp;
                                                g_fses = fsp;
                                                g_eq_out = eqo;
                                            }
                                        }
                                    }
                                }
                            }
                            if best_pair.as_ref().map_or(true, |bp| g_ev.grand_total > bp.0.grand_total) {
                                best_pair = Some((g_ev, g_fses, g_eq_out));
                                coupled_ses = vg_c;
                            }
                        }
                    }
                }
            }
        }

        // Additive Branch 2: SameSkill 6-Tech Rescue (only adds candidate, never replaces original!)
        if has_any_same_skill {
            if let Some((ref cur_ev_ss, cur_fses_ss, _)) = best_pair.clone() {
                let (_, cur_same) = compute_rec9_skill_counts_and_same(&state.recipes, &cur_ev_ss.rec9);
                for k in 0..3 {
                    if state.chefs[team[k]].same_skill_len == 0 || cur_same[k] > 0 {
                        continue;
                    }
                    let ch_k = &state.chefs[team[k]];
                    let se_k = &cur_fses_ss[k];
                    let eff_t = EffectiveChefTech::from(ch_k, se_k);
                    let mut best_mask = 0u8;
                    let mut best_sum3 = 0i32;
                    let mut best_r3 = [0usize; 3];
                    let mut used_other = vec![0u8; r_cnt];
                    for s in 0..9 {
                        if s / 3 != k { used_other[cur_ev_ss.rec9[s]] = 1; }
                    }
                    for tb in 0..6u8 {
                        let mask = 1u8 << tb;
                        let mut t_r = [0usize; 3];
                        let mut t_v = [0i32; 3];
                        let mut t_len = 0usize;
                        for r in 0..r_cnt {
                            if used_other[r] != 0 || (state.recipes.skill_mask[r] & mask) == 0 { continue; }
                            let lim = state.recipes.max_limit[r];
                            let sp = cal_full_proxy_single_price_fast(
                                ch_k, se_k, &eff_t, &state.recipes, r, lim, enable_disk, enable_cond,
                                &state.best_cond_bonus, disk_lvs[k],
                            );
                            if sp <= 0 { continue; }
                            let v = sp * lim;
                            if t_len < 3 {
                                let mut pos = t_len;
                                t_len += 1;
                                while pos > 0 && v > t_v[pos - 1] { t_v[pos] = t_v[pos - 1]; t_r[pos] = t_r[pos - 1]; pos -= 1; }
                                t_v[pos] = v; t_r[pos] = r;
                            } else if v > t_v[2] {
                                let mut pos = 2;
                                while pos > 0 && v > t_v[pos - 1] { t_v[pos] = t_v[pos - 1]; t_r[pos] = t_r[pos - 1]; pos -= 1; }
                                t_v[pos] = v; t_r[pos] = r;
                            }
                        }
                        if t_len == 3 && t_v[0] + t_v[1] + t_v[2] > best_sum3 {
                            best_sum3 = t_v[0] + t_v[1] + t_v[2];
                            best_mask = mask;
                            best_r3 = t_r;
                        }
                    }
                    if best_mask != 0 {
                        let mut ss_rec9 = cur_ev_ss.rec9;
                        ss_rec9[k * 3] = best_r3[0];
                        ss_rec9[k * 3 + 1] = best_r3[1];
                        ss_rec9[k * 3 + 2] = best_r3[2];
                        if let Some((eq_s, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &ss_rec9, &cur_ev_ss.qty9, true, sc) {
                            if let Some((vs_c, vs_e)) = verify_and_rebuild_auras(&ss_rec9, &cur_ev_ss.qty9, &coupled_ses, &eq_s) {
                                if let Some((ev_s, fses_s, eq_s_out)) = eval_final_from_recipes(&ss_rec9, &vs_e, &mut eq_p_buf) {
                                    if best_pair.as_ref().map_or(true, |bp| ev_s.grand_total > bp.0.grand_total) {
                                        best_pair = Some((ev_s, fses_s, eq_s_out));
                                        coupled_ses = vs_c;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Additive Branch 3: Post-Convergence Lagrangian Dual Shadow-Price + 9-Dish Exact-Final-Price Beam!
        if let Some((cur_ev_snap, cur_fses_snap, _)) = best_pair.clone() {
            let (lag_cands, _) = solve_lagrangian_beam_9(
                state,
                chefs3,
                &cur_fses_snap,
                &cur_ev_snap.disk_results,
                &cur_ev_snap.chef_cond_ids,
                &cur_ev_snap.used_x,
                &cur_ev_snap.used_suit,
                &chef_mat_red,
                any_mat_red,
                &cur_ev_snap.rec9,
                if max_search { 36 } else { 28 },
                3,
            );
            for (lag_rec9, _) in lag_cands {
                if let Some((eq_l, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &lag_rec9, &cur_ev_snap.qty9, true, sc) {
                    if let Some((vl_c, vl_e)) = verify_and_rebuild_auras(&lag_rec9, &cur_ev_snap.qty9, &coupled_ses, &eq_l) {
                        if let Some((ev_l, fses_l, eq_l_out)) = eval_final_from_recipes(&lag_rec9, &vl_e, &mut eq_p_buf) {
                            if best_pair.as_ref().map_or(true, |bp| ev_l.grand_total > bp.0.grand_total) {
                                best_pair = Some((ev_l, fses_l, eq_l_out));
                                coupled_ses = vl_c;
                            }
                        }
                    }
                }
            }
        }

        // Additive Branch 3B: Cap-Aware 280-Partition Reassignment (places abundant high-value dishes onto multi-席丰陨 chefs!)
        if let Some((cur_ev_cap, cur_fses_cap, _)) = best_pair.clone() {
            let cap_cands = cap_aware_280_candidates(
                state,
                chefs3,
                &cur_fses_cap,
                &cur_ev_cap.disk_results,
                &cur_ev_cap.chef_cond_ids,
                &cur_ev_cap.used_x,
                &cur_ev_cap.used_suit,
                &chef_mat_red,
                any_mat_red,
                &cur_ev_cap.rec9,
            );
            for cap_rec9 in cap_cands {
                if let Some((eq_c, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &cap_rec9, &cur_ev_cap.qty9, true, sc) {
                    if let Some((vc_c, vc_e)) = verify_and_rebuild_auras(&cap_rec9, &cur_ev_cap.qty9, &coupled_ses, &eq_c) {
                        if let Some((ev_c, fses_c, eq_c_out)) = eval_final_from_recipes(&cap_rec9, &vc_e, &mut eq_p_buf) {
                            if best_pair.as_ref().map_or(true, |bp| ev_c.grand_total > bp.0.grand_total) {
                                best_pair = Some((ev_c, fses_c, eq_c_out));
                                coupled_ses = vc_c;
                            }
                        }
                    }
                }
            }
        }

        // Additive Branch 4: Final-Price EM Qty Re-Opt (strictly monotonic tail polish!)
        if let Some((mut cur_ev, cur_fses, cur_eq_p)) = best_pair.clone() {
            if let Some(new_q9) = reopt_qty_under_final_prices(
                state,
                chefs3,
                &cur_fses,
                &cur_ev.disk_results,
                &cur_ev.chef_cond_ids,
                &cur_ev.used_x,
                &cur_ev.used_suit,
                &cur_ev.rec9,
                &cur_ev.qty9,
                mat_red_opt,
                if max_search { 4000 } else { 2500 },
                &mut eq_p_buf,
            ) {
                let mut d_res2: [Option<DiskResult>; 3] = [None, None, None];
                let mut s_disk2 = 0i32;
                let mut bs9_2 = [0.0f64; 9];
                let mut ok2 = true;
                if enable_disk {
                    for k in 0..3 {
                        let max_lv = disk_max_lv[k];
                        let extra_lv = disk_extra_lv[k];
                        let orig_slots = disk_slots3[k];
                        let recs3 = [cur_ev.rec9[k * 3], cur_ev.rec9[k * 3 + 1], cur_ev.rec9[k * 3 + 2]];
                        let q3 = [new_q9[k * 3], new_q9[k * 3 + 1], new_q9[k * 3 + 2]];
                        let x_cnt = cur_ev.used_x[k];
                        let mut adj_slots = [0u8; 4];
                        let mut adj_len = 0usize;
                        let mut rem = x_cnt;
                        for &col in &orig_slots {
                            if col == 2 && rem > 0 { rem -= 1; continue; }
                            adj_slots[adj_len] = col;
                            adj_len += 1;
                        }
                        if rem == 0 { adj_slots[adj_len] = 0; adj_len += 1; }
                        if let Some(mut dr) = optimize_disk_for_single_chef(
                            chefs3[k], &cur_fses[k], &adj_slots[..adj_len], max_lv, &state.recipes,
                            &recs3, &q3, &state.price_ambers, &state.skill_ambers,
                            cur_ev.used_suit[k], extra_lv, max_search,
                        ) {
                            if x_cnt > 0 {
                                for x in 0..x_cnt {
                                    let idx = dr.slot_len as usize;
                                    if idx < 4 {
                                        dr.amber_ids[idx] = AMBER_ID_XIFENG;
                                        dr.slot_colors[idx] = if x < disk_green_cnt[k] { 2 } else { 0 };
                                        dr.slot_len += 1;
                                    }
                                }
                            }
                            s_disk2 += dr.total_score;
                            bs9_2[k * 3] = dr.base_scores3[0];
                            bs9_2[k * 3 + 1] = dr.base_scores3[1];
                            bs9_2[k * 3 + 2] = dr.base_scores3[2];
                            d_res2[k] = Some(dr);
                        } else {
                            ok2 = false;
                            break;
                        }
                    }
                } else {
                    let eff_t3 = [
                        EffectiveChefTech::from(chefs3[0], &cur_fses[0]),
                        EffectiveChefTech::from(chefs3[1], &cur_fses[1]),
                        EffectiveChefTech::from(chefs3[2], &cur_fses[2]),
                    ];
                    for i in 0..9 {
                        let k = i / 3;
                        let r = cur_ev.rec9[i];
                        let (sp, eb, ratio) = cal_price_and_base_fast(
                            chefs3[k], &cur_fses[k], &eff_t3[k], &state.recipes, r, new_q9[i],
                        );
                        if ratio == 0 || sp <= 0 { ok2 = false; break; }
                        s_disk2 += sp * new_q9[i];
                        bs9_2[i] = eb * (new_q9[i] as f64);
                    }
                }
                if ok2 {
                    let (cg2, cids2, cg9_2) = if enable_cond && state.cond_k > 0 {
                        solve_condiments_1_per_chef_exact(
                            state.cond_k, &state.recipes, &state.cond_bonus,
                            chefs3, &cur_fses, &d_res2, &cur_ev.rec9, &new_q9, &bs9_2, state.cfg.unique_condiment,
                        )
                    } else {
                        (0, [-1; 3], [0; 9])
                    };
                    if s_disk2 + cg2 > cur_ev.grand_total {
                        cur_ev.qty9 = new_q9;
                        cur_ev.disk_results = d_res2;
                        cur_ev.score_after_disk = s_disk2;
                        cur_ev.condiment_gain = cg2;
                        cur_ev.grand_total = s_disk2 + cg2;
                        cur_ev.chef_cond_ids = cids2;
                        cur_ev.cond_gains9 = cg9_2;
                        let eff_t3 = [
                            EffectiveChefTech::from(chefs3[0], &cur_fses[0]),
                            EffectiveChefTech::from(chefs3[1], &cur_fses[1]),
                            EffectiveChefTech::from(chefs3[2], &cur_fses[2]),
                        ];
                        for k in 0..3 {
                            if let Some(ref dr) = cur_ev.disk_results[k] {
                                cur_ev.dish_pre_cond9[k * 3] = dr.dish_totals3[0];
                                cur_ev.dish_pre_cond9[k * 3 + 1] = dr.dish_totals3[1];
                                cur_ev.dish_pre_cond9[k * 3 + 2] = dr.dish_totals3[2];
                            } else {
                                for j in 0..3 {
                                    let idx = k * 3 + j;
                                    let sp = cal_price_and_base_fast(
                                        chefs3[k], &cur_fses[k], &eff_t3[k], &state.recipes, cur_ev.rec9[idx], cur_ev.qty9[idx],
                                    ).0;
                                    cur_ev.dish_pre_cond9[idx] = sp * cur_ev.qty9[idx];
                                }
                            }
                        }
                        best_pair = Some((cur_ev, cur_fses, cur_eq_p));
                    }
                }
            }
        }
    }

    // 7. EXACT-OBJECTIVE FINAL POLISH (max mode only, triggered once per winning team ordering!):
    // Directly optimizes the TRUE grand_total (exact disk + real color-matched ambers + real 3-piece suit +
    // exact 1-condiment-per-chef synergy + exact quantities + conditional auras), closing the proxy-vs-exact gap!
    if run_exact_polish && max_search && !fast_mode {
        if let Some((ref init_ev, _, init_eq)) = best_pair {
            let mut cur_rec9 = init_ev.rec9;
            let mut cur_qty9 = init_ev.qty9;
            let mut cur_eq = init_eq;
            let mut cur_ux = init_ev.used_x;
            let mut cur_usuit = init_ev.used_suit;
            let mut cur_gt = init_ev.grand_total;

            let eval_exact_fixed = |t_rec9: &[usize; 9],
                                    t_eq: &[EquipPick; 3],
                                    ux: [u8; 3],
                                    usuit: [Option<u8>; 3],
                                    p_scr: &mut [i32]|
             -> i32 {
                // Re-verify conditional auras strictly if present
                let mut f_ses = if has_any_cond_aura {
                    let (actual_skill_cnt, actual_same_skill) =
                        compute_rec9_skill_counts_and_same(&state.recipes, t_rec9);
                    let mut actual_per_rank = [[0i32; 6]; 3];
                    for k in 0..3 {
                        let ch = &state.chefs[team[k]];
                        let eff_t = EffectiveChefTech::from(ch, &t_eq[k].se);
                        let recs3 = [t_rec9[k * 3], t_rec9[k * 3 + 1], t_rec9[k * 3 + 2]];
                        actual_per_rank[k] = count_ranks_from_tech(&state.recipes, &eff_t, &recs3);
                    }
                    let rebuilt_c = build_coupled_ses(state, team, actual_per_rank, actual_same_skill, actual_skill_cnt);
                    let mut out_se = rebuilt_c;
                    if state.cfg.enable_equip {
                        for k in 0..3 {
                            let eid = t_eq[k].id;
                            if eid >= 0 {
                                if let Some(eidx) = state.equips.iter().position(|e| e.id == eid) {
                                    out_se[k] = apply_equip_ops(state, &rebuilt_c[k], &state.chefs[team[k]], eidx);
                                }
                            }
                        }
                    }
                    out_se
                } else {
                    [t_eq[0].se, t_eq[1].se, t_eq[2].se]
                };

                let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
                let eff_t3 = [
                    EffectiveChefTech::from(ch3[0], &f_ses[0]),
                    EffectiveChefTech::from(ch3[1], &f_ses[1]),
                    EffectiveChefTech::from(ch3[2], &f_ses[2]),
                ];
                let cd3 = [
                    ch3[0].count_dep || f_ses[0].has_count_dep(),
                    ch3[1].count_dep || f_ses[1].has_count_dep(),
                    ch3[2].count_dep || f_ses[2].has_count_dep(),
                ];
                for k in 0..3 {
                    for j in 0..3 {
                        let r = t_rec9[k * 3 + j];
                        let lim = state.recipes.max_limit[r];
                        let sp = if cd3[k] {
                            max_price_over_qty(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, lim + 30, 0.0)
                        } else {
                            cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, lim).0
                        };
                        if sp <= 0 && !cd3[k] {
                            return -1;
                        }
                        p_scr[k * r_cnt + r] = sp;
                    }
                }
                let eval_f = |k: usize, r: usize, q: i32| -> i32 {
                    cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, q).0
                };

                let mut bon = [0i32; 3];
                if enable_disk {
                    for kk in 0..3 {
                        let elv = disk_max_lv[kk]
                            + disk_extra_lv[kk]
                            + if usuit[kk] == Some(SUIT_ENHANCE) { 2 } else { 0 };
                        bon[kk] = (ux[kk] as i32) * (elv as i32);
                    }
                }
                let mut sl_bon = [0i32; 9];
                fill_self_lim(
                    &state.recipes,
                    &f_ses,
                    t_rec9,
                    if enable_disk { Some(bon) } else { None },
                    &mut sl_bon,
                );
                let mut q_out = [0i32; 9];
                let q_sc = optimize_quantities(
                    &state.recipes,
                    &state.materials,
                    p_scr,
                    &cd3,
                    &chefs9,
                    t_rec9,
                    &mut q_out,
                    1600,
                    allow_partial,
                    mat_red_opt,
                    Some(&sl_bon),
                    eval_f,
                );
                if q_sc <= 0 {
                    return -1;
                }

                let mut s_disk = q_sc;
                let mut bs9 = [0.0f64; 9];
                let mut d_res: [Option<DiskResult>; 3] = [None, None, None];
                if enable_disk {
                    let mut tot = 0i32;
                    for k in 0..3 {
                        let max_lv = disk_max_lv[k];
                        let extra_lv = disk_extra_lv[k];
                        let orig_slots = disk_slots3[k];
                        let recs3 = [t_rec9[k * 3], t_rec9[k * 3 + 1], t_rec9[k * 3 + 2]];
                        let q3 = [q_out[k * 3], q_out[k * 3 + 1], q_out[k * 3 + 2]];
                        let x_cnt = ux[k];
                        let mut adj_slots = [0u8; 4];
                        let mut adj_len = 0usize;
                        let mut rem = x_cnt;
                        for &col in &orig_slots {
                            if col == 2 && rem > 0 {
                                rem -= 1;
                                continue;
                            }
                            adj_slots[adj_len] = col;
                            adj_len += 1;
                        }
                        if rem == 0 {
                            adj_slots[adj_len] = 0;
                            adj_len += 1;
                        }
                        let dr = match optimize_disk_for_single_chef(
                            ch3[k],
                            &f_ses[k],
                            &adj_slots[..adj_len],
                            max_lv,
                            &state.recipes,
                            &recs3,
                            &q3,
                            &state.price_ambers,
                            &state.skill_ambers,
                            usuit[k],
                            extra_lv,
                            true,
                        ) {
                            Some(d) => d,
                            None => return -1,
                        };
                        tot += dr.total_score;
                        bs9[k * 3] = dr.base_scores3[0];
                        bs9[k * 3 + 1] = dr.base_scores3[1];
                        bs9[k * 3 + 2] = dr.base_scores3[2];
                        d_res[k] = Some(dr);
                    }
                    s_disk = tot;
                    if has_any_per_rank {
                        let (skill_cnt, same_skill) =
                            compute_rec9_skill_counts_and_same(&state.recipes, t_rec9);
                        let mut cur_pr = [[0i32; 6]; 3];
                        for k in 0..3 {
                            let recs3 = [t_rec9[k * 3], t_rec9[k * 3 + 1], t_rec9[k * 3 + 2]];
                            cur_pr[k] = count_ranks_from_tech(&state.recipes, &eff_t3[k], &recs3);
                        }
                        for _fp in 0..2 {
                            let mut post_pr = [[0i32; 6]; 3];
                            for k in 0..3 {
                                let recs3 = [t_rec9[k * 3], t_rec9[k * 3 + 1], t_rec9[k * 3 + 2]];
                                post_pr[k] = count_ranks_from_tech(&state.recipes, &d_res[k].as_ref().unwrap().final_eff_tech, &recs3);
                            }
                            if post_pr == cur_pr { break; }
                            cur_pr = post_pr;
                            let rebuilt_c = build_coupled_ses(state, team, cur_pr, same_skill, skill_cnt);
                            let mut new_f = rebuilt_c;
                            if state.cfg.enable_equip {
                                for k in 0..3 {
                                    let eid = t_eq[k].id;
                                    if eid >= 0 {
                                        if let Some(eidx) = state.equips.iter().position(|e| e.id == eid) {
                                            new_f[k] = apply_equip_ops(state, &rebuilt_c[k], ch3[k], eidx);
                                        }
                                    }
                                }
                            }
                            f_ses = new_f;
                            let mut tot2 = 0i32;
                            for k in 0..3 {
                                let max_lv = disk_max_lv[k];
                                let extra_lv = disk_extra_lv[k];
                                let orig_slots = disk_slots3[k];
                                let recs3 = [t_rec9[k * 3], t_rec9[k * 3 + 1], t_rec9[k * 3 + 2]];
                                let q3 = [q_out[k * 3], q_out[k * 3 + 1], q_out[k * 3 + 2]];
                                let x_cnt = ux[k];
                                let mut adj_slots = [0u8; 4];
                                let mut adj_len = 0usize;
                                let mut rem = x_cnt;
                                for &col in &orig_slots {
                                    if col == 2 && rem > 0 { rem -= 1; continue; }
                                    adj_slots[adj_len] = col;
                                    adj_len += 1;
                                }
                                if rem == 0 { adj_slots[adj_len] = 0; adj_len += 1; }
                                let dr = match optimize_disk_for_single_chef(
                                    ch3[k], &f_ses[k], &adj_slots[..adj_len], max_lv,
                                    &state.recipes, &recs3, &q3, &state.price_ambers,
                                    &state.skill_ambers, usuit[k], extra_lv, true,
                                ) {
                                    Some(d) => d,
                                    None => return -1,
                                };
                                tot2 += dr.total_score;
                                bs9[k * 3] = dr.base_scores3[0];
                                bs9[k * 3 + 1] = dr.base_scores3[1];
                                bs9[k * 3 + 2] = dr.base_scores3[2];
                                d_res[k] = Some(dr);
                            }
                            s_disk = tot2;
                        }
                    }
                } else {
                    for i in 0..9 {
                        let k = i / 3;
                        let r = t_rec9[i];
                        let (_, eff_base, _) =
                            cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, q_out[i]);
                        bs9[i] = eff_base * (q_out[i] as f64);
                    }
                }

                let c_gain = if enable_cond && state.cond_k > 0 {
                    solve_condiments_1_per_chef_exact(
                        state.cond_k,
                        &state.recipes,
                        &state.cond_bonus,
                        ch3,
                        &f_ses,
                        &d_res,
                        t_rec9,
                        &q_out,
                        &bs9,
                        state.cfg.unique_condiment,
                    )
                    .0
                } else {
                    0
                };
                s_disk + c_gain
            };

            for _ex_round in 0..2 {
                let mut ex_imp = false;

                // Step A: 100% Exact Full-462-Equip Scoring + 3-Chef Joint Unique Matching + PerRank Cross-Chef Polish!
                if state.cfg.enable_equip {
                    if let Some((ref cur_ev_ref, _, _)) = best_pair {
                        if let Some(eq_ev) = crate::equip_exact::optimize_equips_exact_joint_ex(
                            state,
                            cur_ev_ref,
                            2000,
                            &mut eq_p_buf,
                            equip_whitelist,
                        ) {
                            if eq_ev.grand_total > cur_gt {
                                let (new_c, new_f) = crate::equip_exact::compute_exact_ses_for_team(
                                    state,
                                    team,
                                    &eq_ev.rec9,
                                    eq_ev.equip_ids,
                                );
                                coupled_ses = new_c;
                                for k in 0..3 {
                                    let eid = eq_ev.equip_ids[k];
                                    let copies = if state.cfg.unique_equip && eid >= 0 {
                                        state.equips.iter().find(|e| e.id == eid).map_or(99, |e| e.copies)
                                    } else {
                                        99
                                    };
                                    cur_eq[k] = EquipPick { id: eid, copies, score: 0, se: new_f[k] };
                                }
                                cur_rec9 = eq_ev.rec9;
                                cur_qty9 = eq_ev.qty9;
                                cur_ux = eq_ev.used_x;
                                cur_usuit = eq_ev.used_suit;
                                cur_gt = eq_ev.grand_total;
                                best_pair = Some((eq_ev, new_f, cur_eq));
                                ex_imp = true;
                            }
                        }
                    }
                }

                // Step B: Exact-Objective Cross-Chef Dish Swap (27 swaps -> aligns single-condiment & color-amber synergy!)
                {
                    let mut best_swap: Option<(usize, usize)> = None;
                    for i in 0..9 {
                        for j in (i + 1)..9 {
                            if i / 3 == j / 3 {
                                continue;
                            }
                            cur_rec9.swap(i, j);
                            let gt = eval_exact_fixed(&cur_rec9, &cur_eq, cur_ux, cur_usuit, &mut eq_p_buf);
                            cur_rec9.swap(i, j);
                            if gt > cur_gt {
                                cur_gt = gt;
                                best_swap = Some((i, j));
                            }
                        }
                    }
                    if let Some((bi, bj)) = best_swap {
                        cur_rec9.swap(bi, bj);
                        ex_imp = true;
                    }
                }

                // Step C: Exact-Objective 1-Opt Dish Polish (Top-26 candidates per slot scored by EXACT disk + condiment!)
                {
                    let f_ses = [cur_eq[0].se, cur_eq[1].se, cur_eq[2].se];
                    let ses_ref = [&f_ses[0], &f_ses[1], &f_ses[2]];
                    fill_team_price_matrix(
                        chefs3,
                        ses_ref,
                        &state.recipes,
                        true,
                        enable_disk,
                        enable_cond,
                        &state.best_cond_bonus,
                        disk_lvs,
                        &mut eq_p_buf,
                    );
                    let mut cand_lists: [Vec<(usize, i32)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
                    for k in 0..3 {
                        let elv = disk_max_lv[k]
                            + disk_extra_lv[k]
                            + if cur_usuit[k] == Some(SUIT_ENHANCE) { 2 } else { 0 };
                        let xb = if enable_disk { (cur_ux[k] as i32) * (elv as i32) } else { 0 };
                        let red = &chef_mat_red[k];
                        let row_off = k * r_cnt;
                        let mut list: Vec<(usize, i32)> = Vec::with_capacity(128);
                        for r in 0..r_cnt {
                            let sp = eq_p_buf[row_off + r];
                            if sp <= 0 { continue; }
                            let rar = state.recipes.rarity[r] as usize;
                            let mut cap = state.recipes.base_cap[r] + xb + f_ses[k].self_max_limit[rar] as i32;
                            let ml = state.recipes.mat_len[r] as usize;
                            for j in 0..ml {
                                let mid = state.recipes.mat_ids[r][j] as usize;
                                let mq = if any_mat_red && red[mid] > 0 {
                                    (state.recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                                } else {
                                    state.recipes.mat_qtys[r][j] as i32
                                };
                                let av = state.materials[mid] / mq;
                                if av < cap { cap = av; }
                            }
                            if cap > 0 {
                                list.push((r, sp * cap));
                            }
                        }
                        if list.len() > 20 {
                            list.select_nth_unstable_by(20, |a, b| b.1.cmp(&a.1));
                            list.truncate(20);
                        }
                        list.sort_unstable_by(|a, b| b.1.cmp(&a.1));
                        cand_lists[k] = list;
                    }

                    in_set_buf.fill(0);
                    for &r in &cur_rec9 {
                        in_set_buf[r] = 1;
                    }
                    for slot in 0..9 {
                        let k = slot / 3;
                        let old_r = cur_rec9[slot];
                        in_set_buf[old_r] = 0;
                        let mut best_r: Option<usize> = None;
                        for &(cr, _) in &cand_lists[k] {
                            if in_set_buf[cr] != 0 {
                                continue;
                            }
                            cur_rec9[slot] = cr;
                            let gt = eval_exact_fixed(&cur_rec9, &cur_eq, cur_ux, cur_usuit, &mut eq_p_buf);
                            if gt > cur_gt {
                                cur_gt = gt;
                                best_r = Some(cr);
                            }
                        }
                        if let Some(br) = best_r {
                            cur_rec9[slot] = br;
                            in_set_buf[br] = 1;
                            ex_imp = true;
                        } else {
                            cur_rec9[slot] = old_r;
                            in_set_buf[old_r] = 1;
                        }
                    }
                }

                if ex_imp {
                    // Re-evaluate via full eval_final_from_recipes so 席丰陨/suit/condiment/auras also re-adapt!
                    let rebuilt_eq = if has_any_cond_aura {
                        if let Some((vc, _)) = verify_and_rebuild_auras(&cur_rec9, &cur_qty9, &coupled_ses, &cur_eq) {
                            coupled_ses = vc;
                            let mut re_eq = cur_eq;
                            for k in 0..3 {
                                let eid = cur_eq[k].id;
                                re_eq[k].se = if state.cfg.enable_equip && eid >= 0 {
                                    if let Some(eidx) = state.equips.iter().position(|e| e.id == eid) {
                                        apply_equip_ops(state, &coupled_ses[k], &state.chefs[team[k]], eidx)
                                    } else {
                                        coupled_ses[k]
                                    }
                                } else {
                                    coupled_ses[k]
                                };
                            }
                            re_eq
                        } else {
                            cur_eq
                        }
                    } else {
                        cur_eq
                    };
                    if let Some((new_ev, new_fses, new_eq)) =
                        eval_final_from_recipes(&cur_rec9, &rebuilt_eq, &mut eq_p_buf)
                    {
                        if best_pair.as_ref().map_or(true, |bp| new_ev.grand_total > bp.0.grand_total) {
                            cur_qty9 = new_ev.qty9;
                            cur_ux = new_ev.used_x;
                            cur_usuit = new_ev.used_suit;
                            cur_gt = new_ev.grand_total;
                            cur_eq = new_eq;
                            best_pair = Some((new_ev, new_fses, new_eq));
                        }
                    }
                } else {
                    break;
                }
            }
        }
    }

    let upg_ev = best_pair.map(|(ev, _, _)| ev);
    if run_additive_upgrades && !fast_mode && deep_search && !run_exact_polish {
        (head_ev_snap, upg_ev)
    } else {
        (upg_ev.clone(), upg_ev)
    }
}
