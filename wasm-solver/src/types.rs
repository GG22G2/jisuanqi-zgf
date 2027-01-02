#![allow(dead_code)]

pub const QUALITY_ADD: [f64; 6] = [-1.0, 0.0, 0.1, 0.3, 0.5, 1.0];

// EffectOp kinds
pub const OP_TECH_ADD: u8 = 0;
pub const OP_TECH_PCT: u8 = 1;
pub const OP_USE_TECH: u8 = 2;
pub const OP_USE_FLAVOR: u8 = 3;
pub const OP_USE_TAG: u8 = 4;
pub const OP_BASE_PRICE_PCT: u8 = 5;
pub const OP_BASE_PRICE_ABS: u8 = 6;
pub const OP_BASE_TECH: u8 = 7;
pub const OP_BASE_FLAVOR: u8 = 8;
pub const OP_BASE_TAG: u8 = 9;
pub const OP_RARITY_PCT: u8 = 10;
pub const OP_BASE_RARITY_PCT: u8 = 11;
pub const OP_BASE_RARITY_ABS: u8 = 12;
pub const OP_SELF_MAX_LIMIT: u8 = 13;
pub const OP_EXCESS_RANK: u8 = 14;
pub const OP_BASE_EXCESS_RANK: u8 = 15;
pub const OP_EXCESS_NUM: u8 = 16;
pub const OP_FEWER_NUM: u8 = 17;
pub const OP_BASE_FEWER_NUM: u8 = 18;

#[derive(Copy, Clone, Debug)]
pub struct EffectOp {
    pub kind: u8,
    pub is_pct: u8,
    pub cond_val: u8,
    pub param: i16,
    pub tag_mask: u64,
    pub raw_val: f64,
}

#[derive(Copy, Clone, Debug)]
pub struct SkillEffect {
    pub tech_add: [f64; 6],
    pub tech_pct: [f64; 6],
    pub use_tech: [f64; 6],
    pub use_flavor: [f64; 6],
    pub use_tag: [f64; 4],
    pub base_price: f64,
    pub base_price_abs: f64,
    pub base_tech: [f64; 6],
    pub base_flavor: [f64; 6],
    pub base_tag: [f64; 4],
    pub rarity: [f64; 6],
    pub base_rarity: [f64; 6],
    pub base_rarity_abs: [f64; 6],
    pub self_max_limit: [i16; 6],
    pub excess_rank: [f64; 6],
    pub base_excess_rank: [f64; 6],
    pub excess_num: [(i16, f64); 4],
    pub excess_num_len: u8,
    pub fewer_num: [(i16, f64); 4],
    pub fewer_num_len: u8,
    pub base_fewer_num: [(i16, f64); 4],
    pub base_fewer_num_len: u8,
}

impl SkillEffect {
    #[inline]
    pub const fn zero() -> Self {
        Self {
            tech_add: [0.0; 6],
            tech_pct: [0.0; 6],
            use_tech: [0.0; 6],
            use_flavor: [0.0; 6],
            use_tag: [0.0; 4],
            base_price: 0.0,
            base_price_abs: 0.0,
            base_tech: [0.0; 6],
            base_flavor: [0.0; 6],
            base_tag: [0.0; 4],
            rarity: [0.0; 6],
            base_rarity: [0.0; 6],
            base_rarity_abs: [0.0; 6],
            self_max_limit: [0; 6],
            excess_rank: [0.0; 6],
            base_excess_rank: [0.0; 6],
            excess_num: [(0, 0.0); 4],
            excess_num_len: 0,
            fewer_num: [(0, 0.0); 4],
            fewer_num_len: 0,
            base_fewer_num: [(0, 0.0); 4],
            base_fewer_num_len: 0,
        }
    }

    #[inline(always)]
    pub fn apply_op(&mut self, op: &EffectOp, chef_tag_mask: u64, scale: i32) {
        self.apply_op_f64(op, chef_tag_mask, scale as f64);
    }

    #[inline(always)]
    pub fn apply_op_f64(&mut self, op: &EffectOp, chef_tag_mask: u64, scale: f64) {
        if op.tag_mask != 0 && (chef_tag_mask & op.tag_mask) == 0 {
            return;
        }
        let v = if op.is_pct != 0 {
            (op.raw_val * scale) / 100.0
        } else {
            op.raw_val * scale
        };
        let idx = op.param as usize;
        match op.kind {
            OP_TECH_ADD => {
                if idx < 6 { self.tech_add[idx] += v; }
            }
            OP_TECH_PCT => {
                if idx < 6 { self.tech_pct[idx] += v; }
            }
            OP_USE_TECH => {
                if idx < 6 { self.use_tech[idx] += v; }
            }
            OP_USE_FLAVOR => {
                if idx < 6 { self.use_flavor[idx] += v; }
            }
            OP_USE_TAG => {
                if idx < 4 { self.use_tag[idx] += v; }
            }
            OP_BASE_PRICE_PCT => {
                self.base_price += v;
            }
            OP_BASE_PRICE_ABS => {
                self.base_price_abs += v;
            }
            OP_BASE_TECH => {
                if idx < 6 { self.base_tech[idx] += v; }
            }
            OP_BASE_FLAVOR => {
                if idx < 6 { self.base_flavor[idx] += v; }
            }
            OP_BASE_TAG => {
                if idx < 4 { self.base_tag[idx] += v; }
            }
            OP_RARITY_PCT => {
                if idx == 0 {
                    for r in 1..=5 { self.rarity[r] += v; }
                } else if idx <= 5 {
                    self.rarity[idx] += v;
                }
            }
            OP_BASE_RARITY_PCT => {
                if idx <= 5 { self.base_rarity[idx] += v; }
            }
            OP_BASE_RARITY_ABS => {
                if idx <= 5 { self.base_rarity_abs[idx] += v; }
            }
            OP_SELF_MAX_LIMIT => {
                if idx >= 1 && idx <= 5 {
                    self.self_max_limit[idx] += v as i16;
                }
            }
            OP_EXCESS_RANK => {
                if idx <= 5 { self.excess_rank[idx] += v; }
            }
            OP_BASE_EXCESS_RANK => {
                if idx <= 5 { self.base_excess_rank[idx] += v; }
            }
            OP_EXCESS_NUM => {
                let l = self.excess_num_len as usize;
                if l < 4 {
                    self.excess_num[l] = (op.param, v);
                    self.excess_num_len = (l + 1) as u8;
                }
            }
            OP_FEWER_NUM => {
                let l = self.fewer_num_len as usize;
                if l < 4 {
                    self.fewer_num[l] = (op.param, v);
                    self.fewer_num_len = (l + 1) as u8;
                }
            }
            OP_BASE_FEWER_NUM => {
                let l = self.base_fewer_num_len as usize;
                if l < 4 {
                    self.base_fewer_num[l] = (op.param, v);
                    self.base_fewer_num_len = (l + 1) as u8;
                }
            }
            _ => {}
        }
    }

    #[inline(always)]
    pub fn has_count_dep(&self) -> bool {
        self.excess_num_len > 0 || self.fewer_num_len > 0 || self.base_fewer_num_len > 0
    }
}

#[derive(Clone, Debug)]
pub struct ChefData {
    pub tech: [f64; 6], // Bake, Boil, Stirfry, Knife, Fry, Steam (already includes globalAddition + sex fill)
    pub tag_mask: u64,
    pub sex_add: f64,   // precomputed sexAdd from tags & calculator.sexReward
    pub rarity: u8,
    pub equip_mult: f64,
    pub amber_level_bonus: i16,
    pub disk_max_level: i16,
    pub disk_slots: [u8; 3], // real 3 color slots (1=Red, 2=Green, 3=Blue)
    pub disk_green_cnt: u8,
    pub base_se: SkillEffect,  // archive-equipped or naked depending on enableEquip
    pub naked_se: SkillEffect, // naked SkillEffect (without selfEquip)
    pub count_dep: bool,
    // Slices into SolverState::aura_ops
    pub partial_start: u32,
    pub partial_len: u16,
    pub next_start: u32,
    pub next_len: u16,
    pub self_per_rank_start: u32,
    pub self_per_rank_len: u16,
    pub partial_per_rank_start: u32,
    pub partial_per_rank_len: u16,
    pub same_skill_start: u32,
    pub same_skill_len: u16,
    pub per_skill_start: u32,
    pub per_skill_len: u16,
    pub self_mat_red: [i8; 47],
    pub partial_mat_red: [i8; 47],
    pub has_mat_red: bool,
    pub has_cond_aura: bool,
    pub has_per_rank: bool,
    pub partial_per_rank_tier: u8, // primary tier threshold (4 or 5) for partial_per_rank
    pub per_skill_mask: u8,        // 6-bit mask of technique axes boosted by this chef's PerSkill auras
}

#[derive(Clone, Debug)]
pub struct RecipeSoA {
    pub r_count: usize,
    pub tech: Vec<[i32; 6]>,       // Bake, Boil, Stirfry, Knife, Fry, Steam
    pub skill_mask: Vec<u8>,       // 6-bit mask of non-zero tech
    pub flavor_idx: Vec<u8>,       // 0=Tasty,1=Salty,2=Spicy,3=Sweet,4=Bitter,5=Sour, 255=none
    pub tag_mask: Vec<u8>,         // bit0=Creation, bit1=Meat, bit2=Vegetable, bit3=Fish
    pub rarity: Vec<u8>,           // 1..=5
    pub price: Vec<f64>,           // recipe.price (already includes exPrice if applicable)
    pub base_plus_reward: Vec<f64>, // calculator.base + recipeReward[recipeId]
    pub use_all_by_rarity: [f64; 6], // calculator.useAll[0..6]
    pub max_limit: Vec<i32>,       // initial maxLimit[r] (capped by materials)
    pub base_cap: Vec<i32>,        // recipe.limit + globalAddition.maxequiplimit[rarity]
    pub mat_len: Vec<u8>,
    pub mat_ids: Vec<[u8; 6]>,
    pub mat_qtys: Vec<[i16; 6]>,
}

#[derive(Copy, Clone, Debug)]
pub struct EquipData {
    pub id: i32,
    pub copies: i16,
    pub ops_start: u32,
    pub ops_len: u16,
    pub in_compact: bool,
    pub in_fast: bool,
    pub modifies_tech: bool,
    pub has_neg_tech: bool,
    pub tech_op_mask: u8,
    pub price_tech_mask: u8,
    pub flavor_mask: u8,
    pub tag_mask: u8,
    pub rarity_mask: u8,
    pub always_relevant: bool,
    pub modifies_limit: bool,
}

#[derive(Copy, Clone, Debug)]
pub struct PriceAmber {
    pub amber_id: u16,
    pub color: u8,    // 1=Red, 2=Green, 3=Blue
    pub amp: f64,
    pub eff_cnt: u8,  // 1 or 2
    pub eff_kind: [u8; 2], // 0=UseTech, 1=UseFlavor, 2=Rarity
    pub eff_mask: [u8; 2], // bitmask (for rarity: bit r = 1<<r)
    pub eff_val: [f64; 2],
}

#[derive(Copy, Clone, Debug)]
pub struct SkillAmber {
    pub amber_id: u16,
    pub amp: f64,
    pub tech_val: [f64; 6], // non-zero for affected tech axes
    pub tech_mask: u8,
}

#[derive(Clone, Debug)]
pub struct SolverConfig {
    pub enable_full_auras: bool,
    pub enable_equip: bool,
    pub enable_disk_amber: bool,
    pub enable_condiment: bool,
    pub unique_equip: bool,
    pub unique_condiment: bool,
    pub allow_partial_qty: bool,
    pub beam_width: usize,
    pub max_groups_keep: usize,
    pub lns_rounds: usize,
    pub deep_search_mode: bool, // tier >= 1 (均衡/max): compactEquip in fast screen, wider 2-opt
    pub max_search_mode: bool,  // tier >= 2 (max): exact-objective polish, all-pair 2-opt, multi-start
}

pub struct SolverState {
    pub cfg: SolverConfig,
    pub materials: [i32; 47],
    pub recipes: RecipeSoA,
    pub chefs: Vec<ChefData>,
    pub aura_ops: Vec<EffectOp>,
    pub equips: Vec<EquipData>,
    pub compact_equip_indices: Vec<usize>,
    pub fast_equip_indices: Vec<usize>,
    pub equip_ops: Vec<EffectOp>,
    pub price_ambers: [Vec<PriceAmber>; 4], // index 1, 2, 3
    pub skill_ambers: Vec<SkillAmber>,
    pub cond_k: usize,
    pub cond_bonus: Vec<f64>, // K * R
    pub best_cond_bonus: Vec<f64>, // R
    // Precomputed Stage 0/1 base price matrix (C * R)
    pub base_p: Vec<i32>,
    // Reusable scratch buffers for Stage 2 (zero-alloc across team evaluations!)
    pub scratch_team_p: Vec<i32>,
    pub scratch_eq_p: Vec<i32>,
    pub scratch_in_set: Vec<u8>,
    pub scratch_used_r: Vec<u8>,
    // Cached Stage-2 C(N,3) preprocessing tables (built once per chef_list, bit-exact across shards!)
    pub scan_cache_ch1: Option<crate::triple_scan::ScanCacheCh1>,
    pub scan_cache_ch2: Option<crate::triple_scan::ScanCacheCh2>,
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    #[inline]
    fn read_u8(&mut self) -> u8 {
        let v = self.buf[self.pos];
        self.pos += 1;
        v
    }
    #[inline]
    fn read_i8(&mut self) -> i8 {
        self.read_u8() as i8
    }
    #[inline]
    fn read_u16(&mut self) -> u16 {
        let v = u16::from_le_bytes([self.buf[self.pos], self.buf[self.pos + 1]]);
        self.pos += 2;
        v
    }
    #[inline]
    fn read_i16(&mut self) -> i16 {
        self.read_u16() as i16
    }
    #[inline]
    fn read_u32(&mut self) -> u32 {
        let v = u32::from_le_bytes([
            self.buf[self.pos],
            self.buf[self.pos + 1],
            self.buf[self.pos + 2],
            self.buf[self.pos + 3],
        ]);
        self.pos += 4;
        v
    }
    #[inline]
    fn read_i32(&mut self) -> i32 {
        self.read_u32() as i32
    }
    #[inline]
    fn read_u64(&mut self) -> u64 {
        let lo = self.read_u32() as u64;
        let hi = self.read_u32() as u64;
        lo | (hi << 32)
    }
    #[inline]
    fn read_f32(&mut self) -> f32 {
        f32::from_bits(self.read_u32())
    }
    #[inline]
    fn read_f64(&mut self) -> f64 {
        f64::from_bits(self.read_u64())
    }
    fn read_op(&mut self) -> EffectOp {
        let kind = self.read_u8();
        let is_pct = self.read_u8();
        let cond_val = self.read_u8();
        let param = self.read_i16();
        let tag_mask = self.read_u64();
        let raw_val = self.read_f64();
        EffectOp { kind, is_pct, cond_val, param, tag_mask, raw_val }
    }
    fn read_skill_effect(&mut self) -> SkillEffect {
        let mut se = SkillEffect::zero();
        let op_cnt = self.read_u16() as usize;
        for _ in 0..op_cnt {
            let op = self.read_op();
            // Pre-resolved ops for chef's own SkillEffect already passed ChefTag checks (tag_mask = 0)
            se.apply_op(&op, u64::MAX, 1);
        }
        se
    }
}

pub fn parse_context(bytes: &[u8]) -> Result<SolverState, i32> {
    let mut cur = Cursor::new(bytes);
    let magic = cur.read_u32();
    if magic != 0x42434A48 {
        // "BCJH"
        return Err(-1);
    }
    let flags = cur.read_u32();
    let max_search_mode = (flags & 256) != 0;
    let cfg = SolverConfig {
        enable_full_auras: (flags & 1) != 0,
        enable_equip: (flags & 2) != 0,
        enable_disk_amber: (flags & 4) != 0,
        enable_condiment: (flags & 8) != 0,
        unique_equip: (flags & 16) != 0,
        unique_condiment: (flags & 32) != 0,
        allow_partial_qty: (flags & 64) != 0,
        deep_search_mode: max_search_mode || (flags & 128) != 0,
        max_search_mode,
        beam_width: cur.read_u16() as usize,
        max_groups_keep: cur.read_u16() as usize,
        lns_rounds: cur.read_u16() as usize,
    };
    let _pad = cur.read_u16();

    // 47 materials
    let mut materials = [0i32; 47];
    for m in 0..47 {
        materials[m] = cur.read_i32();
    }
    // useAll[0..6]
    let mut use_all_by_rarity = [0.0f64; 6];
    for r in 0..6 {
        use_all_by_rarity[r] = cur.read_f64();
    }

    // Recipes
    let r_count = cur.read_u32() as usize;
    let mut tech = Vec::with_capacity(r_count);
    let mut skill_mask = Vec::with_capacity(r_count);
    let mut flavor_idx = Vec::with_capacity(r_count);
    let mut tag_mask = Vec::with_capacity(r_count);
    let mut rarity = Vec::with_capacity(r_count);
    let mut price = Vec::with_capacity(r_count);
    let mut base_plus_reward = Vec::with_capacity(r_count);
    let mut max_limit = Vec::with_capacity(r_count);
    let mut base_cap = Vec::with_capacity(r_count);
    let mut mat_len = Vec::with_capacity(r_count);
    let mut mat_ids = Vec::with_capacity(r_count);
    let mut mat_qtys = Vec::with_capacity(r_count);

    for _ in 0..r_count {
        let mut t = [0i32; 6];
        let mut sm: u8 = 0;
        for a in 0..6 {
            t[a] = cur.read_i32();
            if t[a] != 0 {
                sm |= 1 << a;
            }
        }
        tech.push(t);
        skill_mask.push(sm);
        flavor_idx.push(cur.read_u8());
        tag_mask.push(cur.read_u8());
        rarity.push(cur.read_u8());
        let ml = cur.read_u8();
        mat_len.push(ml);
        price.push(cur.read_f64());
        base_plus_reward.push(cur.read_f64());
        max_limit.push(cur.read_i32());
        base_cap.push(cur.read_i32());
        let mut mids = [0u8; 6];
        let mut mqs = [0i16; 6];
        for j in 0..6 {
            mids[j] = cur.read_u8();
        }
        for j in 0..6 {
            mqs[j] = cur.read_i16();
        }
        mat_ids.push(mids);
        mat_qtys.push(mqs);
    }

    let recipes = RecipeSoA {
        r_count,
        tech,
        skill_mask,
        flavor_idx,
        tag_mask,
        rarity,
        price,
        base_plus_reward,
        use_all_by_rarity,
        max_limit,
        base_cap,
        mat_len,
        mat_ids,
        mat_qtys,
    };

    // Chefs
    let c_count = cur.read_u32() as usize;
    let mut chefs = Vec::with_capacity(c_count);
    let mut aura_ops = Vec::with_capacity(c_count * 4);

    for _ in 0..c_count {
        let mut ctech = [0.0f64; 6];
        for a in 0..6 {
            ctech[a] = cur.read_f64();
        }
        let ctag_mask = cur.read_u64();
        let sex_add = cur.read_f64();
        let crarity = cur.read_u8();
        let _pad_eq = cur.read_u8();
        let equip_mult = cur.read_f64();
        let amber_level_bonus = cur.read_i16();
        let disk_max_level = cur.read_i16();
        let ds0 = cur.read_u8();
        let ds1 = cur.read_u8();
        let ds2 = cur.read_u8();
        let disk_slots = [ds0, ds1, ds2];
        let mut green_cnt = 0u8;
        for &s in &disk_slots {
            if s == 2 { green_cnt += 1; }
        }
        let _pad2 = cur.read_u8();

        let base_se = cur.read_skill_effect();
        let naked_se = cur.read_skill_effect();
        let count_dep = base_se.has_count_dep() || naked_se.has_count_dep();

        let read_ops = |c: &mut Cursor, store: &mut Vec<EffectOp>| -> (u32, u16) {
            let start = store.len() as u32;
            let len = c.read_u16();
            for _ in 0..len {
                store.push(c.read_op());
            }
            (start, len)
        };

        let (partial_start, partial_len) = read_ops(&mut cur, &mut aura_ops);
        let (next_start, next_len) = read_ops(&mut cur, &mut aura_ops);
        let (self_per_rank_start, self_per_rank_len) = read_ops(&mut cur, &mut aura_ops);
        let (partial_per_rank_start, partial_per_rank_len) = read_ops(&mut cur, &mut aura_ops);
        let (same_skill_start, same_skill_len) = read_ops(&mut cur, &mut aura_ops);
        let (per_skill_start, per_skill_len) = read_ops(&mut cur, &mut aura_ops);

        let mut self_mat_red = [0i8; 47];
        let mut partial_mat_red = [0i8; 47];
        let mut has_mat_red = false;
        let smr_cnt = cur.read_u8() as usize;
        for _ in 0..smr_cnt {
            let mid = cur.read_u8() as usize;
            let v = cur.read_i8();
            if mid < 47 {
                self_mat_red[mid] = v;
                if v > 0 { has_mat_red = true; }
            }
        }
        let pmr_cnt = cur.read_u8() as usize;
        for _ in 0..pmr_cnt {
            let mid = cur.read_u8() as usize;
            let v = cur.read_i8();
            if mid < 47 {
                partial_mat_red[mid] = v;
                if v > 0 { has_mat_red = true; }
            }
        }

        let has_per_rank = self_per_rank_len > 0 || partial_per_rank_len > 0;
        let partial_per_rank_tier = if partial_per_rank_len > 0 {
            let t = aura_ops[partial_per_rank_start as usize].cond_val;
            if t >= 1 && t <= 5 { t } else { 4 }
        } else {
            4
        };
        let has_cond_aura = has_per_rank
            || same_skill_len > 0
            || per_skill_len > 0;
        let mut per_skill_mask: u8 = 0;
        if per_skill_len > 0 {
            let ps_s = per_skill_start as usize;
            let ps_e = ps_s + per_skill_len as usize;
            for op in &aura_ops[ps_s..ps_e] {
                per_skill_mask |= 1u8 << (op.cond_val.min(5));
            }
        }

        chefs.push(ChefData {
            tech: ctech,
            tag_mask: ctag_mask,
            sex_add,
            rarity: crarity,
            equip_mult,
            amber_level_bonus,
            disk_max_level,
            disk_slots,
            disk_green_cnt: green_cnt,
            base_se,
            naked_se,
            count_dep,
            partial_start,
            partial_len,
            next_start,
            next_len,
            self_per_rank_start,
            self_per_rank_len,
            partial_per_rank_start,
            partial_per_rank_len,
            same_skill_start,
            same_skill_len,
            per_skill_start,
            per_skill_len,
            self_mat_red,
            partial_mat_red,
            has_mat_red,
            has_cond_aura,
            has_per_rank,
            partial_per_rank_tier,
            per_skill_mask,
        });
    }

    // Equips
    let eq_count = cur.read_u32() as usize;
    let mut equips = Vec::with_capacity(eq_count);
    let mut compact_equip_indices = Vec::new();
    let mut fast_equip_indices = Vec::new();
    let mut equip_ops = Vec::with_capacity(eq_count * 3);

    for idx in 0..eq_count {
        let id = cur.read_i32();
        let copies = cur.read_i16();
        let pool_flags = cur.read_u8();
        let in_compact = (pool_flags & 1) != 0;
        let in_fast = (pool_flags & 2) != 0;
        let _pad3 = cur.read_u8();
        let ops_start = equip_ops.len() as u32;
        let ops_len = cur.read_u16();
        let mut modifies_tech = false;
        let mut has_neg_tech = false;
        let mut tech_op_mask = 0u8;
        let mut price_tech_mask = 0u8;
        let mut flavor_mask = 0u8;
        let mut tag_mask = 0u8;
        let mut rarity_mask = 0u8;
        let mut always_relevant = false;
        let mut modifies_limit = false;
        for _ in 0..ops_len {
            let op = cur.read_op();
            let p = op.param;
            match op.kind {
                OP_TECH_ADD | OP_TECH_PCT => {
                    modifies_tech = true;
                    if op.raw_val < 0.0 {
                        has_neg_tech = true;
                    }
                    if (0..6).contains(&p) {
                        tech_op_mask |= 1u8 << (p as u8);
                    }
                }
                OP_USE_TECH | OP_BASE_TECH => {
                    if (0..6).contains(&p) {
                        price_tech_mask |= 1u8 << (p as u8);
                    }
                }
                OP_USE_FLAVOR | OP_BASE_FLAVOR => {
                    if (0..6).contains(&p) {
                        flavor_mask |= 1u8 << (p as u8);
                    }
                }
                OP_USE_TAG | OP_BASE_TAG => {
                    if (0..4).contains(&p) {
                        tag_mask |= 1u8 << (p as u8);
                    }
                }
                OP_RARITY_PCT => {
                    if p == 0 {
                        rarity_mask |= 0b0011_1110;
                    } else if (1..=5).contains(&p) {
                        rarity_mask |= 1u8 << (p as u8);
                    }
                }
                OP_BASE_RARITY_PCT | OP_BASE_RARITY_ABS => {
                    if (1..=5).contains(&p) {
                        rarity_mask |= 1u8 << (p as u8);
                    }
                }
                OP_SELF_MAX_LIMIT => {
                    modifies_limit = true;
                    if (1..=5).contains(&p) {
                        rarity_mask |= 1u8 << (p as u8);
                    }
                }
                _ => {
                    always_relevant = true;
                }
            }
            equip_ops.push(op);
        }
        if in_compact { compact_equip_indices.push(idx); }
        if in_fast { fast_equip_indices.push(idx); }
        equips.push(EquipData {
            id,
            copies,
            ops_start,
            ops_len,
            in_compact,
            in_fast,
            modifies_tech,
            has_neg_tech,
            tech_op_mask,
            price_tech_mask,
            flavor_mask,
            tag_mask,
            rarity_mask,
            always_relevant,
            modifies_limit,
        });
    }

    // Price Ambers
    let pa_count = cur.read_u32() as usize;
    let mut price_ambers: [Vec<PriceAmber>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for _ in 0..pa_count {
        let amber_id = cur.read_u16();
        let color = cur.read_u8();
        let eff_cnt = cur.read_u8();
        let amp = cur.read_f64();
        let mut eff_kind = [0u8; 2];
        let mut eff_mask = [0u8; 2];
        let mut eff_val = [0.0f64; 2];
        for e in 0..(eff_cnt as usize).min(2) {
            eff_kind[e] = cur.read_u8();
            eff_mask[e] = cur.read_u8();
            eff_val[e] = cur.read_f64();
        }
        if (color as usize) <= 3 {
            price_ambers[color as usize].push(PriceAmber {
                amber_id,
                color,
                amp,
                eff_cnt,
                eff_kind,
                eff_mask,
                eff_val,
            });
        }
    }

    // Skill-% Red Ambers
    let sa_count = cur.read_u32() as usize;
    let mut skill_ambers = Vec::with_capacity(sa_count);
    for _ in 0..sa_count {
        let amber_id = cur.read_u16();
        let tech_mask = cur.read_u8();
        let _pad4 = cur.read_u8();
        let amp = cur.read_f64();
        let mut tech_val = [0.0f64; 6];
        for a in 0..6 {
            tech_val[a] = cur.read_f64();
        }
        skill_ambers.push(SkillAmber { amber_id, amp, tech_val, tech_mask });
    }

    // Condiments
    let cond_k = cur.read_u32() as usize;
    let mut cond_bonus = Vec::with_capacity(cond_k * r_count);
    for _ in 0..(cond_k * r_count) {
        cond_bonus.push(cur.read_f64());
    }
    let mut best_cond_bonus = Vec::with_capacity(r_count);
    for _ in 0..r_count {
        best_cond_bonus.push(cur.read_f64());
    }

    // Precompute base_p (C * R) for Stage 0/1
    let mut base_p = vec![0i32; c_count * r_count];
    for c in 0..c_count {
        let ch = &chefs[c];
        let row_off = c * r_count;
        for r in 0..r_count {
            let lim = recipes.max_limit[r];
            let mut sp = crate::price::cal_single_price(ch, &ch.base_se, &recipes, r, lim);
            if ch.count_dep {
                let sp1 = crate::price::cal_single_price(ch, &ch.base_se, &recipes, r, 1);
                if sp1 > sp { sp = sp1; }
            }
            base_p[row_off + r] = sp;
        }
    }

    Ok(SolverState {
        cfg,
        materials,
        recipes,
        chefs,
        aura_ops,
        equips,
        compact_equip_indices,
        fast_equip_indices,
        equip_ops,
        price_ambers,
        skill_ambers,
        cond_k,
        cond_bonus,
        best_cond_bonus,
        base_p,
        scratch_team_p: vec![0i32; 3 * r_count],
        scratch_eq_p: vec![0i32; 3 * r_count],
        scratch_in_set: vec![0u8; r_count],
        scratch_used_r: vec![0u8; r_count],
        scan_cache_ch1: None,
        scan_cache_ch2: None,
    })
}
