use crate::types::{ChefData, RecipeSoA, SkillEffect, QUALITY_ADD};

/// Precomputed effective integer skill levels for a (chef, SkillEffect) pair across all 6 axes.
/// Eliminates recomputing `(chef.tech[a] + se.tech_add[a]) * (1.0 + se.tech_pct[a])` per recipe!
#[derive(Copy, Clone, Debug)]
pub struct EffectiveChefTech {
    pub s: [i32; 6],
}

impl EffectiveChefTech {
    #[inline(always)]
    pub fn from(chef: &ChefData, se: &SkillEffect) -> Self {
        let mut s = [0i32; 6];
        #[cfg(target_arch = "wasm32")]
        {
            use core::arch::wasm32::*;
            let one = f64x2_splat(1.0);
            let zero = f64x2_splat(0.0);
            let eps = f64x2_splat(1e-9);
            // Process 6 axes in 3 SIMD128 f64x2 lanes (ceil matches Baicai & foodgamere)
            for i in 0..3 {
                let a = i * 2;
                let base = f64x2(chef.tech[a], chef.tech[a + 1]);
                let add = f64x2(se.tech_add[a], se.tech_add[a + 1]);
                let pct = f64x2(se.tech_pct[a], se.tech_pct[a + 1]);
                let res = f64x2_mul(f64x2_add(base, add), f64x2_add(one, pct));
                let ceiled = f64x2_ceil(f64x2_sub(res, eps));
                let clamped = f64x2_max(ceiled, zero);
                s[a] = f64x2_extract_lane::<0>(clamped) as i32;
                s[a + 1] = f64x2_extract_lane::<1>(clamped) as i32;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            for a in 0..6 {
                let v = (chef.tech[a] + se.tech_add[a]) * (1.0 + se.tech_pct[a]);
                s[a] = if v > 0.0 { (v - 1e-9).ceil() as i32 } else { 0 };
            }
        }
        Self { s }
    }
}

/// Returns quality tier ratio in `0..=5` (`0` = cannot cook -> qualityAdd = -1.0).
#[inline(always)]
pub fn quality_ratio_fast(eff_tech: &EffectiveChefTech, recipes: &RecipeSoA, r: usize) -> usize {
    let req = unsafe { recipes.tech.get_unchecked(r) };
    let sm = unsafe { *recipes.skill_mask.get_unchecked(r) };
    let mut ratio: i32 = 5;
    if (sm & 1) != 0 {
        let t = eff_tech.s[0] / req[0];
        if t < ratio { ratio = t; }
    }
    if (sm & 2) != 0 {
        let t = eff_tech.s[1] / req[1];
        if t < ratio { ratio = t; }
    }
    if (sm & 4) != 0 {
        let t = eff_tech.s[2] / req[2];
        if t < ratio { ratio = t; }
    }
    if (sm & 8) != 0 {
        let t = eff_tech.s[3] / req[3];
        if t < ratio { ratio = t; }
    }
    if (sm & 16) != 0 {
        let t = eff_tech.s[4] / req[4];
        if t < ratio { ratio = t; }
    }
    if (sm & 32) != 0 {
        let t = eff_tech.s[5] / req[5];
        if t < ratio { ratio = t; }
    }
    if ratio < 0 { 0 } else if ratio > 5 { 5 } else { ratio as usize }
}

#[inline(always)]
fn skill_add_inline(se: &SkillEffect, sm: u8, flav: u8, tm: u8) -> f64 {
    let mut add = 0.0;
    if (sm & 1) != 0 { add += se.use_tech[0]; }
    if (sm & 2) != 0 { add += se.use_tech[1]; }
    if (sm & 4) != 0 { add += se.use_tech[2]; }
    if (sm & 8) != 0 { add += se.use_tech[3]; }
    if (sm & 16) != 0 { add += se.use_tech[4]; }
    if (sm & 32) != 0 { add += se.use_tech[5]; }
    if flav < 6 {
        add += se.use_flavor[flav as usize];
    }
    if tm != 0 {
        if (tm & 1) != 0 { add += se.use_tag[0]; }
        if (tm & 2) != 0 { add += se.use_tag[1]; }
        if (tm & 4) != 0 { add += se.use_tag[2]; }
        if (tm & 8) != 0 { add += se.use_tag[3]; }
    }
    add
}

#[inline(always)]
fn base_price_add_inline(se: &SkillEffect, sm: u8, flav: u8, tm: u8) -> f64 {
    let mut add = se.base_price;
    if (sm & 1) != 0 { add += se.base_tech[0]; }
    if (sm & 2) != 0 { add += se.base_tech[1]; }
    if (sm & 4) != 0 { add += se.base_tech[2]; }
    if (sm & 8) != 0 { add += se.base_tech[3]; }
    if (sm & 16) != 0 { add += se.base_tech[4]; }
    if (sm & 32) != 0 { add += se.base_tech[5]; }
    if flav < 6 {
        add += se.base_flavor[flav as usize];
    }
    if tm != 0 {
        if (tm & 1) != 0 { add += se.base_tag[0]; }
        if (tm & 2) != 0 { add += se.base_tag[1]; }
        if (tm & 4) != 0 { add += se.base_tag[2]; }
        if (tm & 8) != 0 { add += se.base_tag[3]; }
    }
    add
}

/// Computes `(single_price, effective_base_price, mult, ratio)` given an already-known `ratio` (0..=5)
/// plus an optional `extra_buff` merged into the buff layer before ceil.
#[inline(always)]
pub fn cal_price_base_mult_with_ratio_extra(
    chef: &ChefData,
    se: &SkillEffect,
    recipes: &RecipeSoA,
    r: usize,
    count: i32,
    ratio: usize,
    extra_buff: f64,
) -> (i32, f64, f64, usize) {
    if ratio == 0 {
        return (0, 0.0, 0.0, 0);
    }
    let quality_add_q = QUALITY_ADD[ratio];

    let mut quality_add_s = 0.0;
    for tier in 0..=ratio {
        quality_add_s += se.excess_rank[tier];
    }
    if se.excess_num_len > 0 {
        for j in 0..(se.excess_num_len as usize) {
            if count >= (se.excess_num[j].0 as i32) {
                quality_add_s += se.excess_num[j].1;
            }
        }
    }
    if se.fewer_num_len > 0 {
        for j in 0..(se.fewer_num_len as usize) {
            if count <= (se.fewer_num[j].0 as i32) {
                quality_add_s += se.fewer_num[j].1;
            }
        }
    }

    let sm = unsafe { *recipes.skill_mask.get_unchecked(r) };
    let flav = unsafe { *recipes.flavor_idx.get_unchecked(r) };
    let tm = unsafe { *recipes.tag_mask.get_unchecked(r) };
    let rar = unsafe { *recipes.rarity.get_unchecked(r) as usize };

    quality_add_s += skill_add_inline(se, sm, flav, tm);

    let mut price = unsafe { *recipes.price.get_unchecked(r) };
    if se.base_price_abs != 0.0 {
        price += se.base_price_abs;
    }
    if se.base_rarity_abs[rar] != 0.0 {
        price += se.base_rarity_abs[rar];
    }
    let mut base_price_add = base_price_add_inline(se, sm, flav, tm) + se.base_rarity[rar];
    for tier in 0..=ratio {
        base_price_add += se.base_excess_rank[tier];
    }
    if se.base_fewer_num_len > 0 {
        for j in 0..(se.base_fewer_num_len as usize) {
            if count <= (se.base_fewer_num[j].0 as i32) {
                base_price_add += se.base_fewer_num[j].1;
            }
        }
    }
    if base_price_add != 0.0 {
        price = (price * (1.0 + base_price_add) + 1e-9).floor();
    }

    let mult = unsafe { *recipes.base_plus_reward.get_unchecked(r) }
        + chef.sex_add
        + quality_add_q
        + quality_add_s
        + recipes.use_all_by_rarity[rar]
        + se.rarity[rar]
        + extra_buff;
    let sp = ((price * mult - 1e-9).ceil()) as i32;
    (sp, price, mult, ratio)
}

/// Computes `(single_price, effective_base_price, ratio)` given an already-known `ratio` (0..=5)
/// plus an optional `extra_buff` (e.g. price-amber % + condiment %) merged into the buff layer before ceil!
#[inline(always)]
pub fn cal_price_and_base_with_ratio_extra(
    chef: &ChefData,
    se: &SkillEffect,
    recipes: &RecipeSoA,
    r: usize,
    count: i32,
    ratio: usize,
    extra_buff: f64,
) -> (i32, f64, usize) {
    let (sp, price, _, ratio) =
        cal_price_base_mult_with_ratio_extra(chef, se, recipes, r, count, ratio, extra_buff);
    (sp, price, ratio)
}

/// Computes `(single_price, effective_base_price, ratio)` given an already-known `ratio` (0..=5).
/// Eliminates all integer divisions when testing equips that don't modify chef technique!
#[inline(always)]
pub fn cal_price_and_base_with_ratio(
    chef: &ChefData,
    se: &SkillEffect,
    recipes: &RecipeSoA,
    r: usize,
    count: i32,
    ratio: usize,
) -> (i32, f64, usize) {
    cal_price_and_base_with_ratio_extra(chef, se, recipes, r, count, ratio, 0.0)
}

/// Computes `(single_price, effective_base_price, ratio)` with 100% IEEE-754 parity to JS `calSinglePriceEnhanced`!
#[inline(always)]
pub fn cal_price_and_base_fast(
    chef: &ChefData,
    se: &SkillEffect,
    eff_tech: &EffectiveChefTech,
    recipes: &RecipeSoA,
    r: usize,
    count: i32,
) -> (i32, f64, usize) {
    let ratio = quality_ratio_fast(eff_tech, recipes, r);
    cal_price_and_base_with_ratio(chef, se, recipes, r, count, ratio)
}

#[inline(always)]
pub fn cal_full_proxy_with_ratio(
    chef: &ChefData,
    se: &SkillEffect,
    recipes: &RecipeSoA,
    r: usize,
    count: i32,
    ratio: usize,
    enable_disk: bool,
    enable_cond: bool,
    best_cond_bonus: &[f64],
    disk_level: i16,
) -> i32 {
    let (sp, eff_base, ratio) = cal_price_and_base_with_ratio(chef, se, recipes, r, count, ratio);
    if sp <= 0 {
        return 0;
    }
    if !enable_disk && !enable_cond {
        return sp;
    }
    let extra = approx_post_mult(enable_disk, enable_cond, best_cond_bonus, r, ratio, disk_level);
    let bonus = (eff_base * extra + 0.5).floor() as i32;
    sp + bonus
}

#[inline(always)]
pub fn cal_single_price(
    chef: &ChefData,
    se: &SkillEffect,
    recipes: &RecipeSoA,
    r: usize,
    count: i32,
) -> i32 {
    let eff_tech = EffectiveChefTech::from(chef, se);
    cal_price_and_base_fast(chef, se, &eff_tech, recipes, r, count).0
}

#[inline(always)]
pub fn approx_post_mult(
    enable_disk: bool,
    enable_cond: bool,
    best_cond_bonus: &[f64],
    r: usize,
    ratio: usize,
    disk_level: i16,
) -> f64 {
    let mut extra = 0.0;
    if enable_disk {
        if ratio >= 5 {
            extra += 0.50;
        } else if ratio >= 4 {
            extra += 0.30;
        } else if ratio >= 3 {
            extra += 0.15;
        }
        extra += 0.03 * (3.0 + 3.0 * ((disk_level - 1) as f64)) * 3.0;
    }
    if enable_cond && !best_cond_bonus.is_empty() {
        extra += unsafe { *best_cond_bonus.get_unchecked(r) as f64 };
    }
    extra
}

#[inline(always)]
pub fn cal_full_proxy_single_price_fast(
    chef: &ChefData,
    se: &SkillEffect,
    eff_tech: &EffectiveChefTech,
    recipes: &RecipeSoA,
    r: usize,
    count: i32,
    enable_disk: bool,
    enable_cond: bool,
    best_cond_bonus: &[f64],
    disk_level: i16,
) -> i32 {
    let (sp, eff_base, ratio) = cal_price_and_base_fast(chef, se, eff_tech, recipes, r, count);
    if sp <= 0 {
        return 0;
    }
    if !enable_disk && !enable_cond {
        return sp;
    }
    let extra = approx_post_mult(enable_disk, enable_cond, best_cond_bonus, r, ratio, disk_level);
    // JS Math.round(x) = floor(x + 0.5) for non-negative x
    let bonus = (eff_base * extra + 0.5).floor() as i32;
    sp + bonus
}

/// Fill 3xR price matrix for a 3-chef team (either raw or full-proxy).
/// Computes EffectiveChefTech ONCE per chef (3 calls instead of 3*R calls!).
pub fn fill_team_price_matrix(
    chefs_3: [&ChefData; 3],
    ses_3: [&SkillEffect; 3],
    recipes: &RecipeSoA,
    use_proxy: bool,
    enable_disk: bool,
    enable_cond: bool,
    best_cond_bonus: &[f64],
    disk_levels: [i16; 3],
    out_p: &mut [i32],
) {
    let r_cnt = recipes.r_count;
    for k in 0..3 {
        let ch = chefs_3[k];
        let se = ses_3[k];
        let eff_tech = EffectiveChefTech::from(ch, se);
        let d_lv = disk_levels[k];
        let row = &mut out_p[k * r_cnt..(k + 1) * r_cnt];
        if !use_proxy || (!enable_disk && !enable_cond) {
            for r in 0..r_cnt {
                let lim = unsafe { *recipes.max_limit.get_unchecked(r) };
                row[r] = cal_price_and_base_fast(ch, se, &eff_tech, recipes, r, lim).0;
            }
        } else {
            for r in 0..r_cnt {
                let lim = unsafe { *recipes.max_limit.get_unchecked(r) };
                row[r] = cal_full_proxy_single_price_fast(
                    ch,
                    se,
                    &eff_tech,
                    recipes,
                    r,
                    lim,
                    enable_disk,
                    enable_cond,
                    best_cond_bonus,
                    d_lv,
                );
            }
        }
    }
}
