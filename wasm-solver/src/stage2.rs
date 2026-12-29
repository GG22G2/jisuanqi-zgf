use crate::disk_cond::{
    optimize_disk_for_single_chef, solve_condiments_1_per_chef, DiskResult, AMBER_ID_XIFENG,
    SUIT_ENHANCE, SUIT_RANK,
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
struct EquipPick {
    id: i32,
    copies: i16,
    score: i32,
    se: SkillEffect,
}

fn build_coupled_ses(
    state: &SolverState,
    team: [usize; 3],
    per_rank_stacks: [i32; 3],
    same_skill_flag: [i32; 3],
    steam_dish_count: i32,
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

        // Self PerRank
        let pr_s = base_chef.self_per_rank_start as usize;
        let pr_e = pr_s + base_chef.self_per_rank_len as usize;
        let stk = per_rank_stacks[slot];
        if stk > 0 {
            for op in &ops[pr_s..pr_e] {
                se.apply_op(op, base_chef.tag_mask, stk);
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
                // Conditional Partial PerRank (applies to ALL 3 chefs!)
                let ostk = per_rank_stacks[other];
                if ostk > 0 && oc.partial_per_rank_len > 0 {
                    let s = oc.partial_per_rank_start as usize;
                    let e = s + oc.partial_per_rank_len as usize;
                    for op in &ops[s..e] {
                        se.apply_op(op, base_chef.tag_mask, ostk);
                    }
                }
                // Conditional Partial SameSkill
                if same_skill_flag[other] != 0 && oc.same_skill_len > 0 {
                    let s = oc.same_skill_start as usize;
                    let e = s + oc.same_skill_len as usize;
                    for op in &ops[s..e] {
                        se.apply_op(op, base_chef.tag_mask, 1);
                    }
                }
                // Conditional Partial PerSkill
                if steam_dish_count > 0 && oc.per_skill_len > 0 {
                    let s = oc.per_skill_start as usize;
                    let e = s + oc.per_skill_len as usize;
                    for op in &ops[s..e] {
                        se.apply_op(op, base_chef.tag_mask, steam_dish_count);
                    }
                }
            }
        }
        out[slot] = se;
    }
    out
}

#[inline(always)]
fn apply_equip_ops(state: &SolverState, base_se: &SkillEffect, chef: &ChefData, eq_idx: usize) -> SkillEffect {
    let mut se = *base_se;
    let eq = &state.equips[eq_idx];
    let s = eq.ops_start as usize;
    let e = s + eq.ops_len as usize;
    let ops = &state.equip_ops[s..e];
    for op in ops {
        se.apply_op(op, chef.tag_mask, 1);
        if chef.double_equip {
            se.apply_op(op, chef.tag_mask, 1);
        }
    }
    se
}

fn pick_equips(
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
fn fill_self_lim(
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
    let team = [c0, c1, c2];
    let r_cnt = state.recipes.r_count;
    let enable_full_auras = state.cfg.enable_full_auras;
    let enable_disk = state.cfg.enable_disk_amber;
    let enable_cond = state.cfg.enable_condiment;
    let allow_partial = state.cfg.allow_partial_qty;
    let deep_search = state.cfg.deep_search_mode;

    let has_any_cond_aura =
        state.chefs[c0].has_cond_aura || state.chefs[c1].has_cond_aura || state.chefs[c2].has_cond_aura;

    let mut coupled_ses = build_coupled_ses(state, team, [3, 3, 3], [1, 1, 1], 4);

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

    // Helper: construct fresh 9 recipes tailored to teamP
    let construct_9 = |p_mat: &[i32],
                       ses: &[SkillEffect; 3],
                       x_bon: Option<[i32; 3]>,
                       used_r: &mut [u8]|
     -> Option<[usize; 9]> {
        let recipes = &state.recipes;
        let mut rem_mat = state.materials;
        used_r.fill(0);
        let mut slot_cnt = [0usize; 3];
        let mut out = [0usize; 9];

        // Top 70 recipes per chef slot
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
            if arr.len() > 70 {
                arr.select_nth_unstable_by(70, |a, b| b.1.cmp(&a.1));
                arr.truncate(70);
            }
            arr.sort_unstable_by(|a, b| b.1.cmp(&a.1));
            top_lists[k] = arr;
        }

        for _step in 0..9 {
            let mut best_val = -1i32;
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
                    let v = p_mat[row_off + r] * q;
                    if v > best_val {
                        best_val = v;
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

    let q_nodes = if fast_mode { 450 } else { 2000 };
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

    // Borrow split: clone teamP? No, just use a temporary used_r!
    let mut used_r_tmp = vec![0u8; r_cnt];
    if let Some(fresh_rec) = construct_9(&state.scratch_team_p, &coupled_ses, None, &mut used_r_tmp) {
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

    if enable_disk && !fast_mode {
        let x_hint = [
            if disk_green_cnt[0] > 0 { disk_green_cnt[0] as i32 * disk_max_lv[0] as i32 } else { 0 },
            if disk_green_cnt[1] > 0 { disk_green_cnt[1] as i32 * disk_max_lv[1] as i32 } else { 0 },
            if disk_green_cnt[2] > 0 { disk_green_cnt[2] as i32 * disk_max_lv[2] as i32 } else { 0 },
        ];
        if x_hint[0] + x_hint[1] + x_hint[2] > 0 {
            if let Some(fresh_x) = construct_9(&state.scratch_team_p, &coupled_ses, Some(x_hint), &mut used_r_tmp) {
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
                    1500,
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
    if sc <= 0 {
        return None;
    }

    // 3. Optimize 3-Star Equips
    let chefs3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
    let (mut eq_picks, _) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &rec9, &qty9, !fast_mode, sc)?;

    // Helper: Full-system-aware 1-recipe swap + 9-dish re-assignment + Enhanced Bottleneck 2-Opt!
    let run_full_recipe_swap = |cur_ses: &[SkillEffect; 3],
                                cur_rec9: &mut [usize; 9],
                                cur_qty9: &mut [i32; 9],
                                extra_lim: Option<[i32; 3]>,
                                max_passes: usize,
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
            2500,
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
        let swap_cand_lim = if deep_search { 90usize } else { 75usize };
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
                        1500,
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
                        2500,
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
                        2500,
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

        // Enhanced Bottleneck 2-Opt Swap!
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
        let scarce_thresh = if deep_search { 0.65 } else { 0.72 };
        for m in 1..47 {
            if mats[m] > 0 && (used_mat[m] as f64) >= (mats[m] as f64) * scarce_thresh {
                scarce_mat[m] = true;
            }
        }
        let mut slot_scarce_mask = [0u64; 9];
        let mut bottleneck_slots = [0usize; 9];
        let mut b_len = 0usize;
        for i in 0..9 {
            let r = cur_rec9[i];
            let ml = recipes.mat_len[r] as usize;
            let mut mask = 0u64;
            for j in 0..ml {
                let mid = recipes.mat_ids[r][j] as usize;
                if scarce_mat[mid] {
                    mask |= 1u64 << mid;
                }
            }
            slot_scarce_mask[i] = mask;
            if mask != 0 {
                bottleneck_slots[b_len] = i;
                b_len += 1;
            }
        }

        if b_len >= 2 {
            let mut pairs = [(0usize, 0usize); 36];
            let mut p_len = 0usize;
            for a in 0..b_len {
                for b in (a + 1)..b_len {
                    let s1 = bottleneck_slots[a];
                    let s2 = bottleneck_slots[b];
                    if (slot_scarce_mask[s1] & slot_scarce_mask[s2]) != 0 {
                        pairs[p_len] = (s1, s2);
                        p_len += 1;
                    }
                }
            }
            // In deep_search mode, also add pairs involving any slot cooked below its base cap!
            if deep_search && p_len < 14 {
                for s1 in 0..9 {
                    let r1 = cur_rec9[s1];
                    if cur_qty9[s1] < recipes.max_limit[r1] {
                        for s2 in (s1 + 1)..9 {
                            if p_len >= 14 { break; }
                            let mut dup = false;
                            for p in 0..p_len {
                                if pairs[p] == (s1, s2) { dup = true; break; }
                            }
                            if !dup && (slot_scarce_mask[s1] != 0 || slot_scarce_mask[s2] != 0) {
                                pairs[p_len] = (s1, s2);
                                p_len += 1;
                            }
                        }
                    }
                }
            }

            let max_pairs = p_len.min(if deep_search { 14 } else { 8 });
            let two_opt_w = if deep_search { 24usize } else { 15usize };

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

                // Precompute constant sum_max of the other 7 slots for O(1) 2-opt upper-bound rejection
                // Works for 100% of teams including 冬花 MaterialReduce + 席丰陨 + 糕苏苏!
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
                            break; // list2 is sorted descending by true upper bound g2!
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
                            900,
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
                        2500,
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
                                2500,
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
                } else {
                    cur_rec9[s1] = old1;
                    cur_rec9[s2] = old2;
                    in_set_buf[old1] = 1;
                    in_set_buf[old2] = 1;
                }
            }
        }
        eq_score
    };

    // Separate local buffers so borrow checker is happy & zero extra overhead
    let mut eq_p_buf = vec![0i32; 3 * r_cnt];
    let mut in_set_buf = vec![0u8; r_cnt];

    // 4. Full-system-aware 1-recipe swap + 2-opt before 席丰陨
    let mut alt_rec9_cand: Option<[usize; 9]> = None;
    if !fast_mode {
        let eq_ses = [eq_picks[0].se, eq_picks[1].se, eq_picks[2].se];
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
        run_full_recipe_swap(&eq_ses, &mut rec9, &mut qty9, None, 2, &mut eq_p_buf, &mut in_set_buf);
        if let Some(xh) = x_hint_swap {
            let sc_hint = run_full_recipe_swap(
                &eq_ses,
                &mut rec_with_hint,
                &mut qty_with_hint,
                Some(xh),
                2,
                &mut eq_p_buf,
                &mut in_set_buf,
            );
            if sc_hint > 0 && rec_with_hint != rec9 {
                alt_rec9_cand = Some(rec_with_hint);
            }
        }
        if let Some((new_eq, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &rec9, &qty9, true, sc) {
            eq_picks = new_eq;
        }
    }

    // Strict verification of conditional auras (PerRank, SameSkill, PerSkill)
    let verify_and_rebuild_auras = |cur_rec9: &[usize; 9],
                                    cur_qty9: &[i32; 9],
                                    cur_coupled: &[SkillEffect; 3],
                                    cur_eq: &[EquipPick; 3]|
     -> Option<([SkillEffect; 3], [EquipPick; 3])> {
        if !has_any_cond_aura {
            return Some((*cur_coupled, *cur_eq));
        }
        let mut actual_per_rank = [0i32; 3];
        let mut actual_same_skill = [0i32; 3];
        let mut actual_steam_cnt = 0i32;

        for k in 0..3 {
            let ch = &state.chefs[team[k]];
            let eff_t = EffectiveChefTech::from(ch, &cur_eq[k].se);
            let mut common_mask = 0b111111u8;
            for j in 0..3 {
                let r = cur_rec9[k * 3 + j];
                let sm = state.recipes.skill_mask[r];
                if (sm & 32) != 0 {
                    actual_steam_cnt += 1;
                }
                common_mask &= sm;
                let ratio = quality_ratio_fast(&eff_t, &state.recipes, r);
                if ratio >= 4 {
                    // 神级(4) 或 传级(5)
                    actual_per_rank[k] += 1;
                }
            }
            actual_same_skill[k] = if common_mask != 0 { 1 } else { 0 };
        }
        let new_coupled = build_coupled_ses(state, team, actual_per_rank, actual_same_skill, actual_steam_cnt);
        let (new_eq, _) = pick_equips(state, chefs3, &new_coupled, disk_lvs, cur_rec9, cur_qty9, !fast_mode, sc)?;
        Some((new_coupled, new_eq))
    };

    let (v_coupled, v_eq) = verify_and_rebuild_auras(&rec9, &qty9, &coupled_ses, &eq_picks)?;
    coupled_ses = v_coupled;
    eq_picks = v_eq;

    // 5 & 6. Final evaluation (exact quantities + Heart Disk + Multi-席丰陨 + 1-condiment-per-chef)
    let eval_final_from_recipes = |target_rec9: &[usize; 9],
                                   target_eq: &[EquipPick; 3],
                                   p_scratch: &mut [i32]|
     -> Option<(FullTeamEval, [SkillEffect; 3])> {
        let f_ses = [target_eq[0].se, target_eq[1].se, target_eq[2].se];
        let ch3 = [&state.chefs[c0], &state.chefs[c1], &state.chefs[c2]];
        let eff_t3 = [
            EffectiveChefTech::from(ch3[0], &f_ses[0]),
            EffectiveChefTech::from(ch3[1], &f_ses[1]),
            EffectiveChefTech::from(ch3[2], &f_ses[2]),
        ];
        // Build exact price matrix for f_ses on all recipes (or only used 9 recipes — wait, optimize_quantities uses p_mat[k*R + r]!)
        for k in 0..3 {
            for j in 0..3 {
                let r = target_rec9[k * 3 + j];
                let lim = state.recipes.max_limit[r];
                p_scratch[k * r_cnt + r] =
                    cal_price_and_base_fast(ch3[k], &f_ses[k], &eff_t3[k], &state.recipes, r, lim).0;
            }
        }
        let cd3 = [
            ch3[0].count_dep || f_ses[0].has_count_dep(),
            ch3[1].count_dep || f_ses[1].has_count_dep(),
            ch3[2].count_dep || f_ses[2].has_count_dep(),
        ];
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
            if fast_mode { 1200 } else { 3000 },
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
            let rounds = if fast_mode { 1 } else { 2 };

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
                                if fast_mode { 400 } else { 2500 },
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

            if let Some((tot, d_res, bs9, q9)) = best_pack {
                s_after_disk = tot;
                d_res_out = d_res;
                bs9_out = bs9;
                t_qty9 = q9;
                used_x = cur_x;
                used_suit = cur_suit;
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

        // 6. Strictly 1 condiment per chef
        let (c_gain_tot, chef_cond_ids, cond_gains9) = if enable_cond && state.cond_k > 0 {
            solve_condiments_1_per_chef(
                state.cond_k,
                r_cnt,
                &state.cond_bonus,
                target_rec9,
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
        Some((eval, f_ses))
    };

    let mut best_pair = eval_final_from_recipes(&rec9, &eq_picks, &mut eq_p_buf);

    if let Some(alt_rec9) = alt_rec9_cand {
        if !fast_mode {
            if let Some((alt_eq0, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &alt_rec9, &qty9, true, sc) {
                if let Some((va_c, va_e)) = verify_and_rebuild_auras(&alt_rec9, &qty9, &coupled_ses, &alt_eq0) {
                    if let Some((alt_eval, alt_fses)) = eval_final_from_recipes(&alt_rec9, &va_e, &mut eq_p_buf) {
                        if best_pair.as_ref().map_or(true, |bp| alt_eval.grand_total > bp.0.grand_total) {
                            best_pair = Some((alt_eval, alt_fses));
                            coupled_ses = va_c;
                        }
                    }
                }
            }
        }
    }

    // Second-pass joint polish in !fast_mode after discovering 席丰陨 counts!
    if !fast_mode && enable_disk {
        if let Some((ref cur_best, cur_fses)) = best_pair {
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
                    2,
                    &mut eq_p_buf,
                    &mut in_set_buf,
                );
                if let Some((eq_p2, _)) = pick_equips(state, chefs3, &coupled_ses, disk_lvs, &rec_p2, &qty_p2, true, sc) {
                    if let Some((_, vp2_e)) = verify_and_rebuild_auras(&rec_p2, &qty_p2, &coupled_ses, &eq_p2) {
                        if let Some((eval_p2, fses_p2)) = eval_final_from_recipes(&rec_p2, &vp2_e, &mut eq_p_buf) {
                            if eval_p2.grand_total > cur_best.grand_total {
                                best_pair = Some((eval_p2, fses_p2));
                            }
                        }
                    }
                }
            }
        }
    }

    best_pair.map(|(ev, _)| ev)
}
