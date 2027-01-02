use crate::price::{
    cal_price_base_mult_with_ratio_extra, quality_ratio_fast, EffectiveChefTech,
};
use crate::types::{ChefData, PriceAmber, RecipeSoA, SkillAmber, SkillEffect};

pub const SUIT_RANK: u8 = 0;      // 品级至上
pub const SUIT_ALL_SKILL: u8 = 1; // 全技法
pub const SUIT_ENHANCE: u8 = 2;   // 强化玉

/// Represents an amber chosen for a slot:
/// - `0..65533`: amber_id from JS amber table
/// - `65534`: 席丰陨 (+effLv 份)
/// - `65535`: none ("无")
pub const AMBER_ID_XIFENG: u16 = 65534;
pub const AMBER_ID_NONE: u16 = 65535;

/// Apply a DiskResult's suit (品级至上 / 全技法) and red skill-% ambers onto `base_se`.
pub fn apply_disk_tech_to_se(
    base_se: &SkillEffect,
    dr: &DiskResult,
    skill_ambers: &[SkillAmber],
) -> SkillEffect {
    let mut se = *base_se;
    if dr.suit_id == SUIT_RANK {
        se.excess_rank[3] += 0.15;
        se.excess_rank[4] += 0.15;
        se.excess_rank[5] += 0.20;
    } else if dr.suit_id == SUIT_ALL_SKILL {
        for a in 0..6 {
            se.tech_pct[a] += 0.15;
        }
    }
    let lv_m1 = (dr.eff_lv - 1) as f64;
    for s in 0..(dr.slot_len as usize).min(4) {
        let aid = dr.amber_ids[s];
        if aid >= AMBER_ID_XIFENG {
            continue;
        }
        if let Some(sa) = skill_ambers.iter().find(|x| x.amber_id == aid) {
            for a in 0..6 {
                if (sa.tech_mask & (1 << a)) != 0 {
                    se.tech_pct[a] += (sa.tech_val[a] + sa.amp * lv_m1) / 100.0;
                }
            }
        }
    }
    se
}

/// Evaluate exact total price-amber buff percentage from `dr` for any single recipe `r`.
#[inline]
pub fn eval_disk_price_amber_pct(
    dr: &DiskResult,
    recipes: &RecipeSoA,
    price_ambers: &[Vec<PriceAmber>; 4],
    r: usize,
) -> f64 {
    let lv_m1 = (dr.eff_lv - 1) as f64;
    let sm = recipes.skill_mask[r];
    let fl = recipes.flavor_idx[r];
    let rar = recipes.rarity[r];
    let mut total_pct = 0.0f64;

    for s in 0..(dr.slot_len as usize).min(4) {
        let aid = dr.amber_ids[s];
        if aid >= AMBER_ID_XIFENG {
            continue;
        }
        let col = dr.slot_colors[s] as usize;
        let search_cols: &[usize] = if col >= 1 && col <= 3 { &[col] } else { &[1, 2, 3] };
        'find_amb: for &sc in search_cols {
            for amb in &price_ambers[sc] {
                if amb.amber_id == aid {
                    for e in 0..(amb.eff_cnt as usize) {
                        let kind = amb.eff_kind[e];
                        let mask = amb.eff_mask[e];
                        let hit = match kind {
                            0 => (sm & mask) != 0,
                            1 => fl < 6 && ((1u8 << fl) & mask) != 0,
                            2 => rar <= 5 && ((1u8 << rar) & mask) != 0,
                            _ => false,
                        };
                        if hit {
                            total_pct += (amb.eff_val[e] + amb.amp * lv_m1) / 100.0;
                        }
                    }
                    break 'find_amb;
                }
            }
        }
    }
    total_pct
}

#[derive(Copy, Clone, Debug)]
pub struct DiskResult {
    pub total_score: i32,
    pub amber_price_gain: i32,
    pub suit_id: u8,
    pub max_level: i16,
    pub eff_lv: i16,
    pub slot_len: u8,
    pub slot_colors: [u8; 4],
    pub amber_ids: [u16; 4],
    pub base_scores3: [f64; 3],
    pub dish_totals3: [i32; 3],
    pub eff_base3: [f64; 3],
    pub mult_with_amber3: [f64; 3],
    pub final_eff_tech: EffectiveChefTech,
    pub any_sub_max_rank: bool,
}

#[allow(dead_code)]
#[inline(always)]
fn eval_price_amber_gain_per_dish(
    amber: &PriceAmber,
    eff_lv: i16,
    recipes: &RecipeSoA,
    recs3: &[usize; 3],
    base_scores3: &[f64; 3],
    mut out3: Option<&mut [f64; 3]>,
    mut out_pct3: Option<&mut [f64; 3]>,
) -> f64 {
    let mut gain = 0.0;
    let lv_m1 = (eff_lv - 1) as f64;
    for e in 0..(amber.eff_cnt as usize) {
        let pct = (amber.eff_val[e] + amber.amp * lv_m1) / 100.0;
        let kind = amber.eff_kind[e];
        let mask = amber.eff_mask[e];
        for d in 0..3 {
            let r = recs3[d];
            let hit = match kind {
                0 => (recipes.skill_mask[r] & mask) != 0,
                1 => {
                    let fl = recipes.flavor_idx[r];
                    fl < 6 && ((1u8 << fl) & mask) != 0
                }
                2 => {
                    let rar = recipes.rarity[r];
                    rar <= 5 && ((1u8 << rar) & mask) != 0
                }
                _ => false,
            };
            if hit {
                let g = base_scores3[d] * pct;
                gain += g;
                if let Some(ref mut o) = out3 {
                    o[d] += g;
                }
                if let Some(ref mut op) = out_pct3 {
                    op[d] += pct;
                }
            }
        }
    }
    gain
}

#[inline(always)]
fn js_round(x: f64) -> i32 {
    // JS Math.round(x) = Math.floor(x + 0.5)
    (x + 0.5).floor() as i32
}

/// Exact Heart Method Disk + 3-Star Ambers + 3-Piece Suit Optimizer for 1 chef on 3 recipes!
/// Zero heap allocations — 100% stack-based!
pub fn optimize_disk_for_single_chef(
    chef: &ChefData,
    chef_se: &SkillEffect,
    slots: &[u8], // length 0..=4 (already adjusted for 席丰陨!)
    max_level: i16,
    recipes: &RecipeSoA,
    recs3: &[usize; 3],
    qty3: &[i32; 3],
    price_ambers: &[Vec<PriceAmber>; 4],
    skill_ambers: &[SkillAmber],
    forced_suit: Option<u8>,
    extra_level_bonus: i16,
    max_search: bool,
) -> Option<DiskResult> {
    optimize_disk_for_single_chef_ex(
        chef,
        chef_se,
        slots,
        max_level,
        recipes,
        recs3,
        qty3,
        price_ambers,
        skill_ambers,
        forced_suit,
        extra_level_bonus,
        max_search,
        None,
    )
}

/// Extended optimizer with optional `exact_per_rank: Option<(min_tier, required_count)>`.
/// When set, only disk/amber/suit configs whose 3 dishes achieve EXACTLY `required_count`
/// dishes at `ratio >= min_tier` are accepted — enabling cross-chef Partial PerRank trade-offs
/// (e.g. sacrificing a few thousand personal points on 全技法/skill% ambers to unlock +15%
/// base price for all 3 chefs!).
pub fn optimize_disk_for_single_chef_ex(
    chef: &ChefData,
    chef_se: &SkillEffect,
    slots: &[u8], // length 0..=4 (already adjusted for 席丰陨!)
    max_level: i16,
    recipes: &RecipeSoA,
    recs3: &[usize; 3],
    qty3: &[i32; 3],
    price_ambers: &[Vec<PriceAmber>; 4],
    skill_ambers: &[SkillAmber],
    forced_suit: Option<u8>,
    extra_level_bonus: i16,
    max_search: bool,
    exact_per_rank: Option<(usize, i32)>,
) -> Option<DiskResult> {
    let slot_len = slots.len().min(4);
    let mut slot_colors = [0u8; 4];
    for i in 0..slot_len {
        slot_colors[i] = slots[i];
    }

    let suit_list: &[u8] = match forced_suit {
        Some(SUIT_RANK) => &[SUIT_RANK],
        Some(SUIT_ALL_SKILL) => &[SUIT_ALL_SKILL],
        Some(SUIT_ENHANCE) => &[SUIT_ENHANCE],
        _ => &[SUIT_RANK, SUIT_ALL_SKILL, SUIT_ENHANCE],
    };

    // Precompute per-dish static masks and pre-filter relevant price ambers ONCE across all suits & skill amber combos!
    let sm3 = [
        recipes.skill_mask[recs3[0]],
        recipes.skill_mask[recs3[1]],
        recipes.skill_mask[recs3[2]],
    ];
    let fl3 = [
        recipes.flavor_idx[recs3[0]],
        recipes.flavor_idx[recs3[1]],
        recipes.flavor_idx[recs3[2]],
    ];
    let rar3 = [
        recipes.rarity[recs3[0]],
        recipes.rarity[recs3[1]],
        recipes.rarity[recs3[2]],
    ];
    let dish_tech_mask = sm3[0] | sm3[1] | sm3[2];

    // Compact relevant price-amber table per color (1..=3): stores (amber_id, base_pct3[3], amp_cnt3[3])
    // where for any eff_lv, pct_d = base_pct3[d] + amp_cnt3[d] * (eff_lv - 1) * 0.01 (100% bit-exact!)
    #[derive(Copy, Clone)]
    struct RelPriceAmber {
        amber_id: u16,
        base_val3: [f64; 3],
        amp3: [f64; 3],
    }
    let mut rel_pa = [[RelPriceAmber { amber_id: AMBER_ID_NONE, base_val3: [0.0; 3], amp3: [0.0; 3] }; 32]; 4];
    let mut rel_pa_len = [0usize; 4];

    for color in 1..=3usize {
        let mut cnt = 0usize;
        for amb in &price_ambers[color] {
            let mut bv = [0.0f64; 3];
            let mut av = [0.0f64; 3];
            let mut any_hit = false;
            for e in 0..(amb.eff_cnt as usize) {
                let kind = amb.eff_kind[e];
                let mask = amb.eff_mask[e];
                let ev = amb.eff_val[e];
                let am = amb.amp;
                for d in 0..3 {
                    let hit = match kind {
                        0 => (sm3[d] & mask) != 0,
                        1 => fl3[d] < 6 && ((1u8 << fl3[d]) & mask) != 0,
                        2 => rar3[d] <= 5 && ((1u8 << rar3[d]) & mask) != 0,
                        _ => false,
                    };
                    if hit {
                        bv[d] += ev;
                        av[d] += am;
                        any_hit = true;
                    }
                }
            }
            if any_hit && cnt < 32 {
                rel_pa[color][cnt] = RelPriceAmber { amber_id: amb.amber_id, base_val3: bv, amp3: av };
                cnt += 1;
            }
        }
        rel_pa_len[color] = cnt;
    }

    // Precompute relevant red/wild slots and relevant skill ambers ONCE
    let mut rw_slots = [0usize; 4];
    let mut rw_len = 0usize;
    for s in 0..slot_len {
        if slot_colors[s] == 1 || slot_colors[s] == 0 {
            rw_slots[rw_len] = s;
            rw_len += 1;
        }
    }
    let mut rel_sa = [0usize; 32];
    let mut rel_sa_len = 0usize;
    for (a, sa) in skill_ambers.iter().enumerate() {
        if (sa.tech_mask & dish_tech_mask) != 0 && rel_sa_len < 32 {
            rel_sa[rel_sa_len] = a;
            rel_sa_len += 1;
        }
    }

    let mut best_res: Option<DiskResult> = None;

    for &suit_id in suit_list {
        let lv_bonus: i16 = if suit_id == SUIT_ENHANCE { 2 } else { 0 };
        let eff_lv = max_level + lv_bonus + extra_level_bonus;
        let lv_m1 = (eff_lv - 1) as f64;

        let mut se_suit = *chef_se;
        if suit_id == SUIT_RANK {
            se_suit.excess_rank[3] += 0.15;
            se_suit.excess_rank[4] += 0.15;
            se_suit.excess_rank[5] += 0.20;
        } else if suit_id == SUIT_ALL_SKILL {
            for a in 0..6 {
                se_suit.tech_pct[a] += 0.15;
            }
        }

        // Precompute exact pct3 for each relevant price amber at this suit's eff_lv ONCE!
        let mut pa_pct = [[[0.0f64; 3]; 32]; 4];
        for color in 1..=3usize {
            let n = rel_pa_len[color];
            for i in 0..n {
                let rp = &rel_pa[color][i];
                pa_pct[color][i] = [
                    (rp.base_val3[0] + rp.amp3[0] * lv_m1) / 100.0,
                    (rp.base_val3[1] + rp.amp3[1] * lv_m1) / 100.0,
                    (rp.base_val3[2] + rp.amp3[2] * lv_m1) / 100.0,
                ];
            }
        }

        let eval_with_ratios = |skill_picks: &[(usize, usize)],
                                se_test: &SkillEffect,
                                eff_tech: EffectiveChefTech,
                                ratios3: [usize; 3],
                                any_sub_max_rank: bool|
         -> Option<DiskResult> {
            let mut used_mask = [false; 4];
            let mut chosen_ids = [AMBER_ID_NONE; 4];
            for &(s_idx, sa_idx) in skill_picks {
                used_mask[s_idx] = true;
                chosen_ids[s_idx] = skill_ambers[sa_idx].amber_id;
            }

            let mut base_total = 0i32;
            let mut base_scores3 = [0.0f64; 3];
            let mut eff_base3 = [0.0f64; 3];
            let mut base_mult3 = [0.0f64; 3];

            for d in 0..3 {
                let (sp, eff_base, mult, _) = cal_price_base_mult_with_ratio_extra(
                    chef, se_test, recipes, recs3[d], qty3[d], ratios3[d], 0.0,
                );
                eff_base3[d] = eff_base;
                base_mult3[d] = mult;
                base_total += sp * qty3[d];
                base_scores3[d] = eff_base * (qty3[d] as f64);
            }

            let mut best_gain = [0.0f64; 4];
            let mut best_idx = [usize::MAX; 4];
            let mut best_id = [AMBER_ID_NONE; 4];

            for color in 1..=3usize {
                let n = rel_pa_len[color];
                let mut bg = 0.0f64;
                let mut bi = usize::MAX;
                let mut bid = AMBER_ID_NONE;
                for i in 0..n {
                    let p = &pa_pct[color][i];
                    let g = base_scores3[0] * p[0] + base_scores3[1] * p[1] + base_scores3[2] * p[2];
                    if g > bg {
                        bg = g;
                        bi = i;
                        bid = rel_pa[color][i].amber_id;
                    }
                }
                best_gain[color] = bg;
                best_idx[color] = bi;
                best_id[color] = bid;
            }

            let mut best_wild_col = 1usize;
            if best_gain[2] > best_gain[best_wild_col] {
                best_wild_col = 2;
            }
            if best_gain[3] > best_gain[best_wild_col] {
                best_wild_col = 3;
            }

            let mut amber_pct3 = [0.0f64; 3];
            for s in 0..slot_len {
                if used_mask[s] {
                    continue;
                }
                let col = slot_colors[s] as usize;
                let src_col = if col == 0 { best_wild_col } else { col };
                chosen_ids[s] = best_id[src_col];
                let ai = best_idx[src_col];
                if ai != usize::MAX {
                    let p = &pa_pct[src_col][ai];
                    amber_pct3[0] += p[0];
                    amber_pct3[1] += p[1];
                    amber_pct3[2] += p[2];
                }
            }

            let mut dish_totals3 = [0i32; 3];
            let mut mult_with_amber3 = [0.0f64; 3];
            for d in 0..3 {
                let m = base_mult3[d] + amber_pct3[d];
                mult_with_amber3[d] = m;
                let sp_amb = ((eff_base3[d] * m - 1e-9).ceil()) as i32;
                dish_totals3[d] = sp_amb * qty3[d];
            }
            let total_score = dish_totals3[0] + dish_totals3[1] + dish_totals3[2];

            Some(DiskResult {
                total_score,
                amber_price_gain: total_score - base_total,
                suit_id,
                max_level,
                eff_lv,
                slot_len: slot_len as u8,
                slot_colors,
                amber_ids: chosen_ids,
                base_scores3,
                dish_totals3,
                eff_base3,
                mult_with_amber3,
                final_eff_tech: eff_tech,
                any_sub_max_rank,
            })
        };

        // 0-skill-amber baseline for this suit
        let pure_eff_tech = EffectiveChefTech::from(chef, &se_suit);
        let mut pure_ratios = [0usize; 3];
        let mut pure_playable = true;
        let mut pure_sub_max = false;
        for d in 0..3 {
            let ratio = quality_ratio_fast(&pure_eff_tech, recipes, recs3[d]);
            pure_ratios[d] = ratio;
            if ratio == 0 {
                pure_playable = false;
            }
            if ratio < 5 {
                pure_sub_max = true;
            }
        }
        let pure_meets_epr = if let Some((req_tier, req_cnt)) = exact_per_rank {
            let mut hit = 0i32;
            for d in 0..3 {
                if pure_ratios[d] >= req_tier { hit += 1; }
            }
            hit == req_cnt
        } else {
            true
        };
        let pure_valid = pure_playable && pure_meets_epr;
        if pure_valid {
            if let Some(pr) = eval_with_ratios(&[], &se_suit, pure_eff_tech, pure_ratios, pure_sub_max) {
                if best_res.as_ref().map_or(true, |b| pr.total_score > b.total_score) {
                    best_res = Some(pr);
                }
            }
        }

        let need_skill_test = !pure_valid || pure_sub_max;
        if need_skill_test && rw_len > 0 && rel_sa_len > 0 {
            // Compute exact per-axis maximum single-skill-amber tech_pct gain at this eff_lv
            let mut max_sa_axis = [0.0f64; 6];
            for idx in 0..rel_sa_len {
                let sa = &skill_ambers[rel_sa[idx]];
                for a in 0..6 {
                    if (sa.tech_mask & (1 << a)) != 0 {
                        let g = (sa.tech_val[a] + sa.amp * lv_m1) / 100.0;
                        if g > max_sa_axis[a] {
                            max_sa_axis[a] = g;
                        }
                    }
                }
            }

            // Admissible upper-bound check: can `k_slots` best skill ambers promote ANY dish above `pure_ratios`?
            let can_promote_with_k = |k_slots: usize| -> bool {
                let mut ub_se = se_suit;
                let kf = k_slots as f64;
                for a in 0..6 {
                    ub_se.tech_pct[a] += kf * max_sa_axis[a];
                }
                let ub_et = EffectiveChefTech::from(chef, &ub_se);
                for d in 0..3 {
                    if quality_ratio_fast(&ub_et, recipes, recs3[d]) > pure_ratios[d] {
                        return true;
                    }
                }
                false
            };

            // If even max_slots best skill ambers cannot promote ANY dish above pure_ratios, skip ALL skill amber loops (0-diff!)
            let max_k = rw_len.min(3);
            if !can_promote_with_k(max_k) {
                continue;
            }

            // Helper: apply skill_picks, compute ratios3, skip immediately if dominated by pure_ratios (0-diff!)
            let check_and_score = |skill_picks: &[(usize, usize)],
                                   dom_ratios: Option<[usize; 3]>,
                                   best_r: &mut Option<DiskResult>|
             -> ([usize; 3], bool) {
                let mut se_test = se_suit;
                for &(_, sa_idx) in skill_picks {
                    let sa = &skill_ambers[sa_idx];
                    for a in 0..6 {
                        if (sa.tech_mask & (1 << a)) != 0 {
                            se_test.tech_pct[a] += (sa.tech_val[a] + sa.amp * lv_m1) / 100.0;
                        }
                    }
                }
                let eff_tech = EffectiveChefTech::from(chef, &se_test);
                let mut ratios3 = [0usize; 3];
                let mut any_sub = false;
                for d in 0..3 {
                    let ratio = quality_ratio_fast(&eff_tech, recipes, recs3[d]);
                    if ratio == 0 {
                        return (ratios3, false);
                    }
                    ratios3[d] = ratio;
                    if ratio < 5 {
                        any_sub = true;
                    }
                }
                if let Some((req_tier, req_cnt)) = exact_per_rank {
                    let mut hit = 0i32;
                    for d in 0..3 {
                        if ratios3[d] >= req_tier { hit += 1; }
                    }
                    if hit != req_cnt {
                        return (ratios3, false);
                    }
                }
                // Zero-loss dominance pruning: skill ambers ONLY affect ratios3 (never price directly!).
                // If ratios3 equals a strictly fewer-slot valid config (same prefix slots), occupying an extra
                // price-amber slot is mathematically guaranteed <= that config!
                if pure_valid && ratios3 == pure_ratios {
                    return (ratios3, true);
                }
                if let Some(dr) = dom_ratios {
                    if ratios3 == dr {
                        return (ratios3, true);
                    }
                }
                if let Some(res) = eval_with_ratios(skill_picks, &se_test, eff_tech, ratios3, any_sub) {
                    if best_r.as_ref().map_or(true, |b| res.total_score > b.total_score) {
                        *best_r = Some(res);
                    }
                }
                (ratios3, true)
            };

            let s0 = rw_slots[0];
            let mut r1_ratios = [[0usize; 3]; 32];
            let mut r1_valid = [false; 32];
            if can_promote_with_k(1) {
                for ia in 0..rel_sa_len {
                    let a = rel_sa[ia];
                    let (r3, ok) = check_and_score(&[(s0, a)], None, &mut best_res);
                    r1_ratios[ia] = r3;
                    r1_valid[ia] = ok;
                }
            }

            if rw_len >= 2 && can_promote_with_k(2) {
                let s1 = rw_slots[1];
                if max_search {
                    for ia in 0..rel_sa_len {
                        let a = rel_sa[ia];
                        let dom = if r1_valid[ia] { Some(r1_ratios[ia]) } else { None };
                        for ib in ia..rel_sa_len {
                            let b = rel_sa[ib];
                            check_and_score(&[(s0, a), (s1, b)], dom, &mut best_res);
                        }
                    }
                } else {
                    for ia in 0..rel_sa_len {
                        let a = rel_sa[ia];
                        let dom = if r1_valid[ia] { Some(r1_ratios[ia]) } else { None };
                        check_and_score(&[(s0, a), (s1, a)], dom, &mut best_res);
                    }
                }

                if max_search && rw_len >= 3 && best_res.as_ref().map_or(true, |br| br.any_sub_max_rank) && can_promote_with_k(3) {
                    let s2 = rw_slots[2];
                    if rel_sa_len <= 8 {
                        for ia in 0..rel_sa_len {
                            let a = rel_sa[ia];
                            let dom = if r1_valid[ia] { Some(r1_ratios[ia]) } else { None };
                            for ib in ia..rel_sa_len {
                                let b = rel_sa[ib];
                                for ic in ib..rel_sa_len {
                                    let c = rel_sa[ic];
                                    check_and_score(&[(s0, a), (s1, b), (s2, c)], dom, &mut best_res);
                                }
                            }
                        }
                    } else {
                        for ia in 0..rel_sa_len {
                            let a = rel_sa[ia];
                            let dom = if r1_valid[ia] { Some(r1_ratios[ia]) } else { None };
                            check_and_score(&[(s0, a), (s1, a), (s2, a)], dom, &mut best_res);
                        }
                    }
                }
            }
        }
    }

    best_res
}

/// Strictly 1 condiment per chef (applied to all 3 of that chef's dishes), with optional uniqueness across 3 chefs.
pub fn solve_condiments_1_per_chef(
    cond_k: usize,
    r_cnt: usize,
    cond_bonus: &[f64],
    rec9: &[usize; 9],
    bs9: &[f64; 9],
    unique_condiment: bool,
) -> (i32, [i16; 3], [i32; 9]) {
    if cond_k == 0 || cond_bonus.is_empty() {
        return (0, [-1; 3], [0; 9]);
    }

    #[derive(Copy, Clone)]
    struct Cand {
        cid: i16,
        gain: f64,
        g: [f64; 3],
    }

    let mut top3 = [[Cand { cid: -1, gain: 0.0, g: [0.0; 3] }; 3]; 3];
    let mut top_len = [1usize; 3];

    for k in 0..3 {
        let r0 = rec9[k * 3];
        let r1 = rec9[k * 3 + 1];
        let r2 = rec9[k * 3 + 2];
        let bs0 = bs9[k * 3];
        let bs1 = bs9[k * 3 + 1];
        let bs2 = bs9[k * 3 + 2];

        for cid in 0..cond_k {
            let off = cid * r_cnt;
            let g0 = bs0 * (unsafe { *cond_bonus.get_unchecked(off + r0) } as f64);
            let g1 = bs1 * (unsafe { *cond_bonus.get_unchecked(off + r1) } as f64);
            let g2 = bs2 * (unsafe { *cond_bonus.get_unchecked(off + r2) } as f64);
            let g_sum = g0 + g1 + g2;

            let len = top_len[k];
            if len < 3 || g_sum > top3[k][len - 1].gain {
                let mut pos = if len < 3 {
                    top_len[k] = len + 1;
                    len
                } else {
                    2
                };
                while pos > 0 && g_sum > top3[k][pos - 1].gain {
                    top3[k][pos] = top3[k][pos - 1];
                    pos -= 1;
                }
                top3[k][pos] = Cand { cid: cid as i16, gain: g_sum, g: [g0, g1, g2] };
            }
        }
    }

    let mut chosen = [top3[0][0], top3[1][0], top3[2][0]];
    if unique_condiment {
        let mut best_sum = -1.0f64;
        for ia in 0..top_len[0] {
            let a = top3[0][ia];
            for ib in 0..top_len[1] {
                let b = top3[1][ib];
                if a.cid >= 0 && b.cid == a.cid {
                    continue;
                }
                for ic in 0..top_len[2] {
                    let c = top3[2][ic];
                    if c.cid >= 0 && (c.cid == a.cid || c.cid == b.cid) {
                        continue;
                    }
                    let s = a.gain + b.gain + c.gain;
                    if s > best_sum {
                        best_sum = s;
                        chosen = [a, b, c];
                    }
                }
            }
        }
    }

    let mut total_gain = 0i32;
    let mut chef_cids = [-1i16; 3];
    let mut gains9 = [0i32; 9];
    for k in 0..3 {
        let pick = chosen[k];
        if pick.cid < 0 {
            continue;
        }
        chef_cids[k] = pick.cid;
        for j in 0..3 {
            let gi = js_round(pick.g[j]);
            if gi > 0 {
                gains9[k * 3 + j] = gi;
                total_gain += gi;
            }
        }
    }

    (total_gain, chef_cids, gains9)
}

/// Strictly 1 condiment per chef with 100% EXACT buff-layer ceil scoring!
/// Merges `amber_pct + cond_bonus` into the dish buff multiplier before single-dish `ceil`,
/// ensuring `single_price * qty == dish_pre_cond + cond_gain` with zero rounding drift!
pub fn solve_condiments_1_per_chef_exact(
    cond_k: usize,
    recipes: &RecipeSoA,
    cond_bonus: &[f64],
    ch3: [&ChefData; 3],
    f_ses: &[SkillEffect; 3],
    d_res_out: &[Option<DiskResult>; 3],
    rec9: &[usize; 9],
    qty9: &[i32; 9],
    bs9: &[f64; 9],
    unique_condiment: bool,
) -> (i32, [i16; 3], [i32; 9]) {
    let r_cnt = recipes.r_count;
    if cond_k == 0 || cond_bonus.is_empty() {
        return (0, [-1; 3], [0; 9]);
    }

    #[derive(Copy, Clone)]
    struct ApproxCand {
        cid: i16,
        gain: f64,
    }
    #[derive(Copy, Clone)]
    struct ExactCand {
        cid: i16,
        gain: i32,
        g: [i32; 3],
    }

    let mut top5 = [[ExactCand { cid: -1, gain: 0, g: [0; 3] }; 5]; 3];
    let mut top_len = [1usize; 3];

    for k in 0..3 {
        let r0 = rec9[k * 3];
        let r1 = rec9[k * 3 + 1];
        let r2 = rec9[k * 3 + 2];
        let bs0 = bs9[k * 3];
        let bs1 = bs9[k * 3 + 1];
        let bs2 = bs9[k * 3 + 2];

        // Screen top-5 candidate condiments via fast linear proxy
        let mut approx = [ApproxCand { cid: -1, gain: 0.0 }; 5];
        let mut a_len = 1usize; // index 0 = -1 (no condiment)
        for cid in 0..cond_k {
            let off = cid * r_cnt;
            let g_sum = bs0 * (unsafe { *cond_bonus.get_unchecked(off + r0) } as f64)
                + bs1 * (unsafe { *cond_bonus.get_unchecked(off + r1) } as f64)
                + bs2 * (unsafe { *cond_bonus.get_unchecked(off + r2) } as f64);
            if a_len < 5 || g_sum > approx[a_len - 1].gain {
                let mut pos = if a_len < 5 {
                    a_len += 1;
                    a_len - 1
                } else {
                    4
                };
                while pos > 0 && g_sum > approx[pos - 1].gain {
                    approx[pos] = approx[pos - 1];
                    pos -= 1;
                }
                approx[pos] = ApproxCand { cid: cid as i16, gain: g_sum };
            }
        }

        // Exact buff-layer evaluation for each of the top-5 candidates (zero SkillEffect recomputation!)
        let (eff_base3, mult3, pre3) = if let Some(ref dr) = d_res_out[k] {
            (dr.eff_base3, dr.mult_with_amber3, dr.dish_totals3)
        } else {
            let eff_t = EffectiveChefTech::from(ch3[k], &f_ses[k]);
            let mut eb = [0.0f64; 3];
            let mut bm = [0.0f64; 3];
            let mut pre = [0i32; 3];
            for j in 0..3 {
                let idx = k * 3 + j;
                let r = rec9[idx];
                let q = qty9[idx];
                let ratio = quality_ratio_fast(&eff_t, recipes, r);
                let (sp, e_b, m, _) = cal_price_base_mult_with_ratio_extra(
                    ch3[k], &f_ses[k], recipes, r, q, ratio, 0.0,
                );
                eb[j] = e_b;
                bm[j] = m;
                pre[j] = sp * q;
            }
            (eb, bm, pre)
        };

        let mut e_len = 0usize;
        for ai in 0..a_len {
            let cid = approx[ai].cid;
            let cand = if cid < 0 {
                ExactCand { cid: -1, gain: 0, g: [0; 3] }
            } else {
                let off = (cid as usize) * r_cnt;
                let mut g = [0i32; 3];
                let mut sum = 0i32;
                for j in 0..3 {
                    let idx = k * 3 + j;
                    let r = rec9[idx];
                    let q = qty9[idx];
                    let cb = unsafe { *cond_bonus.get_unchecked(off + r) };
                    if cb > 0.0 && eff_base3[j] > 0.0 {
                        let sp_final = ((eff_base3[j] * (mult3[j] + cb) - 1e-9).ceil()) as i32;
                        let diff = sp_final * q - pre3[j];
                        if diff > 0 {
                            g[j] = diff;
                            sum += diff;
                        }
                    }
                }
                ExactCand { cid, gain: sum, g }
            };
            let mut pos = e_len;
            e_len += 1;
            while pos > 0 && cand.gain > top5[k][pos - 1].gain {
                top5[k][pos] = top5[k][pos - 1];
                pos -= 1;
            }
            top5[k][pos] = cand;
        }
        top_len[k] = e_len;
    }

    let mut chosen = [top5[0][0], top5[1][0], top5[2][0]];
    if unique_condiment {
        let mut best_sum = -1i32;
        for ia in 0..top_len[0] {
            let a = top5[0][ia];
            for ib in 0..top_len[1] {
                let b = top5[1][ib];
                if a.cid >= 0 && b.cid == a.cid {
                    continue;
                }
                for ic in 0..top_len[2] {
                    let c = top5[2][ic];
                    if c.cid >= 0 && (c.cid == a.cid || c.cid == b.cid) {
                        continue;
                    }
                    let s = a.gain + b.gain + c.gain;
                    if s > best_sum {
                        best_sum = s;
                        chosen = [a, b, c];
                    }
                }
            }
        }
    }

    let mut total_gain = 0i32;
    let mut chef_cids = [-1i16; 3];
    let mut gains9 = [0i32; 9];
    for k in 0..3 {
        let pick = chosen[k];
        if pick.cid < 0 {
            continue;
        }
        chef_cids[k] = pick.cid;
        for j in 0..3 {
            if pick.g[j] > 0 {
                gains9[k * 3 + j] = pick.g[j];
                total_gain += pick.g[j];
            }
        }
    }

    (total_gain, chef_cids, gains9)
}
