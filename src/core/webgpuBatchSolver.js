// WebGPU Stage-4 & Stage-6 Batch Compute Engine
// - Engine 1 (Stage 6 Exact 2-Opt): 24-step branchless Lagrangian Dual Upper Bound on GPU
//   Mathematically admissible UB (0 false pruning) + exact zero-conflict check.
// - Engine 2 (Stage 4 Exact 462-Equip & Disk): Batch 3-suit + full price-amber + condiment scorer
//   Screens all 462 equips per chef in parallel (~20ms for 500k evals) -> Top-K + force-keep sent to CPU f64 verifier.

// ============================================================================
// SHADER 1: 24-Step Branchless Lagrangian Dual Upper Bound for Stage 6 Exact 2-Opt
// ============================================================================
// Candidate layout: 48 u32s per candidate (192 bytes, 16-byte aligned):
//   [0..8]   = price9 (i32, scaled by 1.22 safety margin on swapped slots)
//   [9..17]  = cap9 (i32)
//   [18]     = target_gt (i32)
//   [19]     = flags (bit0 = force_keep -> always pass!)
//   [20..28] = rec9 (u32, index into recipe table)
//   [29..31] = mat_red_flags (chef slot 0/1/2 has mat_red? if any, mat_red applied via team_mat_red_id)
//   [32..47] = reserved / inline mat_red_idx (actually pass team_idx in [29] to index team_mat_red!)
// Even cleaner: pack `team_idx` in [29], and pass `team_mat_red` buffer (stride 48*3 = 144 u32 per team, packed i8 -> u32)!
const LAG_2OPT_WGSL = /* wgsl */ `
struct LagParams {
  n_cands: u32,
  n_steps: u32,
  has_mat_red: u32,
  _pad: u32,
};

@group(0) @binding(0) var<uniform> params: LagParams;
@group(0) @binding(1) var<storage, read> mats: array<i32>;        // 48 ints (1..46)
// Recipe table: stride 16 u32 per recipe:
//   [0]=mat_len, [1]=base_cap, [2..7]=mat_ids[0..5], [8..13]=mat_qtys[0..5], [14..15]=pad
@group(0) @binding(2) var<storage, read> rec_tbl: array<u32>;
// Per-team mat reduction: stride 36 u32 per team (3 chefs * 12 u32 = 48 bytes per chef, byte m = chef_mat_red[k][m])
@group(0) @binding(3) var<storage, read> team_mat_red: array<u32>;
// Candidates: stride 32 u32 per candidate:
//   [0..8]   = rec9 (u32)
//   [9..17]  = price9 (i32 bitcast)
//   [18..26] = cap9 (i32 bitcast)
//   [27]     = target_gt (i32 bitcast)
//   [28]     = team_idx (u32)
//   [29]     = flags (bit0 = force_keep, bit1 = team_has_mat_red)
//   [30..31] = pad
@group(0) @binding(4) var<storage, read> cands: array<u32>;
// Output: i32 upper bound (-1 = infeasible, 0x7fffffff = force_keep)
@group(0) @binding(5) var<storage, read_write> out_ub: array<i32>;

fn get_mat_red(team_idx: u32, chef_slot: u32, mid: u32) -> i32 {
  let word_idx = team_idx * 36u + chef_slot * 12u + (mid >> 2u);
  let shift = (mid & 3u) * 8u;
  return i32((team_mat_red[word_idx] >> shift) & 255u);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
  let idx = gid.x;
  if (idx >= params.n_cands) { return; }
  let base = idx * 32u;
  let flags = cands[base + 29u];
  if ((flags & 1u) != 0u) {
    out_ub[idx] = 2147483647;
    return;
  }

  let tgt_score = f32(bitcast<i32>(cands[base + 27u]));
  let team_idx = cands[base + 28u];
  let use_red = (params.has_mat_red != 0u) && ((flags & 2u) != 0u);

  var r9: array<u32, 9>;
  var p9: array<f32, 9>;
  var c9: array<f32, 9>;
  var cap_sum: f32 = 0.0;
  for (var i: u32 = 0u; i < 9u; i++) {
    r9[i] = cands[base + i];
    p9[i] = f32(bitcast<i32>(cands[base + 9u + i]));
    c9[i] = f32(bitcast<i32>(cands[base + 18u + i]));
    if (p9[i] <= 0.0 || c9[i] <= 0.0) {
      out_ub[idx] = -1;
      return;
    }
    cap_sum += p9[i] * c9[i];
  }
  if (cap_sum <= tgt_score) {
    out_ub[idx] = i32(cap_sum);
    return;
  }

  var need: array<i32, 48>;
  var min_need: array<i32, 48>;
  for (var m: u32 = 0u; m < 48u; m++) {
    need[m] = 0;
    min_need[m] = 0;
  }
  for (var i: u32 = 0u; i < 9u; i++) {
    let ro = r9[i] * 16u;
    let ml = rec_tbl[ro];
    let ci = i32(c9[i]);
    let slot_k = i / 3u;
    for (var j: u32 = 0u; j < ml; j++) {
      let mid = rec_tbl[ro + 2u + j];
      var mq = i32(rec_tbl[ro + 8u + j]);
      if (use_red) {
        let rd = get_mat_red(team_idx, slot_k, mid);
        if (rd > 0) { mq = max(1, mq - rd); }
      }
      need[mid] += mq * ci;
      min_need[mid] += mq;
    }
  }

  var bm_id: array<u32, 8>;
  var bm_cap: array<f32, 8>;
  var mb: u32 = 0u;
  for (var m: u32 = 1u; m < 47u; m++) {
    if (min_need[m] > mats[m]) {
      out_ub[idx] = -1;
      return;
    }
    if (need[m] > mats[m] && mb < 8u) {
      bm_id[mb] = m;
      bm_cap[mb] = f32(mats[m]);
      mb += 1u;
    }
  }
  if (mb == 0u) {
    out_ub[idx] = i32(ceil(cap_sum + 4.0));
    return;
  }

  var a_mat: array<f32, 72>;
  for (var k: u32 = 0u; k < 72u; k++) { a_mat[k] = 0.0; }
  for (var i: u32 = 0u; i < 9u; i++) {
    let ro = r9[i] * 16u;
    let ml = rec_tbl[ro];
    let slot_k = i / 3u;
    for (var j: u32 = 0u; j < ml; j++) {
      let mid = rec_tbl[ro + 2u + j];
      var mq = i32(rec_tbl[ro + 8u + j]);
      if (use_red) {
        let rd = get_mat_red(team_idx, slot_k, mid);
        if (rd > 0) { mq = max(1, mq - rd); }
      }
      let mq_f = f32(mq);
      for (var b: u32 = 0u; b < mb; b++) {
        if (bm_id[b] == mid) {
          a_mat[i * 8u + b] = mq_f;
          break;
        }
      }
    }
  }

  var lam: array<f32, 8>;
  for (var b: u32 = 0u; b < 8u; b++) { lam[b] = 0.0; }
  var best_ub: f32 = cap_sum;
  var step_scale: f32 = 0.45;
  let steps = params.n_steps;

  for (var it: u32 = 0u; it < steps; it++) {
    var dual: f32 = 0.0;
    var subg: array<f32, 8>;
    for (var b: u32 = 0u; b < mb; b++) {
      dual += lam[b] * bm_cap[b];
      subg[b] = -bm_cap[b];
    }
    for (var i: u32 = 0u; i < 9u; i++) {
      var cost: f32 = 0.0;
      for (var b: u32 = 0u; b < mb; b++) {
        cost += lam[b] * a_mat[i * 8u + b];
      }
      let rc = p9[i] - cost;
      let q_opt = select(1.0, c9[i], rc > 0.0);
      dual += rc * q_opt;
      for (var b: u32 = 0u; b < mb; b++) {
        subg[b] += a_mat[i * 8u + b] * q_opt;
      }
    }
    if (dual < best_ub) {
      best_ub = dual;
      if (best_ub + 8.0 <= tgt_score) {
        break;
      }
    }
    var norm2: f32 = 0.0;
    for (var b: u32 = 0u; b < mb; b++) {
      norm2 += subg[b] * subg[b];
    }
    if (norm2 < 1e-6) { break; }
    let gap = max(1000.0, dual - tgt_score * 0.96);
    let alpha = step_scale * gap / norm2;
    for (var b: u32 = 0u; b < mb; b++) {
      lam[b] = max(0.0, lam[b] + alpha * subg[b]);
    }
    step_scale *= 0.88;
  }

  out_ub[idx] = i32(ceil(best_ub + 8.0));
}
`;

// ============================================================================
// SHADER 2: Batch Exact Disk (3 Suits + Full Price Ambers + Best Condiment) for Stage 4 462-Equip Screening
// ============================================================================
// Price amber layout: stride 16 u32 per amber (supports up to 4 effects):
//   [0]=color(1..3), [1]=eff_cnt(1..4), [2]=amp_f32, [3]=pad
//   For e in 0..4: [4 + e*3]=kind, [5 + e*3]=mask, [6 + e*3]=val_f32
// Eval item layout: stride 20 u32 per (team, chef, equip) item:
//   [0..2]   = eff_base3 (f32)
//   [3..5]   = base_mult3 (f32)
//   [6..8]   = qty3 (u32)
//   [9..11]  = dish_meta3: skill_mask | (flavor<<8) | (rarity<<16) | (ratio<<24)
//   [12]     = slot_colors_packed (4 bytes)
//   [13]     = slot_len | (base_eff_lv<<8) | (forced_suit_enc<<16) | (flags<<24)
//              forced_suit_enc: 255 = try all 3 suits; 0/1/2 = forced suit
//              flags: bit0 = enable_disk, bit1 = enable_cond
//   [14..16] = best_cond_bonus3 (f32, precomputed best single-condiment bonus per dish OR 0 if using cond_list)
//   [17]     = cond_start (u32 index into cond_triples array)
//   [18]     = cond_len (u32 count of relevant condiments for this chef's 3 dishes)
//   [19]     = pad
const EQUIP_DISK_WGSL = /* wgsl */ `
struct DiskParams {
  n_evals: u32,
  n_price_ambers: u32,
  _pad0: u32,
  _pad1: u32,
};

@group(0) @binding(0) var<uniform> dparams: DiskParams;
@group(0) @binding(1) var<storage, read> price_ambers: array<u32>;
@group(0) @binding(2) var<storage, read> cond_triples: array<f32>; // stride 3 f32 per (b0, b1, b2)
@group(0) @binding(3) var<storage, read> evals: array<u32>;
@group(0) @binding(4) var<storage, read_write> out_scores: array<i32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
  let idx = gid.x;
  if (idx >= dparams.n_evals) { return; }
  let base = idx * 20u;

  var eb: array<f32, 3>;
  var bm: array<f32, 3>;
  var q: array<f32, 3>;
  var sm: array<u32, 3>;
  var fl: array<u32, 3>;
  var rar: array<u32, 3>;
  var rat: array<u32, 3>;
  for (var d: u32 = 0u; d < 3u; d++) {
    eb[d] = bitcast<f32>(evals[base + d]);
    bm[d] = bitcast<f32>(evals[base + 3u + d]);
    q[d] = f32(evals[base + 6u + d]);
    let dm = evals[base + 9u + d];
    sm[d] = dm & 255u;
    fl[d] = (dm >> 8u) & 255u;
    rar[d] = (dm >> 16u) & 255u;
    rat[d] = (dm >> 24u) & 255u;
  }

  let slots_p = evals[base + 12u];
  let sl_meta = evals[base + 13u];
  let slot_len = sl_meta & 255u;
  let base_lv = f32((sl_meta >> 8u) & 255u);
  let forced_suit = (sl_meta >> 16u) & 255u;
  let flags = (sl_meta >> 24u) & 255u;
  let enable_disk = (flags & 1u) != 0u;
  let enable_cond = (flags & 2u) != 0u;
  let cond_start = evals[base + 17u];
  let cond_len = evals[base + 18u];

  var bs: array<f32, 3>;
  bs[0] = eb[0] * q[0];
  bs[1] = eb[1] * q[1];
  bs[2] = eb[2] * q[2];

  // Best single-chef condiment gain (independent of suit since eff_base3 doesn't change across suits for pure-price equips!)
  var cond_gain: i32 = 0;
  if (enable_cond && cond_len > 0u) {
    var best_cs: f32 = 0.0;
    var g0_b: f32 = 0.0;
    var g1_b: f32 = 0.0;
    var g2_b: f32 = 0.0;
    for (var ci: u32 = 0u; ci < cond_len; ci++) {
      let co = (cond_start + ci) * 3u;
      let g0 = bs[0] * cond_triples[co];
      let g1 = bs[1] * cond_triples[co + 1u];
      let g2 = bs[2] * cond_triples[co + 2u];
      let s = g0 + g1 + g2;
      if (s > best_cs) {
        best_cs = s;
        g0_b = g0; g1_b = g1; g2_b = g2;
      }
    }
    if (best_cs > 0.0) {
      cond_gain = max(0, i32(floor(g0_b + 0.5)))
                + max(0, i32(floor(g1_b + 0.5)))
                + max(0, i32(floor(g2_b + 0.5)));
    }
  }

  if (!enable_disk) {
    let base_tot = i32(ceil(eb[0] * bm[0] - 1e-6)) * i32(q[0])
                 + i32(ceil(eb[1] * bm[1] - 1e-6)) * i32(q[1])
                 + i32(ceil(eb[2] * bm[2] - 1e-6)) * i32(q[2]);
    out_scores[idx] = base_tot + cond_gain;
    return;
  }

  var best_tot: i32 = -1;
  let s_start = select(0u, forced_suit, forced_suit < 3u);
  let s_end = select(3u, forced_suit + 1u, forced_suit < 3u);
  let np = dparams.n_price_ambers;

  for (var suit: u32 = s_start; suit < s_end; suit++) {
    let eff_lv = base_lv + select(0.0, 2.0, suit == 2u);
    let lv_m1 = eff_lv - 1.0;

    var m_suit: array<f32, 3>;
    for (var d: u32 = 0u; d < 3u; d++) {
      var extra_r: f32 = 0.0;
      if (suit == 0u) {
        if (rat[d] >= 5u) { extra_r = 0.50; }
        else if (rat[d] >= 4u) { extra_r = 0.30; }
        else if (rat[d] >= 3u) { extra_r = 0.15; }
      }
      m_suit[d] = bm[d] + extra_r;
    }

    var best_g: array<f32, 4>;
    var best_p0: array<f32, 4>;
    var best_p1: array<f32, 4>;
    var best_p2: array<f32, 4>;
    for (var c: u32 = 0u; c < 4u; c++) {
      best_g[c] = 0.0; best_p0[c] = 0.0; best_p1[c] = 0.0; best_p2[c] = 0.0;
    }

    for (var a: u32 = 0u; a < np; a++) {
      let ao = a * 16u;
      let col = price_ambers[ao];
      let ecnt = price_ambers[ao + 1u];
      let amp = bitcast<f32>(price_ambers[ao + 2u]);
      var p0: f32 = 0.0; var p1: f32 = 0.0; var p2: f32 = 0.0;
      for (var e: u32 = 0u; e < ecnt; e++) {
        let eo = ao + 4u + e * 3u;
        let kind = price_ambers[eo];
        let mask = price_ambers[eo + 1u];
        let val = bitcast<f32>(price_ambers[eo + 2u]);
        let pct = (val + amp * lv_m1) * 0.01;
        let h0 = select(select((rar[0] <= 5u && ((1u << rar[0]) & mask) != 0u), (fl[0] < 6u && ((1u << fl[0]) & mask) != 0u), kind == 1u), (sm[0] & mask) != 0u, kind == 0u);
        if (h0) { p0 += pct; }
        let h1 = select(select((rar[1] <= 5u && ((1u << rar[1]) & mask) != 0u), (fl[1] < 6u && ((1u << fl[1]) & mask) != 0u), kind == 1u), (sm[1] & mask) != 0u, kind == 0u);
        if (h1) { p1 += pct; }
        let h2 = select(select((rar[2] <= 5u && ((1u << rar[2]) & mask) != 0u), (fl[2] < 6u && ((1u << fl[2]) & mask) != 0u), kind == 1u), (sm[2] & mask) != 0u, kind == 0u);
        if (h2) { p2 += pct; }
      }
      let g = bs[0] * p0 + bs[1] * p1 + bs[2] * p2;
      if (g > best_g[col]) {
        best_g[col] = g;
        best_p0[col] = p0; best_p1[col] = p1; best_p2[col] = p2;
      }
    }

    var wild_col: u32 = 1u;
    if (best_g[2] > best_g[wild_col]) { wild_col = 2u; }
    if (best_g[3] > best_g[wild_col]) { wild_col = 3u; }

    var ap0: f32 = 0.0; var ap1: f32 = 0.0; var ap2: f32 = 0.0;
    for (var s: u32 = 0u; s < slot_len; s++) {
      let col = (slots_p >> (s * 8u)) & 255u;
      let sc = select(col, wild_col, col == 0u);
      ap0 += best_p0[sc];
      ap1 += best_p1[sc];
      ap2 += best_p2[sc];
    }

    let tot = i32(ceil(eb[0] * (m_suit[0] + ap0) - 1e-6)) * i32(q[0])
            + i32(ceil(eb[1] * (m_suit[1] + ap1) - 1e-6)) * i32(q[1])
            + i32(ceil(eb[2] * (m_suit[2] + ap2) - 1e-6)) * i32(q[2]);
    if (tot > best_tot) { best_tot = tot; }
  }
  out_scores[idx] = best_tot + cond_gain;
}
`;

// Cached compiled pipelines per GPUDevice
const pipelineCache = new WeakMap();

function getBatchPipelines(device) {
  let entry = pipelineCache.get(device);
  if (entry) return entry;
  const lagMod = device.createShaderModule({ code: LAG_2OPT_WGSL });
  const lagPipe = device.createComputePipeline({
    layout: 'auto',
    compute: { module: lagMod, entryPoint: 'main' },
  });
  const diskMod = device.createShaderModule({ code: EQUIP_DISK_WGSL });
  const diskPipe = device.createComputePipeline({
    layout: 'auto',
    compute: { module: diskMod, entryPoint: 'main' },
  });
  entry = { lagPipe, diskPipe };
  pipelineCache.set(device, entry);
  return entry;
}

/**
 * Run WebGPU 24-step branchless Lagrangian Dual Upper Bound on a large batch of Stage 6 Exact 2-Opt candidates.
 * Guarantees 0 false pruning: every candidate with `ub > target_gt` (or `force_keep`) survives!
 *
 * @param {object} gpuCtx - from probeWebGPU()
 * @param {Int32Array} matsI32 - length 48
 * @param {Uint32Array} recTblU32 - stride 16 u32 per recipe
 * @param {Uint32Array} teamMatRedU32 - stride 36 u32 per team (or dummy length 36 if unused)
 * @param {Uint32Array} candsU32 - stride 32 u32 per candidate
 * @param {number} nCands - total candidate count
 * @param {boolean} hasAnyMatRed
 * @param {number} nSteps - subgradient iterations (default 24)
 * @returns {Promise<Int32Array>} upper bound per candidate (-1 infeasible, 0x7fffffff force_keep)
 */
export async function runLag2OptBatchWebGPU(
  gpuCtx,
  matsI32,
  recTblU32,
  teamMatRedU32,
  candsU32,
  nCands,
  hasAnyMatRed = false,
  nSteps = 24,
) {
  if (!gpuCtx || !gpuCtx.supported || gpuCtx.isLost() || nCands <= 0) {
    return null;
  }
  const device = gpuCtx.device;
  const { lagPipe } = getBatchPipelines(device);

  const maxBindBytes = Math.min(gpuCtx.maxStorageBytes || (128 * 1024 * 1024), 64 * 1024 * 1024);
  const maxCandsPerChunk = Math.max(4096, Math.floor(maxBindBytes / (32 * 4)));

  const bMats = device.createBuffer({ size: Math.max(16, matsI32.byteLength), usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
  const bRec = device.createBuffer({ size: Math.max(16, recTblU32.byteLength), usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
  const matRedData = (teamMatRedU32 && teamMatRedU32.length > 0) ? teamMatRedU32 : new Uint32Array(36);
  const bRed = device.createBuffer({ size: Math.max(16, matRedData.byteLength), usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
  device.queue.writeBuffer(bMats, 0, matsI32);
  device.queue.writeBuffer(bRec, 0, recTblU32);
  device.queue.writeBuffer(bRed, 0, matRedData);

  const allOut = new Int32Array(nCands);
  try {
    for (let off = 0; off < nCands; off += maxCandsPerChunk) {
      const cnt = Math.min(maxCandsPerChunk, nCands - off);
      const slice = candsU32.subarray(off * 32, (off + cnt) * 32);

      const bParams = device.createBuffer({ size: 16, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
      const bCand = device.createBuffer({ size: slice.byteLength, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
      const bOut = device.createBuffer({ size: cnt * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
      const bRead = device.createBuffer({ size: cnt * 4, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST });

      device.queue.writeBuffer(bParams, 0, new Uint32Array([cnt, nSteps, hasAnyMatRed ? 1 : 0, 0]));
      device.queue.writeBuffer(bCand, 0, slice);

      const bg = device.createBindGroup({
        layout: lagPipe.getBindGroupLayout(0),
        entries: [
          { binding: 0, resource: { buffer: bParams } },
          { binding: 1, resource: { buffer: bMats } },
          { binding: 2, resource: { buffer: bRec } },
          { binding: 3, resource: { buffer: bRed } },
          { binding: 4, resource: { buffer: bCand } },
          { binding: 5, resource: { buffer: bOut } },
        ],
      });

      const enc = device.createCommandEncoder();
      const pass = enc.beginComputePass();
      pass.setPipeline(lagPipe);
      pass.setBindGroup(0, bg);
      pass.dispatchWorkgroups(Math.ceil(cnt / 64));
      pass.end();
      enc.copyBufferToBuffer(bOut, 0, bRead, 0, cnt * 4);
      device.queue.submit([enc.finish()]);

      await bRead.mapAsync(GPUMapMode.READ);
      const mapped = new Int32Array(bRead.getMappedRange());
      allOut.set(mapped, off);
      bRead.unmap();

      bParams.destroy();
      bCand.destroy();
      bOut.destroy();
      bRead.destroy();
    }
  } finally {
    bMats.destroy();
    bRec.destroy();
    bRed.destroy();
  }
  return allOut;
}

/**
 * Run WebGPU Batch Exact Disk + 3-Suit + Full Price-Amber + Best-Condiment scorer for Stage 4 462-Equip screening.
 *
 * @param {object} gpuCtx
 * @param {Uint32Array} priceAmbersU32 - stride 16 u32 per price amber
 * @param {number} nPriceAmbers
 * @param {Float32Array} condTriplesF32 - stride 3 f32 per relevant condiment triple
 * @param {Uint32Array} evalsU32 - stride 20 u32 per eval item
 * @param {number} nEvals
 * @returns {Promise<Int32Array>} score per eval item
 */
export async function runEquipDiskBatchWebGPU(
  gpuCtx,
  priceAmbersU32,
  nPriceAmbers,
  condTriplesF32,
  evalsU32,
  nEvals,
) {
  if (!gpuCtx || !gpuCtx.supported || gpuCtx.isLost() || nEvals <= 0) {
    return null;
  }
  const device = gpuCtx.device;
  const { diskPipe } = getBatchPipelines(device);

  const maxBindBytes = Math.min(gpuCtx.maxStorageBytes || (128 * 1024 * 1024), 64 * 1024 * 1024);
  const maxEvalsPerChunk = Math.max(4096, Math.floor(maxBindBytes / (20 * 4)));

  const paData = (priceAmbersU32 && priceAmbersU32.length > 0) ? priceAmbersU32 : new Uint32Array(16);
  const ctData = (condTriplesF32 && condTriplesF32.length > 0) ? condTriplesF32 : new Float32Array(4);
  const bPa = device.createBuffer({ size: Math.max(16, paData.byteLength), usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
  const bCt = device.createBuffer({ size: Math.max(16, ctData.byteLength), usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
  device.queue.writeBuffer(bPa, 0, paData);
  device.queue.writeBuffer(bCt, 0, ctData);

  const allOut = new Int32Array(nEvals);
  try {
    for (let off = 0; off < nEvals; off += maxEvalsPerChunk) {
      const cnt = Math.min(maxEvalsPerChunk, nEvals - off);
      const slice = evalsU32.subarray(off * 20, (off + cnt) * 20);

      const bParams = device.createBuffer({ size: 16, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
      const bEv = device.createBuffer({ size: slice.byteLength, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
      const bOut = device.createBuffer({ size: cnt * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
      const bRead = device.createBuffer({ size: cnt * 4, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST });

      device.queue.writeBuffer(bParams, 0, new Uint32Array([cnt, nPriceAmbers, 0, 0]));
      device.queue.writeBuffer(bEv, 0, slice);

      const bg = device.createBindGroup({
        layout: diskPipe.getBindGroupLayout(0),
        entries: [
          { binding: 0, resource: { buffer: bParams } },
          { binding: 1, resource: { buffer: bPa } },
          { binding: 2, resource: { buffer: bCt } },
          { binding: 3, resource: { buffer: bEv } },
          { binding: 4, resource: { buffer: bOut } },
        ],
      });

      const enc = device.createCommandEncoder();
      const pass = enc.beginComputePass();
      pass.setPipeline(diskPipe);
      pass.setBindGroup(0, bg);
      pass.dispatchWorkgroups(Math.ceil(cnt / 64));
      pass.end();
      enc.copyBufferToBuffer(bOut, 0, bRead, 0, cnt * 4);
      device.queue.submit([enc.finish()]);

      await bRead.mapAsync(GPUMapMode.READ);
      const mapped = new Int32Array(bRead.getMappedRange());
      allOut.set(mapped, off);
      bRead.unmap();

      bParams.destroy();
      bEv.destroy();
      bOut.destroy();
      bRead.destroy();
    }
  } finally {
    bPa.destroy();
    bCt.destroy();
  }
  return allOut;
}
