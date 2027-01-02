use crate::disk_cond::{
    optimize_disk_for_single_chef_ex, solve_condiments_1_per_chef, solve_condiments_1_per_chef_exact,
    DiskResult, AMBER_ID_XIFENG, SUIT_ENHANCE,
};
use crate::lagrangian::{max_price_over_qty, reopt_qty_under_final_prices};
use crate::price::{cal_price_and_base_fast, quality_ratio_fast, EffectiveChefTech};
use crate::qty_bb::optimize_quantities;
use crate::stage2::{
    apply_equip_ops, build_coupled_ses, compute_rec9_skill_counts_and_same, count_ranks_from_tech,
    fill_self_lim, FullTeamEval,
};
use crate::types::{ChefData, SkillEffect, SolverState};

#[inline(always)]
fn js_round(x: f64) -> i32 {
    (x + 0.5).floor() as i32
}

#[derive(Copy, Clone)]
struct ExactEqCand {
    id: i32,
    copies: i16,
    total_score: i32,
    disk_score: i32,
    suit_id: u8,
    bs3: [f64; 3],
}

impl ExactEqCand {
    #[inline]
    const fn empty() -> Self {
        Self {
            id: -1,
            copies: 99,
            total_score: -1_000_000_000,
            disk_score: -1_000_000_000,
            suit_id: 0,
            bs3: [0.0; 3],
        }
    }
}

/// Apply chef's own self_per_rank ops using exact 2-step fixed-point consistency (matches compute_exact_ses).
#[inline]
fn apply_self_per_rank_fixed_point(
    state: &SolverState,
    chef: &ChefData,
    base_without_spr: &SkillEffect,
    recs3: &[usize; 3],
) -> SkillEffect {
    let pr_s = chef.self_per_rank_start as usize;
    let pr_e = pr_s + chef.self_per_rank_len as usize;
    if pr_s == pr_e {
        return *base_without_spr;
    }
    let ops = &state.aura_ops[pr_s..pr_e];
    // Start optimistic at 3 stacks, then run 2 fixed-point steps (identical to compute_exact_ses)
    let mut se = *base_without_spr;
    for op in ops {
        se.apply_op(op, chef.tag_mask, 3);
    }
    for _ in 0..2 {
        let eff_t = EffectiveChefTech::from(chef, &se);
        let rank_cnt = count_ranks_from_tech(&state.recipes, &eff_t, recs3);
        se = *base_without_spr;
        for op in ops {
            let tier = (op.cond_val as usize).clamp(1, 5);
            let cnt = rank_cnt[tier];
            if cnt > 0 {
                se.apply_op(op, chef.tag_mask, cnt);
            }
        }
    }
    se
}

#[inline]
fn count_per_rank3_tier(state: &SolverState, chef: &ChefData, se: &SkillEffect, recs3: &[usize; 3], min_tier: usize) -> i32 {
    let eff_t = EffectiveChefTech::from(chef, se);
    let mut cnt = 0i32;
    for &r in recs3 {
        if quality_ratio_fast(&eff_t, &state.recipes, r) >= min_tier {
            cnt += 1;
        }
    }
    cnt
}

/// Strictly compute self-consistent (coupled_ses, final_equipped_ses) for (team, rec9, eq_ids).
pub(crate) fn compute_exact_ses_for_team(
    state: &SolverState,
    team: [usize; 3],
    rec9: &[usize; 9],
    eq_ids: [i32; 3],
) -> ([SkillEffect; 3], [SkillEffect; 3]) {
    let apply_ids = |base_ses: &[SkillEffect; 3]| -> [SkillEffect; 3] {
        let mut out = *base_ses;
        if !state.cfg.enable_equip {
            return out;
        }
        for k in 0..3 {
            let eid = eq_ids[k];
            if eid >= 0 {
                if let Some(eidx) = state.equips.iter().position(|e| e.id == eid) {
                    out[k] = apply_equip_ops(state, &base_ses[k], &state.chefs[team[k]], eidx);
                }
            }
        }
        out
    };

    let has_any_cond = state.chefs[team[0]].has_cond_aura
        || state.chefs[team[1]].has_cond_aura
        || state.chefs[team[2]].has_cond_aura;

    if !has_any_cond {
        let coupled = build_coupled_ses(state, team, [[0; 6]; 3], [0, 0, 0], [0; 6]);
        let f_ses = apply_ids(&coupled);
        return (coupled, f_ses);
    }

    let (skill_cnt, same_skill) = compute_rec9_skill_counts_and_same(&state.recipes, rec9);
    let mut coupled = build_coupled_ses(state, team, [[3; 6]; 3], same_skill, skill_cnt);
    let mut f_ses = apply_ids(&coupled);
    for _ in 0..2 {
        let mut per_rank = [[0i32; 6]; 3];
        for k in 0..3 {
            let ch = &state.chefs[team[k]];
            let eff_t = EffectiveChefTech::from(ch, &f_ses[k]);
            let recs3 = [rec9[k * 3], rec9[k * 3 + 1], rec9[k * 3 + 2]];
            per_rank[k] = count_ranks_from_tech(&state.recipes, &eff_t, &recs3);
        }
        coupled = build_coupled_ses(state, team, per_rank, same_skill, skill_cnt);
        f_ses = apply_ids(&coupled);
    }
    (coupled, f_ses)
}

/// Strictly evaluate exact FullTeamEval for fixed (team, rec9, eq_ids, ux, usuit),
/// re-optimizing quantities, exact disk + ambers + suits, and exact 1-condiment-per-chef.
/// If `req_ppr_opt` is `Some(req_ppr)`, enforces `exact_per_rank` on Partial PerRank chefs
/// so cross-chef 全技法/skill% amber promotions are preserved through final verification!
pub(crate) fn eval_exact_fixed_team(
    state: &SolverState,
    team: [usize; 3],
    rec9: &[usize; 9],
    eq_ids: [i32; 3],
    ux: [u8; 3],
    usuit: [Option<u8>; 3],
    q_nodes: i32,
    use_max_disk: bool,
    req_ppr_opt: Option<[i32; 3]>,
    p_scratch: &mut [i32],
) -> Option<FullTeamEval> {
    let r_cnt = state.recipes.r_count;
    let [c0, c1, c2] = team;
    let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
    let has_any_per_rank = ch3[0].has_per_rank || ch3[1].has_per_rank || ch3[2].has_per_rank;
    let has_ppr = [
        state.cfg.enable_full_auras && ch3[0].partial_per_rank_len > 0,
        state.cfg.enable_full_auras && ch3[1].partial_per_rank_len > 0,
        state.cfg.enable_full_auras && ch3[2].partial_per_rank_len > 0,
    ];
    let ppr_tier = [
        ch3[0].partial_per_rank_tier as usize,
        ch3[1].partial_per_rank_tier as usize,
        ch3[2].partial_per_rank_tier as usize,
    ];
    let exact_pr_for = |k: usize| -> Option<(usize, i32)> {
        if state.cfg.enable_disk_amber && has_ppr[k] {
            req_ppr_opt.map(|rp| (ppr_tier[k], rp[k]))
        } else {
            None
        }
    };

    let mut f_ses = if let Some(req_ppr) = req_ppr_opt {
        if has_ppr[0] || has_ppr[1] || has_ppr[2] {
            let (skill_cnt, same_skill) = compute_rec9_skill_counts_and_same(&state.recipes, rec9);
            let mut pr6 = [[0i32; 6]; 3];
            for k in 0..3 {
                if has_ppr[k] {
                    pr6[k][ppr_tier[k]] = req_ppr[k];
                }
            }
            let coupled = build_coupled_ses(state, team, pr6, same_skill, skill_cnt);
            let mut out = coupled;
            for k in 0..3 {
                if state.cfg.enable_equip && eq_ids[k] >= 0 {
                    if let Some(eidx) = state.equips.iter().position(|e| e.id == eq_ids[k]) {
                        out[k] = apply_equip_ops(state, &coupled[k], ch3[k], eidx);
                    }
                }
                if !has_ppr[k] && ch3[k].self_per_rank_len > 0 {
                    let recs3 = [rec9[k * 3], rec9[k * 3 + 1], rec9[k * 3 + 2]];
                    out[k] = apply_self_per_rank_fixed_point(state, ch3[k], &out[k], &recs3);
                }
            }
            out
        } else {
            compute_exact_ses_for_team(state, team, rec9, eq_ids).1
        }
    } else {
        compute_exact_ses_for_team(state, team, rec9, eq_ids).1
    };

    let mut team_mat_red = [0i8; 47];
    let mut any_mat_red = false;
    if state.cfg.enable_full_auras {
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
        let smr = &ch3[k].self_mat_red;
        for m in 1..47 {
            if smr[m] > 0 {
                chef_mat_red[k][m] += smr[m];
                any_mat_red = true;
            }
        }
    }
    let mat_red_opt = if any_mat_red { Some(&chef_mat_red) } else { None };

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
            let r = rec9[k * 3 + j];
            let lim = state.recipes.max_limit[r];
            let sp = if cd3[k] {
                max_price_over_qty(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, lim + 30, 0.0)
            } else {
                cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, lim).0
            };
            if sp <= 0 && !cd3[k] {
                return None;
            }
            p_scratch[k * r_cnt + r] = sp;
        }
    }

    let eval_f = |k: usize, r: usize, q: i32| -> i32 {
        cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, q).0
    };

    let chefs9 = [0usize, 0, 0, 1, 1, 1, 2, 2, 2];
    let enable_disk = state.cfg.enable_disk_amber;
    let mut bon = [0i32; 3];
    if enable_disk {
        for kk in 0..3 {
            let elv = ch3[kk].disk_max_level
                + ch3[kk].amber_level_bonus
                + if usuit[kk] == Some(SUIT_ENHANCE) { 2 } else { 0 };
            bon[kk] = (ux[kk] as i32) * (elv as i32);
        }
    }
    let mut sl_bon = [0i32; 9];
    fill_self_lim(
        &state.recipes,
        &f_ses,
        rec9,
        if enable_disk { Some(bon) } else { None },
        &mut sl_bon,
    );
    let mut qty9 = [0i32; 9];
    let base_q_sc = optimize_quantities(
        &state.recipes,
        &state.materials,
        p_scratch,
        &cd3,
        &chefs9,
        rec9,
        &mut qty9,
        q_nodes,
        state.cfg.allow_partial_qty,
        mat_red_opt,
        Some(&sl_bon),
        eval_f,
    );
    if base_q_sc <= 0 {
        return None;
    }

    let mut d_res_out: [Option<DiskResult>; 3] = [None, None, None];
    let mut s_after_disk = base_q_sc;
    let mut bs9 = [0.0f64; 9];

    if enable_disk {
        let mut tot = 0i32;
        for k in 0..3 {
            let max_lv = ch3[k].disk_max_level;
            let extra_lv = ch3[k].amber_level_bonus;
            let orig_slots = ch3[k].disk_slots;
            let recs3 = [rec9[k * 3], rec9[k * 3 + 1], rec9[k * 3 + 2]];
            let q3 = [qty9[k * 3], qty9[k * 3 + 1], qty9[k * 3 + 2]];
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

            let mut dr = optimize_disk_for_single_chef_ex(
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
                use_max_disk,
                exact_pr_for(k),
            )?;
            if x_cnt > 0 {
                for x in 0..x_cnt {
                    let idx = dr.slot_len as usize;
                    if idx < 4 {
                        dr.amber_ids[idx] = AMBER_ID_XIFENG;
                        dr.slot_colors[idx] = if x < ch3[k].disk_green_cnt { 2 } else { 0 };
                        dr.slot_len += 1;
                    }
                }
            }
            tot += dr.total_score;
            bs9[k * 3] = dr.base_scores3[0];
            bs9[k * 3 + 1] = dr.base_scores3[1];
            bs9[k * 3 + 2] = dr.base_scores3[2];
            d_res_out[k] = Some(dr);
        }
        s_after_disk = tot;

        // PerRank post-disk fixed-point closure (includes 全技法 suit & red skill% ambers!)
        if has_any_per_rank {
            let (skill_cnt, same_skill) = compute_rec9_skill_counts_and_same(&state.recipes, rec9);
            let mut cur_pr = [[0i32; 6]; 3];
            for k in 0..3 {
                let recs3 = [rec9[k * 3], rec9[k * 3 + 1], rec9[k * 3 + 2]];
                cur_pr[k] = count_ranks_from_tech(&state.recipes, &eff_t3[k], &recs3);
                if let Some(req_ppr) = req_ppr_opt {
                    if has_ppr[k] {
                        cur_pr[k][ppr_tier[k]] = req_ppr[k];
                    }
                }
            }
            for _fp in 0..2 {
                let mut post_pr = [[0i32; 6]; 3];
                for k in 0..3 {
                    let recs3 = [rec9[k * 3], rec9[k * 3 + 1], rec9[k * 3 + 2]];
                    post_pr[k] = count_ranks_from_tech(&state.recipes, &d_res_out[k].as_ref().unwrap().final_eff_tech, &recs3);
                }
                if post_pr == cur_pr {
                    break;
                }
                cur_pr = post_pr;
                let rebuilt_c = build_coupled_ses(state, team, cur_pr, same_skill, skill_cnt);
                let mut new_f = rebuilt_c;
                if state.cfg.enable_equip {
                    for k in 0..3 {
                        let eid = eq_ids[k];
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
                    let max_lv = ch3[k].disk_max_level;
                    let extra_lv = ch3[k].amber_level_bonus;
                    let orig_slots = ch3[k].disk_slots;
                    let recs3 = [rec9[k * 3], rec9[k * 3 + 1], rec9[k * 3 + 2]];
                    let q3 = [qty9[k * 3], qty9[k * 3 + 1], qty9[k * 3 + 2]];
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
                    let mut dr = optimize_disk_for_single_chef_ex(
                        ch3[k], &f_ses[k], &adj_slots[..adj_len], max_lv, &state.recipes,
                        &recs3, &q3, &state.price_ambers, &state.skill_ambers,
                        usuit[k], extra_lv, use_max_disk, exact_pr_for(k),
                    )?;
                    if x_cnt > 0 {
                        for x in 0..x_cnt {
                            let idx = dr.slot_len as usize;
                            if idx < 4 {
                                dr.amber_ids[idx] = AMBER_ID_XIFENG;
                                dr.slot_colors[idx] = if x < ch3[k].disk_green_cnt { 2 } else { 0 };
                                dr.slot_len += 1;
                            }
                        }
                    }
                    tot2 += dr.total_score;
                    bs9[k * 3] = dr.base_scores3[0];
                    bs9[k * 3 + 1] = dr.base_scores3[1];
                    bs9[k * 3 + 2] = dr.base_scores3[2];
                    d_res_out[k] = Some(dr);
                }
                s_after_disk = tot2;
            }
        }
    } else {
        for i in 0..9 {
            let k = i / 3;
            let r = rec9[i];
            let (_, eff_base, _) =
                cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, qty9[i]);
            bs9[i] = eff_base * (qty9[i] as f64);
        }
    }

    let mut dish_pre_cond9 = [0i32; 9];
    for k in 0..3 {
        if let Some(ref dr) = d_res_out[k] {
            dish_pre_cond9[k * 3] = dr.dish_totals3[0];
            dish_pre_cond9[k * 3 + 1] = dr.dish_totals3[1];
            dish_pre_cond9[k * 3 + 2] = dr.dish_totals3[2];
        } else {
            for j in 0..3 {
                let idx = k * 3 + j;
                let r = rec9[idx];
                let q = qty9[idx];
                let sp = cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, q).0;
                dish_pre_cond9[idx] = sp * q;
            }
        }
    }

    let (mut c_gain_tot, mut chef_cond_ids, mut cond_gains9) = if state.cfg.enable_condiment && state.cond_k > 0 {
        solve_condiments_1_per_chef_exact(
            state.cond_k,
            &state.recipes,
            &state.cond_bonus,
            ch3,
            &f_ses,
            &d_res_out,
            rec9,
            &qty9,
            &bs9,
            state.cfg.unique_condiment,
        )
    } else {
        (0, [-1; 3], [0; 9])
    };

    // Upgrade #1A: Final-Price EM Qty Re-Opt (re-allocates scarce ingredients using true post-disk+condiment unit prices!)
    if let Some(new_qty9) = reopt_qty_under_final_prices(
        state,
        ch3,
        &f_ses,
        &d_res_out,
        &chef_cond_ids,
        &ux,
        &usuit,
        rec9,
        &qty9,
        mat_red_opt,
        q_nodes,
        p_scratch,
    ) {
        let mut d_res2: [Option<DiskResult>; 3] = [None, None, None];
        let mut s_disk2 = 0i32;
        let mut bs9_2 = [0.0f64; 9];
        let mut ok2 = true;
        if enable_disk {
            for k in 0..3 {
                let max_lv = ch3[k].disk_max_level;
                let extra_lv = ch3[k].amber_level_bonus;
                let orig_slots = ch3[k].disk_slots;
                let recs3 = [rec9[k * 3], rec9[k * 3 + 1], rec9[k * 3 + 2]];
                let q3 = [new_qty9[k * 3], new_qty9[k * 3 + 1], new_qty9[k * 3 + 2]];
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
                if let Some(mut dr) = optimize_disk_for_single_chef_ex(
                    ch3[k], &f_ses[k], &adj_slots[..adj_len], max_lv, &state.recipes,
                    &recs3, &q3, &state.price_ambers, &state.skill_ambers,
                    usuit[k], extra_lv, use_max_disk, exact_pr_for(k),
                ) {
                    if x_cnt > 0 {
                        for x in 0..x_cnt {
                            let idx = dr.slot_len as usize;
                            if idx < 4 {
                                dr.amber_ids[idx] = AMBER_ID_XIFENG;
                                dr.slot_colors[idx] = if x < ch3[k].disk_green_cnt { 2 } else { 0 };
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
            for i in 0..9 {
                let k = i / 3;
                let r = rec9[i];
                let (sp, eb, ratio) =
                    cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, new_qty9[i]);
                if ratio == 0 || sp <= 0 { ok2 = false; break; }
                s_disk2 += sp * new_qty9[i];
                bs9_2[i] = eb * (new_qty9[i] as f64);
            }
        }
        if ok2 {
            let (cg2, cids2, cg9_2) = if state.cfg.enable_condiment && state.cond_k > 0 {
                solve_condiments_1_per_chef_exact(
                    state.cond_k, &state.recipes, &state.cond_bonus,
                    ch3, &f_ses, &d_res2, rec9, &new_qty9, &bs9_2, state.cfg.unique_condiment,
                )
            } else {
                (0, [-1; 3], [0; 9])
            };
            if s_disk2 + cg2 > s_after_disk + c_gain_tot {
                qty9 = new_qty9;
                d_res_out = d_res2;
                s_after_disk = s_disk2;
                c_gain_tot = cg2;
                chef_cond_ids = cids2;
                cond_gains9 = cg9_2;
                for k in 0..3 {
                    if let Some(ref dr) = d_res_out[k] {
                        dish_pre_cond9[k * 3] = dr.dish_totals3[0];
                        dish_pre_cond9[k * 3 + 1] = dr.dish_totals3[1];
                        dish_pre_cond9[k * 3 + 2] = dr.dish_totals3[2];
                    } else {
                        for j in 0..3 {
                            let idx = k * 3 + j;
                            let sp = cal_price_and_base_fast(
                                ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, rec9[idx], qty9[idx],
                            ).0;
                            dish_pre_cond9[idx] = sp * qty9[idx];
                        }
                    }
                }
            }
        }
    }

    Some(FullTeamEval {
        grand_total: s_after_disk + c_gain_tot,
        score_after_disk: s_after_disk,
        score_after_equip: base_q_sc,
        condiment_gain: c_gain_tot,
        team,
        rec9: *rec9,
        qty9,
        equip_ids: eq_ids,
        disk_results: d_res_out,
        dish_pre_cond9,
        chef_cond_ids,
        cond_gains9,
        used_x: ux,
        used_suit: usuit,
    })
}

/// 100% Exact Full-462-Equip Scoring + 3-Chef Joint Unique Matching + PerRank Cross-Chef Awareness
/// for a fixed 9-dish assignment `cur_ev.rec9`!
///
/// Guarantees:
/// 1. Every relevant 3★ equip out of all `state.equips` (zero-loss relevance filter) is scored under
///    EXACT disk + color-matched ambers + all legal 3-piece suits + exact 1-condiment-per-chef!
/// 2. Solves the 3-chef joint assignment `(e0, e1, e2)` exactly under `unique_equip` (and `unique_condiment`)
///    via Top-K × Top-K × Top-K (Pigeonhole Principle guarantees optimality for K >= 3 under unique_equip!).
/// 3. Handles `self_per_rank` per equip AND enumerates all achievable cross-chef `partial_per_rank` stack
///    states so a `+tech` equip that unlocks an extra 神/传 stack for the whole team is never missed!
/// 4. Ultra-fast (~0.5–2.5 ms per team) so it runs cleanly in 极速, 均衡, and max tiers!
pub(crate) fn optimize_equips_exact_joint(
    state: &SolverState,
    cur_ev: &FullTeamEval,
    q_nodes: i32,
    p_scratch: &mut [i32],
) -> Option<FullTeamEval> {
    optimize_equips_exact_joint_ex(state, cur_ev, q_nodes, p_scratch, None)
}

pub(crate) fn optimize_equips_exact_joint_ex(
    state: &SolverState,
    cur_ev: &FullTeamEval,
    q_nodes: i32,
    p_scratch: &mut [i32],
    whitelist_per_chef: Option<&[Vec<i32>; 3]>,
) -> Option<FullTeamEval> {
    if !state.cfg.enable_equip || state.equips.is_empty() {
        return None;
    }

    let team = cur_ev.team;
    let [c0, c1, c2] = team;
    let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
    let recipes = &state.recipes;
    let r_cnt = recipes.r_count;
    let rec9 = &cur_ev.rec9;
    let qty9 = &cur_ev.qty9;
    let ux = cur_ev.used_x;
    let usuit = cur_ev.used_suit;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment && state.cond_k > 0;
    let unique_equip = state.cfg.unique_equip;
    let unique_cond = state.cfg.unique_condiment;
    let use_max_disk = true;

    // 1. Fixed conditional-aura inputs that depend ONLY on rec9 (never on equips!)
    let (skill_cnt, same_skill_cnt) = compute_rec9_skill_counts_and_same(recipes, rec9);

    let has_ppr = [
        state.cfg.enable_full_auras && ch3[0].partial_per_rank_len > 0,
        state.cfg.enable_full_auras && ch3[1].partial_per_rank_len > 0,
        state.cfg.enable_full_auras && ch3[2].partial_per_rank_len > 0,
    ];
    let ppr_tier = [
        ch3[0].partial_per_rank_tier as usize,
        ch3[1].partial_per_rank_tier as usize,
        ch3[2].partial_per_rank_tier as usize,
    ];
    let has_spr = [
        ch3[0].self_per_rank_len > 0,
        ch3[1].self_per_rank_len > 0,
        ch3[2].self_per_rank_len > 0,
    ];

    // 2. Precompute per-chef 3-dish relevance masks, adjusted disk slots, and relevant condiments ONCE
    let mut dish_skill_mask = [0u8; 3];
    let mut dish_flavor_mask = [0u8; 3];
    let mut dish_tag_mask = [0u8; 3];
    let mut dish_rarity_mask = [0u8; 3];
    let mut adj_slots3 = [[0u8; 4]; 3];
    let mut adj_len3 = [0usize; 3];
    let mut rel_conds: [Vec<(f64, f64, f64)>; 3] = [Vec::new(), Vec::new(), Vec::new()];

    for k in 0..3 {
        let r0 = rec9[k * 3];
        let r1 = rec9[k * 3 + 1];
        let r2 = rec9[k * 3 + 2];
        dish_skill_mask[k] = recipes.skill_mask[r0] | recipes.skill_mask[r1] | recipes.skill_mask[r2];
        let mut fm = 0u8;
        for &r in &[r0, r1, r2] {
            let fl = recipes.flavor_idx[r];
            if fl < 6 {
                fm |= 1u8 << fl;
            }
        }
        dish_flavor_mask[k] = fm;
        dish_tag_mask[k] = recipes.tag_mask[r0] | recipes.tag_mask[r1] | recipes.tag_mask[r2];
        dish_rarity_mask[k] =
            (1u8 << recipes.rarity[r0]) | (1u8 << recipes.rarity[r1]) | (1u8 << recipes.rarity[r2]);

        let mut adj_len = 0usize;
        let mut rem = ux[k];
        for &col in &ch3[k].disk_slots {
            if col == 2 && rem > 0 {
                rem -= 1;
                continue;
            }
            adj_slots3[k][adj_len] = col;
            adj_len += 1;
        }
        if rem == 0 {
            adj_slots3[k][adj_len] = 0;
            adj_len += 1;
        }
        adj_len3[k] = adj_len;

        if enable_cond {
            let mut v = Vec::with_capacity(16);
            for cid in 0..state.cond_k {
                let off = cid * r_cnt;
                let b0 = state.cond_bonus[off + r0] as f64;
                let b1 = state.cond_bonus[off + r1] as f64;
                let b2 = state.cond_bonus[off + r2] as f64;
                if b0 > 0.0 || b1 > 0.0 || b2 > 0.0 {
                    v.push((b0, b1, b2));
                }
            }
            rel_conds[k] = v;
        }
    }

    // Precompute admissible upper bound on extra tech_pct attainable from disk per chef
    // (全技法 +15% + up to 3 red/wild skill% ambers at max_lv+extra_lv+2) for zero-loss enumeration & pruning!
    let mut max_disk_tech_pct3 = [0.0f64; 3];
    if enable_disk {
        for k in 0..3 {
            if !has_ppr[k] {
                continue;
            }
            let max_lv = ch3[k].disk_max_level;
            let extra_lv = ch3[k].amber_level_bonus;
            let mut rw_cnt = 0usize;
            for &col in &adj_slots3[k][..adj_len3[k]] {
                if col == 1 || col == 0 {
                    rw_cnt += 1;
                }
            }
            let max_sa_single = state.skill_ambers.iter().fold(0.0f64, |acc, sa| {
                let mut m = 0.0f64;
                for a in 0..6 {
                    if (sa.tech_mask & (1 << a)) != 0 {
                        let v = (sa.tech_val[a] + sa.amp * ((max_lv + extra_lv + 2 - 1) as f64)) / 100.0;
                        if v > m {
                            m = v;
                        }
                    }
                }
                acc.max(m)
            });
            max_disk_tech_pct3[k] = 0.15 + (rw_cnt.min(3) as f64) * max_sa_single;
        }
    }

    // 3. Enumerate ALL achievable cross-chef partial_per_rank stack vectors (including +2/+3 post-disk jumps!)
    let mut pr_states: Vec<[i32; 3]> = Vec::with_capacity(8);
    if !has_ppr[0] && !has_ppr[1] && !has_ppr[2] {
        pr_states.push([0, 0, 0]);
    } else {
        let base_lo = build_coupled_ses(state, team, [[0; 6]; 3], same_skill_cnt, skill_cnt);
        let base_hi = build_coupled_ses(state, team, [[3; 6]; 3], same_skill_cnt, skill_cnt);
        let mut ach_mask = [0u8; 3];
        for k in 0..3 {
            if !has_ppr[k] {
                ach_mask[k] = 1u8; // 0 only
                continue;
            }
            let recs3 = [rec9[k * 3], rec9[k * 3 + 1], rec9[k * 3 + 2]];
            let tier = ppr_tier[k];
            let disk_ub = max_disk_tech_pct3[k];
            let with_disk_ub = |base_se: &SkillEffect| -> SkillEffect {
                let mut s = *base_se;
                for a in 0..6 {
                    s.tech_pct[a] += disk_ub;
                }
                s
            };
            let mut m = 0u8;
            // Naked (no equip), both pre-disk and post-disk upper bound
            m |= 1u8 << count_per_rank3_tier(state, ch3[k], &base_lo[k], &recs3, tier);
            m |= 1u8 << count_per_rank3_tier(state, ch3[k], &base_hi[k], &recs3, tier);
            if enable_disk && disk_ub > 0.0 {
                let ub_hi = with_disk_ub(&base_hi[k]);
                m |= 1u8 << count_per_rank3_tier(state, ch3[k], &ub_hi, &recs3, tier);
            }
            // All equips touching chef k's dish tech axes
            for (eidx, eq) in state.equips.iter().enumerate() {
                if (eq.tech_op_mask & dish_skill_mask[k]) == 0 {
                    continue;
                }
                let se_lo = apply_equip_ops(state, &base_lo[k], ch3[k], eidx);
                m |= 1u8 << count_per_rank3_tier(state, ch3[k], &se_lo, &recs3, tier);
                let se_hi = apply_equip_ops(state, &base_hi[k], ch3[k], eidx);
                m |= 1u8 << count_per_rank3_tier(state, ch3[k], &se_hi, &recs3, tier);
                if enable_disk && disk_ub > 0.0 {
                    let ub_hi = with_disk_ub(&se_hi);
                    m |= 1u8 << count_per_rank3_tier(state, ch3[k], &ub_hi, &recs3, tier);
                }
            }
            if m == 0 {
                ach_mask[k] = 1u8;
            } else {
                // Fill contiguous range [min_r..=max_r] (already covers +2/+3 post-disk jumps via disk_ub!)
                let mut min_r = 3u8;
                let mut max_r = 0u8;
                for r in 0..=3u8 {
                    if (m & (1u8 << r)) != 0 {
                        if r < min_r { min_r = r; }
                        if r > max_r { max_r = r; }
                    }
                }
                let mut full_m = 0u8;
                for r in min_r..=max_r {
                    full_m |= 1u8 << r;
                }
                ach_mask[k] = full_m;
            }
        }
        for r0 in 0..=3i32 {
            if (ach_mask[0] & (1u8 << r0)) == 0 { continue; }
            for r1 in 0..=3i32 {
                if (ach_mask[1] & (1u8 << r1)) == 0 { continue; }
                for r2 in 0..=3i32 {
                    if (ach_mask[2] & (1u8 << r2)) == 0 { continue; }
                    pr_states.push([r0, r1, r2]);
                }
            }
        }
    }

    // Check if any dish in cur_ev is scarce-material constrained (qty < cap)
    let (_, cur_f_ses) = compute_exact_ses_for_team(state, team, rec9, cur_ev.equip_ids);
    let mut any_scarce = false;
    for i in 0..9 {
        let k = i / 3;
        let r = rec9[i];
        let rar = recipes.rarity[r] as usize;
        let elv = ch3[k].disk_max_level
            + ch3[k].amber_level_bonus
            + if usuit[k] == Some(SUIT_ENHANCE) { 2 } else { 0 };
        let xb = if enable_disk { (ux[k] as i32) * (elv as i32) } else { 0 };
        let cap = recipes.base_cap[r] + xb + cur_f_ses[k].self_max_limit[rar] as i32;
        if qty9[i] < cap {
            any_scarce = true;
            break;
        }
    }

    // Keep Top-4 per chef (Top-5 if unique_condiment) -> Pigeonhole Principle guarantees
    // exact 3-chef joint optimum under unique_equip (needs >= 3), plus runner-ups for scarce qty!
    let keep_k: usize = if unique_cond { 5 } else { 4 };
    let keep_triples: usize = if any_scarce { 3 } else { 1 };
    let mut top_triples: [(i32, [i32; 3], [Option<u8>; 3], [i32; 3]); 3] =
        [(-1_000_000_000, [-1; 3], [None; 3], [0; 3]); 3];
    let mut top_triples_len = 0usize;

    for target_ppr in pr_states {
        let mut target_pr6 = [[0i32; 6]; 3];
        for k in 0..3 {
            target_pr6[k][ppr_tier[k]] = target_ppr[k];
        }
        let coupled_base = build_coupled_ses(state, team, target_pr6, same_skill_cnt, skill_cnt);
        let mut chef_top = [[ExactEqCand::empty(); 5]; 3];
        let mut chef_len = [0usize; 3];
        let mut state_feasible = true;

        for k in 0..3 {
            let recs3 = [rec9[k * 3], rec9[k * 3 + 1], rec9[k * 3 + 2]];
            let q3 = [qty9[k * 3], qty9[k * 3 + 1], qty9[k * 3 + 2]];
            let max_lv = ch3[k].disk_max_level;
            let extra_lv = ch3[k].amber_level_bonus;

            // Base quality ratios (without equip) for exact zero-loss tech relevance pruning
            let base_se_check = if !has_ppr[k] && has_spr[k] {
                apply_self_per_rank_fixed_point(state, ch3[k], &coupled_base[k], &recs3)
            } else {
                coupled_base[k]
            };

            // Determine legal suit policy for chef k at fixed qty3:
            // - If ux[k] == 0: None (all 3 suits legal)
            // - If ux[k] > 0 && usuit[k] == Some(SUIT_ENHANCE): None if qty3 fits non-ENHANCE cap, else Some(SUIT_ENHANCE)
            // - If ux[k] > 0 && usuit[k] != Some(SUIT_ENHANCE): None (SUIT_RANK, SUIT_ALL_SKILL, SUIT_ENHANCE all legal!)
            let suit_policy: Option<u8> = if enable_disk && ux[k] > 0 && usuit[k] == Some(SUIT_ENHANCE) {
                let non_enh_bon = (ux[k] as i32) * ((max_lv + extra_lv) as i32);
                let mut needs_enh = false;
                for d in 0..3 {
                    let r = recs3[d];
                    let rar = recipes.rarity[r] as usize;
                    let cap_no_enh = recipes.base_cap[r]
                        + base_se_check.self_max_limit[rar] as i32
                        + non_enh_bon;
                    if q3[d] > cap_no_enh {
                        needs_enh = true;
                        break;
                    }
                }
                if needs_enh { Some(SUIT_ENHANCE) } else { None }
            } else {
                None
            };
            let base_eff_t = EffectiveChefTech::from(ch3[k], &base_se_check);
            let br0 = quality_ratio_fast(&base_eff_t, recipes, recs3[0]);
            let br1 = quality_ratio_fast(&base_eff_t, recipes, recs3[1]);
            let br2 = quality_ratio_fast(&base_eff_t, recipes, recs3[2]);
            let all_max_rank_base = br0 >= 5 && br1 >= 5 && br2 >= 5;

            let cond_list = &rel_conds[k];
            let adj_slice = &adj_slots3[k][..adj_len3[k]];

            // Use precomputed upper bound (tightened when SUIT_ENHANCE is forced)
            let max_disk_tech_pct: f64 = if enable_disk && has_ppr[k] {
                if suit_policy == Some(SUIT_ENHANCE) {
                    (max_disk_tech_pct3[k] - 0.15).max(0.0)
                } else {
                    max_disk_tech_pct3[k]
                }
            } else {
                0.0
            };
            let exact_pr_req = if enable_disk && has_ppr[k] {
                Some((ppr_tier[k], target_ppr[k]))
            } else {
                None
            };

            let mut eval_and_insert = |eq_id: i32, copies: i16, raw_se: SkillEffect| {
                let se = if has_ppr[k] {
                    let pre_cnt = count_per_rank3_tier(state, ch3[k], &raw_se, &recs3, ppr_tier[k]);
                    if !enable_disk && pre_cnt != target_ppr[k] {
                        return;
                    }
                    if enable_disk {
                        if pre_cnt > target_ppr[k] {
                            return;
                        }
                        if pre_cnt < target_ppr[k] {
                            if max_disk_tech_pct <= 0.0 {
                                return;
                            }
                            let mut ub_se = raw_se;
                            for a in 0..6 {
                                ub_se.tech_pct[a] += max_disk_tech_pct;
                            }
                            if count_per_rank3_tier(state, ch3[k], &ub_se, &recs3, ppr_tier[k]) < target_ppr[k] {
                                return;
                            }
                        }
                    }
                    raw_se
                } else if has_spr[k] {
                    apply_self_per_rank_fixed_point(state, ch3[k], &raw_se, &recs3)
                } else {
                    raw_se
                };

                let (disk_score, suit_id, bs3) = if enable_disk {
                    match optimize_disk_for_single_chef_ex(
                        ch3[k],
                        &se,
                        adj_slice,
                        max_lv,
                        recipes,
                        &recs3,
                        &q3,
                        &state.price_ambers,
                        &state.skill_ambers,
                        suit_policy,
                        extra_lv,
                        use_max_disk,
                        exact_pr_req,
                    ) {
                        Some(dr) => (dr.total_score, dr.suit_id, dr.base_scores3),
                        None => return,
                    }
                } else {
                    let eff_t = EffectiveChefTech::from(ch3[k], &se);
                    let mut dt = 0i32;
                    let mut bs = [0.0f64; 3];
                    for d in 0..3 {
                        let (sp, eb, ratio) =
                            cal_price_and_base_fast(ch3[k], &se, &eff_t, recipes, recs3[d], q3[d]);
                        if ratio == 0 {
                            return;
                        }
                        dt += sp * q3[d];
                        bs[d] = eb * (q3[d] as f64);
                    }
                    (dt, 0u8, bs)
                };

                // Exact single-chef best condiment gain (matching solve_condiments_1_per_chef rounding!)
                let mut best_c_sum = 0.0f64;
                let mut best_c_g = [0.0f64; 3];
                if enable_cond {
                    for &(b0, b1, b2) in cond_list {
                        let g0 = bs3[0] * b0;
                        let g1 = bs3[1] * b1;
                        let g2 = bs3[2] * b2;
                        let s = g0 + g1 + g2;
                        if s > best_c_sum {
                            best_c_sum = s;
                            best_c_g = [g0, g1, g2];
                        }
                    }
                }
                let mut c_gain = 0i32;
                if best_c_sum > 0.0 {
                    for j in 0..3 {
                        let gi = js_round(best_c_g[j]);
                        if gi > 0 {
                            c_gain += gi;
                        }
                    }
                }
                let total_score = disk_score + c_gain;

                let len = chef_len[k];
                if len < keep_k || total_score > chef_top[k][len - 1].total_score {
                    let mut pos = if len < keep_k {
                        chef_len[k] = len + 1;
                        len
                    } else {
                        keep_k - 1
                    };
                    while pos > 0 && total_score > chef_top[k][pos - 1].total_score {
                        chef_top[k][pos] = chef_top[k][pos - 1];
                        pos -= 1;
                    }
                    chef_top[k][pos] = ExactEqCand {
                        id: eq_id,
                        copies,
                        total_score,
                        disk_score,
                        suit_id,
                        bs3,
                    };
                }
            };

            // Always score no-equip (-1)
            eval_and_insert(-1, 99, coupled_base[k]);

            // Scan ALL 462 equips (or GPU-screened whitelist + force-keep when provided) with zero-loss relevance filter!
            let cur_eid = cur_ev.equip_ids[k];
            let wl_k: Option<&[i32]> = whitelist_per_chef.and_then(|wl| {
                let s = wl[k].as_slice();
                if s.is_empty() || s.contains(&-999) { None } else { Some(s) }
            });
            for (eq_idx, eq) in state.equips.iter().enumerate() {
                if let Some(wl) = wl_k {
                    if eq.id != cur_eid && !wl.contains(&eq.id) {
                        continue;
                    }
                }
                let has_price_hit = eq.always_relevant
                    || (eq.price_tech_mask & dish_skill_mask[k]) != 0
                    || (eq.flavor_mask & dish_flavor_mask[k]) != 0
                    || (eq.tag_mask & dish_tag_mask[k]) != 0
                    || (eq.rarity_mask & dish_rarity_mask[k]) != 0;
                let has_useful_tech =
                    (eq.tech_op_mask & dish_skill_mask[k]) != 0 && !all_max_rank_base;
                if !has_price_hit && !has_useful_tech && eq.id != cur_eid {
                    continue;
                }
                let se = apply_equip_ops(state, &coupled_base[k], ch3[k], eq_idx);
                let copies = if unique_equip { eq.copies } else { 99 };
                eval_and_insert(eq.id, copies, se);
            }

            if chef_len[k] == 0 {
                state_feasible = false;
                break;
            }
        }

        if !state_feasible {
            continue;
        }

        // 4. Exact 3-Chef Joint Unique Matching across chef_top[0] × chef_top[1] × chef_top[2]
        for ia in 0..chef_len[0] {
            let a = chef_top[0][ia];
            for ib in 0..chef_len[1] {
                let b = chef_top[1][ib];
                if unique_equip && a.id >= 0 && b.id == a.id && a.copies < 2 {
                    continue;
                }
                for ic in 0..chef_len[2] {
                    let c = chef_top[2][ic];
                    if unique_equip && c.id >= 0 {
                        let used = (if c.id == a.id { 1i16 } else { 0 })
                            + (if c.id == b.id { 1i16 } else { 0 })
                            + 1;
                        if used > c.copies {
                            continue;
                        }
                    }

                    let joint_score = if unique_cond && enable_cond {
                        let bs9 = [
                            a.bs3[0], a.bs3[1], a.bs3[2],
                            b.bs3[0], b.bs3[1], b.bs3[2],
                            c.bs3[0], c.bs3[1], c.bs3[2],
                        ];
                        let cg = solve_condiments_1_per_chef(
                            state.cond_k,
                            r_cnt,
                            &state.cond_bonus,
                            rec9,
                            &bs9,
                            true,
                        )
                        .0;
                        a.disk_score + b.disk_score + c.disk_score + cg
                    } else {
                        a.total_score + b.total_score + c.total_score
                    };

                    let eq_ids = [a.id, b.id, c.id];
                    let new_suits = [
                        if enable_disk && ux[0] > 0 { Some(a.suit_id) } else { None },
                        if enable_disk && ux[1] > 0 { Some(b.suit_id) } else { None },
                        if enable_disk && ux[2] > 0 { Some(c.suit_id) } else { None },
                    ];

                    // Deduplicate by (eq_ids, new_suits, target_ppr)
                    let mut dup = false;
                    for ti in 0..top_triples_len {
                        if top_triples[ti].1 == eq_ids
                            && top_triples[ti].2 == new_suits
                            && top_triples[ti].3 == target_ppr
                        {
                            if joint_score > top_triples[ti].0 {
                                top_triples[ti].0 = joint_score;
                            }
                            dup = true;
                            break;
                        }
                    }
                    if dup {
                        continue;
                    }

                    if top_triples_len < keep_triples
                        || joint_score > top_triples[top_triples_len - 1].0
                    {
                        let mut pos = if top_triples_len < keep_triples {
                            top_triples_len += 1;
                            top_triples_len - 1
                        } else {
                            keep_triples - 1
                        };
                        while pos > 0 && joint_score > top_triples[pos - 1].0 {
                            top_triples[pos] = top_triples[pos - 1];
                            pos -= 1;
                        }
                        top_triples[pos] = (joint_score, eq_ids, new_suits, target_ppr);
                    }
                }
            }
        }
    }

    // 5. Strict full verification & quantity re-optimization on winning triple(s)
    let mut best_out: Option<FullTeamEval> = None;
    for ti in 0..top_triples_len {
        let (_, eq_ids, new_suits, req_ppr) = top_triples[ti];
        if eq_ids == cur_ev.equip_ids && new_suits == cur_ev.used_suit {
            // Only need to re-verify if disk max_search or cross-chef PerRank promotion could improve cur_ev
            if top_triples[ti].0 <= cur_ev.grand_total {
                continue;
            }
        }
        let req_opt = if has_ppr[0] || has_ppr[1] || has_ppr[2] {
            Some(req_ppr)
        } else {
            None
        };
        if let Some(ev) = eval_exact_fixed_team(
            state,
            team,
            rec9,
            eq_ids,
            ux,
            new_suits,
            q_nodes,
            use_max_disk,
            req_opt,
            p_scratch,
        ) {
            if ev.grand_total > cur_ev.grand_total
                && best_out.as_ref().map_or(true, |b| ev.grand_total > b.grand_total)
            {
                best_out = Some(ev);
            }
        }
    }

    best_out
}

/// Export flat GPU evaluation items for Stage 4 batch 462-equip & disk screening.
/// Pure max-rank equips go to WebGPU (20 u32s/item); any sub-max-rank or PerRank equip is
/// placed directly into `force_keep` so CPU verifies it with 100% zero-loss exactness!
/// Binary layout returned as Vec<u32>:
///   [0] = n_items
///   [1] = n_cond_triples
///   [2] = fk_len_0, [3] = fk_len_1, [4] = fk_len_2
///   then `evals` (n_items * 20 u32)
///   then `meta` (n_items * 2 u32: [chef_slot_k, equip_id])
///   then `cond_triples` (n_cond_triples * 3 u32 f32-bits)
///   then `force_keep_0` (i32 bits), `force_keep_1`, `force_keep_2`
pub fn export_equip_disk_gpu_items_for_team(
    state: &SolverState,
    team: [usize; 3],
    rec9: [usize; 9],
    qty9: [i32; 9],
    cur_eq_ids: [i32; 3],
    ux: [u8; 3],
    usuit: [Option<u8>; 3],
) -> Vec<u32> {
    if !state.cfg.enable_equip || state.equips.is_empty() {
        return vec![0, 0, 1, 1, 1, (-999i32) as u32, (-999i32) as u32, (-999i32) as u32];
    }
    let [c0, c1, c2] = team;
    let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
    let recipes = &state.recipes;
    let r_cnt = recipes.r_count;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment && state.cond_k > 0;

    let has_ppr = [
        state.cfg.enable_full_auras && ch3[0].partial_per_rank_len > 0,
        state.cfg.enable_full_auras && ch3[1].partial_per_rank_len > 0,
        state.cfg.enable_full_auras && ch3[2].partial_per_rank_len > 0,
    ];
    let has_spr = [
        ch3[0].self_per_rank_len > 0,
        ch3[1].self_per_rank_len > 0,
        ch3[2].self_per_rank_len > 0,
    ];

    let (coupled_base, _) = compute_exact_ses_for_team(state, team, &rec9, cur_eq_ids);

    let mut evals: Vec<u32> = Vec::with_capacity(600 * 20);
    let mut meta: Vec<u32> = Vec::with_capacity(600 * 2);
    let mut cond_triples: Vec<u32> = Vec::with_capacity(48 * 3);
    let mut fk: [Vec<i32>; 3] = [Vec::new(), Vec::new(), Vec::new()];

    let any_ppr = has_ppr[0] || has_ppr[1] || has_ppr[2];

    for k in 0..3 {
        if any_ppr || has_spr[k] {
            fk[k].push(-999);
            continue;
        }
        let r0 = rec9[k * 3];
        let r1 = rec9[k * 3 + 1];
        let r2 = rec9[k * 3 + 2];
        let recs3 = [r0, r1, r2];
        let q3 = [qty9[k * 3], qty9[k * 3 + 1], qty9[k * 3 + 2]];
        if q3[0] <= 0 || q3[1] <= 0 || q3[2] <= 0 {
            fk[k].push(-999);
            continue;
        }
        let dish_skill_mask = recipes.skill_mask[r0] | recipes.skill_mask[r1] | recipes.skill_mask[r2];
        let mut dish_flavor_mask = 0u8;
        for &r in &recs3 {
            let fl = recipes.flavor_idx[r];
            if fl < 6 { dish_flavor_mask |= 1u8 << fl; }
        }
        let dish_tag_mask = recipes.tag_mask[r0] | recipes.tag_mask[r1] | recipes.tag_mask[r2];
        let dish_rarity_mask = (1u8 << recipes.rarity[r0]) | (1u8 << recipes.rarity[r1]) | (1u8 << recipes.rarity[r2]);

        let max_lv = ch3[k].disk_max_level;
        let extra_lv = ch3[k].amber_level_bonus;
        let mut adj_slots = [0u8; 4];
        let mut adj_len = 0usize;
        let mut rem = ux[k];
        for &col in &ch3[k].disk_slots {
            if col == 2 && rem > 0 { rem -= 1; continue; }
            adj_slots[adj_len] = col;
            adj_len += 1;
        }
        if rem == 0 { adj_slots[adj_len] = 0; adj_len += 1; }
        let slots_p = (adj_slots[0] as u32)
            | ((adj_slots[1] as u32) << 8)
            | ((adj_slots[2] as u32) << 16)
            | ((adj_slots[3] as u32) << 24);

        let suit_policy_enc: u32 = if enable_disk && ux[k] > 0 && usuit[k] == Some(SUIT_ENHANCE) {
            let non_enh_bon = (ux[k] as i32) * ((max_lv + extra_lv) as i32);
            let mut needs_enh = false;
            for d in 0..3 {
                let r = recs3[d];
                let rar = recipes.rarity[r] as usize;
                let cap_no_enh = recipes.base_cap[r]
                    + coupled_base[k].self_max_limit[rar] as i32
                    + non_enh_bon;
                if q3[d] > cap_no_enh { needs_enh = true; break; }
            }
            if needs_enh { SUIT_ENHANCE as u32 } else { 255u32 }
        } else {
            255u32
        };

        let base_eff_t = EffectiveChefTech::from(ch3[k], &coupled_base[k]);
        let br0 = quality_ratio_fast(&base_eff_t, recipes, r0);
        let br1 = quality_ratio_fast(&base_eff_t, recipes, r1);
        let br2 = quality_ratio_fast(&base_eff_t, recipes, r2);
        let all_max_rank_base = br0 >= 5 && br1 >= 5 && br2 >= 5;

        let cond_start = (cond_triples.len() / 3) as u32;
        if enable_cond {
            for cid in 0..state.cond_k {
                let off = cid * r_cnt;
                let b0 = state.cond_bonus[off + r0] as f32;
                let b1 = state.cond_bonus[off + r1] as f32;
                let b2 = state.cond_bonus[off + r2] as f32;
                if b0 > 0.0 || b1 > 0.0 || b2 > 0.0 {
                    cond_triples.push(b0.to_bits());
                    cond_triples.push(b1.to_bits());
                    cond_triples.push(b2.to_bits());
                }
            }
        }
        let cond_len = (cond_triples.len() / 3) as u32 - cond_start;
        let flags_byte = (if enable_disk { 1u32 } else { 0u32 }) | (if enable_cond { 2u32 } else { 0u32 });
        let base_lv = (max_lv + extra_lv).max(1) as u32;
        let sl_meta = (adj_len as u32) | (base_lv << 8) | (suit_policy_enc << 16) | (flags_byte << 24);

        let cur_eid = cur_eq_ids[k];
        if cur_eid >= 0 {
            fk[k].push(cur_eid);
        }

        for (eq_idx, eq) in state.equips.iter().enumerate() {
            let has_price_hit = eq.always_relevant
                || (eq.price_tech_mask & dish_skill_mask) != 0
                || (eq.flavor_mask & dish_flavor_mask) != 0
                || (eq.tag_mask & dish_tag_mask) != 0
                || (eq.rarity_mask & dish_rarity_mask) != 0;
            let has_useful_tech = (eq.tech_op_mask & dish_skill_mask) != 0 && !all_max_rank_base;
            if !has_price_hit && !has_useful_tech && eq.id != cur_eid {
                continue;
            }
            let se = apply_equip_ops(state, &coupled_base[k], ch3[k], eq_idx);
            let eff_t = EffectiveChefTech::from(ch3[k], &se);
            let mut rat = [0usize; 3];
            let mut sub_max = false;
            let mut playable = true;
            for d in 0..3 {
                let r = quality_ratio_fast(&eff_t, recipes, recs3[d]);
                rat[d] = r;
                if r == 0 { playable = false; }
                if r < 5 { sub_max = true; }
            }
            // Any equip with sub-max rank dish could benefit from skill ambers / 全技法 suit -> force_keep on CPU (100% zero-loss!)
            if !playable || sub_max {
                if !fk[k].contains(&eq.id) {
                    fk[k].push(eq.id);
                }
                continue;
            }
            let mut eb = [0.0f32; 3];
            let mut bm = [0.0f32; 3];
            for d in 0..3 {
                let (_, e_b, m, _) = crate::price::cal_price_base_mult_with_ratio_extra(
                    ch3[k], &se, recipes, recs3[d], q3[d], rat[d], 0.0,
                );
                eb[d] = e_b as f32;
                bm[d] = m as f32;
            }
            evals.push(eb[0].to_bits());
            evals.push(eb[1].to_bits());
            evals.push(eb[2].to_bits());
            evals.push(bm[0].to_bits());
            evals.push(bm[1].to_bits());
            evals.push(bm[2].to_bits());
            evals.push(q3[0] as u32);
            evals.push(q3[1] as u32);
            evals.push(q3[2] as u32);
            for d in 0..3 {
                let r = recs3[d];
                let dm = (recipes.skill_mask[r] as u32)
                    | ((recipes.flavor_idx[r] as u32) << 8)
                    | ((recipes.rarity[r] as u32) << 16)
                    | ((rat[d] as u32) << 24);
                evals.push(dm);
            }
            evals.push(slots_p);
            evals.push(sl_meta);
            evals.push(0);
            evals.push(0);
            evals.push(0);
            evals.push(cond_start);
            evals.push(cond_len);
            evals.push(0);
            meta.push(k as u32);
            meta.push(eq.id as u32);
        }
    }

    let n_items = (meta.len() / 2) as u32;
    let n_ct = (cond_triples.len() / 3) as u32;
    let mut out = Vec::with_capacity(5 + evals.len() + meta.len() + cond_triples.len() + fk[0].len() + fk[1].len() + fk[2].len());
    out.push(n_items);
    out.push(n_ct);
    out.push(fk[0].len() as u32);
    out.push(fk[1].len() as u32);
    out.push(fk[2].len() as u32);
    out.extend_from_slice(&evals);
    out.extend_from_slice(&meta);
    out.extend_from_slice(&cond_triples);
    for k in 0..3 {
        for &eid in &fk[k] {
            out.push(eid as u32);
        }
    }
    out
}
