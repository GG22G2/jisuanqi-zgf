use crate::disk_cond::{
    optimize_disk_for_single_chef, solve_condiments_1_per_chef_exact, DiskResult, AMBER_ID_XIFENG,
    SUIT_ALL_SKILL, SUIT_ENHANCE, SUIT_RANK,
};
use crate::equip_exact::optimize_equips_exact_joint;
use crate::lagrangian::{
    build_exact_final_price_matrix, cap_aware_280_candidates, max_price_over_qty,
    reopt_qty_under_final_prices, solve_lagrangian_beam_9,
};
use crate::price::{
    cal_full_proxy_single_price_fast, cal_price_and_base_fast, fill_team_price_matrix,
    EffectiveChefTech,
};
use crate::qty_bb::{
    best_assign_9_to_3_chefs, fast_can_beat_target_ex, optimize_quantities, PARTITIONS_280, PERMS_6,
};
use crate::stage2::{
    apply_equip_ops, build_coupled_ses, compute_rec9_skill_counts_and_same, count_ranks_from_tech,
    evaluate_full_team_base, evaluate_full_team_ex, fill_self_lim, pick_equips, FullTeamEval,
};
use crate::types::{
    SkillEffect, SolverState, OP_BASE_FLAVOR, OP_BASE_PRICE_ABS, OP_BASE_PRICE_PCT,
    OP_BASE_RARITY_ABS, OP_BASE_RARITY_PCT, OP_BASE_TECH, OP_RARITY_PCT, OP_SELF_MAX_LIMIT,
    OP_TECH_ADD, OP_TECH_PCT, OP_USE_FLAVOR, OP_USE_TECH,
};

struct UltraTeam {
    team: [usize; 3],
    disk_max_lv: [i16; 3],
    disk_extra_lv: [i16; 3],
    disk_green_cnt: [u8; 3],
    disk_slots3: [[u8; 3]; 3],
    disk_lvs: [i16; 3],
    chef_mat_red: [[i8; 47]; 3],
    any_mat_red: bool,
    has_any_cond_aura: bool,
    r_cnt: usize,
}

impl UltraTeam {
    fn new(state: &SolverState, team: [usize; 3]) -> Self {
        let [c0, c1, c2] = team;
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
            let smr = &state.chefs[team[k]].self_mat_red;
            for m in 1..47 {
                if smr[m] > 0 {
                    chef_mat_red[k][m] += smr[m];
                    any_mat_red = true;
                }
            }
        }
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
        let has_any_cond_aura =
            state.chefs[c0].has_cond_aura || state.chefs[c1].has_cond_aura || state.chefs[c2].has_cond_aura;
        Self {
            team,
            disk_max_lv,
            disk_extra_lv,
            disk_green_cnt,
            disk_slots3,
            disk_lvs,
            chef_mat_red,
            any_mat_red,
            has_any_cond_aura,
            r_cnt: state.recipes.r_count,
        }
    }

    #[inline]
    fn mat_red_opt(&self) -> Option<&[[i8; 47]; 3]> {
        if self.any_mat_red {
            Some(&self.chef_mat_red)
        } else {
            None
        }
    }

    fn apply_equip_ids(&self, state: &SolverState, base_ses: &[SkillEffect; 3], eq_ids: [i32; 3]) -> [SkillEffect; 3] {
        let mut out = *base_ses;
        if !state.cfg.enable_equip {
            return out;
        }
        for k in 0..3 {
            let eid = eq_ids[k];
            if eid >= 0 {
                if let Some(eidx) = state.equips.iter().position(|e| e.id == eid) {
                    out[k] = apply_equip_ops(state, &base_ses[k], &state.chefs[self.team[k]], eidx);
                }
            }
        }
        out
    }

    /// Strictly compute coupled SkillEffects + equipped SkillEffects for (rec9, eq_ids).
    fn compute_exact_ses(&self, state: &SolverState, rec9: &[usize; 9], eq_ids: [i32; 3]) -> ([SkillEffect; 3], [SkillEffect; 3]) {
        if !self.has_any_cond_aura {
            let coupled = build_coupled_ses(state, self.team, [[0; 6]; 3], [0, 0, 0], [0; 6]);
            let f_ses = self.apply_equip_ids(state, &coupled, eq_ids);
            return (coupled, f_ses);
        }
        let (skill_cnt, same_skill) = compute_rec9_skill_counts_and_same(&state.recipes, rec9);
        let mut coupled = build_coupled_ses(state, self.team, [[3; 6]; 3], same_skill, skill_cnt);
        let mut f_ses = self.apply_equip_ids(state, &coupled, eq_ids);
        // 2-step fixed-point verification so conditional triggers are 100% self-consistent
        for _ in 0..2 {
            let mut per_rank = [[0i32; 6]; 3];
            for k in 0..3 {
                let ch = &state.chefs[self.team[k]];
                let eff_t = EffectiveChefTech::from(ch, &f_ses[k]);
                let recs3 = [rec9[k * 3], rec9[k * 3 + 1], rec9[k * 3 + 2]];
                per_rank[k] = count_ranks_from_tech(&state.recipes, &eff_t, &recs3);
            }
            coupled = build_coupled_ses(state, self.team, per_rank, same_skill, skill_cnt);
            f_ses = self.apply_equip_ids(state, &coupled, eq_ids);
        }
        (coupled, f_ses)
    }

    /// Evaluate exact FullTeamEval for fixed (rec9, eq_ids, ux, usuit).
    fn eval_exact_fixed_full(
        &self,
        state: &SolverState,
        rec9: &[usize; 9],
        eq_ids: [i32; 3],
        ux: [u8; 3],
        usuit: [Option<u8>; 3],
        q_nodes: i32,
        p_scratch: &mut [i32],
    ) -> Option<FullTeamEval> {
        let (_, f_ses) = self.compute_exact_ses(state, rec9, eq_ids);
        self.eval_exact_with_ses(state, rec9, eq_ids, &f_ses, ux, usuit, q_nodes, p_scratch)
    }

    fn eval_exact_with_ses(
        &self,
        state: &SolverState,
        rec9: &[usize; 9],
        eq_ids: [i32; 3],
        init_f_ses: &[SkillEffect; 3],
        ux: [u8; 3],
        usuit: [Option<u8>; 3],
        q_nodes: i32,
        p_scratch: &mut [i32],
    ) -> Option<FullTeamEval> {
        let mut f_ses = *init_f_ses;
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let has_any_per_rank = ch3[0].has_per_rank || ch3[1].has_per_rank || ch3[2].has_per_rank;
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
                p_scratch[k * self.r_cnt + r] = sp;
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
                let elv = self.disk_max_lv[kk]
                    + self.disk_extra_lv[kk]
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
            self.mat_red_opt(),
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
                let max_lv = self.disk_max_lv[k];
                let extra_lv = self.disk_extra_lv[k];
                let orig_slots = self.disk_slots3[k];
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
                    usuit[k],
                    extra_lv,
                    true,
                )?;
                if x_cnt > 0 {
                    for x in 0..x_cnt {
                        let idx = dr.slot_len as usize;
                        if idx < 4 {
                            dr.amber_ids[idx] = AMBER_ID_XIFENG;
                            dr.slot_colors[idx] = if x < self.disk_green_cnt[k] { 2 } else { 0 };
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
                    let rebuilt_c = build_coupled_ses(state, self.team, cur_pr, same_skill, skill_cnt);
                    f_ses = self.apply_equip_ids(state, &rebuilt_c, eq_ids);
                    let mut tot2 = 0i32;
                    for k in 0..3 {
                        let max_lv = self.disk_max_lv[k];
                        let extra_lv = self.disk_extra_lv[k];
                        let orig_slots = self.disk_slots3[k];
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
                        let mut dr = optimize_disk_for_single_chef(
                            ch3[k], &f_ses[k], &adj_slots[..adj_len], max_lv, &state.recipes,
                            &recs3, &q3, &state.price_ambers, &state.skill_ambers,
                            usuit[k], extra_lv, true,
                        )?;
                        if x_cnt > 0 {
                            for x in 0..x_cnt {
                                let idx = dr.slot_len as usize;
                                if idx < 4 {
                                    dr.amber_ids[idx] = AMBER_ID_XIFENG;
                                    dr.slot_colors[idx] = if x < self.disk_green_cnt[k] { 2 } else { 0 };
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
            self.mat_red_opt(),
            q_nodes,
            p_scratch,
        ) {
            let mut d_res2: [Option<DiskResult>; 3] = [None, None, None];
            let mut s_disk2 = 0i32;
            let mut bs9_2 = [0.0f64; 9];
            let mut ok2 = true;
            if enable_disk {
                for k in 0..3 {
                    let max_lv = self.disk_max_lv[k];
                    let extra_lv = self.disk_extra_lv[k];
                    let orig_slots = self.disk_slots3[k];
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
                    if let Some(mut dr) = optimize_disk_for_single_chef(
                        ch3[k], &f_ses[k], &adj_slots[..adj_len], max_lv, &state.recipes,
                        &recs3, &q3, &state.price_ambers, &state.skill_ambers,
                        usuit[k], extra_lv, true,
                    ) {
                        if x_cnt > 0 {
                            for x in 0..x_cnt {
                                let idx = dr.slot_len as usize;
                                if idx < 4 {
                                    dr.amber_ids[idx] = AMBER_ID_XIFENG;
                                    dr.slot_colors[idx] = if x < self.disk_green_cnt[k] { 2 } else { 0 };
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
                    let (sp, eb, ratio) = cal_price_and_base_fast(
                        ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, new_qty9[i],
                    );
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
            team: self.team,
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

    /// Upgrade #6: EXHAUSTIVE 3-chef (x0, x1, x2) 席丰陨 + suit enumeration!
    fn eval_exhaustive_x(
        &self,
        state: &SolverState,
        rec9: &[usize; 9],
        eq_ids: [i32; 3],
        q_nodes: i32,
        p_scratch: &mut [i32],
    ) -> Option<FullTeamEval> {
        let (_, f_ses) = self.compute_exact_ses(state, rec9, eq_ids);
        if !state.cfg.enable_disk_amber {
            return self.eval_exact_with_ses(state, rec9, eq_ids, &f_ses, [0, 0, 0], [None, None, None], q_nodes, p_scratch);
        }

        let max_x0 = self.disk_green_cnt[0] + 1;
        let max_x1 = self.disk_green_cnt[1] + 1;
        let max_x2 = self.disk_green_cnt[2] + 1;

        // Phase 1: Exhaustively score ALL (x0, x1, x2) triples under BOTH SUIT_RANK and SUIT_ENHANCE
        // (keeps Top-6 by SUIT_RANK + Top-4 by SUIT_ENHANCE deduplicated so high-x 强化玉 never gets pruned!)
        let mut best_ev: Option<FullTeamEval> = None;
        let mut top_rank: [([u8; 3], i32); 6] = [([0, 0, 0], -1); 6];
        let mut tr_len = 0usize;
        let mut top_enh: [([u8; 3], i32); 4] = [([0, 0, 0], -1); 4];
        let mut te_len = 0usize;

        for x0 in 0..=max_x0 {
            let s0r = if x0 == 0 { None } else { Some(SUIT_RANK) };
            let s0e = if x0 == 0 { None } else { Some(SUIT_ENHANCE) };
            for x1 in 0..=max_x1 {
                let s1r = if x1 == 0 { None } else { Some(SUIT_RANK) };
                let s1e = if x1 == 0 { None } else { Some(SUIT_ENHANCE) };
                for x2 in 0..=max_x2 {
                    let s2r = if x2 == 0 { None } else { Some(SUIT_RANK) };
                    let s2e = if x2 == 0 { None } else { Some(SUIT_ENHANCE) };
                    let ux = [x0, x1, x2];
                    if let Some(ev) = self.eval_exact_with_ses(state, rec9, eq_ids, &f_ses, ux, [s0r, s1r, s2r], q_nodes, p_scratch) {
                        let gt = ev.grand_total;
                        if best_ev.as_ref().map_or(true, |b| gt > b.grand_total) {
                            best_ev = Some(ev);
                        }
                        if tr_len < 6 || gt > top_rank[tr_len - 1].1 {
                            let mut pos = if tr_len < 6 { tr_len += 1; tr_len - 1 } else { 5 };
                            while pos > 0 && gt > top_rank[pos - 1].1 {
                                top_rank[pos] = top_rank[pos - 1];
                                pos -= 1;
                            }
                            top_rank[pos] = (ux, gt);
                        }
                    }
                    if x0 + x1 + x2 > 0 {
                        if let Some(ev) = self.eval_exact_with_ses(state, rec9, eq_ids, &f_ses, ux, [s0e, s1e, s2e], q_nodes, p_scratch) {
                            let gt = ev.grand_total;
                            if best_ev.as_ref().map_or(true, |b| gt > b.grand_total) {
                                best_ev = Some(ev);
                            }
                            if te_len < 4 || gt > top_enh[te_len - 1].1 {
                                let mut pos = if te_len < 4 { te_len += 1; te_len - 1 } else { 3 };
                                while pos > 0 && gt > top_enh[pos - 1].1 {
                                    top_enh[pos] = top_enh[pos - 1];
                                    pos -= 1;
                                }
                                top_enh[pos] = (ux, gt);
                            }
                        }
                    }
                }
            }
        }

        let mut merged_ux: [[u8; 3]; 10] = [[0, 0, 0]; 10];
        let mut merged_len = 0usize;
        for i in 0..tr_len {
            merged_ux[merged_len] = top_rank[i].0;
            merged_len += 1;
        }
        for i in 0..te_len {
            let ux = top_enh[i].0;
            if !merged_ux[..merged_len].contains(&ux) {
                merged_ux[merged_len] = ux;
                merged_len += 1;
            }
        }

        // Phase 2: For the merged Top-(6+4) (x0, x1, x2) triples, test ALL suit combinations!
        for ti in 0..merged_len {
            let ux = merged_ux[ti];
            if ux[0] + ux[1] + ux[2] == 0 {
                continue;
            }
            let opts0: &[Option<u8>] = if ux[0] == 0 { &[None] } else { &[Some(SUIT_RANK), Some(SUIT_ENHANCE), Some(SUIT_ALL_SKILL)] };
            let opts1: &[Option<u8>] = if ux[1] == 0 { &[None] } else { &[Some(SUIT_RANK), Some(SUIT_ENHANCE), Some(SUIT_ALL_SKILL)] };
            let opts2: &[Option<u8>] = if ux[2] == 0 { &[None] } else { &[Some(SUIT_RANK), Some(SUIT_ENHANCE), Some(SUIT_ALL_SKILL)] };
            for &s0 in opts0 {
                for &s1 in opts1 {
                    for &s2 in opts2 {
                        let all_rank = (ux[0] == 0 || s0 == Some(SUIT_RANK))
                            && (ux[1] == 0 || s1 == Some(SUIT_RANK))
                            && (ux[2] == 0 || s2 == Some(SUIT_RANK));
                        let all_enh = (ux[0] == 0 || s0 == Some(SUIT_ENHANCE))
                            && (ux[1] == 0 || s1 == Some(SUIT_ENHANCE))
                            && (ux[2] == 0 || s2 == Some(SUIT_ENHANCE));
                        if all_rank || all_enh {
                            continue; // already tested in Phase 1
                        }
                        if let Some(ev) = self.eval_exact_with_ses(state, rec9, eq_ids, &f_ses, ux, [s0, s1, s2], q_nodes, p_scratch) {
                            if best_ev.as_ref().map_or(true, |b| ev.grand_total > b.grand_total) {
                                best_ev = Some(ev);
                            }
                        }
                    }
                }
            }
        }

        best_ev
    }

    /// Upgrade #2B (Part 1): EXACT 280-Partition Reassignment over full Disk + Ambers + 1-Condiment-per-Chef!
    /// Precomputes all 3 * C(9,3) = 252 exact triple scores, then scans all 280 * 6 = 1680 assignments in microseconds!
    fn exact_280_partition(
        &self,
        state: &SolverState,
        cur_ev: &FullTeamEval,
        p_scratch: &mut [i32],
    ) -> Option<FullTeamEval> {
        let rec9 = &cur_ev.rec9;
        let qty9 = &cur_ev.qty9;
        let (coupled_ses, f_ses) = self.compute_exact_ses(state, rec9, cur_ev.equip_ids);
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let eff_t3 = [
            EffectiveChefTech::from(ch3[0], &f_ses[0]),
            EffectiveChefTech::from(ch3[1], &f_ses[1]),
            EffectiveChefTech::from(ch3[2], &f_ses[2]),
        ];

        // Index all C(9,3) = 84 unordered triples (a < b < c) in 0..9
        let mut tri_idx = [[[255u8; 9]; 9]; 9];
        let mut tri_nodes = [[0usize; 3]; 84];
        let mut t_cnt = 0usize;
        for a in 0..9 {
            for b in (a + 1)..9 {
                for c in (b + 1)..9 {
                    tri_idx[a][b][c] = t_cnt as u8;
                    tri_nodes[t_cnt] = [a, b, c];
                    t_cnt += 1;
                }
            }
        }

        let enable_disk = state.cfg.enable_disk_amber;
        let enable_cond = state.cfg.enable_condiment && state.cond_k > 0;
        let mut tri_score = [[-1_000_000_000i64; 84]; 3];

        for k in 0..3 {
            let max_lv = self.disk_max_lv[k];
            let extra_lv = self.disk_extra_lv[k];
            let orig_slots = self.disk_slots3[k];
            let x_cnt = cur_ev.used_x[k];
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

            // Precompute single-dish (sp, eff_base) for all 9 dishes on chef k
            let mut sp9 = [0i32; 9];
            let mut bs9_k = [0.0f64; 9];
            for i in 0..9 {
                let (sp, eb, ratio) =
                    cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, rec9[i], qty9[i]);
                if ratio > 0 && sp > 0 {
                    sp9[i] = sp;
                    bs9_k[i] = eb * (qty9[i] as f64);
                }
            }

            for ti in 0..84 {
                let [i0, i1, i2] = tri_nodes[ti];
                if sp9[i0] <= 0 || sp9[i1] <= 0 || sp9[i2] <= 0 {
                    continue;
                }
                let recs3 = [rec9[i0], rec9[i1], rec9[i2]];
                let q3 = [qty9[i0], qty9[i1], qty9[i2]];
                let (base_tot, bs3) = if enable_disk {
                    match optimize_disk_for_single_chef(
                        ch3[k],
                        &f_ses[k],
                        &adj_slots[..adj_len],
                        max_lv,
                        &state.recipes,
                        &recs3,
                        &q3,
                        &state.price_ambers,
                        &state.skill_ambers,
                        cur_ev.used_suit[k],
                        extra_lv,
                        false,
                    ) {
                        Some(dr) => (dr.total_score as i64, dr.base_scores3),
                        None => continue,
                    }
                } else {
                    (
                        (sp9[i0] * q3[0] + sp9[i1] * q3[1] + sp9[i2] * q3[2]) as i64,
                        [bs9_k[i0], bs9_k[i1], bs9_k[i2]],
                    )
                };

                let mut best_cond = 0.0f64;
                if enable_cond {
                    for cid in 0..state.cond_k {
                        let off = cid * self.r_cnt;
                        let g = bs3[0] * (state.cond_bonus[off + recs3[0]] as f64)
                            + bs3[1] * (state.cond_bonus[off + recs3[1]] as f64)
                            + bs3[2] * (state.cond_bonus[off + recs3[2]] as f64);
                        if g > best_cond {
                            best_cond = g;
                        }
                    }
                }
                tri_score[k][ti] = base_tot + (best_cond + 0.5).floor() as i64;
            }
        }

        // Scan all 280 * 6 = 1680 assignments and keep Top-4 distinct assignments
        let mut top_assign: [(i64, usize, usize); 4] = [(-1, 0, 0); 4];
        let mut top_len = 0usize;
        for p in 0..280 {
            let pt = &PARTITIONS_280[p];
            let t0 = tri_idx[pt[0] as usize][pt[1] as usize][pt[2] as usize] as usize;
            let t1 = tri_idx[pt[3] as usize][pt[4] as usize][pt[5] as usize] as usize;
            let t2 = tri_idx[pt[6] as usize][pt[7] as usize][pt[8] as usize] as usize;
            let ts = [t0, t1, t2];
            for pm in 0..6 {
                let perm = PERMS_6[pm];
                let s = tri_score[0][ts[perm[0]]] + tri_score[1][ts[perm[1]]] + tri_score[2][ts[perm[2]]];
                if s <= cur_ev.grand_total as i64 {
                    continue;
                }
                if top_len < 4 || s > top_assign[top_len - 1].0 {
                    let mut pos = if top_len < 4 {
                        top_len += 1;
                        top_len - 1
                    } else {
                        3
                    };
                    while pos > 0 && s > top_assign[pos - 1].0 {
                        top_assign[pos] = top_assign[pos - 1];
                        pos -= 1;
                    }
                    top_assign[pos] = (s, p, pm);
                }
            }
        }

        let mut best_out: Option<FullTeamEval> = None;
        for idx in 0..top_len {
            let (_, p, pm) = top_assign[idx];
            let pt = &PARTITIONS_280[p];
            let perm = PERMS_6[pm];
            let mut new_rec9 = [0usize; 9];
            let mut new_qty9 = [0i32; 9];
            for k in 0..3 {
                let b = perm[k] * 3;
                for j in 0..3 {
                    let src = pt[b + j] as usize;
                    new_rec9[k * 3 + j] = rec9[src];
                    new_qty9[k * 3 + j] = qty9[src];
                }
            }
            if new_rec9 == *rec9 {
                continue;
            }
            // Test with both current equips and freshly re-picked equips
            if let Some(ev) = self.eval_exhaustive_x(state, &new_rec9, cur_ev.equip_ids, 3500, p_scratch) {
                if ev.grand_total > cur_ev.grand_total
                    && best_out.as_ref().map_or(true, |b| ev.grand_total > b.grand_total)
                {
                    best_out = Some(ev);
                }
            }
            if state.cfg.enable_equip {
                if let Some((new_eq, _)) = pick_equips(
                    state,
                    ch3,
                    &coupled_ses,
                    self.disk_lvs,
                    &new_rec9,
                    &new_qty9,
                    true,
                    cur_ev.grand_total,
                ) {
                    let ne_ids = [new_eq[0].id, new_eq[1].id, new_eq[2].id];
                    if ne_ids != cur_ev.equip_ids {
                        if let Some(ev) = self.eval_exhaustive_x(state, &new_rec9, ne_ids, 3500, p_scratch) {
                            if ev.grand_total > cur_ev.grand_total
                                && best_out.as_ref().map_or(true, |b| ev.grand_total > b.grand_total)
                            {
                                best_out = Some(ev);
                            }
                        }
                    }
                }
            }
        }
        best_out
    }

    /// Fast proxy local search (1-opt + 9-dish reassign + bottleneck 2-opt), supporting:
    /// - locked_cond[k] = Some(cid) to use EXACT single-condiment bonus for chef k!
    /// - tech_mask_req[k] != 0 to enforce SameSkill technique bit for chef k!
    /// - ban_rec: optional recipe ban mask for ILS perturbation!
    fn proxy_local_search(
        &self,
        state: &SolverState,
        f_ses: &[SkillEffect; 3],
        cur_rec9: &mut [usize; 9],
        cur_qty9: &mut [i32; 9],
        extra_lim: Option<[i32; 3]>,
        locked_cond: [Option<usize>; 3],
        tech_mask_req: [u8; 3],
        ban_rec: Option<&[u8]>,
        max_passes: usize,
        do_2opt: bool,
        p_buf: &mut [i32],
    ) -> i32 {
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let recipes = &state.recipes;
        let mats = &state.materials;
        let enable_disk = state.cfg.enable_disk_amber;
        let enable_cond = state.cfg.enable_condiment;
        let allow_partial = state.cfg.allow_partial_qty;
        let mat_red_opt = self.mat_red_opt();
        let chefs9 = [0usize, 0, 0, 1, 1, 1, 2, 2, 2];

        let eff_t3 = [
            EffectiveChefTech::from(ch3[0], &f_ses[0]),
            EffectiveChefTech::from(ch3[1], &f_ses[1]),
            EffectiveChefTech::from(ch3[2], &f_ses[2]),
        ];
        let ses_ref = [&f_ses[0], &f_ses[1], &f_ses[2]];
        fill_team_price_matrix(
            ch3,
            ses_ref,
            recipes,
            true,
            enable_disk,
            enable_cond,
            &state.best_cond_bonus,
            self.disk_lvs,
            p_buf,
        );

        // If any chef has a locked condiment cid, replace that chef's row with EXACT cond_bonus[cid * R + r]!
        if enable_cond && state.cond_k > 0 {
            for k in 0..3 {
                if let Some(cid) = locked_cond[k] {
                    let c_off = cid * self.r_cnt;
                    let row_off = k * self.r_cnt;
                    let d_lv = self.disk_lvs[k];
                    for r in 0..self.r_cnt {
                        let lim = recipes.max_limit[r];
                        let (sp, eb, ratio) =
                            cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], recipes, r, lim);
                        if sp <= 0 {
                            p_buf[row_off + r] = 0;
                            continue;
                        }
                        let mut extra = state.cond_bonus[c_off + r] as f64;
                        if enable_disk {
                            if ratio >= 5 { extra += 0.50; }
                            else if ratio >= 4 { extra += 0.30; }
                            else if ratio >= 3 { extra += 0.15; }
                            extra += 0.03 * (3.0 + 3.0 * ((d_lv - 1) as f64)) * 3.0;
                        }
                        p_buf[row_off + r] = sp + (eb * extra + 0.5).floor() as i32;
                    }
                }
            }
        }

        // Enforce tech_mask_req if set (for SameSkill chefs!)
        for k in 0..3 {
            let req = tech_mask_req[k];
            if req != 0 {
                let row_off = k * self.r_cnt;
                for r in 0..self.r_cnt {
                    if (recipes.skill_mask[r] & req) == 0 {
                        p_buf[row_off + r] = 0;
                    }
                }
            }
        }

        let cd3 = [
            ch3[0].count_dep || f_ses[0].has_count_dep(),
            ch3[1].count_dep || f_ses[1].has_count_dep(),
            ch3[2].count_dep || f_ses[2].has_count_dep(),
        ];
        let eval_eq = |k: usize, r: usize, q: i32| -> i32 {
            if !cd3[k] {
                unsafe { *p_buf.get_unchecked(k * self.r_cnt + r) }
            } else {
                cal_full_proxy_single_price_fast(
                    ch3[k],
                    &f_ses[k],
                    &eff_t3[k],
                    recipes,
                    r,
                    q,
                    enable_disk,
                    enable_cond,
                    &state.best_cond_bonus,
                    self.disk_lvs[k],
                )
            }
        };

        let mut sl_bon = [0i32; 9];
        fill_self_lim(recipes, f_ses, cur_rec9, extra_lim, &mut sl_bon);
        let mut eq_score = optimize_quantities(
            recipes,
            mats,
            p_buf,
            &cd3,
            &chefs9,
            cur_rec9,
            cur_qty9,
            3000,
            allow_partial,
            mat_red_opt,
            Some(&sl_bon),
            eval_eq,
        );
        if eq_score <= 0 {
            return eq_score;
        }

        let mut in_set = vec![0u8; self.r_cnt];
        for &r in cur_rec9.iter() {
            in_set[r] = 1;
        }

        let swap_cand_lim = 110usize;
        let mut eff_cap = vec![0i32; 3 * self.r_cnt];
        let mut ranked: [Vec<(usize, i32)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for k in 0..3 {
            let xb = extra_lim.map_or(0, |x| x[k]);
            let red = &self.chef_mat_red[k];
            let row_off = k * self.r_cnt;
            let mut list: Vec<(usize, i32)> = Vec::with_capacity(200);
            for r in 0..self.r_cnt {
                if let Some(bm) = ban_rec {
                    if bm[r] != 0 { continue; }
                }
                let sp = p_buf[row_off + r];
                if sp <= 0 { continue; }
                let rar = recipes.rarity[r] as usize;
                let mut cap = recipes.base_cap[r] + xb + f_ses[k].self_max_limit[rar] as i32;
                let ml = recipes.mat_len[r] as usize;
                for j in 0..ml {
                    let mid = recipes.mat_ids[r][j] as usize;
                    let mq = if self.any_mat_red && red[mid] > 0 {
                        (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                    } else {
                        recipes.mat_qtys[r][j] as i32
                    };
                    let av = mats[mid] / mq;
                    if av < cap { cap = av; }
                }
                if cap <= 0 { continue; }
                eff_cap[row_off + r] = cap;
                list.push((r, sp * cap));
            }
            if list.len() > swap_cand_lim {
                list.select_nth_unstable_by(swap_cand_lim, |a, b| b.1.cmp(&a.1));
                list.truncate(swap_cand_lim);
            }
            list.sort_unstable_by(|a, b| b.1.cmp(&a.1));
            ranked[k] = list;
        }

        let mut q_tmp = [0i32; 9];
        for _pass in 0..max_passes {
            let mut imp = false;
            for slot in 0..9 {
                let k = slot / 3;
                let list = &ranked[k];
                let old_r = cur_rec9[slot];
                let mut best_r: Option<usize> = None;
                let mut best_sc = eq_score;
                let mut other8_max = 0i32;
                for s in 0..9 {
                    if s == slot { continue; }
                    let sk = s / 3;
                    let sr = cur_rec9[s];
                    other8_max += p_buf[sk * self.r_cnt + sr] * eff_cap[sk * self.r_cnt + sr];
                }
                in_set[old_r] = 0;

                for &(cr, cg) in list {
                    if in_set[cr] != 0 { continue; }
                    if !cd3[k] && other8_max + cg <= best_sc {
                        break;
                    }
                    cur_rec9[slot] = cr;
                    fill_self_lim(recipes, f_ses, cur_rec9, extra_lim, &mut sl_bon);
                    if !cd3[0] && !cd3[1] && !cd3[2]
                        && !fast_can_beat_target_ex(
                            recipes,
                            mats,
                            p_buf,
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
                        p_buf,
                        &cd3,
                        &chefs9,
                        cur_rec9,
                        &mut q_tmp,
                        1800,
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
                    in_set[br] = 1;
                    fill_self_lim(recipes, f_ses, cur_rec9, extra_lim, &mut sl_bon);
                    eq_score = optimize_quantities(
                        recipes,
                        mats,
                        p_buf,
                        &cd3,
                        &chefs9,
                        cur_rec9,
                        cur_qty9,
                        3000,
                        allow_partial,
                        mat_red_opt,
                        Some(&sl_bon),
                        eval_eq,
                    );
                    imp = true;
                } else {
                    cur_rec9[slot] = old_r;
                    in_set[old_r] = 1;
                }
            }

            if tech_mask_req == [0, 0, 0] {
                if let Some((re_sc, re_rec, _)) = best_assign_9_to_3_chefs(0, 1, 2, cur_rec9, cur_qty9, eval_eq) {
                    if re_sc > eq_score {
                        *cur_rec9 = re_rec;
                        fill_self_lim(recipes, f_ses, cur_rec9, extra_lim, &mut sl_bon);
                        let s2 = optimize_quantities(
                            recipes,
                            mats,
                            p_buf,
                            &cd3,
                            &chefs9,
                            cur_rec9,
                            cur_qty9,
                            3000,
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
            }
            if !imp {
                break;
            }
        }

        if do_2opt {
            let mut used_mat = [0i32; 47];
            for i in 0..9 {
                let r = cur_rec9[i];
                let ml = recipes.mat_len[r] as usize;
                let red = &self.chef_mat_red[i / 3];
                for j in 0..ml {
                    let mid = recipes.mat_ids[r][j] as usize;
                    let mq = if self.any_mat_red && red[mid] > 0 {
                        (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                    } else {
                        recipes.mat_qtys[r][j] as i32
                    };
                    used_mat[mid] += mq * cur_qty9[i];
                }
            }
            let mut scarce = [false; 47];
            for m in 1..47 {
                if mats[m] > 0 && (used_mat[m] as f64) >= (mats[m] as f64) * 0.55 {
                    scarce[m] = true;
                }
            }
            let mut slot_scarce = [0u64; 9];
            let mut slot_all = [0u64; 9];
            for i in 0..9 {
                let r = cur_rec9[i];
                let ml = recipes.mat_len[r] as usize;
                for j in 0..ml {
                    let mid = recipes.mat_ids[r][j] as usize;
                    slot_all[i] |= 1u64 << mid;
                    if scarce[mid] {
                        slot_scarce[i] |= 1u64 << mid;
                    }
                }
            }

            let mut pairs = [(0usize, 0usize); 24];
            let mut p_len = 0usize;
            let mut seen = [[false; 9]; 9];
            for s1 in 0..9 {
                for s2 in (s1 + 1)..9 {
                    if p_len < 24 && (slot_scarce[s1] & slot_scarce[s2]) != 0 {
                        pairs[p_len] = (s1, s2);
                        seen[s1][s2] = true;
                        p_len += 1;
                    }
                }
            }
            for s1 in 0..9 {
                let cap1 = eff_cap[(s1 / 3) * self.r_cnt + cur_rec9[s1]];
                if cur_qty9[s1] < cap1 {
                    for s2 in (s1 + 1)..9 {
                        if p_len < 24 && !seen[s1][s2] && (slot_all[s1] & slot_all[s2]) != 0 {
                            pairs[p_len] = (s1, s2);
                            seen[s1][s2] = true;
                            p_len += 1;
                        }
                    }
                }
            }

            let no_cd = !cd3[0] && !cd3[1] && !cd3[2];
            for pi in 0..p_len {
                let (s1, s2) = pairs[pi];
                let k1 = s1 / 3;
                let k2 = s2 / 3;
                let lim1 = ranked[k1].len().min(22);
                let lim2 = ranked[k2].len().min(22);
                let old1 = cur_rec9[s1];
                let old2 = cur_rec9[s2];
                in_set[old1] = 0;
                in_set[old2] = 0;
                let mut best_r1 = None;
                let mut best_r2 = None;
                let mut best_sc = eq_score;
                let mut other7_max = 0i32;
                if no_cd {
                    for s in 0..9 {
                        if s == s1 || s == s2 { continue; }
                        other7_max += p_buf[(s / 3) * self.r_cnt + cur_rec9[s]]
                            * eff_cap[(s / 3) * self.r_cnt + cur_rec9[s]];
                    }
                }

                for i1 in 0..lim1 {
                    let (r1, g1) = ranked[k1][i1];
                    if in_set[r1] != 0 { continue; }
                    if no_cd && lim2 > 0 && other7_max + g1 + ranked[k2][0].1 <= best_sc {
                        break;
                    }
                    cur_rec9[s1] = r1;
                    for i2 in 0..lim2 {
                        let (r2, g2) = ranked[k2][i2];
                        if r2 == r1 || in_set[r2] != 0 { continue; }
                        if no_cd && other7_max + g1 + g2 <= best_sc {
                            break;
                        }
                        cur_rec9[s2] = r2;
                        fill_self_lim(recipes, f_ses, cur_rec9, extra_lim, &mut sl_bon);
                        if no_cd
                            && !fast_can_beat_target_ex(
                                recipes,
                                mats,
                                p_buf,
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
                            p_buf,
                            &cd3,
                            &chefs9,
                            cur_rec9,
                            &mut q_tmp,
                            1000,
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
                    in_set[br1] = 1;
                    in_set[br2] = 1;
                    fill_self_lim(recipes, f_ses, cur_rec9, extra_lim, &mut sl_bon);
                    eq_score = optimize_quantities(
                        recipes,
                        mats,
                        p_buf,
                        &cd3,
                        &chefs9,
                        cur_rec9,
                        cur_qty9,
                        3000,
                        allow_partial,
                        mat_red_opt,
                        Some(&sl_bon),
                        eval_eq,
                    );
                } else {
                    cur_rec9[s1] = old1;
                    cur_rec9[s2] = old2;
                    in_set[old1] = 1;
                    in_set[old2] = 1;
                }
            }
        }

        eq_score
    }

    /// Upgrade #1A: Explicit 6-tech constraint enforcement for SameSkill chefs (南飞/年糕/泉映月 etc.)!
    fn run_same_skill_enforced(&self, state: &SolverState, best_ev: &mut FullTeamEval, p_buf: &mut [i32]) {
        let mut ss_chefs = [false; 3];
        let mut any_ss = false;
        for k in 0..3 {
            if state.chefs[self.team[k]].same_skill_len > 0 {
                ss_chefs[k] = true;
                any_ss = true;
            }
        }
        if !any_ss {
            return;
        }
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let recipes = &state.recipes;

        for k in 0..3 {
            if !ss_chefs[k] {
                continue;
            }
            // Optimistic coupled_ses with SameSkill = 1 for chef k
            let opt_coupled = build_coupled_ses(state, self.team, [[3; 6]; 3], [1, 1, 1], [4; 6]);
            let opt_f_ses = self.apply_equip_ids(state, &opt_coupled, best_ev.equip_ids);
            let eff_t = EffectiveChefTech::from(ch3[k], &opt_f_ses[k]);

            for tech_bit in 0..6u8 {
                let mask = 1u8 << tech_bit;
                let mut candidates: Vec<(usize, i32)> = Vec::new();
                for r in 0..self.r_cnt {
                    if (recipes.skill_mask[r] & mask) == 0 {
                        continue;
                    }
                    let (sp, _, ratio) = cal_price_and_base_fast(ch3[k], &opt_f_ses[k], &eff_t, recipes, r, recipes.max_limit[r]);
                    if ratio > 0 && sp > 0 {
                        candidates.push((r, sp * recipes.max_limit[r]));
                    }
                }
                if candidates.len() < 3 {
                    continue;
                }
                candidates.sort_unstable_by(|a, b| b.1.cmp(&a.1));

                let mut test_rec9 = best_ev.rec9;
                let mut test_qty9 = best_ev.qty9;
                let mut used = vec![0u8; self.r_cnt];
                for s in 0..9 {
                    if s / 3 != k {
                        used[test_rec9[s]] = 1;
                    }
                }
                let mut picked = 0usize;
                for &(r, _) in &candidates {
                    if used[r] != 0 { continue; }
                    test_rec9[k * 3 + picked] = r;
                    used[r] = 1;
                    picked += 1;
                    if picked == 3 { break; }
                }
                if picked < 3 {
                    continue;
                }
                let mut req = [0u8; 3];
                req[k] = mask;
                let sc = self.proxy_local_search(
                    state,
                    &opt_f_ses,
                    &mut test_rec9,
                    &mut test_qty9,
                    None,
                    [None, None, None],
                    req,
                    None,
                    2,
                    true,
                    p_buf,
                );
                if sc <= 0 {
                    continue;
                }
                let mut eq_ids = best_ev.equip_ids;
                if state.cfg.enable_equip {
                    if let Some((ne, _)) = pick_equips(state, ch3, &opt_coupled, self.disk_lvs, &test_rec9, &test_qty9, true, sc) {
                        eq_ids = [ne[0].id, ne[1].id, ne[2].id];
                    }
                }
                if let Some(ev) = self.eval_exhaustive_x(state, &test_rec9, eq_ids, 3000, p_buf) {
                    if ev.grand_total > best_ev.grand_total {
                        *best_ev = ev;
                    }
                }
            }
        }
    }

    /// Upgrade #3: Equip-Prototype Multi-Start (breaks "recipes-before-equip" chicken-and-egg lock!)
    fn run_equip_prototype_multistart(&self, state: &SolverState, best_ev: &mut FullTeamEval, p_buf: &mut [i32]) {
        if !state.cfg.enable_equip || state.equips.is_empty() {
            return;
        }
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let unique_eq = state.cfg.unique_equip;

        // Classify equips into diverse archetypes:
        // buckets 0..6 = Tech add/pct/UseTech/BaseTech for axes 0..6
        // buckets 6..12 = UseFlavor/BaseFlavor for flavors 0..6
        // bucket 12 = BasePrice / Rarity / SelfMaxLimit
        let mut bucket_best = [(usize::MAX, 0.0f64); 13];
        for (eidx, eq) in state.equips.iter().enumerate() {
            let s = eq.ops_start as usize;
            let e = s + eq.ops_len as usize;
            let mut b_score = [0.0f64; 13];
            for op in &state.equip_ops[s..e] {
                let v = op.raw_val.abs();
                let idx = op.param as usize;
                match op.kind {
                    OP_TECH_ADD => if idx < 6 { b_score[idx] += v * 0.4; },
                    OP_TECH_PCT => if idx < 6 { b_score[idx] += v * 3.0; },
                    OP_USE_TECH => if idx < 6 { b_score[idx] += v * 2.5; },
                    OP_BASE_TECH => if idx < 6 { b_score[idx] += v * 4.0; },
                    OP_USE_FLAVOR => if idx < 6 { b_score[6 + idx] += v * 2.5; },
                    OP_BASE_FLAVOR => if idx < 6 { b_score[6 + idx] += v * 4.0; },
                    OP_BASE_PRICE_PCT | OP_BASE_RARITY_PCT => b_score[12] += v * 3.0,
                    OP_BASE_PRICE_ABS | OP_BASE_RARITY_ABS => b_score[12] += v * 0.25,
                    OP_RARITY_PCT => b_score[12] += v * 2.0,
                    OP_SELF_MAX_LIMIT => b_score[12] += v * 35.0,
                    _ => {}
                }
            }
            for b in 0..13 {
                if b_score[b] > bucket_best[b].1 {
                    bucket_best[b] = (eidx, b_score[b]);
                }
            }
        }

        let mut protos: Vec<usize> = Vec::with_capacity(13);
        for &(eidx, sc) in &bucket_best {
            if eidx != usize::MAX && sc > 0.0 && !protos.contains(&eidx) {
                protos.push(eidx);
            }
        }
        if protos.len() > 9 {
            protos.truncate(9);
        }

        for k in 0..3 {
            let cur_eq_ids = best_ev.equip_ids;
            let (coupled_ses, _) = self.compute_exact_ses(state, &best_ev.rec9, cur_eq_ids);

            // Only try prototypes relevant to chef k (plus top overall base-price/limit prototype)
            for &eidx in &protos {
                let eq = &state.equips[eidx];
                if eq.id == cur_eq_ids[k] {
                    continue;
                }
                if unique_eq {
                    let mut used = 1i16;
                    for ok in 0..3 {
                        if ok != k && cur_eq_ids[ok] == eq.id {
                            used += 1;
                        }
                    }
                    if used > eq.copies {
                        continue;
                    }
                }
                let mut test_eq_ids = cur_eq_ids;
                test_eq_ids[k] = eq.id;
                let test_f_ses = self.apply_equip_ids(state, &coupled_ses, test_eq_ids);
                let mut test_rec9 = best_ev.rec9;
                let mut test_qty9 = best_ev.qty9;
                let mut bon = [0i32; 3];
                if state.cfg.enable_disk_amber {
                    for kk in 0..3 {
                        let elv = self.disk_max_lv[kk]
                            + self.disk_extra_lv[kk]
                            + if best_ev.used_suit[kk] == Some(SUIT_ENHANCE) { 2 } else { 0 };
                        bon[kk] = (best_ev.used_x[kk] as i32) * (elv as i32);
                    }
                }
                let extra = if state.cfg.enable_disk_amber && bon[0] + bon[1] + bon[2] > 0 {
                    Some(bon)
                } else {
                    None
                };
                let sc = self.proxy_local_search(
                    state,
                    &test_f_ses,
                    &mut test_rec9,
                    &mut test_qty9,
                    extra,
                    [None, None, None],
                    [0, 0, 0],
                    None,
                    2,
                    false,
                    p_buf,
                );
                if sc <= 0 || test_rec9 == best_ev.rec9 {
                    continue;
                }
                if let Some(ev) = self.eval_exhaustive_x(state, &test_rec9, test_eq_ids, 2500, p_buf) {
                    if ev.grand_total > best_ev.grand_total {
                        *best_ev = ev;
                    }
                }
                // Also test if re-picking equips on the newly discovered recipes improves even further!
                if let Some((re_eq, _)) = pick_equips(state, ch3, &coupled_ses, self.disk_lvs, &test_rec9, &test_qty9, true, sc) {
                    let re_ids = [re_eq[0].id, re_eq[1].id, re_eq[2].id];
                    if re_ids != test_eq_ids {
                        if let Some(ev) = self.eval_exhaustive_x(state, &test_rec9, re_ids, 2500, p_buf) {
                            if ev.grand_total > best_ev.grand_total {
                                *best_ev = ev;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Upgrade #2A: Condiment-Clustered Single-Chef 3-Dish Re-Selection!
    /// Explicitly locks chef k to each of their Top-8 strongest 3★ condiments and re-selects dishes
    /// under that EXACT condiment bonus, breaking single-dish local optima!
    fn run_condiment_clustered_search(&self, state: &SolverState, best_ev: &mut FullTeamEval, p_buf: &mut [i32]) {
        if !state.cfg.enable_condiment || state.cond_k == 0 {
            return;
        }
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let recipes = &state.recipes;

        for k in 0..3 {
            let cur_eq_ids = best_ev.equip_ids;
            let (coupled_ses, f_ses) = self.compute_exact_ses(state, &best_ev.rec9, cur_eq_ids);
            let eff_t = EffectiveChefTech::from(ch3[k], &f_ses[k]);

            // Precompute chef k's base_score_cap[r] = eff_base * max_limit for positive recipes
            let mut dish_bs_cap: Vec<(usize, f64)> = Vec::with_capacity(256);
            for r in 0..self.r_cnt {
                let lim = recipes.max_limit[r];
                let (sp, eb, ratio) = cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t, recipes, r, lim);
                if ratio > 0 && sp > 0 {
                    dish_bs_cap.push((r, eb * (lim as f64)));
                }
            }
            if dish_bs_cap.len() < 3 {
                continue;
            }

            // Rank all condiments by sum of Top-3 dish condiment gains for chef k
            let mut cond_ranks: Vec<(usize, f64)> = Vec::with_capacity(state.cond_k);
            for cid in 0..state.cond_k {
                let off = cid * self.r_cnt;
                let mut t0 = 0.0f64;
                let mut t1 = 0.0f64;
                let mut t2 = 0.0f64;
                for &(r, bs_cap) in &dish_bs_cap {
                    let b = state.cond_bonus[off + r] as f64;
                    if b <= 0.0 { continue; }
                    let g = bs_cap * b;
                    if g > t0 { t2 = t1; t1 = t0; t0 = g; }
                    else if g > t1 { t2 = t1; t1 = g; }
                    else if g > t2 { t2 = g; }
                }
                let tot = t0 + t1 + t2;
                if tot > 0.0 {
                    cond_ranks.push((cid, tot));
                }
            }
            cond_ranks.sort_unstable_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            let top_c = cond_ranks.len().min(8);

            let mut bon = [0i32; 3];
            if state.cfg.enable_disk_amber {
                for kk in 0..3 {
                    let elv = self.disk_max_lv[kk]
                        + self.disk_extra_lv[kk]
                        + if best_ev.used_suit[kk] == Some(SUIT_ENHANCE) { 2 } else { 0 };
                    bon[kk] = (best_ev.used_x[kk] as i32) * (elv as i32);
                }
            }
            let extra = if state.cfg.enable_disk_amber && bon[0] + bon[1] + bon[2] > 0 {
                Some(bon)
            } else {
                None
            };

            for ci in 0..top_c {
                let cid = cond_ranks[ci].0;
                if best_ev.chef_cond_ids[k] == cid as i16 {
                    continue; // already using this condiment
                }
                let mut locked = [None; 3];
                locked[k] = Some(cid);
                let mut test_rec9 = best_ev.rec9;
                let mut test_qty9 = best_ev.qty9;
                let sc = self.proxy_local_search(
                    state,
                    &f_ses,
                    &mut test_rec9,
                    &mut test_qty9,
                    extra,
                    locked,
                    [0, 0, 0],
                    None,
                    2,
                    false,
                    p_buf,
                );
                if sc <= 0 || test_rec9 == best_ev.rec9 {
                    continue;
                }
                if let Some(ev) = self.eval_exhaustive_x(state, &test_rec9, cur_eq_ids, 2500, p_buf) {
                    if ev.grand_total > best_ev.grand_total {
                        *best_ev = ev;
                    }
                }
                if state.cfg.enable_equip {
                    if let Some((re_eq, _)) = pick_equips(state, ch3, &coupled_ses, self.disk_lvs, &test_rec9, &test_qty9, true, sc) {
                        let re_ids = [re_eq[0].id, re_eq[1].id, re_eq[2].id];
                        if re_ids != cur_eq_ids {
                            if let Some(ev) = self.eval_exhaustive_x(state, &test_rec9, re_ids, 2500, p_buf) {
                                if ev.grand_total > best_ev.grand_total {
                                    *best_ev = ev;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Upgrade #2B (Part 2): Exact-Objective Equip + Exact 280-Partition + Exact 1-Opt + Exact 2-Opt Polish!
    fn exact_polish_full(
        &self,
        state: &SolverState,
        best_ev: &mut FullTeamEval,
        do_exact_2opt: bool,
        p_buf: &mut [i32],
    ) {
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];

        for _round in 0..2 {
            let mut improved = false;

            // Step A: 100% Exact Full-462-Equip Scoring + 3-Chef Joint Unique Matching + PerRank Cross-Chef Polish!
            if state.cfg.enable_equip {
                if let Some(eq_ev) = optimize_equips_exact_joint(state, best_ev, 2500, p_buf) {
                    if eq_ev.grand_total > best_ev.grand_total {
                        *best_ev = eq_ev;
                        improved = true;
                    }
                }
            }

            // Step B: Exact-Objective 280-Partition Reassignment
            if let Some(ev280) = self.exact_280_partition(state, best_ev, p_buf) {
                if ev280.grand_total > best_ev.grand_total {
                    *best_ev = ev280;
                    improved = true;
                }
            }

            // Step C: Exact-Objective 1-Opt Dish Polish (Multi-view union: exact current-disk+condiment Top-20
            //         + proxy Top-12 + Lagrangian shadow-price Top-8 -> max 30 distinct candidates per chef!)
            let (_, f_ses) = self.compute_exact_ses(state, &best_ev.rec9, best_ev.equip_ids);
            let mut exact_p = vec![0i32; 3 * self.r_cnt];
            let mut exact_cap = vec![0i32; 3 * self.r_cnt];
            build_exact_final_price_matrix(
                state,
                ch3,
                &f_ses,
                &best_ev.disk_results,
                &best_ev.chef_cond_ids,
                &best_ev.used_x,
                &best_ev.used_suit,
                &self.chef_mat_red,
                self.any_mat_red,
                &mut exact_p,
                &mut exact_cap,
            );
            let ses_ref = [&f_ses[0], &f_ses[1], &f_ses[2]];
            fill_team_price_matrix(
                ch3,
                ses_ref,
                &state.recipes,
                true,
                state.cfg.enable_disk_amber,
                state.cfg.enable_condiment,
                &state.best_cond_bonus,
                self.disk_lvs,
                p_buf,
            );
            let mut cand_lists: [Vec<(usize, i32)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
            for k in 0..3 {
                let row_off = k * self.r_cnt;
                let mut by_exact: Vec<(usize, i32)> = Vec::with_capacity(128);
                let mut by_proxy: Vec<(usize, i32)> = Vec::with_capacity(128);
                let mut by_eff: Vec<(usize, f64, i32)> = Vec::with_capacity(128);
                let red = &self.chef_mat_red[k];
                for r in 0..self.r_cnt {
                    let cap = exact_cap[row_off + r];
                    if cap <= 0 { continue; }
                    let esp = exact_p[row_off + r];
                    let psp = p_buf[row_off + r];
                    if esp > 0 {
                        let g = esp * cap;
                        by_exact.push((r, g));
                        let ml = state.recipes.mat_len[r] as usize;
                        let mut sc = 0.0f64;
                        for j in 0..ml {
                            let mid = state.recipes.mat_ids[r][j] as usize;
                            let mq = if self.any_mat_red && red[mid] > 0 {
                                (state.recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                            } else {
                                state.recipes.mat_qtys[r][j] as i32
                            };
                            sc += (mq as f64) / (state.materials[mid].max(1) as f64);
                        }
                        by_eff.push((r, (esp as f64) / sc.max(1e-9), g));
                    }
                    if psp > 0 {
                        by_proxy.push((r, psp * cap));
                    }
                }
                if by_proxy.len() > 26 {
                    by_proxy.select_nth_unstable_by(26, |a, b| b.1.cmp(&a.1));
                    by_proxy.truncate(26);
                }
                by_proxy.sort_unstable_by(|a, b| b.1.cmp(&a.1));
                if by_exact.len() > 18 {
                    by_exact.select_nth_unstable_by(18, |a, b| b.1.cmp(&a.1));
                    by_exact.truncate(18);
                }
                by_exact.sort_unstable_by(|a, b| b.1.cmp(&a.1));
                if by_eff.len() > 6 {
                    by_eff.select_nth_unstable_by(6, |a, b| {
                        b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal)
                    });
                    by_eff.truncate(6);
                }
                let mut merged: Vec<(usize, i32)> = Vec::with_capacity(40);
                // Interleave top proxy & top exact so Step D (exact 2-opt Top-14) covers BOTH views!
                let max_i = by_proxy.len().max(by_exact.len());
                for i in 0..max_i {
                    if i < by_proxy.len() {
                        let (r, g) = by_proxy[i];
                        if !merged.iter().any(|&(er, _)| er == r) {
                            merged.push((r, g.max(exact_p[row_off + r] * exact_cap[row_off + r])));
                        }
                    }
                    if i < by_exact.len() {
                        let (r, g) = by_exact[i];
                        if !merged.iter().any(|&(er, _)| er == r) {
                            merged.push((r, g.max(p_buf[row_off + r] * exact_cap[row_off + r])));
                        }
                    }
                }
                for &(r, _, g) in &by_eff {
                    if !merged.iter().any(|&(er, _)| er == r) {
                        merged.push((r, g.max(p_buf[row_off + r] * exact_cap[row_off + r])));
                    }
                }
                if merged.len() > 36 {
                    merged.truncate(36);
                }
                cand_lists[k] = merged;
            }

            let mut in_set = vec![0u8; self.r_cnt];
            for &r in &best_ev.rec9 {
                in_set[r] = 1;
            }
            for slot in 0..9 {
                let k = slot / 3;
                let old_r = best_ev.rec9[slot];
                in_set[old_r] = 0;
                let mut best_cand: Option<FullTeamEval> = None;
                let mut test_rec9 = best_ev.rec9;
                let cur_gt = best_ev.grand_total;
                for &(cr, _) in &cand_lists[k] {
                    if in_set[cr] != 0 { continue; }
                    test_rec9[slot] = cr;
                    if let Some(ev) = self.eval_exact_fixed_full(
                        state,
                        &test_rec9,
                        best_ev.equip_ids,
                        best_ev.used_x,
                        best_ev.used_suit,
                        1800,
                        p_buf,
                    ) {
                        if ev.grand_total > cur_gt
                            && best_cand.as_ref().map_or(true, |b| ev.grand_total > b.grand_total)
                        {
                            best_cand = Some(ev);
                        }
                    }
                }
                if let Some(ev) = best_cand {
                    let br = ev.rec9[slot];
                    in_set[br] = 1;
                    *best_ev = ev;
                    improved = true;
                } else {
                    in_set[old_r] = 1;
                }
            }

            // Step D: Exact-Objective 2-Opt on coupled pairs (scarce-material + same-chef condiment/amber pairs!)
            if do_exact_2opt {
                // Re-fill proxy scores to build admissible pre-filter
                let (_, f_ses2) = self.compute_exact_ses(state, &best_ev.rec9, best_ev.equip_ids);
                let ses_ref2 = [&f_ses2[0], &f_ses2[1], &f_ses2[2]];
                fill_team_price_matrix(
                    ch3,
                    ses_ref2,
                    &state.recipes,
                    true,
                    state.cfg.enable_disk_amber,
                    state.cfg.enable_condiment,
                    &state.best_cond_bonus,
                    self.disk_lvs,
                    p_buf,
                );
                // Find up to 12 high-value pairs: all 9 same-chef pairs (for 1-condiment + color-amber synergy!)
                // plus top scarce-material cross-chef pairs!
                let mut used_mat = [0i32; 47];
                for i in 0..9 {
                    let r = best_ev.rec9[i];
                    let ml = state.recipes.mat_len[r] as usize;
                    let red = &self.chef_mat_red[i / 3];
                    for j in 0..ml {
                        let mid = state.recipes.mat_ids[r][j] as usize;
                        let mq = if self.any_mat_red && red[mid] > 0 {
                            (state.recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                        } else {
                            state.recipes.mat_qtys[r][j] as i32
                        };
                        used_mat[mid] += mq * best_ev.qty9[i];
                    }
                }
                let mut slot_scarce = [0u64; 9];
                for i in 0..9 {
                    let r = best_ev.rec9[i];
                    let ml = state.recipes.mat_len[r] as usize;
                    for j in 0..ml {
                        let mid = state.recipes.mat_ids[r][j] as usize;
                        if state.materials[mid] > 0 && (used_mat[mid] as f64) >= (state.materials[mid] as f64) * 0.65 {
                            slot_scarce[i] |= 1u64 << mid;
                        }
                    }
                }

                let mut pairs: [(usize, usize); 15] = [(0, 0); 15];
                let mut p_len = 0usize;
                let mut p_seen = [[false; 9]; 9];
                // Priority 1: scarce-material overlap pairs (up to 6)
                for s1 in 0..9 {
                    for s2 in (s1 + 1)..9 {
                        if p_len < 6 && (slot_scarce[s1] & slot_scarce[s2]) != 0 {
                            pairs[p_len] = (s1, s2);
                            p_seen[s1][s2] = true;
                            p_len += 1;
                        }
                    }
                }
                // Priority 2: all 9 same-chef pairs (condiment & disk color synergy!)
                for k in 0..3 {
                    let b = k * 3;
                    for &(a, c) in &[(b, b + 1), (b, b + 2), (b + 1, b + 2)] {
                        if p_len < 15 && !p_seen[a][c] {
                            pairs[p_len] = (a, c);
                            p_seen[a][c] = true;
                            p_len += 1;
                        }
                    }
                }

                let mut p_work = vec![0i32; 3 * self.r_cnt];
                for pi in 0..p_len {
                    let (s1, s2) = pairs[pi];
                    let k1 = s1 / 3;
                    let k2 = s2 / 3;
                    let lim1 = cand_lists[k1].len().min(14);
                    let lim2 = cand_lists[k2].len().min(14);
                    let old1 = best_ev.rec9[s1];
                    let old2 = best_ev.rec9[s2];
                    in_set[old1] = 0;
                    in_set[old2] = 0;

                    // Precompute other-7 exact dish sum (with safety margin * 1.18 for cross-dish synergies)
                    let mut other7_exact = 0i32;
                    for s in 0..9 {
                        if s == s1 || s == s2 { continue; }
                        other7_exact += best_ev.dish_pre_cond9[s] + best_ev.cond_gains9[s];
                    }
                    let cur_gt = best_ev.grand_total;
                    let mut best_cand: Option<FullTeamEval> = None;
                    let mut test_rec9 = best_ev.rec9;

                    for i1 in 0..lim1 {
                        let (r1, g1) = cand_lists[k1][i1];
                        if in_set[r1] != 0 { continue; }
                        test_rec9[s1] = r1;
                        for i2 in 0..lim2 {
                            let (r2, g2) = cand_lists[k2][i2];
                            if r2 == r1 || in_set[r2] != 0 { continue; }
                            // Generous 1.22x margin on upper bounds (continue since interleaved list isn't monotonic)
                            if ((other7_exact as f64) + ((g1 + g2) as f64) * 1.22) < (cur_gt as f64) {
                                continue;
                            }
                            test_rec9[s2] = r2;
                            if let Some(ev) = self.eval_exact_fixed_full(
                                state,
                                &test_rec9,
                                best_ev.equip_ids,
                                best_ev.used_x,
                                best_ev.used_suit,
                                1200,
                                &mut p_work,
                            ) {
                                if ev.grand_total > cur_gt
                                    && best_cand.as_ref().map_or(true, |b| ev.grand_total > b.grand_total)
                                {
                                    best_cand = Some(ev);
                                }
                            }
                        }
                    }

                    if let Some(ev) = best_cand {
                        in_set[ev.rec9[s1]] = 1;
                        in_set[ev.rec9[s2]] = 1;
                        *best_ev = ev;
                        improved = true;
                    } else {
                        in_set[old1] = 1;
                        in_set[old2] = 1;
                    }
                }
            }

            if improved {
                if let Some(ev) = self.eval_exhaustive_x(state, &best_ev.rec9, best_ev.equip_ids, 4000, p_buf) {
                    if ev.grand_total >= best_ev.grand_total {
                        *best_ev = ev;
                    }
                }
            } else {
                break;
            }
        }
    }

    /// Upgrade #5: Iterated Local Search (Ruin & Recreate, 14 deterministic rounds per cycle)
    /// Breaks 3-way scarce-ingredient & whole-chef local optima!
    fn run_ils_ruin_recreate(&self, state: &SolverState, best_ev: &mut FullTeamEval, p_buf: &mut [i32], cycle: usize) {
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let recipes = &state.recipes;
        let mats = &state.materials;

        let scarce_weights = [0.0f64, 0.35, 0.85, 1.4, 0.2, 0.6, 1.1, 0.0, 0.45, 0.95, 0.15, 0.7, 1.25, 0.5];
        let mut ban_mask = vec![0u8; self.r_cnt];

        for round in 0..14usize {
            let cur_rec9 = best_ev.rec9;
            let cur_qty9 = best_ev.qty9;
            let cur_eq_ids = best_ev.equip_ids;
            let (coupled_ses, f_ses) = self.compute_exact_ses(state, &cur_rec9, cur_eq_ids);

            // Determine which 3 slots to ruin
            let ruin_slots: [usize; 3] = if round < 3 {
                // Whole-chef 3-dish ruin
                let k = (round + cycle) % 3;
                [k * 3, k * 3 + 1, k * 3 + 2]
            } else if round < 9 {
                // Scarce-material 3-dish ruin: pick top 3 slots by scarce-material pressure
                let mut used_m = [0i32; 47];
                for i in 0..9 {
                    let r = cur_rec9[i];
                    let ml = recipes.mat_len[r] as usize;
                    let red = &self.chef_mat_red[i / 3];
                    for j in 0..ml {
                        let mid = recipes.mat_ids[r][j] as usize;
                        let mq = if self.any_mat_red && red[mid] > 0 {
                            (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                        } else {
                            recipes.mat_qtys[r][j] as i32
                        };
                        used_m[mid] += mq * cur_qty9[i];
                    }
                }
                let mut slot_press = [(0usize, 0.0f64); 9];
                for i in 0..9 {
                    let r = cur_rec9[i];
                    let ml = recipes.mat_len[r] as usize;
                    let mut pr = 0.0f64;
                    for j in 0..ml {
                        let mid = recipes.mat_ids[r][j] as usize;
                        if mats[mid] > 0 {
                            let util = (used_m[mid] as f64) / (mats[mid] as f64);
                            pr += util * util;
                        }
                    }
                    let jitter = ((((round + cycle * 5) * 7 + i * 13) % 11) as f64) * 0.03;
                    slot_press[i] = (i, pr + jitter);
                }
                slot_press.sort_unstable_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                let off = (round - 3 + cycle) % 4;
                [slot_press[off].0, slot_press[(off + 1) % 9].0, slot_press[(off + 2) % 9].0]
            } else {
                // Cross-chef 3-dish ruin (1 from each chef)
                let d = round - 9 + cycle * 2;
                [d % 3, 3 + ((d + 1) % 3), 6 + ((d + 2) % 3)]
            };

            // Temporarily ban 1-2 of the ruined dishes so repair jumps to a genuinely new basin!
            ban_mask.fill(0);
            ban_mask[cur_rec9[ruin_slots[0]]] = 1;
            if round % 2 == 1 {
                ban_mask[cur_rec9[ruin_slots[1]]] = 1;
            }

            // Build proxy price matrix for repair
            let ses_ref = [&f_ses[0], &f_ses[1], &f_ses[2]];
            fill_team_price_matrix(
                ch3,
                ses_ref,
                recipes,
                true,
                state.cfg.enable_disk_amber,
                state.cfg.enable_condiment,
                &state.best_cond_bonus,
                self.disk_lvs,
                p_buf,
            );

            // Compute remaining materials after keeping the 6 unruined dishes
            let mut is_ruin = [false; 9];
            is_ruin[ruin_slots[0]] = true;
            is_ruin[ruin_slots[1]] = true;
            is_ruin[ruin_slots[2]] = true;

            let mut rem_mat = *mats;
            let mut used_r = vec![0u8; self.r_cnt];
            for i in 0..9 {
                if is_ruin[i] { continue; }
                let r = cur_rec9[i];
                used_r[r] = 1;
                let ml = recipes.mat_len[r] as usize;
                let red = &self.chef_mat_red[i / 3];
                for j in 0..ml {
                    let mid = recipes.mat_ids[r][j] as usize;
                    let mq = if self.any_mat_red && red[mid] > 0 {
                        (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                    } else {
                        recipes.mat_qtys[r][j] as i32
                    };
                    rem_mat[mid] -= mq * cur_qty9[i];
                }
            }
            for m in 1..47 {
                if rem_mat[m] < 0 { rem_mat[m] = 0; }
            }

            let mut bon = [0i32; 3];
            if state.cfg.enable_disk_amber {
                for kk in 0..3 {
                    let elv = self.disk_max_lv[kk]
                        + self.disk_extra_lv[kk]
                        + if best_ev.used_suit[kk] == Some(SUIT_ENHANCE) { 2 } else { 0 };
                    bon[kk] = (best_ev.used_x[kk] as i32) * (elv as i32);
                }
            }
            let sw = scarce_weights[round % scarce_weights.len()];
            let mut cand_rec9 = cur_rec9;
            let mut repair_ok = true;

            for &slot in &ruin_slots {
                let k = slot / 3;
                let red = &self.chef_mat_red[k];
                let row_off = k * self.r_cnt;
                let mut best_rk = -1.0f64;
                let mut best_r = None;
                let mut best_q = 0i32;
                for r in 0..self.r_cnt {
                    if used_r[r] != 0 || ban_mask[r] != 0 { continue; }
                    let sp = p_buf[row_off + r];
                    if sp <= 0 { continue; }
                    let rar = recipes.rarity[r] as usize;
                    let mut q = recipes.base_cap[r] + bon[k] + f_ses[k].self_max_limit[rar] as i32;
                    let ml = recipes.mat_len[r] as usize;
                    for j in 0..ml {
                        let mid = recipes.mat_ids[r][j] as usize;
                        let mq = if self.any_mat_red && red[mid] > 0 {
                            (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                        } else {
                            recipes.mat_qtys[r][j] as i32
                        };
                        let av = rem_mat[mid] / mq;
                        if av < q {
                            q = av;
                            if q == 0 { break; }
                        }
                    }
                    if q <= 0 { continue; }
                    let v = (sp * q) as f64;
                    let rk = if sw > 0.0 {
                        let mut dc = 0.0f64;
                        for j in 0..ml {
                            let mid = recipes.mat_ids[r][j] as usize;
                            let mq = if self.any_mat_red && red[mid] > 0 {
                                (recipes.mat_qtys[r][j] as i32 - red[mid] as i32).max(1)
                            } else {
                                recipes.mat_qtys[r][j] as i32
                            };
                            dc += ((mq * q) as f64) / (rem_mat[mid].max(1) as f64);
                        }
                        v / (1.0 + sw * dc)
                    } else {
                        v
                    };
                    if rk > best_rk {
                        best_rk = rk;
                        best_r = Some(r);
                        best_q = q;
                    }
                }
                if let Some(br) = best_r {
                    cand_rec9[slot] = br;
                    used_r[br] = 1;
                    let ml = recipes.mat_len[br] as usize;
                    for j in 0..ml {
                        let mid = recipes.mat_ids[br][j] as usize;
                        let mq = if self.any_mat_red && red[mid] > 0 {
                            (recipes.mat_qtys[br][j] as i32 - red[mid] as i32).max(1)
                        } else {
                            recipes.mat_qtys[br][j] as i32
                        };
                        rem_mat[mid] = (rem_mat[mid] - mq * best_q).max(0);
                    }
                } else {
                    repair_ok = false;
                    break;
                }
            }
            if !repair_ok {
                continue;
            }

            let mut cand_qty9 = cur_qty9;
            let extra = if state.cfg.enable_disk_amber && bon[0] + bon[1] + bon[2] > 0 {
                Some(bon)
            } else {
                None
            };
            // Local search WITHOUT ban_mask (so it can freely refine the new basin!)
            let sc = self.proxy_local_search(
                state,
                &f_ses,
                &mut cand_rec9,
                &mut cand_qty9,
                extra,
                [None, None, None],
                [0, 0, 0],
                None,
                2,
                true,
                p_buf,
            );
            if sc <= 0 || cand_rec9 == best_ev.rec9 {
                continue;
            }
            let mut eq_ids = cur_eq_ids;
            if state.cfg.enable_equip {
                if let Some((ne, _)) = pick_equips(state, ch3, &coupled_ses, self.disk_lvs, &cand_rec9, &cand_qty9, true, sc) {
                    eq_ids = [ne[0].id, ne[1].id, ne[2].id];
                }
            }
            if let Some(ev) = self.eval_exhaustive_x(state, &cand_rec9, eq_ids, 3000, p_buf) {
                if ev.grand_total > best_ev.grand_total {
                    *best_ev = ev;
                }
            }
        }
    }
    /// Upgrade #10: Cap-Aware 280-Partition Reassignment (places abundant high-value dishes onto multi-席丰陨 chefs!)
    fn run_cap_aware_280(&self, state: &SolverState, best_ev: &mut FullTeamEval, p_buf: &mut [i32]) {
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let (coupled_ses, f_ses) = self.compute_exact_ses(state, &best_ev.rec9, best_ev.equip_ids);
        let cands = cap_aware_280_candidates(
            state,
            ch3,
            &f_ses,
            &best_ev.disk_results,
            &best_ev.chef_cond_ids,
            &best_ev.used_x,
            &best_ev.used_suit,
            &self.chef_mat_red,
            self.any_mat_red,
            &best_ev.rec9,
        );
        let cur_eq_ids = best_ev.equip_ids;
        let cur_qty9 = best_ev.qty9;
        for cap_rec9 in cands {
            if let Some(ev) = self.eval_exhaustive_x(state, &cap_rec9, cur_eq_ids, 3500, p_buf) {
                if ev.grand_total > best_ev.grand_total {
                    *best_ev = ev;
                }
            }
            if state.cfg.enable_equip {
                if let Some((ne, _)) = pick_equips(
                    state, ch3, &coupled_ses, self.disk_lvs, &cap_rec9, &cur_qty9, true, best_ev.grand_total,
                ) {
                    let ne_ids = [ne[0].id, ne[1].id, ne[2].id];
                    if ne_ids != cur_eq_ids {
                        if let Some(ev) = self.eval_exhaustive_x(state, &cap_rec9, ne_ids, 3500, p_buf) {
                            if ev.grand_total > best_ev.grand_total {
                                *best_ev = ev;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Upgrade #7: Lagrangian Dual Shadow-Price + Multi-Dish Exact-Final-Price Beam Search!
    /// Automatically breaks 3~6-dish simultaneous scarce-material local optima (like #24 & #04)!
    fn run_lagrangian_9_upgrade(&self, state: &SolverState, best_ev: &mut FullTeamEval, p_buf: &mut [i32]) {
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let (coupled_ses, f_ses) = self.compute_exact_ses(state, &best_ev.rec9, best_ev.equip_ids);
        let (cands, _) = solve_lagrangian_beam_9(
            state,
            ch3,
            &f_ses,
            &best_ev.disk_results,
            &best_ev.chef_cond_ids,
            &best_ev.used_x,
            &best_ev.used_suit,
            &self.chef_mat_red,
            self.any_mat_red,
            &best_ev.rec9,
            48,
            6,
        );
        let cur_eq_ids = best_ev.equip_ids;
        let cur_qty9 = best_ev.qty9;
        for (cand_rec9, _) in cands {
            if cand_rec9 == best_ev.rec9 {
                continue;
            }
            if let Some(ev) = self.eval_exhaustive_x(state, &cand_rec9, cur_eq_ids, 3500, p_buf) {
                if ev.grand_total > best_ev.grand_total {
                    *best_ev = ev;
                }
            }
            if state.cfg.enable_equip {
                if let Some((ne, _)) = pick_equips(
                    state, ch3, &coupled_ses, self.disk_lvs, &cand_rec9, &cur_qty9, true, best_ev.grand_total,
                ) {
                    let ne_ids = [ne[0].id, ne[1].id, ne[2].id];
                    if ne_ids != cur_eq_ids {
                        if let Some(ev) = self.eval_exhaustive_x(state, &cand_rec9, ne_ids, 3500, p_buf) {
                            if ev.grand_total > best_ev.grand_total {
                                *best_ev = ev;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Upgrade #8: Disk-Color × Condiment × Equip Joint Clustered Package Search!
    /// Aligns a chef's 3 dishes simultaneously with their real disk color slots (Blue=flavor, Red=tech) + matching condiment + matching equip!
    fn run_disk_cond_equip_clustered(&self, state: &SolverState, best_ev: &mut FullTeamEval, p_buf: &mut [i32]) {
        if !state.cfg.enable_disk_amber {
            return;
        }
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let recipes = &state.recipes;

        for k in 0..3 {
            let mut red_cnt = 1usize; // includes wild slot
            let mut blue_cnt = 1usize;
            for &col in &self.disk_slots3[k] {
                if col == 1 { red_cnt += 1; }
                else if col == 3 { blue_cnt += 1; }
            }
            let (coupled_ses, f_ses) = self.compute_exact_ses(state, &best_ev.rec9, best_ev.equip_ids);
            let eff_t = EffectiveChefTech::from(ch3[k], &f_ses[k]);
            let mut flav_rev = [0.0f64; 6];
            let mut tech_rev = [0.0f64; 6];

            for r in 0..self.r_cnt {
                let lim = recipes.max_limit[r];
                let (sp, eb, ratio) = cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t, recipes, r, lim);
                if ratio == 0 || sp <= 0 { continue; }
                let w = eb * (lim as f64);
                let fl = recipes.flavor_idx[r] as usize;
                if fl < 6 { flav_rev[fl] += w; }
                let sm = recipes.skill_mask[r];
                for a in 0..6 {
                    if (sm & (1u8 << a)) != 0 {
                        tech_rev[a] += w;
                    }
                }
            }

            let mut bon = [0i32; 3];
            for kk in 0..3 {
                let elv = self.disk_max_lv[kk]
                    + self.disk_extra_lv[kk]
                    + if best_ev.used_suit[kk] == Some(SUIT_ENHANCE) { 2 } else { 0 };
                bon[kk] = (best_ev.used_x[kk] as i32) * (elv as i32);
            }
            let extra = if bon[0] + bon[1] + bon[2] > 0 { Some(bon) } else { None };
            let amber_pct_unit = (3.0 + 3.0 * ((self.disk_lvs[k] - 1) as f64)) / 100.0;

            // Collect top-2 flavors (if blue_cnt >= 2) and top-2 techs (if red_cnt >= 2)
            let mut targets: Vec<(u8, usize)> = Vec::with_capacity(4); // (0=flavor, 1=tech), axis
            if blue_cnt >= 2 {
                let mut f_ord: [usize; 6] = [0, 1, 2, 3, 4, 5];
                f_ord.sort_unstable_by(|&a, &b| flav_rev[b].partial_cmp(&flav_rev[a]).unwrap_or(std::cmp::Ordering::Equal));
                for &fl in f_ord.iter().take(2) {
                    if flav_rev[fl] > 0.0 { targets.push((0, fl)); }
                }
            }
            if red_cnt >= 2 {
                let mut t_ord: [usize; 6] = [0, 1, 2, 3, 4, 5];
                t_ord.sort_unstable_by(|&a, &b| tech_rev[b].partial_cmp(&tech_rev[a]).unwrap_or(std::cmp::Ordering::Equal));
                for &tx in t_ord.iter().take(2) {
                    if tech_rev[tx] > 0.0 { targets.push((1, tx)); }
                }
            }

            for (kind, axis) in targets {
                // Find best matching condiment for this flavor/tech cluster
                let mut best_cid: Option<usize> = None;
                if state.cfg.enable_condiment && state.cond_k > 0 {
                    let mut bc_sc = 0.0f64;
                    for cid in 0..state.cond_k {
                        let off = cid * self.r_cnt;
                        let mut s = 0.0f64;
                        let mut hits = 0usize;
                        for r in 0..self.r_cnt {
                            let match_ax = if kind == 0 {
                                recipes.flavor_idx[r] as usize == axis
                            } else {
                                (recipes.skill_mask[r] & (1u8 << axis)) != 0
                            };
                            if !match_ax { continue; }
                            let b = state.cond_bonus[off + r];
                            if b > 0.0 {
                                s += b * recipes.price[r];
                                hits += 1;
                                if hits >= 20 { break; }
                            }
                        }
                        if s > bc_sc {
                            bc_sc = s;
                            best_cid = Some(cid);
                        }
                    }
                }

                // Construct boosted SkillEffect for chef k favoring this exact disk-color + condiment package
                let mut boost_f = f_ses;
                if kind == 0 {
                    boost_f[k].use_flavor[axis] += amber_pct_unit * (blue_cnt as f64);
                } else {
                    boost_f[k].use_tech[axis] += amber_pct_unit * (red_cnt as f64);
                }
                let mut locked = [None; 3];
                locked[k] = best_cid;
                let mut test_rec9 = best_ev.rec9;
                let mut test_qty9 = best_ev.qty9;
                let sc = self.proxy_local_search(
                    state,
                    &boost_f,
                    &mut test_rec9,
                    &mut test_qty9,
                    extra,
                    locked,
                    [0, 0, 0],
                    None,
                    2,
                    false,
                    p_buf,
                );
                if sc <= 0 || test_rec9 == best_ev.rec9 {
                    continue;
                }
                if let Some(ev) = self.eval_exhaustive_x(state, &test_rec9, best_ev.equip_ids, 2500, p_buf) {
                    if ev.grand_total > best_ev.grand_total {
                        *best_ev = ev;
                    }
                }
                if state.cfg.enable_equip {
                    if let Some((ne, _)) = pick_equips(
                        state, ch3, &coupled_ses, self.disk_lvs, &test_rec9, &test_qty9, true, sc,
                    ) {
                        let ne_ids = [ne[0].id, ne[1].id, ne[2].id];
                        if ne_ids != best_ev.equip_ids {
                            if let Some(ev) = self.eval_exhaustive_x(state, &test_rec9, ne_ids, 2500, p_buf) {
                                if ev.grand_total > best_ev.grand_total {
                                    *best_ev = ev;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Upgrade #9: Explicit PerSkill (e.g. 小乔 Steam +4%/dish across all 9 dishes) Steam-Stacking Sweep!
    fn run_per_skill_sweep(&self, state: &SolverState, best_ev: &mut FullTeamEval, p_buf: &mut [i32]) {
        if !state.cfg.enable_full_auras {
            return;
        }
        let mut active_axis: Option<usize> = None;
        for k in 0..3 {
            let ch = &state.chefs[self.team[k]];
            if ch.per_skill_len > 0 {
                let op = state.aura_ops[ch.per_skill_start as usize];
                active_axis = Some((op.cond_val as usize).min(5));
                break;
            }
        }
        let axis = match active_axis {
            Some(a) => a,
            None => return,
        };
        let mask = 1u8 << axis;
        let [c0, c1, c2] = self.team;
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let opt_coupled = build_coupled_ses(state, self.team, [[3; 6]; 3], [1, 1, 1], [9; 6]);
        let base_f = self.apply_equip_ids(state, &opt_coupled, best_ev.equip_ids);

        // Try forcing 1, 2, or all 3 chefs onto `axis` (Steam) recipes + high bonus guidance!
        let masks_to_try = [
            [mask, mask, mask],
            [mask, mask, 0],
            [mask, 0, mask],
            [0, mask, mask],
        ];
        let mut bon = [0i32; 3];
        if state.cfg.enable_disk_amber {
            for kk in 0..3 {
                let elv = self.disk_max_lv[kk]
                    + self.disk_extra_lv[kk]
                    + if best_ev.used_suit[kk] == Some(SUIT_ENHANCE) { 2 } else { 0 };
                bon[kk] = (best_ev.used_x[kk] as i32) * (elv as i32);
            }
        }
        let extra = if state.cfg.enable_disk_amber && bon[0] + bon[1] + bon[2] > 0 { Some(bon) } else { None };

        for req in masks_to_try {
            let mut test_rec9 = best_ev.rec9;
            let mut test_qty9 = best_ev.qty9;
            let mut used = vec![0u8; self.r_cnt];
            for s in 0..9 {
                if req[s / 3] == 0 {
                    used[test_rec9[s]] = 1;
                }
            }
            let mut ok = true;
            for k in 0..3 {
                if req[k] == 0 { continue; }
                let eff_t = EffectiveChefTech::from(ch3[k], &base_f[k]);
                let mut cands: Vec<(usize, i32)> = Vec::new();
                for r in 0..self.r_cnt {
                    if used[r] != 0 || (state.recipes.skill_mask[r] & mask) == 0 { continue; }
                    let lim = state.recipes.max_limit[r];
                    let (sp, _, ratio) = cal_price_and_base_fast(ch3[k], &base_f[k], &eff_t, &state.recipes, r, lim);
                    if ratio > 0 && sp > 0 {
                        cands.push((r, sp * (lim + bon[k])));
                    }
                }
                cands.sort_unstable_by(|a, b| b.1.cmp(&a.1));
                if cands.len() < 3 { ok = false; break; }
                for j in 0..3 {
                    test_rec9[k * 3 + j] = cands[j].0;
                    used[cands[j].0] = 1;
                }
            }
            if !ok { continue; }

            let sc = self.proxy_local_search(
                state, &base_f, &mut test_rec9, &mut test_qty9, extra, [None, None, None], req, None, 2, true, p_buf,
            );
            if sc <= 0 || test_rec9 == best_ev.rec9 { continue; }
            let mut eq_ids = best_ev.equip_ids;
            if state.cfg.enable_equip {
                if let Some((ne, _)) = pick_equips(state, ch3, &opt_coupled, self.disk_lvs, &test_rec9, &test_qty9, true, sc) {
                    eq_ids = [ne[0].id, ne[1].id, ne[2].id];
                }
            }
            if let Some(ev) = self.eval_exhaustive_x(state, &test_rec9, eq_ids, 3500, p_buf) {
                if ev.grand_total > best_ev.grand_total {
                    *best_ev = ev;
                }
            }
        }
    }
}

/// Stage 6 Ultra Global Optimizer for Top Champion Teams (max tier only!).
/// Runs all 6 seatings/starts + SameSkill enforcement + Exhaustive 3-Chef 席丰陨 +
/// Equip-Prototype Multi-Start + Condiment-Clustered 3-Dish Re-Selection +
/// 10-Round Ruin-and-Recreate ILS + Exact 280-Partition + Exact Equip/1-Opt/2-Opt Polish!
pub fn optimize_team_ultra(
    state: &mut SolverState,
    c0: usize,
    c1: usize,
    c2: usize,
    init_rec9: [usize; 9],
) -> Option<FullTeamEval> {
    // 1. Find best seat ordering using HEAD-identical base evaluation (strictly preserves S_old!)
    let mut best_ev = evaluate_full_team_base(state, c0, c1, c2, init_rec9, false, false);
    let has_next_0 = state.chefs[c0].next_len > 0;
    let has_next_1 = state.chefs[c1].next_len > 0;
    let has_next_2 = state.chefs[c2].next_len > 0;
    if has_next_0 || has_next_1 || has_next_2 {
        let perms = [
            [c0, c2, c1],
            [c1, c0, c2],
            [c1, c2, c0],
            [c2, c0, c1],
            [c2, c1, c0],
        ];
        let cnt_next = (has_next_0 as u8) + (has_next_1 as u8) + (has_next_2 as u8);
        for p in &perms {
            if cnt_next == 1 && state.chefs[p[2]].next_len > 0 {
                continue;
            }
            if let Some(cand) = evaluate_full_team_base(state, p[0], p[1], p[2], init_rec9, false, false) {
                if best_ev.as_ref().map_or(true, |b| cand.grand_total > b.grand_total) {
                    best_ev = Some(cand);
                }
            }
        }
    } else {
        for p in &[[c2, c1, c0], [c1, c2, c0]] {
            if let Some(cand) = evaluate_full_team_base(state, p[0], p[1], p[2], init_rec9, false, false) {
                if best_ev.as_ref().map_or(true, |b| cand.grand_total > b.grand_total) {
                    best_ev = Some(cand);
                }
            }
        }
    }

    let mut best = best_ev?;
    let ut = UltraTeam::new(state, best.team);
    let mut p_buf = vec![0i32; 3 * ut.r_cnt];

    // Monotonicity Floor: evaluate caller's exact `init_rec9` into a separate floor candidate
    // (guarantees `Ultra >= init_rec9` without perturbing Phase A!)
    let mut init_floor: Option<FullTeamEval> = None;
    {
        let ut_init = UltraTeam::new(state, [c0, c1, c2]);
        let (c_init, _) = ut_init.compute_exact_ses(state, &init_rec9, best.equip_ids);
        let ch_init = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let mut init_eq_ids = best.equip_ids;
        if state.cfg.enable_equip {
            let mut dummy_q = [1i32; 9];
            for i in 0..9 { dummy_q[i] = state.recipes.max_limit[init_rec9[i]].max(1); }
            if let Some((ne, _)) = pick_equips(state, ch_init, &c_init, ut_init.disk_lvs, &init_rec9, &dummy_q, true, 0) {
                init_eq_ids = [ne[0].id, ne[1].id, ne[2].id];
            }
        }
        if let Some(mut ev_in) = ut_init.eval_exhaustive_x(state, &init_rec9, init_eq_ids, 4000, &mut p_buf) {
            if state.cfg.enable_equip {
                if let Some(eq_ev) = optimize_equips_exact_joint(state, &ev_in, 4000, &mut p_buf) {
                    if eq_ev.grand_total > ev_in.grand_total {
                        ev_in = eq_ev;
                    }
                }
            }
            init_floor = Some(ev_in);
        }
    }

    // =========================================================================
    // PHASE A: Complete Original Ultra Pipeline (S_old strictly preserved!)
    // =========================================================================
    if let Some(ev) = ut.eval_exhaustive_x(state, &best.rec9, best.equip_ids, 4000, &mut p_buf) {
        if ev.grand_total > best.grand_total {
            best = ev;
        }
    }
    let mut phase_a_converged_c0 = false;
    for cycle in 0..2usize {
        let prev_gt = best.grand_total;
        ut.run_same_skill_enforced(state, &mut best, &mut p_buf);
        ut.run_equip_prototype_multistart(state, &mut best, &mut p_buf);
        ut.run_condiment_clustered_search(state, &mut best, &mut p_buf);
        ut.run_ils_ruin_recreate(state, &mut best, &mut p_buf, cycle);
        ut.exact_polish_full(state, &mut best, true, &mut p_buf);
        if best.grand_total <= prev_gt {
            if cycle == 0 {
                phase_a_converged_c0 = true;
            }
            break;
        }
    }

    // =========================================================================
    // PHASE B: Strictly Additive Ultra+ Expansion (S_new = S_old ∪ S_extra)
    // Preserves `phase_a_best` untouched as a mathematical floor; seeds `best_b`
    // from Stage 2's additive Lagrangian/PerSkill basin (if distinct from Phase A's
    // start) or `phase_a_best`, runs the full Ultra+ operator chain, and takes
    // `max(phase_a_best, best_b, init_floor)`!
    // =========================================================================
    let phase_a_best = best.clone();
    let [b0, b1, b2] = best.team;
    let mut from_phase_a = false;
    let mut best_b = match evaluate_full_team_ex(state, b0, b1, b2, init_rec9, false, false) {
        Some(ev_plus) if ev_plus.rec9 != phase_a_best.rec9 => ev_plus,
        _ => {
            from_phase_a = true;
            best
        }
    };
    if !from_phase_a {
        if let Some(ev) = ut.eval_exhaustive_x(state, &best_b.rec9, best_b.equip_ids, 4000, &mut p_buf) {
            if ev.grand_total > best_b.grand_total {
                best_b = ev;
            }
        }
    }
    for cycle in 0..2usize {
        let prev_gt = best_b.grand_total;
        let skip_dup_c0 = cycle == 0 && from_phase_a && phase_a_converged_c0;
        if !skip_dup_c0 {
            ut.run_same_skill_enforced(state, &mut best_b, &mut p_buf);
        }
        ut.run_per_skill_sweep(state, &mut best_b, &mut p_buf);
        ut.run_disk_cond_equip_clustered(state, &mut best_b, &mut p_buf);
        ut.run_cap_aware_280(state, &mut best_b, &mut p_buf);
        ut.run_lagrangian_9_upgrade(state, &mut best_b, &mut p_buf);
        // Bit-exact short-circuit: when Phase A already converged in cycle 0 on this exact state
        // AND none of the 4 new Ultra+ operators changed `best_b`, re-running the deterministic
        // Phase-A cycle-0 operators on the exact same state is guaranteed to be a no-op!
        if skip_dup_c0
            && best_b.grand_total == prev_gt
            && best_b.rec9 == phase_a_best.rec9
            && best_b.equip_ids == phase_a_best.equip_ids
        {
            break;
        }
        ut.run_equip_prototype_multistart(state, &mut best_b, &mut p_buf);
        ut.run_condiment_clustered_search(state, &mut best_b, &mut p_buf);
        ut.run_ils_ruin_recreate(state, &mut best_b, &mut p_buf, cycle);
        ut.exact_polish_full(state, &mut best_b, true, &mut p_buf);
        ut.run_cap_aware_280(state, &mut best_b, &mut p_buf);
        if best_b.grand_total <= prev_gt {
            break;
        }
    }
    best = if best_b.grand_total >= phase_a_best.grand_total {
        best_b
    } else {
        phase_a_best
    };

    // Final high-precision exact verification (20,000 B&B nodes + exhaustive 席丰陨 + exact full-462 equip joint check!)
    if let Some(ev) = ut.eval_exhaustive_x(state, &best.rec9, best.equip_ids, 20000, &mut p_buf) {
        if ev.grand_total >= best.grand_total {
            best = ev;
        }
    }
    if state.cfg.enable_equip {
        if let Some(eq_ev) = optimize_equips_exact_joint(state, &best, 20000, &mut p_buf) {
            if eq_ev.grand_total > best.grand_total {
                best = eq_ev;
                if let Some(ev2) = ut.eval_exhaustive_x(state, &best.rec9, best.equip_ids, 20000, &mut p_buf) {
                    if ev2.grand_total >= best.grand_total {
                        best = ev2;
                    }
                }
            }
        }
    }

    // Compare against Monotonicity Floor (and give it 1 quick exact polish if it beats `best`!)
    if let Some(mut fl) = init_floor {
        if fl.grand_total > best.grand_total {
            let ut_fl = UltraTeam::new(state, fl.team);
            ut_fl.run_lagrangian_9_upgrade(state, &mut fl, &mut p_buf);
            ut_fl.exact_polish_full(state, &mut fl, false, &mut p_buf);
            if fl.grand_total > best.grand_total {
                best = fl;
            }
        }
    }

    Some(best)
}
