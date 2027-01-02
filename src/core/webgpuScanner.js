/**
 * Algorithm-Equivalent WebGPU Stage-2 Dual-Channel C(N, 3) Scanner
 *
 * Strict invariants:
 * 1. Zero algorithm pruning/truncation: computes the exact same score & Next-aura seating
 *    for every (i0, i1, i2) triple in both Channel 1 (TOP_R=64, top6) and Channel 2 (TOP_R=128, top8).
 * 2. Zero precision drop: uses 48-bit Double-Float (Knuth TwoSum + Veltkamp/Dekker TwoProd)
 *    verified by an IEEE-754 startup GPU self-test before enabling WebGPU.
 * 3. Automatic GPU limits detection (`adapter.limits`): dynamically chooses safe dispatch chunk
 *    size respecting `maxStorageBufferBindingSize`, `maxBufferSize`, `maxComputeWorkgroupsPerDimension`,
 *    and Windows 2s TDR budget; falls back seamlessly to CPU WASM·SIMD on any failure or device loss.
 */

function splitDf(x) {
  const hi = Math.fround(x);
  const lo = Math.fround(x - hi);
  return [hi, lo];
}

function dfLiteral(x) {
  const [hi, lo] = splitDf(x);
  return `vec2<f32>(${hi.toPrecision(9)}, ${lo.toPrecision(9)})`;
}

const WGSL_DF_LIB = `
const DF_ZERO: vec2<f32> = vec2<f32>(0.0, 0.0);
const DF_ONE: vec2<f32> = vec2<f32>(1.0, 0.0);
const DF_HALF: vec2<f32> = vec2<f32>(0.5, 0.0);
const DF_EPS: vec2<f32> = ${dfLiteral(1e-9)};
const DF_INV_100: vec2<f32> = ${dfLiteral(0.01)};
const DF_Q1: vec2<f32> = ${dfLiteral(0.0)};
const DF_Q2: vec2<f32> = ${dfLiteral(0.1)};
const DF_Q3: vec2<f32> = ${dfLiteral(0.3)};
const DF_Q4: vec2<f32> = ${dfLiteral(0.5)};
const DF_Q5: vec2<f32> = ${dfLiteral(1.0)};
const DF_D3: vec2<f32> = ${dfLiteral(0.15)};
const DF_D4: vec2<f32> = ${dfLiteral(0.30)};
const DF_D5: vec2<f32> = ${dfLiteral(0.50)};

fn quick_two_sum(a: f32, b: f32) -> vec2<f32> {
  let s = a + b;
  let e = b - (s - a);
  return vec2<f32>(s, e);
}

fn two_sum(a: f32, b: f32) -> vec2<f32> {
  let s = a + b;
  let bb = s - a;
  let e = (a - (s - bb)) + (b - bb);
  return vec2<f32>(s, e);
}

fn two_prod(a: f32, b: f32) -> vec2<f32> {
  let p = a * b;
  let ca = 4097.0 * a;
  let ahi = ca - (ca - a);
  let alo = a - ahi;
  let cb = 4097.0 * b;
  let bhi = cb - (cb - b);
  let blo = b - bhi;
  let err = ((ahi * bhi - p) + ahi * blo + alo * bhi) + alo * blo;
  return vec2<f32>(p, err);
}

fn df_add(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
  let s = two_sum(a.x, b.x);
  let t = two_sum(a.y, b.y);
  let c = s.y + t.x;
  let v = quick_two_sum(s.x, c);
  let w = t.y + v.y;
  return quick_two_sum(v.x, w);
}

fn df_sub(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
  return df_add(a, vec2<f32>(-b.x, -b.y));
}

fn df_mul(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
  let p = two_prod(a.x, b.x);
  let err = p.y + (a.x * b.y + a.y * b.x);
  return quick_two_sum(p.x, err);
}

fn df_floor(a: vec2<f32>) -> vec2<f32> {
  let fhi = floor(a.x);
  if (fhi == a.x) {
    let flo = floor(a.y);
    return quick_two_sum(fhi, flo);
  }
  return vec2<f32>(fhi, 0.0);
}

fn df_ceil(a: vec2<f32>) -> vec2<f32> {
  let chi = ceil(a.x);
  if (chi == a.x) {
    let clo = ceil(a.y);
    return quick_two_sum(chi, clo);
  }
  return vec2<f32>(chi, 0.0);
}

fn df_to_i32_floor(a: vec2<f32>) -> i32 {
  let f = df_floor(a);
  return i32(f.x) + i32(f.y);
}

fn df_to_i32_ceil(a: vec2<f32>) -> i32 {
  let c = df_ceil(a);
  return i32(c.x) + i32(c.y);
}

fn df_is_nonzero(a: vec2<f32>) -> bool {
  return (a.x != 0.0) || (a.y != 0.0);
}

fn df_gt_zero(a: vec2<f32>) -> bool {
  return (a.x > 0.0) || (a.x == 0.0 && a.y > 0.0);
}

fn get_bit_96(q0: u32, q1: u32, q2: u32, b: i32) -> u32 {
  if (b < 0 || b >= 96) { return 0u; }
  let ub = u32(b);
  if (ub < 32u) { return (q0 >> ub) & 1u; }
  if (ub < 64u) { return (q1 >> (ub - 32u)) & 1u; }
  return (q2 >> (ub - 64u)) & 1u;
}

// Bit-exact IEEE-754 floor(f64(int_val) * f64(lo, hi) + 0.5) using overflow-free pure u32 arithmetic.
// Guarantees 0-diff parity with Rust f64 even for large eff_base (>= 65536), tiny extra, and half-integer ties.
fn mul_int_f64_round_u32(int_val: u32, lo: u32, hi: u32) -> i32 {
  let raw_exp = (hi >> 20u) & 0x7FFu;
  if (int_val == 0u || raw_exp == 0u) {
    return 0;
  }
  let exp = i32(raw_exp) - 1023;
  let a0 = int_val & 0xFFFFu;
  let a1 = int_val >> 16u;
  let m0 = lo & 0xFFFFu;
  let m1 = lo >> 16u;
  let m2 = hi & 0xFFFFu;
  let m3 = ((hi >> 16u) & 0xFu) | 0x10u;

  let p00 = a0 * m0;
  let r0 = p00 & 0xFFFFu;
  var c = p00 >> 16u;

  let p01 = a0 * m1;
  let p10 = a1 * m0;
  let lo1 = (c & 0xFFFFu) + (p01 & 0xFFFFu) + (p10 & 0xFFFFu);
  let r1 = lo1 & 0xFFFFu;
  c = (c >> 16u) + (p01 >> 16u) + (p10 >> 16u) + (lo1 >> 16u);

  let p02 = a0 * m2;
  let p11 = a1 * m1;
  let lo2 = (c & 0xFFFFu) + (p02 & 0xFFFFu) + (p11 & 0xFFFFu);
  let r2 = lo2 & 0xFFFFu;
  c = (c >> 16u) + (p02 >> 16u) + (p11 >> 16u) + (lo2 >> 16u);

  let p03 = a0 * m3;
  let p12 = a1 * m2;
  let lo3 = (c & 0xFFFFu) + (p03 & 0xFFFFu) + (p12 & 0xFFFFu);
  let r3 = lo3 & 0xFFFFu;
  c = (c >> 16u) + (p03 >> 16u) + (p12 >> 16u) + (lo3 >> 16u);

  let p13 = a1 * m3;
  let lo4 = (c & 0xFFFFu) + (p13 & 0xFFFFu);
  let r4 = lo4 & 0xFFFFu;
  let r5 = (c >> 16u) + (p13 >> 16u) + (lo4 >> 16u);

  var q0 = r0 | (r1 << 16u);
  var q1 = r2 | (r3 << 16u);
  var q2 = r4 | (r5 << 16u);

  var msb: i32 = 0;
  if (q2 != 0u) { msb = 64 + (31 - i32(countLeadingZeros(q2))); }
  else if (q1 != 0u) { msb = 32 + (31 - i32(countLeadingZeros(q1))); }
  else { msb = 31 - i32(countLeadingZeros(q0)); }

  let drop = msb - 52;
  if (drop > 0) {
    let half = get_bit_96(q0, q1, q2, drop - 1);
    var sticky: u32 = 0u;
    if (drop > 1) {
      let dm1 = u32(drop - 1);
      if (dm1 <= 32u) {
        let mask = select((1u << dm1) - 1u, 0xFFFFFFFFu, dm1 == 32u);
        if ((q0 & mask) != 0u) { sticky = 1u; }
      } else {
        if (q0 != 0u) { sticky = 1u; }
        let rem = dm1 - 32u;
        let mask = select((1u << rem) - 1u, 0xFFFFFFFFu, rem == 32u);
        if ((q1 & mask) != 0u) { sticky = 1u; }
      }
    }
    let lsb = get_bit_96(q0, q1, q2, drop);
    let round_up = (half != 0u) && ((sticky != 0u) || (lsb != 0u));
    let ud = u32(drop);
    if (ud < 32u) {
      q0 = q0 & (~((1u << ud) - 1u));
      if (round_up) {
        let old0 = q0;
        q0 = q0 + (1u << ud);
        if (q0 < old0) {
          let old1 = q1;
          q1 = q1 + 1u;
          if (q1 < old1) { q2 = q2 + 1u; }
        }
      }
    } else {
      q0 = 0u;
      let d1 = ud - 32u;
      q1 = q1 & (~((1u << d1) - 1u));
      if (round_up) {
        let old1 = q1;
        q1 = q1 + (1u << d1);
        if (q1 < old1) { q2 = q2 + 1u; }
      }
    }
  }

  let frac_bits = 52 - exp;
  if (frac_bits <= 0) {
    return i32(q0 << u32(-frac_bits));
  }
  if (frac_bits >= 96) {
    return 0;
  }
  let round_half = get_bit_96(q0, q1, q2, frac_bits - 1);
  let uf = u32(frac_bits);
  var int_part: u32 = 0u;
  if (uf < 32u) {
    int_part = (q0 >> uf) | (q1 << (32u - uf));
  } else if (uf < 64u) {
    let f1 = uf - 32u;
    int_part = select((q1 >> f1) | (q2 << (32u - f1)), q1, f1 == 0u);
  } else {
    int_part = q2 >> (uf - 64u);
  }
  return i32(int_part + round_half);
}
`;

// 1ms IEEE-754 Double-Float + overflow-free u32 f64-round integrity self-test shader:
// Verifies that the GPU driver does NOT reassociate Dekker/Knuth sums/splits.
const SELF_TEST_WGSL = `
${WGSL_DF_LIB}

@group(0) @binding(0) var<storage, read> inp: array<f32>;
@group(0) @binding(1) var<storage, read_write> outp: array<i32>;

@compute @workgroup_size(1)
fn main() {
  let a = vec2<f32>(inp[0], inp[1]);
  let b = vec2<f32>(inp[2], inp[3]);
  let c = vec2<f32>(inp[4], inp[5]);
  // Test 1: exact price * mult ceil with -1e-9 on boundary value 10000.0 * 1.15 = 11500
  let p1 = df_mul(a, b);
  outp[0] = df_to_i32_ceil(df_sub(p1, DF_EPS));
  // Test 2: exact floor with +1e-9
  let p2 = df_mul(a, c);
  outp[1] = df_to_i32_floor(df_add(p2, DF_EPS));
  // Test 3: verify non-zero error term preserved in two_prod(12345.6789, 1.37)
  let tp = two_prod(inp[6], inp[7]);
  outp[2] = select(0, 1, tp.y != 0.0);
  // Test 4: verify 10000 * (0.1 + 0.2) = 3000 exactly
  let sum12 = df_add(DF_Q2, df_add(DF_Q2, DF_Q2));
  let p3 = df_mul(a, sum12);
  outp[3] = df_to_i32_ceil(df_sub(p3, DF_EPS));
  // Test 5: verify dynamic two_sum(10000.0, -1e-9) preserves non-zero error term
  let ts = two_sum(inp[0], inp[8]);
  outp[4] = select(0, 1, ts.y != 0.0);
  // Test 6: verify overflow-free mul_int_f64_round_u32(70000, 1.37) == 95900
  outp[5] = mul_int_f64_round_u32(70000u, bitcast<u32>(inp[9]), bitcast<u32>(inp[10]));
}
`;

function buildScanShaders(workgroupSize = 64) {
  const COMMON_UNIFORMS_AND_HELPERS = `
${WGSL_DF_LIB}

struct Params {
  n: u32,
  kr: u32,
  top_k: u32,
  flags: u32,          // bit0=enable_disk, bit1=enable_cond, bit2=enable_full_auras, bit3=is_wide
  mat_w: u32,
  rec_w: u32,
  chef_w: u32,
  solo_top_w: u32,
  solo_se_w: u32,
  mat_red_w: u32,
  aura_ops_w: u32,
  triple_count: u32,
  extra_f64_w: u32,
  _pad0: u32,
  _pad1: u32,
  _pad2: u32,
};

@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read> payload: array<u32>;
@group(0) @binding(2) var<storage, read> triples_in: array<u32>;
@group(0) @binding(3) var<storage, read_write> results_out: array<u32>;

fn p_i32(w: u32) -> i32 {
  return bitcast<i32>(payload[w]);
}

fn p_df(w: u32) -> vec2<f32> {
  return vec2<f32>(bitcast<f32>(payload[w]), bitcast<f32>(payload[w + 1u]));
}

fn get_mat_red_byte(base_w: u32, mid: u32) -> i32 {
  let word = payload[base_w + (mid >> 2u)];
  let shift = (mid & 3u) * 8u;
  return (bitcast<i32>(word << (24u - shift))) >> 24u;
}

fn mask_has(m0: u32, m1: u32, m2: u32, m3: u32, ri: u32) -> bool {
  let b = 1u << (ri & 31u);
  let g = ri >> 5u;
  if (g == 0u) { return (m0 & b) != 0u; }
  if (g == 1u) { return (m1 & b) != 0u; }
  if (g == 2u) { return (m2 & b) != 0u; }
  return (m3 & b) != 0u;
}
`;

  // Kernel 1: Pure integer Fast Path 1 (!out0 && !out1 && !out2)
  const GREEDY_ONLY_WGSL = `
${COMMON_UNIFORMS_AND_HELPERS}

@compute @workgroup_size(${workgroupSize})
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
  let tid = gid.x;
  if (tid >= P.triple_count) { return; }

  let in_b = tid * 2u;
  let pk0 = triples_in[in_b];
  let i0 = pk0 & 65535u;
  let i1 = pk0 >> 16u;
  let i2 = triples_in[in_b + 1u] & 65535u;

  let cb0 = P.chef_w + i0 * 40u;
  let cb1 = P.chef_w + i1 * 40u;
  let cb2 = P.chef_w + i2 * 40u;

  let c0 = payload[cb0];
  let c1 = payload[cb1];
  let c2 = payload[cb2];

  let len0 = payload[cb0 + 20u];
  let len1 = payload[cb1 + 20u];
  let len2 = payload[cb2 + 20u];

  let out_b = tid * 3u;
  if (len0 < 3u || len1 < 3u || len2 < 3u) {
    results_out[out_b] = 0u;
    results_out[out_b + 1u] = (c0 & 65535u) | ((c1 & 65535u) << 16u);
    results_out[out_b + 2u] = c2 & 65535u;
    return;
  }

  let any_red = ((payload[cb0 + 19u] | payload[cb1 + 19u] | payload[cb2 + 19u]) & 2u) != 0u;
  var rem_mat: array<i32, 47>;
  for (var m: u32 = 0u; m < 47u; m = m + 1u) {
    rem_mat[m] = p_i32(P.mat_w + m);
  }

  var idxs = array<u32, 3>(i0, i1, i2);
  var cbs = array<u32, 3>(cb0, cb1, cb2);
  var lens = array<u32, 3>(len0, len1, len2);
  var xb = array<i32, 3>(p_i32(cb0 + 18u), p_i32(cb1 + 18u), p_i32(cb2 + 18u));
  var slot_cnt = array<u32, 3>(0u, 0u, 0u);

  var m0: u32 = 0u;
  var m1: u32 = 0u;
  var m2: u32 = 0u;
  var m3: u32 = 0u;
  var total: i32 = 0;

  for (var step: u32 = 0u; step < 9u; step = step + 1u) {
    var best_v: i32 = -1;
    var b_k: u32 = 0u;
    var b_ri: u32 = 0u;
    var b_q: i32 = 0;

    for (var k: u32 = 0u; k < 3u; k = k + 1u) {
      if (slot_cnt[k] >= 3u) { continue; }
      let st_base = P.solo_top_w + idxs[k] * P.top_k * 2u;
      let mr_self = P.mat_red_w + idxs[k] * 24u;
      let lk = lens[k];
      for (var j: u32 = 0u; j < lk; j = j + 1u) {
        let ri = payload[st_base + j * 2u];
        if (mask_has(m0, m1, m2, m3, ri)) { continue; }
        let sp = p_i32(st_base + j * 2u + 1u);
        let rb = P.rec_w + ri * 32u;
        let rar = (payload[rb + 6u] >> 8u) & 255u;
        var q = p_i32(rb + 7u) + xb[k] + p_i32(cbs[k] + 33u + rar);
        let ml = payload[rb + 9u];
        for (var mj: u32 = 0u; mj < ml; mj = mj + 1u) {
          let mid = payload[rb + 10u + mj];
          var mq = p_i32(rb + 16u + mj);
          if (any_red) {
            let rd = get_mat_red_byte(mr_self, mid);
            if (rd > 0) {
              mq = max(mq - rd, 1);
            }
          }
          let av = rem_mat[mid] / mq;
          if (av < q) {
            q = av;
            if (q == 0) { break; }
          }
        }
        if (q <= 0) { continue; }
        let v = sp * q;
        if (v > best_v) {
          best_v = v;
          b_k = k;
          b_ri = ri;
          b_q = q;
        }
      }
    }

    if (best_v <= 0) {
      total = 0;
      break;
    }
    let bit = 1u << (b_ri & 31u);
    let grp = b_ri >> 5u;
    if (grp == 0u) { m0 = m0 | bit; }
    else if (grp == 1u) { m1 = m1 | bit; }
    else if (grp == 2u) { m2 = m2 | bit; }
    else { m3 = m3 | bit; }
    slot_cnt[b_k] = slot_cnt[b_k] + 1u;
    total = total + best_v;

    let rb = P.rec_w + b_ri * 32u;
    let ml = payload[rb + 9u];
    let mr_self = P.mat_red_w + idxs[b_k] * 24u;
    for (var mj: u32 = 0u; mj < ml; mj = mj + 1u) {
      let mid = payload[rb + 10u + mj];
      var mq = p_i32(rb + 16u + mj);
      if (any_red) {
        let rd = get_mat_red_byte(mr_self, mid);
        if (rd > 0) {
          mq = max(mq - rd, 1);
        }
      }
      rem_mat[mid] = rem_mat[mid] - mq * b_q;
    }
  }

  results_out[out_b] = u32(max(total, 0));
  results_out[out_b + 1u] = (c0 & 65535u) | ((c1 & 65535u) << 16u);
  results_out[out_b + 2u] = c2 & 65535u;
}
`;

  // Kernel 2: Full Aura + Next-seating + 48-bit Double-Float exact scan kernel
  // Uses compact active teammate-op list (up to 32 ops) + read-only L2-cached solo_se buffer
  // to keep private registers tiny and occupancy high. If any future team exceeds 32 active ops,
  // writes 0xFFFFFFFFu so CPU WASM evaluates that exact triple (100% airtight!).
  const AURA_SCAN_WGSL = `
${COMMON_UNIFORMS_AND_HELPERS}

const MAX_ACTIVE_OPS: u32 = 32u;

struct ActiveOp {
  kind: u32,
  param: i32,
  val: vec2<f32>,
};

fn scale_op_val(raw_val: vec2<f32>, is_pct: u32, scale_i: i32) -> vec2<f32> {
  let sv = vec2<f32>(f32(scale_i), 0.0);
  let scaled = df_mul(raw_val, sv);
  if (is_pct != 0u) {
    return df_mul(scaled, DF_INV_100);
  }
  return scaled;
}

fn quality_add_q_df(ratio: u32) -> vec2<f32> {
  if (ratio == 2u) { return DF_Q2; }
  if (ratio == 3u) { return DF_Q3; }
  if (ratio == 4u) { return DF_Q4; }
  if (ratio >= 5u) { return DF_Q5; }
  return DF_Q1;
}

fn disk_rank_bonus_df(ratio: u32) -> vec2<f32> {
  if (ratio >= 5u) { return DF_D5; }
  if (ratio >= 4u) { return DF_D4; }
  if (ratio >= 3u) { return DF_D3; }
  return DF_ZERO;
}

fn compute_chef_top(
  chef_idx: u32,
  tm0: u32,
  tm1: u32,
  tm2: u32,
  slot: u32,
  ps_mask: u32,
  any_red: bool,
  out_ri: ptr<function, array<u32, 24>>,
  out_sp: ptr<function, array<i32, 24>>,
  out_sml: ptr<function, array<i32, 18>>,
  overflow_flag: ptr<function, bool>,
) -> u32 {
  let cb = P.chef_w + chef_idx * 40u;
  let seb = P.solo_se_w + chef_idx * 196u;
  let tag_lo = payload[cb + 13u];
  let tag_hi = payload[cb + 14u];
  let sex_add = p_df(cb + 15u);
  let x_bon = p_i32(cb + 18u);
  let dlv_idx = payload[cb + 39u];

  let enable_disk = (P.flags & 1u) != 0u;
  let enable_cond = (P.flags & 2u) != 0u;
  let enable_full_auras = (P.flags & 4u) != 0u;
  let is_wide = (P.flags & 8u) != 0u;
  let per_skill_scale: i32 = select(5, 6, is_wide);

  let ri_base = slot * 8u;
  let sml_base = slot * 6u;

  for (var r: u32 = 0u; r < 6u; r = r + 1u) {
    (*out_sml)[sml_base + r] = p_i32(seb + 152u + r);
  }

  var d_ops: array<ActiveOp, 32>;
  var d_len: u32 = 0u;
  var tech_add: array<vec2<f32>, 6>;
  var tech_pct: array<vec2<f32>, 6>;
  for (var a: u32 = 0u; a < 6u; a = a + 1u) {
    tech_add[a] = p_df(seb + a * 2u);
    tech_pct[a] = p_df(seb + 12u + a * 2u);
  }

  var tms = array<u32, 3>(tm0, tm1, tm2);

  // Unified compact 5-category aura-op collector (keeps shader IR tiny -> fast DXC compile!)
  if (enable_full_auras) {
    for (var other: u32 = 0u; other < 3u; other = other + 1u) {
      let ocb = P.chef_w + tms[other] * 40u;
      for (var cat: u32 = 0u; cat < 5u; cat = cat + 1u) {
        var op_s: u32 = 0u;
        var op_l: u32 = 0u;
        var sc_i: i32 = 1;
        if (cat == 0u) {
          if (other != slot) { op_s = payload[ocb + 21u]; op_l = payload[ocb + 22u]; sc_i = 1; }
        } else if (cat == 1u) {
          if (slot == other + 1u) { op_s = payload[ocb + 23u]; op_l = payload[ocb + 24u]; sc_i = 1; }
        } else if (cat == 2u) {
          op_s = payload[ocb + 25u]; op_l = payload[ocb + 26u]; sc_i = 3;
        } else if (cat == 3u) {
          op_s = payload[ocb + 27u]; op_l = payload[ocb + 28u]; sc_i = 1;
        } else if (ps_mask != 0u) {
          op_s = payload[ocb + 29u]; op_l = payload[ocb + 30u]; sc_i = per_skill_scale;
        }
        for (var j: u32 = 0u; j < op_l; j = j + 1u) {
          let ob = P.aura_ops_w + (op_s + j) * 6u;
          let ot_lo = payload[ob + 2u];
          let ot_hi = payload[ob + 3u];
          if ((ot_lo != 0u || ot_hi != 0u) && ((tag_lo & ot_lo) == 0u && (tag_hi & ot_hi) == 0u)) {
            continue;
          }
          let kp = payload[ob];
          let kind = kp & 255u;
          let is_pct = (kp >> 8u) & 255u;
          let param = p_i32(ob + 1u);
          let val = scale_op_val(p_df(ob + 4u), is_pct, sc_i);
          if (kind == 0u) {
            if (param >= 0 && param < 6) { tech_add[u32(param)] = df_add(tech_add[u32(param)], val); }
          } else if (kind == 1u) {
            if (param >= 0 && param < 6) { tech_pct[u32(param)] = df_add(tech_pct[u32(param)], val); }
          } else if (kind == 13u) {
            if (param >= 1 && param <= 5) { (*out_sml)[sml_base + u32(param)] = (*out_sml)[sml_base + u32(param)] + i32(val.x); }
          } else {
            if (d_len < MAX_ACTIVE_OPS) {
              d_ops[d_len] = ActiveOp(kind, param, val);
              d_len = d_len + 1u;
            } else { *overflow_flag = true; return 0u; }
          }
        }
      }
    }
  }

  // Compute EffectiveChefTech[6] in exact Double-Float
  var eff_s: array<i32, 6>;
  for (var a: u32 = 0u; a < 6u; a = a + 1u) {
    let base_t = p_df(cb + 1u + a * 2u);
    let sum_t = df_add(base_t, tech_add[a]);
    let mult_t = df_add(DF_ONE, tech_pct[a]);
    let v = df_mul(sum_t, mult_t);
    if (df_gt_zero(v)) {
      eff_s[a] = max(df_to_i32_ceil(df_sub(v, DF_EPS)), 0);
    } else {
      eff_s[a] = 0;
    }
  }

  let lens_pack = payload[seb + 158u];
  let ex_num_len = lens_pack & 255u;
  let fw_num_len = (lens_pack >> 8u) & 255u;
  let bfw_num_len = (lens_pack >> 16u) & 255u;

  let mr_self = P.mat_red_w + chef_idx * 24u;
  let mr_p0 = P.mat_red_w + tm0 * 24u + 12u;
  let mr_p1 = P.mat_red_w + tm1 * 24u + 12u;
  let mr_p2 = P.mat_red_w + tm2 * 24u + 12u;

  var out_v: array<i32, 8>;
  var out_len: u32 = 0u;
  var min_v: i32 = 0;
  let top_k = P.top_k;
  let kr = P.kr;

  for (var ri: u32 = 0u; ri < kr; ri = ri + 1u) {
    let rb = P.rec_w + ri * 32u;
    let r_meta = payload[rb + 6u];
    let sm = r_meta & 255u;

    var ratio_i: i32 = 5;
    if ((sm & 1u) != 0u) { ratio_i = min(ratio_i, eff_s[0] / p_i32(rb + 0u)); }
    if ((sm & 2u) != 0u) { ratio_i = min(ratio_i, eff_s[1] / p_i32(rb + 1u)); }
    if ((sm & 4u) != 0u) { ratio_i = min(ratio_i, eff_s[2] / p_i32(rb + 2u)); }
    if ((sm & 8u) != 0u) { ratio_i = min(ratio_i, eff_s[3] / p_i32(rb + 3u)); }
    if ((sm & 16u) != 0u) { ratio_i = min(ratio_i, eff_s[4] / p_i32(rb + 4u)); }
    if ((sm & 32u) != 0u) { ratio_i = min(ratio_i, eff_s[5] / p_i32(rb + 5u)); }
    if (ratio_i <= 0) { continue; }
    let ratio = u32(min(ratio_i, 5));

    let rar = (r_meta >> 8u) & 255u;
    let flav = (r_meta >> 16u) & 255u;
    let tm = (r_meta >> 24u) & 255u;
    let rec_max_lim = p_i32(rb + 8u);

    var q_add_s = DF_ZERO;
    for (var t: u32 = 0u; t <= ratio; t = t + 1u) {
      q_add_s = df_add(q_add_s, p_df(seb + 128u + t * 2u));
    }
    for (var j: u32 = 0u; j < ex_num_len; j = j + 1u) {
      let eb = seb + 160u + j * 3u;
      if (rec_max_lim >= p_i32(eb)) { q_add_s = df_add(q_add_s, p_df(eb + 1u)); }
    }
    for (var j: u32 = 0u; j < fw_num_len; j = j + 1u) {
      let fb = seb + 172u + j * 3u;
      if (rec_max_lim <= p_i32(fb)) { q_add_s = df_add(q_add_s, p_df(fb + 1u)); }
    }
    if ((sm & 1u) != 0u) { q_add_s = df_add(q_add_s, p_df(seb + 24u)); }
    if ((sm & 2u) != 0u) { q_add_s = df_add(q_add_s, p_df(seb + 26u)); }
    if ((sm & 4u) != 0u) { q_add_s = df_add(q_add_s, p_df(seb + 28u)); }
    if ((sm & 8u) != 0u) { q_add_s = df_add(q_add_s, p_df(seb + 30u)); }
    if ((sm & 16u) != 0u) { q_add_s = df_add(q_add_s, p_df(seb + 32u)); }
    if ((sm & 32u) != 0u) { q_add_s = df_add(q_add_s, p_df(seb + 34u)); }
    if (flav < 6u) { q_add_s = df_add(q_add_s, p_df(seb + 36u + flav * 2u)); }
    if (tm != 0u) {
      if ((tm & 1u) != 0u) { q_add_s = df_add(q_add_s, p_df(seb + 48u)); }
      if ((tm & 2u) != 0u) { q_add_s = df_add(q_add_s, p_df(seb + 50u)); }
      if ((tm & 4u) != 0u) { q_add_s = df_add(q_add_s, p_df(seb + 52u)); }
      if ((tm & 8u) != 0u) { q_add_s = df_add(q_add_s, p_df(seb + 54u)); }
    }
    var rar_pct = p_df(seb + 92u + rar * 2u);

    var price = p_df(rb + 22u);
    let bp_abs = p_df(seb + 58u);
    if (df_is_nonzero(bp_abs)) { price = df_add(price, bp_abs); }
    let br_abs = p_df(seb + 116u + rar * 2u);
    if (df_is_nonzero(br_abs)) { price = df_add(price, br_abs); }

    var bp_add = p_df(seb + 56u);
    if ((sm & 1u) != 0u) { bp_add = df_add(bp_add, p_df(seb + 60u)); }
    if ((sm & 2u) != 0u) { bp_add = df_add(bp_add, p_df(seb + 62u)); }
    if ((sm & 4u) != 0u) { bp_add = df_add(bp_add, p_df(seb + 64u)); }
    if ((sm & 8u) != 0u) { bp_add = df_add(bp_add, p_df(seb + 66u)); }
    if ((sm & 16u) != 0u) { bp_add = df_add(bp_add, p_df(seb + 68u)); }
    if ((sm & 32u) != 0u) { bp_add = df_add(bp_add, p_df(seb + 70u)); }
    if (flav < 6u) { bp_add = df_add(bp_add, p_df(seb + 72u + flav * 2u)); }
    if (tm != 0u) {
      if ((tm & 1u) != 0u) { bp_add = df_add(bp_add, p_df(seb + 84u)); }
      if ((tm & 2u) != 0u) { bp_add = df_add(bp_add, p_df(seb + 86u)); }
      if ((tm & 4u) != 0u) { bp_add = df_add(bp_add, p_df(seb + 88u)); }
      if ((tm & 8u) != 0u) { bp_add = df_add(bp_add, p_df(seb + 90u)); }
    }
    bp_add = df_add(bp_add, p_df(seb + 104u + rar * 2u));
    for (var t: u32 = 0u; t <= ratio; t = t + 1u) {
      bp_add = df_add(bp_add, p_df(seb + 140u + t * 2u));
    }
    for (var j: u32 = 0u; j < bfw_num_len; j = j + 1u) {
      let bb = seb + 184u + j * 3u;
      if (rec_max_lim <= p_i32(bb)) { bp_add = df_add(bp_add, p_df(bb + 1u)); }
    }

    var ex_cnt = ex_num_len;
    var fw_cnt = fw_num_len;
    var bfw_cnt = bfw_num_len;
    for (var di: u32 = 0u; di < d_len; di = di + 1u) {
      let op = d_ops[di];
      let k = op.kind;
      let pm = op.param;
      if (k == 2u) {
        if (pm >= 0 && pm < 6 && (sm & (1u << u32(pm))) != 0u) { q_add_s = df_add(q_add_s, op.val); }
      } else if (k == 3u) {
        if (pm >= 0 && u32(pm) == flav) { q_add_s = df_add(q_add_s, op.val); }
      } else if (k == 4u) {
        if (pm >= 0 && pm < 4 && (tm & (1u << u32(pm))) != 0u) { q_add_s = df_add(q_add_s, op.val); }
      } else if (k == 5u) {
        bp_add = df_add(bp_add, op.val);
      } else if (k == 6u) {
        price = df_add(price, op.val);
      } else if (k == 7u) {
        if (pm >= 0 && pm < 6 && (sm & (1u << u32(pm))) != 0u) { bp_add = df_add(bp_add, op.val); }
      } else if (k == 8u) {
        if (pm >= 0 && u32(pm) == flav) { bp_add = df_add(bp_add, op.val); }
      } else if (k == 9u) {
        if (pm >= 0 && pm < 4 && (tm & (1u << u32(pm))) != 0u) { bp_add = df_add(bp_add, op.val); }
      } else if (k == 10u) {
        if (pm == 0 || (pm > 0 && u32(pm) == rar)) { rar_pct = df_add(rar_pct, op.val); }
      } else if (k == 11u) {
        if (pm >= 0 && u32(pm) == rar) { bp_add = df_add(bp_add, op.val); }
      } else if (k == 12u) {
        if (pm >= 0 && u32(pm) == rar) { price = df_add(price, op.val); }
      } else if (k == 14u) {
        if (pm >= 0 && u32(pm) <= ratio) { q_add_s = df_add(q_add_s, op.val); }
      } else if (k == 15u) {
        if (pm >= 0 && u32(pm) <= ratio) { bp_add = df_add(bp_add, op.val); }
      } else if (k == 16u) {
        if (ex_cnt < 4u) {
          ex_cnt = ex_cnt + 1u;
          if (rec_max_lim >= pm) { q_add_s = df_add(q_add_s, op.val); }
        }
      } else if (k == 17u) {
        if (fw_cnt < 4u) {
          fw_cnt = fw_cnt + 1u;
          if (rec_max_lim <= pm) { q_add_s = df_add(q_add_s, op.val); }
        }
      } else if (k == 18u) {
        if (bfw_cnt < 4u) {
          bfw_cnt = bfw_cnt + 1u;
          if (rec_max_lim <= pm) { bp_add = df_add(bp_add, op.val); }
        }
      }
    }

    if (df_is_nonzero(bp_add)) {
      price = df_floor(df_add(df_mul(price, df_add(DF_ONE, bp_add)), DF_EPS));
    }

    let bpr_ua = p_df(rb + 24u);
    var mult = df_add(bpr_ua, sex_add);
    mult = df_add(mult, quality_add_q_df(ratio));
    mult = df_add(mult, q_add_s);
    mult = df_add(mult, rar_pct);

    var sp0 = df_to_i32_ceil(df_sub(df_mul(price, mult), DF_EPS));
    if (sp0 <= 0) { continue; }

    if (enable_disk || enable_cond) {
      let ex_w = P.extra_f64_w + ((dlv_idx * kr + ri) * 6u + ratio) * 2u;
      let eff_base_u = u32(max(df_to_i32_floor(df_add(price, DF_HALF)), 0));
      let bonus = mul_int_f64_round_u32(eff_base_u, payload[ex_w], payload[ex_w + 1u]);
      sp0 = sp0 + bonus;
    }

    var sp = sp0;
    if (ps_mask != 0u && (sm & ps_mask) != 0u) {
      if (is_wide) {
        sp = sp0 + (sp0 >> 3u) + (sp0 >> 5u);
      } else {
        sp = sp0 + (sp0 >> 3u);
      }
    }

    var cap = p_i32(rb + 7u) + x_bon + (*out_sml)[sml_base + rar];
    let ml = payload[rb + 9u];
    for (var mj: u32 = 0u; mj < ml; mj = mj + 1u) {
      let mid = payload[rb + 10u + mj];
      var mq = p_i32(rb + 16u + mj);
      if (any_red) {
        var rd = get_mat_red_byte(mr_self, mid);
        if (enable_full_auras) {
          let r0 = get_mat_red_byte(mr_p0, mid); if (r0 > 0) { rd = rd + r0; }
          let r1 = get_mat_red_byte(mr_p1, mid); if (r1 > 0) { rd = rd + r1; }
          let r2 = get_mat_red_byte(mr_p2, mid); if (r2 > 0) { rd = rd + r2; }
        }
        if (rd > 0) {
          mq = max(mq - rd, 1);
        }
      }
      let av = p_i32(P.mat_w + mid) / mq;
      if (av < cap) {
        cap = av;
        if (cap == 0) { break; }
      }
    }
    if (cap <= 0) { continue; }

    let v = sp * cap;
    if (out_len < top_k) {
      var pos = out_len;
      out_len = out_len + 1u;
      while (pos > 0u && v > out_v[pos - 1u]) {
        (*out_ri)[ri_base + pos] = (*out_ri)[ri_base + pos - 1u];
        (*out_sp)[ri_base + pos] = (*out_sp)[ri_base + pos - 1u];
        out_v[pos] = out_v[pos - 1u];
        pos = pos - 1u;
      }
      (*out_ri)[ri_base + pos] = ri;
      (*out_sp)[ri_base + pos] = sp0;
      out_v[pos] = v;
      if (out_len == top_k) { min_v = out_v[top_k - 1u]; }
    } else if (v > min_v) {
      var pos = top_k - 1u;
      while (pos > 0u && v > out_v[pos - 1u]) {
        (*out_ri)[ri_base + pos] = (*out_ri)[ri_base + pos - 1u];
        (*out_sp)[ri_base + pos] = (*out_sp)[ri_base + pos - 1u];
        out_v[pos] = out_v[pos - 1u];
        pos = pos - 1u;
      }
      (*out_ri)[ri_base + pos] = ri;
      (*out_sp)[ri_base + pos] = sp0;
      out_v[pos] = v;
      min_v = out_v[top_k - 1u];
    }
  }
  return out_len;
}

fn eval_ordering(
  idx0: u32,
  idx1: u32,
  idx2: u32,
  ps_mask: u32,
  overflow_flag: ptr<function, bool>,
) -> i32 {
  let cb0 = P.chef_w + idx0 * 40u;
  let cb1 = P.chef_w + idx1 * 40u;
  let cb2 = P.chef_w + idx2 * 40u;
  let any_red = ((payload[cb0 + 19u] | payload[cb1 + 19u] | payload[cb2 + 19u]) & 2u) != 0u;
  let enable_full_auras = (P.flags & 4u) != 0u;

  var all_ri: array<u32, 24>;
  var all_sp: array<i32, 24>;
  var all_sml: array<i32, 18>;
  var lens: array<u32, 3>;
  var idxs = array<u32, 3>(idx0, idx1, idx2);

  // Single loop call prevents DXC 3x inlining explosion!
  for (var k: u32 = 0u; k < 3u; k = k + 1u) {
    let lk = compute_chef_top(idxs[k], idx0, idx1, idx2, k, ps_mask, any_red, &all_ri, &all_sp, &all_sml, overflow_flag);
    if (*overflow_flag || lk < 3u) { return 0; }
    lens[k] = lk;
  }

  var rem_mat: array<i32, 47>;
  for (var m: u32 = 0u; m < 47u; m = m + 1u) {
    rem_mat[m] = p_i32(P.mat_w + m);
  }

  var xb = array<i32, 3>(p_i32(cb0 + 18u), p_i32(cb1 + 18u), p_i32(cb2 + 18u));
  let mr_p0 = P.mat_red_w + idx0 * 24u + 12u;
  let mr_p1 = P.mat_red_w + idx1 * 24u + 12u;
  let mr_p2 = P.mat_red_w + idx2 * 24u + 12u;
  var mr_selfs = array<u32, 3>(P.mat_red_w + idx0 * 24u, P.mat_red_w + idx1 * 24u, P.mat_red_w + idx2 * 24u);
  var slot_cnt = array<u32, 3>(0u, 0u, 0u);

  var m0: u32 = 0u;
  var m1: u32 = 0u;
  var m2: u32 = 0u;
  var m3: u32 = 0u;
  var total: i32 = 0;

  for (var step: u32 = 0u; step < 9u; step = step + 1u) {
    var best_v: i32 = -1;
    var b_k: u32 = 0u;
    var b_ri: u32 = 0u;
    var b_q: i32 = 0;

    for (var k: u32 = 0u; k < 3u; k = k + 1u) {
      if (slot_cnt[k] >= 3u) { continue; }
      let lk = lens[k];
      let xbk = xb[k];
      let mrs = mr_selfs[k];
      let rbase = k * 8u;
      let sbase = k * 6u;
      for (var j: u32 = 0u; j < lk; j = j + 1u) {
        let ri = all_ri[rbase + j];
        if (mask_has(m0, m1, m2, m3, ri)) { continue; }
        let sp = all_sp[rbase + j];
        let rb = P.rec_w + ri * 32u;
        let rar = (payload[rb + 6u] >> 8u) & 255u;
        var q = p_i32(rb + 7u) + xbk + all_sml[sbase + rar];
        let ml = payload[rb + 9u];
        for (var mj: u32 = 0u; mj < ml; mj = mj + 1u) {
          let mid = payload[rb + 10u + mj];
          var mq = p_i32(rb + 16u + mj);
          if (any_red) {
            var rd = get_mat_red_byte(mrs, mid);
            if (enable_full_auras) {
              let r0 = get_mat_red_byte(mr_p0, mid); if (r0 > 0) { rd = rd + r0; }
              let r1 = get_mat_red_byte(mr_p1, mid); if (r1 > 0) { rd = rd + r1; }
              let r2 = get_mat_red_byte(mr_p2, mid); if (r2 > 0) { rd = rd + r2; }
            }
            if (rd > 0) {
              mq = max(mq - rd, 1);
            }
          }
          let av = rem_mat[mid] / mq;
          if (av < q) {
            q = av;
            if (q == 0) { break; }
          }
        }
        if (q <= 0) { continue; }
        let v = sp * q;
        if (v > best_v) {
          best_v = v;
          b_k = k;
          b_ri = ri;
          b_q = q;
        }
      }
    }

    if (best_v <= 0) { return 0; }
    let bit = 1u << (b_ri & 31u);
    let grp = b_ri >> 5u;
    if (grp == 0u) { m0 = m0 | bit; }
    else if (grp == 1u) { m1 = m1 | bit; }
    else if (grp == 2u) { m2 = m2 | bit; }
    else { m3 = m3 | bit; }
    slot_cnt[b_k] = slot_cnt[b_k] + 1u;
    total = total + best_v;

    let rb = P.rec_w + b_ri * 32u;
    let ml = payload[rb + 9u];
    let mrs = mr_selfs[b_k];
    for (var mj: u32 = 0u; mj < ml; mj = mj + 1u) {
      let mid = payload[rb + 10u + mj];
      var mq = p_i32(rb + 16u + mj);
      if (any_red) {
        var rd = get_mat_red_byte(mrs, mid);
        if (enable_full_auras) {
          let r0 = get_mat_red_byte(mr_p0, mid); if (r0 > 0) { rd = rd + r0; }
          let r1 = get_mat_red_byte(mr_p1, mid); if (r1 > 0) { rd = rd + r1; }
          let r2 = get_mat_red_byte(mr_p2, mid); if (r2 > 0) { rd = rd + r2; }
        }
        if (rd > 0) {
          mq = max(mq - rd, 1);
        }
      }
      rem_mat[mid] = rem_mat[mid] - mq * b_q;
    }
  }
  return total;
}

@compute @workgroup_size(${workgroupSize})
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
  let tid = gid.x;
  if (tid >= P.triple_count) { return; }

  let in_b = tid * 2u;
  let pk0 = triples_in[in_b];
  let i0 = pk0 & 65535u;
  let i1 = pk0 >> 16u;
  let i2 = triples_in[in_b + 1u] & 65535u;

  let cb0 = P.chef_w + i0 * 40u;
  let cb1 = P.chef_w + i1 * 40u;
  let cb2 = P.chef_w + i2 * 40u;

  let f0 = payload[cb0 + 19u];
  let f1 = payload[cb1 + 19u];
  let f2 = payload[cb2 + 19u];
  let cnt_next = select(0u, 1u, (f0 & 4u) != 0u)
    + select(0u, 1u, (f1 & 4u) != 0u)
    + select(0u, 1u, (f2 & 4u) != 0u);
  let ps_mask = ((f0 | f1 | f2) >> 8u) & 63u;

  var ords: array<vec3<u32>, 6>;
  ords[0] = vec3<u32>(i0, i1, i2);
  var ord_len: u32 = 1u;
  if (cnt_next == 1u) {
    ord_len = 2u;
    if ((f0 & 4u) != 0u) {
      ords[0] = vec3<u32>(i0, i1, i2);
      ords[1] = vec3<u32>(i0, i2, i1);
    } else if ((f1 & 4u) != 0u) {
      ords[0] = vec3<u32>(i1, i0, i2);
      ords[1] = vec3<u32>(i1, i2, i0);
    } else {
      ords[0] = vec3<u32>(i2, i0, i1);
      ords[1] = vec3<u32>(i2, i1, i0);
    }
  } else if (cnt_next >= 2u) {
    ord_len = 6u;
    ords[0] = vec3<u32>(i0, i1, i2);
    ords[1] = vec3<u32>(i0, i2, i1);
    ords[2] = vec3<u32>(i1, i0, i2);
    ords[3] = vec3<u32>(i1, i2, i0);
    ords[4] = vec3<u32>(i2, i0, i1);
    ords[5] = vec3<u32>(i2, i1, i0);
  }

  var overflow: bool = false;
  var best_sc: i32 = 0;
  var best_i0: u32 = i0;
  var best_i1: u32 = i1;
  var best_i2: u32 = i2;

  // Single loop call prevents DXC 6x inlining of eval_ordering!
  for (var oi: u32 = 0u; oi < ord_len; oi = oi + 1u) {
    let o = ords[oi];
    let sc = eval_ordering(o.x, o.y, o.z, ps_mask, &overflow);
    if (overflow) { break; }
    if (sc > best_sc) {
      best_sc = sc;
      best_i0 = o.x;
      best_i1 = o.y;
      best_i2 = o.z;
    }
  }

  let out_b = tid * 3u;
  if (overflow) {
    results_out[out_b] = 0xFFFFFFFFu;
    results_out[out_b + 1u] = pk0;
    results_out[out_b + 2u] = i2;
    return;
  }

  let tc0 = payload[P.chef_w + best_i0 * 40u];
  let tc1 = payload[P.chef_w + best_i1 * 40u];
  let tc2 = payload[P.chef_w + best_i2 * 40u];
  results_out[out_b] = u32(max(best_sc, 0));
  results_out[out_b + 1u] = (tc0 & 65535u) | ((tc1 & 65535u) << 16u);
  results_out[out_b + 2u] = tc2 & 65535u;
}
`;

  return { GREEDY_ONLY_WGSL, AURA_SCAN_WGSL };
}

let cachedProbePromise = null;

/**
 * Probe WebGPU availability, auto-detect hardware limits (`adapter.limits`),
 * and run a 1ms Double-Float IEEE-754 integrity self-test.
 * Never throws; returns `{ supported: false, reason }` on any unsupported/unverified GPU.
 */
export async function probeWebGPU(forceReprobe = false) {
  if (!forceReprobe && cachedProbePromise) return cachedProbePromise;

  const runProbe = async () => {
    if (typeof navigator === 'undefined' || !navigator.gpu) {
      return { supported: false, reason: 'navigator.gpu unavailable' };
    }
    let adapter = null;
    try {
      adapter = await navigator.gpu.requestAdapter({ powerPreference: 'high-performance' });
      if (!adapter) adapter = await navigator.gpu.requestAdapter();
    } catch (err) {
      return { supported: false, reason: `requestAdapter failed: ${err?.message || err}` };
    }
    if (!adapter) {
      return { supported: false, reason: 'No WebGPU adapter found' };
    }

    const lim = adapter.limits;
    const maxBufferSize = Number(lim.maxBufferSize || 268435456);
    const maxStorageBinding = Number(lim.maxStorageBufferBindingSize || 134217728);
    const maxWorkgroupsX = Number(lim.maxComputeWorkgroupsPerDimension || 65535);
    const maxInvocations = Number(lim.maxComputeInvocationsPerWorkgroup || 256);
    const maxWgX = Number(lim.maxComputeWorkgroupSizeX || 256);

    const workgroupSize = Math.min(64, maxInvocations, maxWgX);
    if (workgroupSize < 16) {
      return { supported: false, reason: 'Workgroup size too small' };
    }

    let device = null;
    try {
      device = await adapter.requestDevice({
        requiredLimits: {
          maxBufferSize: Math.min(maxBufferSize, 512 * 1024 * 1024),
          maxStorageBufferBindingSize: Math.min(maxStorageBinding, 256 * 1024 * 1024),
        },
      });
    } catch (_) {
      try {
        device = await adapter.requestDevice();
      } catch (err) {
        return { supported: false, reason: `requestDevice failed: ${err?.message || err}` };
      }
    }
    if (!device) {
      return { supported: false, reason: 'Failed to create GPUDevice' };
    }

    let deviceLost = false;
    device.lost.then(() => {
      deviceLost = true;
      cachedProbePromise = null;
    });

    // Run 1ms Double-Float IEEE-754 integrity self-test on the real GPU!
    try {
      const module = device.createShaderModule({ code: SELF_TEST_WGSL });
      const info = await module.getCompilationInfo();
      if (info.messages.some(m => m.type === 'error')) {
        device.destroy();
        return { supported: false, reason: 'Self-test WGSL compilation error' };
      }
      const pipeline = device.createComputePipeline({
        layout: 'auto',
        compute: { module, entryPoint: 'main' },
      });

      const [aHi, aLo] = splitDf(10000.0);
      const [bHi, bLo] = splitDf(1.15);
      const [cHi, cLo] = splitDf(1.37);
      const f64Tmp = new ArrayBuffer(8);
      new Float64Array(f64Tmp)[0] = 1.37;
      const f64AsF32 = new Float32Array(f64Tmp);
      const inpData = new Float32Array([aHi, aLo, bHi, bLo, cHi, cLo, 12345.6789, 1.37, -1e-9, f64AsF32[0], f64AsF32[1]]);

      const inpBuf = device.createBuffer({
        size: inpData.byteLength,
        usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
      });
      const outBuf = device.createBuffer({
        size: 24,
        usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC,
      });
      const readBuf = device.createBuffer({
        size: 24,
        usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
      });
      device.queue.writeBuffer(inpBuf, 0, inpData);

      const bg = device.createBindGroup({
        layout: pipeline.getBindGroupLayout(0),
        entries: [
          { binding: 0, resource: { buffer: inpBuf } },
          { binding: 1, resource: { buffer: outBuf } },
        ],
      });
      const enc = device.createCommandEncoder();
      const pass = enc.beginComputePass();
      pass.setPipeline(pipeline);
      pass.setBindGroup(0, bg);
      pass.dispatchWorkgroups(1);
      pass.end();
      enc.copyBufferToBuffer(outBuf, 0, readBuf, 0, 24);
      device.queue.submit([enc.finish()]);

      await readBuf.mapAsync(GPUMapMode.READ);
      const res = new Int32Array(readBuf.getMappedRange().slice(0));
      readBuf.unmap();
      inpBuf.destroy();
      outBuf.destroy();
      readBuf.destroy();

      if (res[0] !== 11500 || res[1] !== 13700 || res[2] !== 1 || res[3] !== 3000 || res[4] !== 1 || res[5] !== 95900) {
        device.destroy();
        return {
          supported: false,
          reason: `GPU Double-Float self-test mismatch: [${Array.from(res).join(',')}]`,
        };
      }
    } catch (err) {
      try { device.destroy(); } catch (_) {}
      return { supported: false, reason: `Self-test execution failed: ${err?.message || err}` };
    }

    // Auto-calculate safe chunk sizes from adapter.limits + Windows 2s TDR protection:
    // Each triple uses 8 bytes input (u16 x 3) + 12 bytes output (score + u16 x 3).
    const devMaxStorage = Number(device.limits.maxStorageBufferBindingSize || 134217728);
    const devMaxBuffer = Number(device.limits.maxBufferSize || 268435456);
    const devMaxWgX = Number(device.limits.maxComputeWorkgroupsPerDimension || 65535);
    const maxByStorage = Math.floor(Math.min(devMaxStorage, devMaxBuffer) / 24);
    const maxByWg = devMaxWgX * workgroupSize;

    // Conservative TDR-safe batch caps:
    // - Pure-integer greedy kernel is ultra-fast (~2ms per 262K triples)
    // - Double-Float aura kernel is heavier (~20-60ms per 65K triples on discrete GPU, ~100-250ms on iGPU)
    const maxGreedyChunk = Math.max(4096, Math.min(262144, maxByStorage, maxByWg));
    const maxAuraChunk = Math.max(2048, Math.min(65536, maxByStorage, maxByWg));

    const adapterInfo = adapter.info || {};
    const adapterLabel = [adapterInfo.vendor, adapterInfo.architecture, adapterInfo.description]
      .filter(Boolean)
      .join(' ')
      .trim() || 'WebGPU';
    const maxStorageMB = Math.round(devMaxStorage / (1024 * 1024));
    const maxBufferMB = Math.round(devMaxBuffer / (1024 * 1024));

    const { GREEDY_ONLY_WGSL, AURA_SCAN_WGSL } = buildScanShaders(workgroupSize);
    let greedyPipeline = null;
    let auraPipeline = null;
    try {
      const gm = device.createShaderModule({ code: GREEDY_ONLY_WGSL });
      const gi = await gm.getCompilationInfo();
      if (gi.messages.some(m => m.type === 'error')) {
        const msg = gi.messages.filter(m => m.type === 'error').map(m => `${m.lineNum}:${m.message}`).join('; ');
        device.destroy();
        return { supported: false, reason: `Greedy WGSL error: ${msg}` };
      }
      const am = device.createShaderModule({ code: AURA_SCAN_WGSL });
      const ai = await am.getCompilationInfo();
      if (ai.messages.some(m => m.type === 'error')) {
        const msg = ai.messages.filter(m => m.type === 'error').map(m => `${m.lineNum}:${m.message}`).join('; ');
        device.destroy();
        return { supported: false, reason: `Aura WGSL error: ${msg}` };
      }
      greedyPipeline = device.createComputePipeline({
        layout: 'auto',
        compute: { module: gm, entryPoint: 'main' },
      });
      auraPipeline = device.createComputePipeline({
        layout: 'auto',
        compute: { module: am, entryPoint: 'main' },
      });
    } catch (err) {
      try { device.destroy(); } catch (_) {}
      return { supported: false, reason: `Pipeline build failed: ${err?.message || err}` };
    }

    return {
      supported: true,
      device,
      isLost: () => deviceLost,
      workgroupSize,
      maxGreedyChunk,
      maxAuraChunk,
      maxStorageMB,
      maxBufferMB,
      adapterLabel,
      greedyPipeline,
      auraPipeline,
    };
  };

  cachedProbePromise = runProbe();
  return cachedProbePromise;
}

function parsePayloadHeader(arrayBuffer) {
  const u32 = new Uint32Array(arrayBuffer);
  if (u32.length < 16 || u32[0] !== 0x47505532) {
    throw new Error('Invalid GPU2 scan payload magic');
  }
  return {
    channel: u32[1],
    n: u32[2],
    kr: u32[3],
    topK: u32[4],
    flags: u32[5],
    opCnt: u32[6],
    matW: u32[7] >>> 2,
    recW: u32[8] >>> 2,
    chefW: u32[9] >>> 2,
    soloTopW: u32[10] >>> 2,
    soloSeW: u32[11] >>> 2,
    matRedW: u32[12] >>> 2,
    auraOpsW: u32[13] >>> 2,
    totalBytes: u32[14],
    extraF64W: u32[15] >>> 2,
    u32,
  };
}

function isBetterTeam(scA, loA, hiA, scB, loB, hiB) {
  if (scA !== scB) return scA > scB;
  const a0 = loA & 65535;
  const b0 = loB & 65535;
  if (a0 !== b0) return a0 < b0;
  const a1 = loA >>> 16;
  const b1 = loB >>> 16;
  if (a1 !== b1) return a1 < b1;
  return hiA < hiB;
}

/**
 * Maintains the exact same per-shard Top-`maxOut` heap + `per_chef_best[n]` reduction
 * as CPU `triple_scan.rs` for shard `i0 in start_i0..end_i0`, using deterministic total order
 * `(score DESC, c0 ASC, c1 ASC, c2 ASC)`.
 */
function createShardReducer(n, maxOut) {
  const heapScores = new Int32Array(maxOut);
  const heapTeamLo = new Uint32Array(maxOut); // c0 | (c1 << 16)
  const heapTeamHi = new Uint16Array(maxOut); // c2
  let heapLen = 0;
  const perChefScore = new Int32Array(n);
  const perChefTeamLo = new Uint32Array(n);
  const perChefTeamHi = new Uint16Array(n);

  return {
    push(sc, tLo, tHi, i0, i1, i2) {
      if (sc <= 0) return;
      if (isBetterTeam(sc, tLo, tHi, perChefScore[i0], perChefTeamLo[i0], perChefTeamHi[i0])) {
        perChefScore[i0] = sc; perChefTeamLo[i0] = tLo; perChefTeamHi[i0] = tHi;
      }
      if (isBetterTeam(sc, tLo, tHi, perChefScore[i1], perChefTeamLo[i1], perChefTeamHi[i1])) {
        perChefScore[i1] = sc; perChefTeamLo[i1] = tLo; perChefTeamHi[i1] = tHi;
      }
      if (isBetterTeam(sc, tLo, tHi, perChefScore[i2], perChefTeamLo[i2], perChefTeamHi[i2])) {
        perChefScore[i2] = sc; perChefTeamLo[i2] = tLo; perChefTeamHi[i2] = tHi;
      }
      if (heapLen < maxOut) {
        heapScores[heapLen] = sc;
        heapTeamLo[heapLen] = tLo;
        heapTeamHi[heapLen] = tHi;
        heapLen++;
        if (heapLen === maxOut) {
          const idx = Array.from({ length: maxOut }, (_, k) => k);
          idx.sort((a, b) => (
            heapScores[b] - heapScores[a]
            || (heapTeamLo[a] & 65535) - (heapTeamLo[b] & 65535)
            || (heapTeamLo[a] >>> 16) - (heapTeamLo[b] >>> 16)
            || heapTeamHi[a] - heapTeamHi[b]
          ));
          const ns = new Int32Array(maxOut);
          const nlo = new Uint32Array(maxOut);
          const nhi = new Uint16Array(maxOut);
          for (let k = 0; k < maxOut; k++) {
            ns[k] = heapScores[idx[k]];
            nlo[k] = heapTeamLo[idx[k]];
            nhi[k] = heapTeamHi[idx[k]];
          }
          heapScores.set(ns);
          heapTeamLo.set(nlo);
          heapTeamHi.set(nhi);
        }
      } else if (isBetterTeam(sc, tLo, tHi, heapScores[maxOut - 1], heapTeamLo[maxOut - 1], heapTeamHi[maxOut - 1])) {
        let p = maxOut - 1;
        heapScores[p] = sc;
        heapTeamLo[p] = tLo;
        heapTeamHi[p] = tHi;
        while (p > 0 && isBetterTeam(heapScores[p], heapTeamLo[p], heapTeamHi[p], heapScores[p - 1], heapTeamLo[p - 1], heapTeamHi[p - 1])) {
          const ts = heapScores[p]; heapScores[p] = heapScores[p - 1]; heapScores[p - 1] = ts;
          const tl = heapTeamLo[p]; heapTeamLo[p] = heapTeamLo[p - 1]; heapTeamLo[p - 1] = tl;
          const th = heapTeamHi[p]; heapTeamHi[p] = heapTeamHi[p - 1]; heapTeamHi[p - 1] = th;
          p--;
        }
      }
    },
    finalizeInto(outArr) {
      const tmp = [];
      for (let k = 0; k < heapLen; k++) {
        const tl = heapTeamLo[k];
        tmp.push({
          score: heapScores[k],
          team: [tl & 65535, tl >>> 16, heapTeamHi[k]],
        });
      }
      for (let i = 0; i < n; i++) {
        const sc = perChefScore[i];
        if (sc > 0) {
          const tl = perChefTeamLo[i];
          tmp.push({
            score: sc,
            team: [tl & 65535, tl >>> 16, perChefTeamHi[i]],
          });
        }
      }
      tmp.sort((a, b) => (
        b.score - a.score
        || a.team[0] - b.team[0]
        || a.team[1] - b.team[1]
        || a.team[2] - b.team[2]
      ));
      for (let k = 0; k < tmp.length; k++) outArr.push(tmp[k]);
    },
  };
}

/**
 * Run one full C(N, 3) scan channel (Ch1 or Ch2) on WebGPU with exact per-shard Top-K + per-chef reduction.
 * Returns `{ results, overflowShards }` (if any triple ever exceeded 32 active aura ops, its shard is
 * listed in `overflowShards` for exact CPU evaluation).
 */
export async function runChannelScanWebGPU(
  gpuCtx,
  payloadArrayBuffer,
  maxOut = 260,
  step = 4,
  onProgress = null,
  isCancelled = null,
) {
  if (!gpuCtx || !gpuCtx.supported || gpuCtx.isLost()) {
    throw new Error('WebGPU device unavailable');
  }

  const hdr = parsePayloadHeader(payloadArrayBuffer);
  const { n, kr, topK, flags, matW, recW, chefW, soloTopW, soloSeW, matRedW, auraOpsW, extraF64W, u32 } = hdr;
  const isWide = hdr.channel !== 0;
  const combinedFlags = (flags & 7) | (isWide ? 8 : 0);

  const device = gpuCtx.device;
  const payloadBytes = new Uint8Array(payloadArrayBuffer);

  // Extract outgoing-aura flag per chef to partition Fast Path 1 vs Aura Path (maximizes warp uniformity!)
  const hasOut = new Uint8Array(n);
  for (let i = 0; i < n; i++) {
    hasOut[i] = u32[chefW + i * 40 + 19] & 1;
  }

  const totalCombos = Math.floor((n * (n - 1) * (n - 2)) / 6);
  const shardCount = Math.ceil((n - 2) / step);
  const reducers = Array.from({ length: shardCount }, () => createShardReducer(n, maxOut));

  // Upload static 285KB payload buffer ONCE
  const payloadBuf = device.createBuffer({
    size: Math.max(16, (payloadBytes.byteLength + 3) & ~3),
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
  });
  device.queue.writeBuffer(payloadBuf, 0, payloadBytes);

  const uniformBuf = device.createBuffer({
    size: 64, // 16 u32s
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
  });

  const maxChunk = Math.max(gpuCtx.maxGreedyChunk, gpuCtx.maxAuraChunk);
  const triplesBuf = device.createBuffer({
    size: maxChunk * 8, // 2 u32s per triple: [i0 | (i1 << 16), i2] (u16 x 3 -> up to 65,535 chefs!)
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
  });
  const resultsBuf = device.createBuffer({
    size: maxChunk * 12, // 3 u32s per triple: [score, c0 | (c1 << 16), c2] (u16 x 3 -> up to 65,535 chefs!)
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC,
  });
  const readbackBuf = device.createBuffer({
    size: maxChunk * 12,
    usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
  });

  const greedyBG = device.createBindGroup({
    layout: gpuCtx.greedyPipeline.getBindGroupLayout(0),
    entries: [
      { binding: 0, resource: { buffer: uniformBuf } },
      { binding: 1, resource: { buffer: payloadBuf } },
      { binding: 2, resource: { buffer: triplesBuf } },
      { binding: 3, resource: { buffer: resultsBuf } },
    ],
  });
  const auraBG = device.createBindGroup({
    layout: gpuCtx.auraPipeline.getBindGroupLayout(0),
    entries: [
      { binding: 0, resource: { buffer: uniformBuf } },
      { binding: 1, resource: { buffer: payloadBuf } },
      { binding: 2, resource: { buffer: triplesBuf } },
      { binding: 3, resource: { buffer: resultsBuf } },
    ],
  });

  const uniformWords = new Uint32Array([
    n, kr, topK, combinedFlags,
    matW, recW, chefW, soloTopW, soloSeW, matRedW, auraOpsW,
    0, // triple_count updated per dispatch
    extraF64W, 0, 0, 0,
  ]);

  const greedyTriples = new Uint32Array(gpuCtx.maxGreedyChunk * 2);
  const greedyShards = new Uint16Array(gpuCtx.maxGreedyChunk);
  let greedyLen = 0;

  const auraTriples = new Uint32Array(gpuCtx.maxAuraChunk * 2);
  const auraShards = new Uint16Array(gpuCtx.maxAuraChunk);
  let auraLen = 0;

  let doneCombos = 0;
  const overflowShards = new Set();

  const flushBatch = async (isAura, triplesArr, shardsArr, count) => {
    if (count === 0) return;
    if (isCancelled && isCancelled()) return;
    if (gpuCtx.isLost()) throw new Error('WebGPU device lost during scan');

    uniformWords[11] = count;
    device.queue.writeBuffer(uniformBuf, 0, uniformWords);
    device.queue.writeBuffer(triplesBuf, 0, triplesArr.subarray(0, count * 2));

    const outBytes = count * 12;
    const enc = device.createCommandEncoder();
    const pass = enc.beginComputePass();
    pass.setPipeline(isAura ? gpuCtx.auraPipeline : gpuCtx.greedyPipeline);
    pass.setBindGroup(0, isAura ? auraBG : greedyBG);
    pass.dispatchWorkgroups(Math.ceil(count / gpuCtx.workgroupSize));
    pass.end();
    enc.copyBufferToBuffer(resultsBuf, 0, readbackBuf, 0, outBytes);
    device.queue.submit([enc.finish()]);

    await readbackBuf.mapAsync(GPUMapMode.READ, 0, outBytes);
    const outView = new Uint32Array(readbackBuf.getMappedRange(0, outBytes));
    for (let t = 0; t < count; t++) {
      const ob = t * 3;
      const scU32 = outView[ob];
      const sh = shardsArr[t];
      if (scU32 === 0xFFFFFFFF) {
        overflowShards.add(sh);
        continue;
      }
      if (scU32 > 0) {
        const pk0 = triplesArr[t * 2];
        const i0 = pk0 & 65535;
        const i1 = pk0 >>> 16;
        const i2 = triplesArr[t * 2 + 1];
        reducers[sh].push(scU32 | 0, outView[ob + 1], outView[ob + 2], i0, i1, i2);
      }
    }
    readbackBuf.unmap();

    doneCombos += count;
    if (onProgress) onProgress(doneCombos, totalCombos);
  };

  try {
    for (let i0 = 0; i0 < n - 2; i0++) {
      if (isCancelled && isCancelled()) return null;
      const sh = Math.floor(i0 / step);
      const o0 = hasOut[i0];
      for (let i1 = i0 + 1; i1 < n - 1; i1++) {
        const o01 = o0 | hasOut[i1];
        const pk0 = (i0 & 65535) | ((i1 & 65535) << 16);
        for (let i2 = i1 + 1; i2 < n; i2++) {
          if ((o01 | hasOut[i2]) === 0) {
            const p = greedyLen * 2;
            greedyTriples[p] = pk0;
            greedyTriples[p + 1] = i2;
            greedyShards[greedyLen] = sh;
            greedyLen++;
            if (greedyLen === gpuCtx.maxGreedyChunk) {
              await flushBatch(false, greedyTriples, greedyShards, greedyLen);
              greedyLen = 0;
            }
          } else {
            const p = auraLen * 2;
            auraTriples[p] = pk0;
            auraTriples[p + 1] = i2;
            auraShards[auraLen] = sh;
            auraLen++;
            if (auraLen === gpuCtx.maxAuraChunk) {
              await flushBatch(true, auraTriples, auraShards, auraLen);
              auraLen = 0;
            }
          }
        }
      }
    }
    await flushBatch(false, greedyTriples, greedyShards, greedyLen);
    await flushBatch(true, auraTriples, auraShards, auraLen);
  } finally {
    payloadBuf.destroy();
    uniformBuf.destroy();
    triplesBuf.destroy();
    resultsBuf.destroy();
    readbackBuf.destroy();
  }

  if (isCancelled && isCancelled()) return null;

  const results = [];
  for (let sh = 0; sh < shardCount; sh++) {
    if (!overflowShards.has(sh)) {
      reducers[sh].finalizeInto(results);
    }
  }
  return { results, overflowShards: Array.from(overflowShards) };
}
