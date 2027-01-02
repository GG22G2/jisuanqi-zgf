mod disk_cond;
mod equip_exact;
mod lagrangian;
mod price;
mod qty_bb;
mod stage01;
mod stage2;
mod triple_scan;
mod types;
mod ultra;

use std::cell::UnsafeCell;
use std::slice;
use types::{parse_context, SolverState};

struct StateCell(UnsafeCell<Option<SolverState>>);
unsafe impl Sync for StateCell {}

// Single-threaded per Web Worker instance -> safe zero-overhead global state
static STATE: StateCell = StateCell(UnsafeCell::new(None));

#[inline(always)]
unsafe fn state_ref() -> Option<&'static SolverState> {
    (*STATE.0.get()).as_ref()
}

#[inline(always)]
unsafe fn state_mut() -> Option<&'static mut SolverState> {
    (*STATE.0.get()).as_mut()
}

#[no_mangle]
pub extern "C" fn wasm_alloc(size: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(size);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[no_mangle]
pub extern "C" fn wasm_free(ptr: *mut u8, size: usize) {
    if !ptr.is_null() && size > 0 {
        unsafe {
            let _ = Vec::from_raw_parts(ptr, 0, size);
        }
    }
}

/// Initialize the solver context from a binary buffer written by JS (`wasmBridge.js`).
/// Returns 1 on success, negative error code on failure.
#[no_mangle]
pub extern "C" fn init_context(ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || len < 16 {
        return -10;
    }
    let bytes = unsafe { slice::from_raw_parts(ptr, len) };
    match parse_context(bytes) {
        Ok(st) => {
            unsafe {
                *STATE.0.get() = Some(st);
            }
            1
        }
        Err(code) => code,
    }
}

/// Parity testing helper: compute exact single price for (chef_idx, rec_idx, qty).
#[no_mangle]
pub extern "C" fn test_single_price(chef_idx: u32, rec_idx: u32, qty: i32) -> i32 {
    let st = match unsafe { state_ref() } {
        Some(s) => s,
        None => return -1,
    };
    let c = chef_idx as usize;
    let r = rec_idx as usize;
    if c >= st.chefs.len() || r >= st.recipes.r_count {
        return -2;
    }
    let ch = &st.chefs[c];
    price::cal_single_price(ch, &ch.base_se, &st.recipes, r, qty)
}

/// Parity testing helper: exact optimize_quantities on base context.
#[no_mangle]
pub extern "C" fn test_optimize_qty(
    chefs9_ptr: *const i32,
    recs9_ptr: *const i32,
    max_nodes: i32,
    allow_partial: i32,
    out_qty9_ptr: *mut i32,
) -> i32 {
    let st = match unsafe { state_ref() } {
        Some(s) => s,
        None => return -1,
    };
    let c9_raw = unsafe { slice::from_raw_parts(chefs9_ptr, 9) };
    let r9_raw = unsafe { slice::from_raw_parts(recs9_ptr, 9) };
    let out_q = unsafe { slice::from_raw_parts_mut(out_qty9_ptr, 9) };
    let mut chefs9 = [0usize; 9];
    let mut recs9 = [0usize; 9];
    for i in 0..9 {
        chefs9[i] = c9_raw[i] as usize;
        recs9[i] = r9_raw[i] as usize;
    }
    let cd: Vec<bool> = st.chefs.iter().map(|c| c.count_dep).collect();
    let mut qty9 = [0i32; 9];
    let sc = qty_bb::optimize_quantities(
        &st.recipes,
        &st.materials,
        &st.base_p,
        &cd,
        &chefs9,
        &recs9,
        &mut qty9,
        max_nodes,
        allow_partial != 0,
        None,
        None,
        |c, r, q| {
            let ch = &st.chefs[c];
            if !ch.count_dep {
                st.base_p[c * st.recipes.r_count + r]
            } else {
                price::cal_single_price(ch, &ch.base_se, &st.recipes, r, q)
            }
        },
    );
    out_q.copy_from_slice(&qty9);
    sc
}

/// Run Stage 0 (Multi-objective Beam + 280 partitions) + Stage 1 (LNS).
/// Output buffer `out_ptr` layout (i32 array, caller allocates >= 256 i32s):
/// - [0]: baseBest.score
/// - [1..4]: baseBest.chefs[0..3]
/// - [4..13]: baseBest.recipes[0..9]
/// - [13..22]: baseBest.qty[0..9]
/// - [22]: num_elites (<= 5)
/// - For each elite e (stride 13): [score, c0, c1, c2, r0..r8]
/// Returns 1 on success, 0 if no solution.
#[no_mangle]
pub extern "C" fn run_stage01(out_ptr: *mut i32) -> i32 {
    let st = match unsafe { state_ref() } {
        Some(s) => s,
        None => return -1,
    };
    let res = match stage01::run_stage0_and_1(st) {
        Some(r) => r,
        None => return 0,
    };
    let out = unsafe { slice::from_raw_parts_mut(out_ptr, 256) };
    out[0] = res.score;
    out[1] = res.chefs[0] as i32;
    out[2] = res.chefs[1] as i32;
    out[3] = res.chefs[2] as i32;
    for i in 0..9 {
        out[4 + i] = res.recipes[i] as i32;
        out[13 + i] = res.qty[i];
    }
    let n_elites = res.elites.len().min(12);
    out[22] = n_elites as i32;
    let mut off = 23;
    for e in res.elites.iter().take(n_elites) {
        out[off] = e.score;
        out[off + 1] = e.chefs[0] as i32;
        out[off + 2] = e.chefs[1] as i32;
        out[off + 3] = e.chefs[2] as i32;
        for i in 0..9 {
            out[off + 4 + i] = e.recipes[i] as i32;
        }
        off += 13;
    }
    1
}

/// Evaluate a batch of tasks in fast screening mode!
/// Input `tasks_ptr`: `task_count * 12` u16 values `[c0, c1, c2, r0..r8]`.
/// Output `out_ptr`: up to `task_count * 13` i32 values `[grand_total, c0, c1, c2, r0..r8]`.
/// Returns number of valid results written.
#[no_mangle]
pub extern "C" fn eval_batch_fast(
    tasks_ptr: *const u16,
    task_count: u32,
    out_ptr: *mut i32,
) -> u32 {
    let st = match unsafe { state_mut() } {
        Some(s) => s,
        None => return 0,
    };
    let n = task_count as usize;
    let tasks = unsafe { slice::from_raw_parts(tasks_ptr, n * 12) };
    let out = unsafe { slice::from_raw_parts_mut(out_ptr, n * 13) };

    let mut written = 0usize;
    for i in 0..n {
        let base = i * 12;
        let c0 = tasks[base] as usize;
        let c1 = tasks[base + 1] as usize;
        let c2 = tasks[base + 2] as usize;
        let mut rec9 = [0usize; 9];
        for j in 0..9 {
            rec9[j] = tasks[base + 3 + j] as usize;
        }
        if let Some(ev) = stage2::evaluate_full_team(st, c0, c1, c2, rec9, true) {
            let ob = written * 13;
            out[ob] = ev.grand_total;
            out[ob + 1] = ev.team[0] as i32;
            out[ob + 2] = ev.team[1] as i32;
            out[ob + 3] = ev.team[2] as i32;
            for j in 0..9 {
                out[ob + 4 + j] = ev.rec9[j] as i32;
            }
            written += 1;
        }
    }
    written as u32
}

/// Evaluate 1 team in full deep polish mode!
/// Output `out_ptr` layout (caller allocates >= 128 i32s):
/// - [0]: grand_total
/// - [1]: score_after_disk
/// - [2]: score_after_equip
/// - [3]: condiment_gain
/// - [4..7]: team[0..3]
/// - [7..16]: rec9[0..9]
/// - [16..25]: qty9[0..9]
/// - [25..28]: equip_ids[0..3] (-1 = none)
/// - [28..37]: dish_pre_cond9[0..9]
/// - [37..40]: chef_cond_ids[0..3] (-1 = none)
/// - [40..49]: cond_gains9[0..9]
/// - [49..52]: has_disk[0..3] (0 or 1)
/// - For each chef k=0..3 starting at offset 52 + k*16 (16 i32s per chef):
///   - [+0]: suit_id (0=品级至上, 1=全技法, 2=强化玉)
///   - [+1]: max_level
///   - [+2]: eff_lv
///   - [+3]: amber_price_gain
///   - [+4]: slot_len
///   - [+5..9]: slot_colors[0..4]
///   - [+9..13]: amber_ids[0..4] (65534=席丰陨, 65535=无)
///   - [+13..16]: dish_totals3[0..3]
/// Total i32s = 52 + 48 = 100.
/// Returns 1 on success, 0 if invalid.
#[no_mangle]
pub extern "C" fn eval_team_deep(
    c0: u32,
    c1: u32,
    c2: u32,
    recs9_ptr: *const u16,
    out_ptr: *mut i32,
) -> i32 {
    let st = match unsafe { state_mut() } {
        Some(s) => s,
        None => return -1,
    };
    let r9_raw = unsafe { slice::from_raw_parts(recs9_ptr, 9) };
    let mut rec9 = [0usize; 9];
    for i in 0..9 {
        rec9[i] = r9_raw[i] as usize;
    }
    let (mut best_head_ev, mut best_upg_ev) =
        stage2::evaluate_full_team_pair(st, c0 as usize, c1 as usize, c2 as usize, rec9, false, false);
    let t0 = c0 as usize;
    let t1 = c1 as usize;
    let t2 = c2 as usize;
    let has_next_0 = st.chefs[t0].next_len > 0;
    let has_next_1 = st.chefs[t1].next_len > 0;
    let has_next_2 = st.chefs[t2].next_len > 0;
    if has_next_0 || has_next_1 || has_next_2 {
        // Test all valid seat orderings for Next-aura chefs
        let perms = [
            [t0, t2, t1],
            [t1, t0, t2],
            [t1, t2, t0],
            [t2, t0, t1],
            [t2, t1, t0],
        ];
        let cnt_next = (has_next_0 as u8) + (has_next_1 as u8) + (has_next_2 as u8);
        for p in &perms {
            if cnt_next == 1 && st.chefs[p[2]].next_len > 0 {
                continue;
            }
            let (cand_h, cand_u) =
                stage2::evaluate_full_team_pair(st, p[0], p[1], p[2], rec9, false, false);
            if let Some(ch) = cand_h {
                if best_head_ev.as_ref().map_or(true, |b| ch.grand_total > b.grand_total) {
                    best_head_ev = Some(ch);
                }
            }
            if let Some(cu) = cand_u {
                if best_upg_ev.as_ref().map_or(true, |b| cu.grand_total > b.grand_total) {
                    best_upg_ev = Some(cu);
                }
            }
        }
    } else if st.cfg.deep_search_mode {
        // Multi-start reverse chef order breaks 1-opt/席丰陨 greedy slot-order bias!
        let (cand_h, cand_u) =
            stage2::evaluate_full_team_pair(st, t2, t1, t0, rec9, false, false);
        if let Some(ch) = cand_h {
            if best_head_ev.as_ref().map_or(true, |b| ch.grand_total > b.grand_total) {
                best_head_ev = Some(ch);
            }
        }
        if let Some(cu) = cand_u {
            if best_upg_ev.as_ref().map_or(true, |b| cu.grand_total > b.grand_total) {
                best_upg_ev = Some(cu);
            }
        }
    }

    // Strict-superset post-polish: apply exact post-pass to BOTH the exact HEAD winner
    // and the additive upgraded winner (when distinct), then take max(final_head, final_upg)!
    let mut best_ev: Option<stage2::FullTeamEval> = None;
    let same_winner = match (&best_head_ev, &best_upg_ev) {
        (Some(h), Some(u)) => h.team == u.team && h.rec9 == u.rec9 && h.grand_total == u.grand_total,
        _ => false,
    };

    if st.cfg.max_search_mode {
        if let Some(mut h) = best_head_ev {
            if let Some(polished) = stage2::evaluate_full_team_base(st, h.team[0], h.team[1], h.team[2], h.rec9, false, true) {
                if polished.grand_total > h.grand_total {
                    h = polished;
                }
            }
            best_ev = Some(h);
        }
        if !same_winner {
            if let Some(mut u) = best_upg_ev {
                if let Some(polished) = stage2::evaluate_full_team_ex(st, u.team[0], u.team[1], u.team[2], u.rec9, false, true) {
                    if polished.grand_total > u.grand_total {
                        u = polished;
                    }
                }
                if best_ev.as_ref().map_or(true, |b| u.grand_total > b.grand_total) {
                    best_ev = Some(u);
                }
            }
        }
    } else if st.cfg.enable_equip {
        // In 极速 & 均衡 tiers: run exact full-462-equip + 3-chef joint unique matching + PerRank
        // cross-chef polish ONCE on the exact HEAD winner AND on the upgraded winner if distinct!
        let mut p_buf = vec![0i32; 3 * st.recipes.r_count];
        if let Some(mut h) = best_head_ev {
            if let Some(eq_ev) = equip_exact::optimize_equips_exact_joint(st, &h, 2500, &mut p_buf) {
                if eq_ev.grand_total > h.grand_total {
                    h = eq_ev;
                }
            }
            best_ev = Some(h);
        }
        if !same_winner {
            if let Some(mut u) = best_upg_ev {
                if let Some(eq_ev) = equip_exact::optimize_equips_exact_joint(st, &u, 2500, &mut p_buf) {
                    if eq_ev.grand_total > u.grand_total {
                        u = eq_ev;
                    }
                }
                if best_ev.as_ref().map_or(true, |b| u.grand_total > b.grand_total) {
                    best_ev = Some(u);
                }
            }
        }
    } else {
        best_ev = best_head_ev;
        if let Some(u) = best_upg_ev {
            if best_ev.as_ref().map_or(true, |b| u.grand_total > b.grand_total) {
                best_ev = Some(u);
            }
        }
    }
    let ev = match best_ev {
        Some(e) => e,
        None => return 0,
    };
    write_full_eval_out(&ev, out_ptr);
    1
}

/// Stage 6 Ultra Global Optimizer export (max tier Top-24 champions!).
/// Output buffer layout is identical to `eval_team_deep` (128 i32s).
#[no_mangle]
pub extern "C" fn eval_team_ultra(
    c0: u32,
    c1: u32,
    c2: u32,
    recs9_ptr: *const u16,
    out_ptr: *mut i32,
) -> i32 {
    eval_team_ultra_ex(c0, c1, c2, recs9_ptr, 0, out_ptr)
}

#[no_mangle]
pub extern "C" fn eval_team_ultra_ex(
    c0: u32,
    c1: u32,
    c2: u32,
    recs9_ptr: *const u16,
    skip_exact_2opt: i32,
    out_ptr: *mut i32,
) -> i32 {
    let st = match unsafe { state_mut() } {
        Some(s) => s,
        None => return -1,
    };
    let r9_raw = unsafe { slice::from_raw_parts(recs9_ptr, 9) };
    let mut rec9 = [0usize; 9];
    for i in 0..9 {
        rec9[i] = r9_raw[i] as usize;
    }
    let ev = match ultra::optimize_team_ultra_ex(st, c0 as usize, c1 as usize, c2 as usize, rec9, skip_exact_2opt != 0) {
        Some(e) => e,
        None => return 0,
    };
    write_full_eval_out(&ev, out_ptr);
    1
}

/// Stage 4 Phase 1 (skips Step 7 exact polish so WebGPU can batch-screen 462 equips across all 360+ teams!).
/// Writes `best_ev` into `out_ptr` (128 i32s) and optionally distinct `upg_ev` into `out_ptr2` if non-null.
/// Returns bitmask: bit0 = best_head_ok, bit1 = distinct_upg_ok.
#[no_mangle]
pub extern "C" fn eval_team_deep_phase1(
    c0: u32,
    c1: u32,
    c2: u32,
    recs9_ptr: *const u16,
    out_ptr1: *mut i32,
    out_ptr2: *mut i32,
) -> i32 {
    let st = match unsafe { state_mut() } {
        Some(s) => s,
        None => return -1,
    };
    let r9_raw = unsafe { slice::from_raw_parts(recs9_ptr, 9) };
    let mut rec9 = [0usize; 9];
    for i in 0..9 {
        rec9[i] = r9_raw[i] as usize;
    }
    let (mut best_head_ev, mut best_upg_ev) =
        stage2::evaluate_full_team_pair(st, c0 as usize, c1 as usize, c2 as usize, rec9, false, false);
    let t0 = c0 as usize;
    let t1 = c1 as usize;
    let t2 = c2 as usize;
    let has_next_0 = st.chefs[t0].next_len > 0;
    let has_next_1 = st.chefs[t1].next_len > 0;
    let has_next_2 = st.chefs[t2].next_len > 0;
    if has_next_0 || has_next_1 || has_next_2 {
        let perms = [[t0, t2, t1], [t1, t0, t2], [t1, t2, t0], [t2, t0, t1], [t2, t1, t0]];
        let cnt_next = (has_next_0 as u8) + (has_next_1 as u8) + (has_next_2 as u8);
        for p in &perms {
            if cnt_next == 1 && st.chefs[p[2]].next_len > 0 { continue; }
            let (cand_h, cand_u) = stage2::evaluate_full_team_pair(st, p[0], p[1], p[2], rec9, false, false);
            if let Some(ch) = cand_h {
                if best_head_ev.as_ref().map_or(true, |b| ch.grand_total > b.grand_total) { best_head_ev = Some(ch); }
            }
            if let Some(cu) = cand_u {
                if best_upg_ev.as_ref().map_or(true, |b| cu.grand_total > b.grand_total) { best_upg_ev = Some(cu); }
            }
        }
    } else if st.cfg.deep_search_mode {
        let (cand_h, cand_u) = stage2::evaluate_full_team_pair(st, t2, t1, t0, rec9, false, false);
        if let Some(ch) = cand_h {
            if best_head_ev.as_ref().map_or(true, |b| ch.grand_total > b.grand_total) { best_head_ev = Some(ch); }
        }
        if let Some(cu) = cand_u {
            if best_upg_ev.as_ref().map_or(true, |b| cu.grand_total > b.grand_total) { best_upg_ev = Some(cu); }
        }
    }

    let same_winner = match (&best_head_ev, &best_upg_ev) {
        (Some(h), Some(u)) => h.team == u.team && h.rec9 == u.rec9 && h.grand_total == u.grand_total,
        _ => false,
    };
    let mut mask = 0i32;
    if let Some(ref h) = best_head_ev {
        write_full_eval_out(h, out_ptr1);
        mask |= 1;
    }
    if !same_winner && !out_ptr2.is_null() {
        if let Some(ref u) = best_upg_ev {
            write_full_eval_out(u, out_ptr2);
            mask |= 2;
        }
    }
    mask
}

/// Stage 4 Phase 2: Run Step 7 Exact Polish using GPU-screened equip whitelist per chef (100% zero-loss!).
/// `wl_ptr` layout: [len0, len1, len2, ...ids0, ...ids1, ...ids2] (i32s). Pass null/0 for full CPU scan.
#[no_mangle]
pub extern "C" fn eval_team_deep_polish_wl(
    c0: u32,
    c1: u32,
    c2: u32,
    recs9_ptr: *const u16,
    is_upgraded: i32,
    wl_ptr: *const i32,
    wl_total_len: u32,
    out_ptr: *mut i32,
) -> i32 {
    let st = match unsafe { state_mut() } {
        Some(s) => s,
        None => return -1,
    };
    let r9_raw = unsafe { slice::from_raw_parts(recs9_ptr, 9) };
    let mut rec9 = [0usize; 9];
    for i in 0..9 {
        rec9[i] = r9_raw[i] as usize;
    }
    let wl_opt: Option<[Vec<i32>; 3]> = if !wl_ptr.is_null() && wl_total_len >= 3 {
        let raw = unsafe { slice::from_raw_parts(wl_ptr, wl_total_len as usize) };
        let l0 = raw[0].max(0) as usize;
        let l1 = raw[1].max(0) as usize;
        let l2 = raw[2].max(0) as usize;
        if 3 + l0 + l1 + l2 <= raw.len() {
            Some([
                raw[3..3 + l0].to_vec(),
                raw[3 + l0..3 + l0 + l1].to_vec(),
                raw[3 + l0 + l1..3 + l0 + l1 + l2].to_vec(),
            ])
        } else {
            None
        }
    } else {
        None
    };
    let ev = match stage2::evaluate_full_team_polish_wl(
        st,
        c0 as usize,
        c1 as usize,
        c2 as usize,
        rec9,
        is_upgraded != 0,
        wl_opt.as_ref(),
    ) {
        Some(e) => e,
        None => return 0,
    };
    write_full_eval_out(&ev, out_ptr);
    1
}

/// Export static GPU lookup tables once per rule:
///   [0] = r_cnt
///   [1] = n_price_ambers
///   [2..50] = mats[0..48] (i32 bits)
///   then rec_tbl (r_cnt * 16 u32s)
///   then price_ambers (n_price_ambers * 16 u32s)
#[no_mangle]
pub extern "C" fn export_gpu_static_tables(out_len_ptr: *mut u32) -> *mut u8 {
    let st = match unsafe { state_ref() } {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let r_cnt = st.recipes.r_count;
    let mut pa_words: Vec<u32> = Vec::new();
    let mut n_pa = 0u32;
    for col in 1..=3usize {
        for amb in &st.price_ambers[col] {
            pa_words.push(col as u32);
            pa_words.push((amb.eff_cnt as u32).min(4));
            pa_words.push((amb.amp as f32).to_bits());
            pa_words.push(0);
            for e in 0..4 {
                if e < amb.eff_cnt as usize {
                    pa_words.push(amb.eff_kind[e] as u32);
                    pa_words.push(amb.eff_mask[e] as u32);
                    pa_words.push((amb.eff_val[e] as f32).to_bits());
                } else {
                    pa_words.push(0);
                    pa_words.push(0);
                    pa_words.push(0);
                }
            }
            n_pa += 1;
        }
    }
    let mut words = Vec::with_capacity(50 + r_cnt * 16 + pa_words.len());
    words.push(r_cnt as u32);
    words.push(n_pa);
    for m in 0..48 {
        let v = if m < 47 { st.materials[m] } else { 0 };
        words.push(v as u32);
    }
    for r in 0..r_cnt {
        let ml = st.recipes.mat_len[r] as usize;
        words.push(ml as u32);
        words.push(st.recipes.base_cap[r] as u32);
        for j in 0..6 {
            words.push(if j < ml { st.recipes.mat_ids[r][j] as u32 } else { 0 });
        }
        for j in 0..6 {
            words.push(if j < ml { st.recipes.mat_qtys[r][j] as u32 } else { 0 });
        }
        words.push(0);
        words.push(0);
    }
    words.extend_from_slice(&pa_words);

    let byte_len = words.len() * 4;
    let mut bytes = Vec::<u8>::with_capacity(byte_len);
    for w in words {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    let ptr = bytes.as_mut_ptr();
    std::mem::forget(bytes);
    if !out_len_ptr.is_null() {
        unsafe { *out_len_ptr = byte_len as u32; }
    }
    ptr
}

#[no_mangle]
pub extern "C" fn export_equip_disk_gpu_items(
    c0: u32,
    c1: u32,
    c2: u32,
    recs9_ptr: *const u16,
    qty9_ptr: *const i32,
    eq_ids_ptr: *const i32,
    ux_ptr: *const i32,
    usuit_ptr: *const i32,
    out_len_ptr: *mut u32,
) -> *mut u8 {
    let st = match unsafe { state_ref() } {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let r9_raw = unsafe { slice::from_raw_parts(recs9_ptr, 9) };
    let q9_raw = unsafe { slice::from_raw_parts(qty9_ptr, 9) };
    let eq_raw = unsafe { slice::from_raw_parts(eq_ids_ptr, 3) };
    let ux_raw = unsafe { slice::from_raw_parts(ux_ptr, 3) };
    let us_raw = unsafe { slice::from_raw_parts(usuit_ptr, 3) };
    let mut rec9 = [0usize; 9];
    let mut qty9 = [0i32; 9];
    for i in 0..9 {
        rec9[i] = r9_raw[i] as usize;
        qty9[i] = q9_raw[i];
    }
    let eq_ids = [eq_raw[0], eq_raw[1], eq_raw[2]];
    let ux = [ux_raw[0] as u8, ux_raw[1] as u8, ux_raw[2] as u8];
    let usuit = [
        if us_raw[0] >= 0 { Some(us_raw[0] as u8) } else { None },
        if us_raw[1] >= 0 { Some(us_raw[1] as u8) } else { None },
        if us_raw[2] >= 0 { Some(us_raw[2] as u8) } else { None },
    ];
    let words = equip_exact::export_equip_disk_gpu_items_for_team(
        st,
        [c0 as usize, c1 as usize, c2 as usize],
        rec9,
        qty9,
        eq_ids,
        ux,
        usuit,
    );
    let byte_len = words.len() * 4;
    let mut bytes = Vec::<u8>::with_capacity(byte_len);
    for w in words {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    let ptr = bytes.as_mut_ptr();
    std::mem::forget(bytes);
    if !out_len_ptr.is_null() {
        unsafe { *out_len_ptr = byte_len as u32; }
    }
    ptr
}

#[no_mangle]
pub extern "C" fn export_ultra_2opt_gpu_cands(
    c0: u32,
    c1: u32,
    c2: u32,
    recs9_ptr: *const u16,
    eq_ids_ptr: *const i32,
    ux_ptr: *const i32,
    usuit_ptr: *const i32,
    cur_gt: i32,
    team_slot_idx: u32,
    out_len_ptr: *mut u32,
) -> *mut u8 {
    let st = match unsafe { state_ref() } {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let r9_raw = unsafe { slice::from_raw_parts(recs9_ptr, 9) };
    let eq_raw = unsafe { slice::from_raw_parts(eq_ids_ptr, 3) };
    let ux_raw = unsafe { slice::from_raw_parts(ux_ptr, 3) };
    let us_raw = unsafe { slice::from_raw_parts(usuit_ptr, 3) };
    let mut rec9 = [0usize; 9];
    for i in 0..9 { rec9[i] = r9_raw[i] as usize; }
    let eq_ids = [eq_raw[0], eq_raw[1], eq_raw[2]];
    let ux = [ux_raw[0] as u8, ux_raw[1] as u8, ux_raw[2] as u8];
    let usuit = [
        if us_raw[0] >= 0 { Some(us_raw[0] as u8) } else { None },
        if us_raw[1] >= 0 { Some(us_raw[1] as u8) } else { None },
        if us_raw[2] >= 0 { Some(us_raw[2] as u8) } else { None },
    ];
    let words = ultra::export_ultra_2opt_gpu_cands(
        st,
        [c0 as usize, c1 as usize, c2 as usize],
        rec9,
        eq_ids,
        ux,
        usuit,
        cur_gt,
        team_slot_idx,
    );
    let byte_len = words.len() * 4;
    let mut bytes = Vec::<u8>::with_capacity(byte_len);
    for w in words {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    let ptr = bytes.as_mut_ptr();
    std::mem::forget(bytes);
    if !out_len_ptr.is_null() {
        unsafe { *out_len_ptr = byte_len as u32; }
    }
    ptr
}

#[no_mangle]
pub extern "C" fn apply_ultra_2opt_gpu_survivors(
    c0: u32,
    c1: u32,
    c2: u32,
    recs9_ptr: *const u16,
    eq_ids_ptr: *const i32,
    ux_ptr: *const i32,
    usuit_ptr: *const i32,
    surv_ptr: *const u32,
    surv_cnt: u32,
    out_ptr: *mut i32,
) -> i32 {
    let st = match unsafe { state_mut() } {
        Some(s) => s,
        None => return -1,
    };
    let r9_raw = unsafe { slice::from_raw_parts(recs9_ptr, 9) };
    let eq_raw = unsafe { slice::from_raw_parts(eq_ids_ptr, 3) };
    let ux_raw = unsafe { slice::from_raw_parts(ux_ptr, 3) };
    let us_raw = unsafe { slice::from_raw_parts(usuit_ptr, 3) };
    let mut rec9 = [0usize; 9];
    for i in 0..9 { rec9[i] = r9_raw[i] as usize; }
    let eq_ids = [eq_raw[0], eq_raw[1], eq_raw[2]];
    let ux = [ux_raw[0] as u8, ux_raw[1] as u8, ux_raw[2] as u8];
    let usuit = [
        if us_raw[0] >= 0 { Some(us_raw[0] as u8) } else { None },
        if us_raw[1] >= 0 { Some(us_raw[1] as u8) } else { None },
        if us_raw[2] >= 0 { Some(us_raw[2] as u8) } else { None },
    ];
    let mut moves = Vec::with_capacity(surv_cnt as usize);
    if !surv_ptr.is_null() && surv_cnt > 0 {
        let raw = unsafe { slice::from_raw_parts(surv_ptr, (surv_cnt as usize) * 4) };
        for i in 0..(surv_cnt as usize) {
            moves.push((raw[i * 4] as usize, raw[i * 4 + 1] as usize, raw[i * 4 + 2] as usize, raw[i * 4 + 3] as usize));
        }
    }
    let ev = match ultra::apply_ultra_2opt_gpu_survivors(
        st,
        [c0 as usize, c1 as usize, c2 as usize],
        rec9,
        eq_ids,
        ux,
        usuit,
        &moves,
    ) {
        Some(e) => e,
        None => return 0,
    };
    write_full_eval_out(&ev, out_ptr);
    1
}

/// Exhaustive C(N, 3) 3-Chef Synergy Scanner for a shard `i0 in start_i0..end_i0`.
/// `chef_ids_ptr`: `chef_cnt` u16 chef indices.
/// `out_ptr`: caller allocates `(max_out + chef_cnt) * 4` u32s -> `[score, c0, c1, c2]` per entry.
/// Returns number of entries written.
#[no_mangle]
pub extern "C" fn scan_triples_range(
    chef_ids_ptr: *const u16,
    chef_cnt: u32,
    start_i0: u32,
    end_i0: u32,
    max_out: u32,
    out_ptr: *mut u32,
) -> u32 {
    let st = match unsafe { state_mut() } {
        Some(s) => s,
        None => return 0,
    };
    let n = chef_cnt as usize;
    if n < 3 {
        return 0;
    }
    let raw_ids = unsafe { slice::from_raw_parts(chef_ids_ptr, n) };
    let mut chef_list = Vec::with_capacity(n);
    for &id in raw_ids {
        let idx = id as usize;
        if idx < st.chefs.len() {
            chef_list.push(idx);
        }
    }
    let res = triple_scan::scan_triples_range(
        st,
        &chef_list,
        start_i0 as usize,
        end_i0 as usize,
        max_out as usize,
    );
    let cap = (max_out as usize) + n;
    let out = unsafe { slice::from_raw_parts_mut(out_ptr, cap * 4) };
    let written = res.len().min(cap);
    for i in 0..written {
        let (sc, c0, c1, c2) = res[i];
        let b = i * 4;
        out[b] = sc as u32;
        out[b + 1] = c0 as u32;
        out[b + 2] = c1 as u32;
        out[b + 3] = c2 as u32;
    }
    written as u32
}

/// Channel-2 Wide & Synergy-Aware Exhaustive C(N, 3) Rescue Scanner export (128 recipes + top8 + full 席丰陨 upside).
#[no_mangle]
pub extern "C" fn scan_triples_wide_range(
    chef_ids_ptr: *const u16,
    chef_cnt: u32,
    start_i0: u32,
    end_i0: u32,
    max_out: u32,
    out_ptr: *mut u32,
) -> u32 {
    let st = match unsafe { state_mut() } {
        Some(s) => s,
        None => return 0,
    };
    let n = chef_cnt as usize;
    if n < 3 {
        return 0;
    }
    let raw_ids = unsafe { slice::from_raw_parts(chef_ids_ptr, n) };
    let mut chef_list = Vec::with_capacity(n);
    for &id in raw_ids {
        let idx = id as usize;
        if idx < st.chefs.len() {
            chef_list.push(idx);
        }
    }
    let res = triple_scan::scan_triples_wide_range(
        st,
        &chef_list,
        start_i0 as usize,
        end_i0 as usize,
        max_out as usize,
    );
    let cap = (max_out as usize) + n;
    let out = unsafe { slice::from_raw_parts_mut(out_ptr, cap * 4) };
    let written = res.len().min(cap);
    for i in 0..written {
        let (sc, c0, c1, c2) = res[i];
        let b = i * 4;
        out[b] = sc as u32;
        out[b + 1] = c0 as u32;
        out[b + 2] = c1 as u32;
        out[b + 3] = c2 as u32;
    }
    written as u32
}

/// Export bit-exact binary GPU buffers for Stage 2 Channel 1 (`channel == 0`) or Channel 2 (`channel == 1`).
/// Allocates an owned buffer returned via pointer; writes byte length to `out_len_ptr`.
/// Caller frees it via `wasm_free(ptr, byte_len)`.
#[no_mangle]
pub extern "C" fn build_scan_gpu_payload(
    channel: u32,
    chef_ids_ptr: *const u16,
    chef_cnt: u32,
    out_len_ptr: *mut u32,
) -> *mut u8 {
    let st = match unsafe { state_mut() } {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    let n = chef_cnt as usize;
    if n < 3 {
        return std::ptr::null_mut();
    }
    let raw_ids = unsafe { slice::from_raw_parts(chef_ids_ptr, n) };
    let mut chef_list = Vec::with_capacity(n);
    for &id in raw_ids {
        let idx = id as usize;
        if idx < st.chefs.len() {
            chef_list.push(idx);
        }
    }
    let words = triple_scan::export_scan_gpu_payload(st, channel, &chef_list);
    if words.is_empty() {
        return std::ptr::null_mut();
    }
    let byte_len = words.len() * 4;
    let mut bytes = Vec::<u8>::with_capacity(byte_len);
    for w in words {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    let ptr = bytes.as_mut_ptr();
    std::mem::forget(bytes);
    if !out_len_ptr.is_null() {
        unsafe { *out_len_ptr = byte_len as u32; }
    }
    ptr
}

fn write_full_eval_out(ev: &stage2::FullTeamEval, out_ptr: *mut i32) {
    let out = unsafe { slice::from_raw_parts_mut(out_ptr, 128) };
    out[0] = ev.grand_total;
    out[1] = ev.score_after_disk;
    out[2] = ev.score_after_equip;
    out[3] = ev.condiment_gain;
    for k in 0..3 {
        out[4 + k] = ev.team[k] as i32;
        out[25 + k] = ev.equip_ids[k];
        out[37 + k] = ev.chef_cond_ids[k] as i32;
        out[49 + k] = if ev.disk_results[k].is_some() { 1 } else { 0 };
    }
    for i in 0..9 {
        out[7 + i] = ev.rec9[i] as i32;
        out[16 + i] = ev.qty9[i];
        out[28 + i] = ev.dish_pre_cond9[i];
        out[40 + i] = ev.cond_gains9[i];
    }
    for k in 0..3 {
        let base = 52 + k * 16;
        if let Some(ref dr) = ev.disk_results[k] {
            out[base] = dr.suit_id as i32;
            out[base + 1] = dr.max_level as i32;
            out[base + 2] = dr.eff_lv as i32;
            out[base + 3] = dr.amber_price_gain;
            out[base + 4] = dr.slot_len as i32;
            for s in 0..4 {
                out[base + 5 + s] = dr.slot_colors[s] as i32;
                out[base + 9 + s] = dr.amber_ids[s] as i32;
            }
            for d in 0..3 {
                out[base + 13 + d] = dr.dish_totals3[d];
            }
        }
    }
    for k in 0..3 {
        out[100 + k] = ev.used_x[k] as i32;
        out[103 + k] = match ev.used_suit[k] {
            Some(s) => s as i32,
            None => -1,
        };
    }
}
