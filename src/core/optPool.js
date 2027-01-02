import { OptimizedGodInference } from './optEngine.js';
import { probeWebGPU, runChannelScanWebGPU } from './webgpuScanner.js';
import { runLag2OptBatchWebGPU, runEquipDiskBatchWebGPU } from './webgpuBatchSolver.js';

let activeWorkers = [];
let activePendingCancel = [];
let activeRunToken = 0;
let cachedWasmBytes = null;
let wasmFetchFailed = false;

function nowMs() {
  return typeof performance !== 'undefined' && performance.now ? performance.now() : Date.now();
}

function getWorkerCount(calConfig) {
  if (calConfig && calConfig.workerCount > 0) return calConfig.workerCount;
  const hc = typeof navigator !== 'undefined' && navigator.hardwareConcurrency ? navigator.hardwareConcurrency : 4;
  return Math.min(16, Math.max(2, hc - 1));
}

async function loadWasmBytes() {
  if (cachedWasmBytes) return cachedWasmBytes;
  if (wasmFetchFailed || typeof fetch === 'undefined' || typeof WebAssembly === 'undefined') {
    return null;
  }
  try {
    const base = (typeof import.meta !== 'undefined' && import.meta.env && import.meta.env.BASE_URL)
      ? import.meta.env.BASE_URL
      : '/';
    const cleanBase = base.endsWith('/') ? base : `${base}/`;
    const origin = (typeof self !== 'undefined' && self.location && self.location.origin)
      ? self.location.origin
      : '';
    const url = origin ? `${origin}${cleanBase}wasm/bcjh_opt.wasm` : `${cleanBase}wasm/bcjh_opt.wasm`;
    const resp = await fetch(url);
    if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
    const buf = await resp.arrayBuffer();
    if (buf.byteLength < 1024) throw new Error('Invalid WASM payload');
    cachedWasmBytes = buf;
    return cachedWasmBytes;
  } catch (_) {
    wasmFetchFailed = true;
    return null;
  }
}

function toPlainOfficial(officialGameData) {
  return {
    skills: officialGameData.skills || [],
    equips: officialGameData.equips || [],
    ambers: officialGameData.ambers || [],
    amberSuits: officialGameData.amberSuits || [],
    disks: officialGameData.disks || [],
    condiments: officialGameData.condiments || [],
  };
}

function toPlainMyData(myGameData) {
  return {
    chefs: (myGameData.chefs || []).map(c => ({
      chefId: c.chefId,
      name: c.name,
      rarity: c.rarity,
      bake: c.bake,
      boil: c.boil,
      stirfry: c.stirfry,
      knife: c.knife,
      fry: c.fry,
      steam: c.steam,
      tags: c.tags ? Array.from(c.tags) : null,
      skill: c.skill,
      ultimateSkill: c.ultimateSkill,
      ultimateSkillList: c.ultimateSkillList ? Array.from(c.ultimateSkillList) : null,
      ult: c.ult,
      disk: c.disk,
      selfEquipSkillIds: c.selfEquipSkillIds ? Array.from(c.selfEquipSkillIds) : null,
      remark: c.remark || '',
    })),
    recipes: (myGameData.recipes || []).map(r => ({
      recipeId: r.recipeId,
      name: r.name,
      rarity: r.rarity,
      stirfry: r.stirfry,
      boil: r.boil,
      knife: r.knife,
      fry: r.fry,
      bake: r.bake,
      steam: r.steam,
      materials: (r.materials || []).map(m => ({ material: m.material, quantity: m.quantity })),
      price: r.price,
      exPrice: r.exPrice,
      limit: r.limit,
      condiment: r.condiment,
      tags: r.tags ? Array.from(r.tags) : null,
    })),
  };
}

function toPlainRule(rule) {
  return {
    materialCount: rule.materialCount ? Array.from(rule.materialCount) : [],
    recipeReward: rule.recipeReward ? Array.from(rule.recipeReward) : [],
    sexReward: rule.sexReward ? Array.from(rule.sexReward) : [0, 0],
  };
}

function toPlainConfig(cfg) {
  return {
    enableFullAuras: !!cfg.enableFullAuras,
    enableEquip: !!(cfg.enableEquip || cfg.useEquip),
    useEquip: !!(cfg.enableEquip || cfg.useEquip),
    enableDiskAmber: !!cfg.enableDiskAmber,
    enableCondiment: !!cfg.enableCondiment,
    uniqueEquip: cfg.uniqueEquip !== false,
    uniqueCondiment: !!cfg.uniqueCondiment,
    allowPartialQty: cfg.allowPartialQty !== false,
    chefMinRarity: cfg.chefMinRarity ?? 5,
    mustChefs: cfg.mustChefs ? Array.from(cfg.mustChefs) : ['二郎神'],
    beamWidth: cfg.beamWidth || 240,
    maxGroupsKeep: cfg.maxGroupsKeep || 650,
    lnsRounds: cfg.lnsRounds || 4,
    searchDepth: cfg.searchDepth || 'balanced',
  };
}

function resolveSearchTier(depth) {
  if (depth === 'max') return 2;
  if (depth === 'balanced' || depth === 'extreme') return 1;
  return 0;
}

export function cancelActiveSolve() {
  activeRunToken++;
  const pending = activePendingCancel;
  activePendingCancel = [];
  for (let i = 0; i < pending.length; i++) {
    try { pending[i](); } catch (_) {}
  }
  for (let i = 0; i < activeWorkers.length; i++) {
    try { activeWorkers[i].terminate(); } catch (_) {}
  }
  activeWorkers = [];
}

function callWorker(worker, payload, onProgress, transfer = null) {
  return new Promise((resolve, reject) => {
    const reqId = Math.random().toString(36).slice(2);
    let settled = false;
    const cleanup = () => {
      worker.removeEventListener('message', handler);
      worker.removeEventListener('error', errHandler);
      const idx = activePendingCancel.indexOf(onCancel);
      if (idx >= 0) activePendingCancel.splice(idx, 1);
    };
    const onCancel = () => {
      if (settled) return;
      settled = true;
      cleanup();
      resolve(null);
    };
    const handler = (ev) => {
      const msg = ev.data || {};
      if (msg.reqId !== reqId) return;
      if (msg.type === 'batchProgress') {
        if (onProgress) onProgress(msg.done, msg.total, msg.localBest);
        return;
      }
      if (settled) return;
      settled = true;
      cleanup();
      if (msg.type === 'error') {
        reject(new Error(msg.message || 'Worker error'));
      } else {
        resolve(msg);
      }
    };
    const errHandler = (err) => {
      if (settled) return;
      settled = true;
      cleanup();
      reject(err instanceof Error ? err : new Error(err?.message || 'Worker runtime error'));
    };
    activePendingCancel.push(onCancel);
    worker.addEventListener('message', handler);
    worker.addEventListener('error', errHandler);
    if (transfer && transfer.length > 0) {
      worker.postMessage({ ...payload, reqId }, transfer);
    } else {
      worker.postMessage({ ...payload, reqId });
    }
  });
}

/**
 * Multi-Core Web Worker + Rust WASM SIMD128 Parallel Solver with Throttled Progress Reporting (>= 150ms)
 * Falls back transparently to pure JS if WASM or Web Workers are unavailable.
 */
export async function solveOptimizedParallel(officialGameData, myGameData, rule, calConfig, onProgress = null) {
  const tStart = nowMs();

  // Fallback for Node.js or environments without Web Workers
  if (typeof Worker === 'undefined') {
    const engine = new OptimizedGodInference(officialGameData, myGameData, rule, calConfig);
    return engine.solve();
  }

  cancelActiveSolve();
  const runToken = activeRunToken;
  const isCancelled = () => runToken !== activeRunToken;

  const plainOfficial = toPlainOfficial(officialGameData);
  const plainMy = toPlainMyData(myGameData);
  const plainRule = toPlainRule(rule);
  const plainCfg = toPlainConfig(calConfig || {});
  const anyCoupled = plainCfg.enableFullAuras || plainCfg.enableEquip || plainCfg.enableDiskAmber || plainCfg.enableCondiment;
  const workerCount = anyCoupled ? getWorkerCount(calConfig) : 1;

  // Throttled progress emitter (min 150ms between non-forced updates -> near-zero UI overhead)
  let lastEmitMs = 0;
  let globalBestScore = 0;
  let activeBackend = 'WASM·SIMD';
  const emitProgress = (percent, stage, detail, force = false) => {
    if (!onProgress || isCancelled()) return;
    const now = nowMs();
    if (!force && now - lastEmitMs < 150) return;
    lastEmitMs = now;
    onProgress({
      percent: Math.max(0, Math.min(100, Math.round(percent))),
      stage,
      detail,
      bestScore: globalBestScore,
      workers: workerCount,
      backend: activeBackend,
      elapsedMs: Math.round(now - tStart),
    });
  };

  const workers = [];
  try {
    emitProgress(2, '初始化 Rust WASM 多核引擎', `加载 SIMD128 内核并启动 ${workerCount} 核 Worker...`, true);
    const wasmBytes = await loadWasmBytes();
    if (isCancelled()) return null;

    for (let i = 0; i < workerCount; i++) {
      workers.push(new Worker(new URL('./optWorker.js', import.meta.url), { type: 'module' }));
    }
    activeWorkers = workers;

    // 1. Parallel Worker Initialization + WebGPU Hardware Capability Probe
    const searchTierPreview = resolveSearchTier(plainCfg.searchDepth);
    const gpuProbePromise = (searchTierPreview === 2 && plainCfg.enableFullAuras)
      ? probeWebGPU().catch(() => ({ supported: false, reason: 'probe exception' }))
      : Promise.resolve({ supported: false, reason: 'not needed for tier' });

    const [initResults, gpuCtx] = await Promise.all([
      Promise.all(
        workers.map(w => callWorker(w, {
          type: 'init',
          officialData: plainOfficial,
          myData: plainMy,
          rule: plainRule,
          calConfig: plainCfg,
          wasmBytes,
        }))
      ),
      gpuProbePromise,
    ]);
    if (isCancelled()) return null;
    if (!initResults[0] || !initResults[0].ok) return null;

    const usingWasm = initResults.every(r => r && r.backend === 'WASM·SIMD');
    const underScreenedSet = new Set((initResults[0] && initResults[0].underScreenedChefs) || []);
    const hasUnderScreenedChef = (team) =>
      underScreenedSet.has(team[0]) || underScreenedSet.has(team[1]) || underScreenedSet.has(team[2]);
    let usedWebGPU = false;
    const gpuTag = (gpuCtx && gpuCtx.supported && gpuCtx.adapterLabel && gpuCtx.adapterLabel !== 'WebGPU')
      ? `WASM·SIMD + WebGPU(${gpuCtx.adapterLabel})`
      : 'WASM·SIMD + WebGPU';
    activeBackend = usingWasm
      ? ((gpuCtx && gpuCtx.supported && searchTierPreview === 2 && plainCfg.enableFullAuras) ? gpuTag : 'WASM·SIMD')
      : 'JS';
    const searchTier = resolveSearchTier(plainCfg.searchDepth);
    const isMax = usingWasm && searchTier === 2;
    const isBalanced = usingWasm && searchTier === 1;
    const totalStages = isMax ? (plainCfg.enableFullAuras ? 6 : 5) : 4;

    // 2. Stage 0 + Stage 1 on Worker 0 (non-blocking UI!)
    emitProgress(4, `阶段 1/${totalStages} · 基础排布搜索`, `${activeBackend} 多目标 Beam + 280 划分 + LNS 求解...`, true);
    const st01 = await callWorker(workers[0], { type: 'stage01' });
    if (isCancelled()) return null;
    if (!st01 || !st01.ok) return null;

    const baseBest = st01.baseBest;
    if (baseBest.score > globalBestScore) globalBestScore = baseBest.score;

    if (!st01.anyCoupledSystem) {
      const elapsedMs = +(nowMs() - tStart).toFixed(1);
      const res = st01.basicResult;
      if (res && res.meta) {
        res.meta.elapsedMs = elapsedMs;
        res.meta.workersUsed = 1;
        res.meta.backend = activeBackend;
      }
      emitProgress(100, '计算完成', `${activeBackend} · 耗时 ${elapsedMs}ms`, true);
      return res ? [res] : null;
    }

    // Helper: fan out a list of tasks across all workers with throttled progress aggregation
    const runParallelEval = async (tasks, fastMode, pctStart, pctEnd, stageLabel, ultraMode = false) => {
      if (!tasks || tasks.length === 0) return [];
      const total = tasks.length;
      const donePerWorker = new Int32Array(workerCount);

      if (fastMode) {
        // Static balanced round-robin sharding for fast screening
        const buckets = Array.from({ length: workerCount }, () => []);
        for (let i = 0; i < total; i++) buckets[i % workerCount].push(tasks[i]);

        const chunkPromises = buckets.map((chunk, wi) => {
          if (chunk.length === 0) return Promise.resolve([]);
          return callWorker(workers[wi], { type: 'evalBatch', tasks: chunk, fastMode: true }, (done, _tot, localBest) => {
            donePerWorker[wi] = done;
            if (localBest > globalBestScore) globalBestScore = localBest;
            let doneSum = 0;
            for (let k = 0; k < workerCount; k++) doneSum += donePerWorker[k];
            const pct = pctStart + (pctEnd - pctStart) * (doneSum / total);
            emitProgress(pct, stageLabel, `${workerCount} 核 ${activeBackend} 并行初筛 ${doneSum}/${total} 组阵容`);
          }).then(msg => msg.results || []);
        });
        const parts = await Promise.all(chunkPromises);
        const merged = [];
        for (const p of parts) for (const r of p) merged.push(r);
        for (const r of merged) if (r.grandTotal > globalBestScore) globalBestScore = r.grandTotal;
        return merged;
      } else {
        // Dynamic 1-task-at-a-time work-stealing queue for deep / ultra polish (balances uneven team runtimes!)
        let nextIdx = 0;
        let finished = 0;
        const merged = [];
        const runner = async (wi) => {
          while (!isCancelled()) {
            const idx = nextIdx++;
            if (idx >= total) break;
            const msg = await callWorker(workers[wi], { type: 'evalBatch', tasks: [tasks[idx]], fastMode: false, ultraMode });
            if (isCancelled()) break;
            const resArr = msg.results || [];
            for (const r of resArr) {
              merged.push(r);
              if (r.grandTotal > globalBestScore) globalBestScore = r.grandTotal;
            }
            finished++;
            const pct = pctStart + (pctEnd - pctStart) * (finished / total);
            emitProgress(
              pct,
              stageLabel,
              ultraMode
                ? `${workerCount} 核 ${activeBackend} 终极冲榜精算（厨具原型+调料集群+ILS+精确280/2-opt）${finished}/${total} 组`
                : `${workerCount} 核 ${activeBackend} 深度精修（含双起点 2-opt）${finished}/${total} 组`,
              finished === total,
            );
          }
        };
        await Promise.all(workers.map((_, wi) => runner(wi)));
        return merged;
      }
    };

    // Lazy-loaded static GPU lookup tables (mats + recipe table + price ambers) for Stage 4/6 WebGPU Batch Engines
    let gpuStaticTables = null;
    const ensureGpuStaticTables = async () => {
      if (gpuStaticTables) return gpuStaticTables;
      if (!usingWasm || !gpuCtx || !gpuCtx.supported || gpuCtx.isLost()) return null;
      const msg = await callWorker(workers[0], { type: 'exportGpuStaticTables' });
      if (!msg || !msg.buffer) return null;
      const u32 = new Uint32Array(msg.buffer);
      const rCnt = u32[0];
      const nPriceAmbers = u32[1];
      const matsI32 = new Int32Array(48);
      for (let m = 0; m < 48; m++) matsI32[m] = u32[2 + m] | 0;
      const recOff = 50;
      const recTblU32 = u32.slice(recOff, recOff + rCnt * 16);
      const paOff = recOff + rCnt * 16;
      const priceAmbersU32 = u32.slice(paOff, paOff + nPriceAmbers * 16);
      gpuStaticTables = { rCnt, nPriceAmbers, matsI32, recTblU32, priceAmbersU32 };
      return gpuStaticTables;
    };

    // Stage 4/5 WebGPU Batch 462-Equip & Disk Screener + 11-Core CPU f64 Exact Polish!
    const runDeepWithWebGPU = async (tasks, pctStart, pctEnd, stageLabel) => {
      if (!tasks || tasks.length === 0) return [];
      const tbl = (isMax && plainCfg.enableEquip && tasks.length >= 16) ? await ensureGpuStaticTables() : null;
      if (!tbl || isCancelled()) {
        return runParallelEval(tasks, false, pctStart, pctEnd, stageLabel, false);
      }
      try {
        const total = tasks.length;
        const p1Mid = pctStart + (pctEnd - pctStart) * 0.68;
        const p2Mid = pctStart + (pctEnd - pctStart) * 0.74;

        // Wave 1: 11-core parallel Phase 1 + parallel GPU equip-item packing
        let nextIdx = 0;
        let finished = 0;
        const phase1Out = new Array(total);
        const runner1 = async (wi) => {
          while (!isCancelled()) {
            const idx = nextIdx++;
            if (idx >= total) break;
            const msg = await callWorker(workers[wi], {
              type: 'evalDeepPhase1',
              task: tasks[idx],
              exportGpuEquip: true,
            });
            if (isCancelled()) break;
            phase1Out[idx] = msg;
            if (msg && msg.res) {
              if (msg.res.head && msg.res.head.grandTotal > globalBestScore) globalBestScore = msg.res.head.grandTotal;
              if (msg.res.upg && msg.res.upg.grandTotal > globalBestScore) globalBestScore = msg.res.upg.grandTotal;
            }
            finished++;
            const pct = pctStart + (p1Mid - pctStart) * (finished / total);
            emitProgress(pct, stageLabel, `${workerCount} 核 ${activeBackend} 深度精修 Phase-1 ${finished}/${total} 组`);
          }
        };
        await Promise.all(workers.map((_, wi) => runner1(wi)));
        if (isCancelled()) return [];

        // Check if WASM fallback occurred
        const entries = []; // each entry corresponds to one (head or upg) buf
        let totalItems = 0;
        let totalCondTriples = 0;
        const parsedPerTask = new Array(total);

        const parseEquipBuf = (buf) => {
          if (!buf) return null;
          const u32 = new Uint32Array(buf);
          const nItems = u32[0];
          const nCt = u32[1];
          const fkLen = [u32[2], u32[3], u32[4]];
          let off = 5;
          const evals = u32.subarray(off, off + nItems * 20); off += nItems * 20;
          const meta = u32.subarray(off, off + nItems * 2); off += nItems * 2;
          const condU32 = u32.subarray(off, off + nCt * 3); off += nCt * 3;
          const fk = [[], [], []];
          for (let k = 0; k < 3; k++) {
            for (let j = 0; j < fkLen[k]; j++) fk[k].push(u32[off++] | 0);
          }
          return { nItems, nCt, evals, meta, condU32, fk };
        };

        for (let i = 0; i < total; i++) {
          const m = phase1Out[i];
          if (!m || !m.res) continue;
          if (m.res.fallback) {
            parsedPerTask[i] = { fallbackEv: m.res.head };
            continue;
          }
          const rec = { head: m.res.head, upg: m.res.upg, headEntryIdx: -1, upgEntryIdx: -1 };
          if (m.res.head && m.headBuf) {
            const p = parseEquipBuf(m.headBuf);
            if (p) {
              rec.headEntryIdx = entries.length;
              entries.push({ ...p, itemOffset: totalItems, condOffset: totalCondTriples });
              totalItems += p.nItems;
              totalCondTriples += p.nCt;
            }
          }
          if (m.res.upg && m.upgBuf) {
            const p = parseEquipBuf(m.upgBuf);
            if (p) {
              rec.upgEntryIdx = entries.length;
              entries.push({ ...p, itemOffset: totalItems, condOffset: totalCondTriples });
              totalItems += p.nItems;
              totalCondTriples += p.nCt;
            }
          }
          parsedPerTask[i] = rec;
        }

        // Wave 2: Single WebGPU Batch scoring of all ~300k-500k (team, chef, equip) disk+condiment items!
        const entryWhitelists = entries.map(e => [e.fk[0].slice(), e.fk[1].slice(), e.fk[2].slice()]);
        if (totalItems > 0) {
          emitProgress(p1Mid, stageLabel, `WebGPU 批量精确评分 ${totalItems.toLocaleString()} 项 462-厨具×玉盘×调料组合...`, true);
          const allEvals = new Uint32Array(totalItems * 20);
          const allCondU32 = new Uint32Array(Math.max(4, totalCondTriples * 3));
          for (let ei = 0; ei < entries.length; ei++) {
            const e = entries[ei];
            if (e.nCt > 0) {
              allCondU32.set(e.condU32, e.condOffset * 3);
            }
            if (e.nItems > 0) {
              const dstBase = e.itemOffset * 20;
              allEvals.set(e.evals, dstBase);
              if (e.condOffset > 0) {
                for (let j = 0; j < e.nItems; j++) {
                  allEvals[dstBase + j * 20 + 17] += e.condOffset;
                }
              }
            }
          }
          const allCondF32 = new Float32Array(allCondU32.buffer, allCondU32.byteOffset, allCondU32.length);
          const gpuScores = await runEquipDiskBatchWebGPU(
            gpuCtx, tbl.priceAmbersU32, tbl.nPriceAmbers, allCondF32, allEvals, totalItems,
          );
          if (!gpuScores || isCancelled()) {
            return runParallelEval(tasks, false, pctStart, pctEnd, stageLabel, false);
          }

          // Select Top-12 GPU-scored equips per chef + merge with force-keep list (zero-loss guarantee!)
          const TOP_K_EQ = 12;
          for (let ei = 0; ei < entries.length; ei++) {
            const e = entries[ei];
            const wl = entryWhitelists[ei];
            if (e.nItems === 0) continue;
            const byChef = [[], [], []];
            for (let j = 0; j < e.nItems; j++) {
              const k = e.meta[j * 2];
              const eid = e.meta[j * 2 + 1] | 0;
              const sc = gpuScores[e.itemOffset + j];
              byChef[k].push([sc, eid]);
            }
            for (let k = 0; k < 3; k++) {
              if (wl[k].includes(-999)) continue;
              const arr = byChef[k];
              if (arr.length === 0) continue;
              arr.sort((a, b) => b[0] - a[0]);
              const lim = Math.min(TOP_K_EQ, arr.length);
              for (let j = 0; j < lim; j++) {
                const eid = arr[j][1];
                if (!wl[k].includes(eid)) wl[k].push(eid);
              }
            }
          }
        }
        if (isCancelled()) return [];

        // Wave 3: 11-core CPU exact f64 Step 7 Polish using GPU whitelists!
        const polishItems = [];
        const merged = [];
        for (let i = 0; i < total; i++) {
          const rec = parsedPerTask[i];
          if (!rec) continue;
          if (rec.fallbackEv) {
            merged.push(rec.fallbackEv);
            continue;
          }
          if (!rec.head && !rec.upg) continue;
          polishItems.push({
            head: rec.head,
            headWl: rec.headEntryIdx >= 0 ? entryWhitelists[rec.headEntryIdx] : null,
            upg: rec.upg,
            upgWl: rec.upgEntryIdx >= 0 ? entryWhitelists[rec.upgEntryIdx] : null,
          });
        }
        let nextP = 0;
        let doneP = 0;
        const pTot = polishItems.length;
        const runner3 = async (wi) => {
          while (!isCancelled()) {
            const idx = nextP++;
            if (idx >= pTot) break;
            const msg = await callWorker(workers[wi], {
              type: 'evalDeepPolishWl',
              items: [polishItems[idx]],
            });
            if (isCancelled()) break;
            const resArr = (msg && msg.results) || [];
            for (const r of resArr) {
              merged.push(r);
              if (r.grandTotal > globalBestScore) globalBestScore = r.grandTotal;
            }
            doneP++;
            const pct = p2Mid + (pctEnd - p2Mid) * (doneP / pTot);
            emitProgress(pct, stageLabel, `${workerCount} 核 ${activeBackend} 精确终审（GPU Top-12厨具白名单）${doneP}/${pTot} 组`, doneP === pTot);
          }
        };
        await Promise.all(workers.map((_, wi) => runner3(wi)));
        usedWebGPU = true;
        return merged;
      } catch (_gpuDeepErr) {
        return runParallelEval(tasks, false, pctStart, pctEnd, stageLabel, false);
      }
    };

    // Stage 6 WebGPU Batch Exact 2-Opt Lagrangian Dual Upper-Bound Pruner + 11-Core CPU Exact Verifier!
    const runUltraWithWebGPU = async (tasks, pctStart, pctEnd, stageLabel) => {
      if (!tasks || tasks.length === 0) return [];
      const tbl = (isMax && tasks.length >= 4) ? await ensureGpuStaticTables() : null;
      if (!tbl || isCancelled()) {
        return runParallelEval(tasks, false, pctStart, pctEnd, stageLabel, true);
      }
      try {
        const total = tasks.length;
        const w1End = pctStart + (pctEnd - pctStart) * 0.72;

        // Wave 1: 11-core Ultra Prep (all operators EXCEPT CPU serial ue_2opt) + parallel GPU 2-opt cand export
        let nextIdx = 0;
        let finished = 0;
        const curEvs = new Array(total).fill(null);
        const curCandBufs = new Array(total).fill(null);

        const runner1 = async (wi) => {
          while (!isCancelled()) {
            const idx = nextIdx++;
            if (idx >= total) break;
            const msg = await callWorker(workers[wi], {
              type: 'evalUltraPrep',
              task: tasks[idx],
              exportGpu2Opt: true,
              teamSlotIdx: idx,
            });
            if (isCancelled()) break;
            if (msg && msg.ev) {
              curEvs[idx] = msg.ev;
              curCandBufs[idx] = msg.candBuf || null;
              if (msg.ev.grandTotal > globalBestScore) globalBestScore = msg.ev.grandTotal;
            }
            finished++;
            const pct = pctStart + (w1End - pctStart) * (finished / total);
            emitProgress(pct, stageLabel, `${workerCount} 核 ${activeBackend} 终极主搜索 ${finished}/${total} 组`);
          }
        };
        await Promise.all(workers.map((_, wi) => runner1(wi)));
        if (isCancelled()) return [];

        // Wave 2 -> Wave 3: Up to 2 global rounds of WebGPU Batch Exact 2-Opt Lag-UB + 11-core CPU Exact Verify!
        let activeIndices = [];
        for (let i = 0; i < total; i++) {
          if (curEvs[i] && curCandBufs[i]) activeIndices.push(i);
        }

        for (let round = 0; round < 2 && activeIndices.length > 0 && !isCancelled(); round++) {
          let totalCands = 0;
          let anyMatRed = false;
          const parsed = [];
          for (let ai = 0; ai < activeIndices.length; ai++) {
            const ti = activeIndices[ai];
            const buf = curCandBufs[ti];
            if (!buf) continue;
            const u32 = new Uint32Array(buf);
            const nCands = u32[0];
            const hasRed = u32[1] !== 0;
            if (hasRed) anyMatRed = true;
            const matRed = u32.subarray(2, 38);
            const cands = u32.subarray(38, 38 + nCands * 32);
            const moves = u32.subarray(38 + nCands * 32, 38 + nCands * 36);
            parsed.push({ ti, ai, nCands, matRed, cands, moves, offset: totalCands });
            totalCands += nCands;
          }
          if (totalCands === 0) break;

          const allMatRed = new Uint32Array(parsed.length * 36);
          const allCands = new Uint32Array(totalCands * 32);
          for (let pi = 0; pi < parsed.length; pi++) {
            const p = parsed[pi];
            allMatRed.set(p.matRed, pi * 36);
            if (p.nCands > 0) {
              const dst = p.offset * 32;
              allCands.set(p.cands, dst);
              // Remap team_idx in [28] to compact local index `pi`
              for (let j = 0; j < p.nCands; j++) {
                allCands[dst + j * 32 + 28] = pi;
              }
            }
          }

          const rPct0 = round === 0 ? w1End : (w1End + (pctEnd - w1End) * 0.7);
          const rPct1 = round === 0 ? (w1End + (pctEnd - w1End) * 0.7) : pctEnd;
          emitProgress(
            rPct0,
            stageLabel,
            `WebGPU 第 ${round + 1} 轮批量 2-Opt 拉格朗日对偶上界剪枝（${totalCands.toLocaleString()} 候选）...`,
            true,
          );

          const ubs = await runLag2OptBatchWebGPU(
            gpuCtx, tbl.matsI32, tbl.recTblU32, allMatRed, allCands, totalCands, anyMatRed, 24,
          );
          if (!ubs || isCancelled()) {
            return runParallelEval(tasks, false, pctStart, pctEnd, stageLabel, true);
          }

          // Collect all mathematically surviving candidates (ub > curGt) per team (0 false pruning!)
          const verifyJobs = [];
          for (let pi = 0; pi < parsed.length; pi++) {
            const p = parsed[pi];
            const ev = curEvs[p.ti];
            const curGt = ev.grandTotal;
            const surv = [];
            for (let j = 0; j < p.nCands; j++) {
              const ub = ubs[p.offset + j];
              if (ub > curGt) {
                surv.push([ub, j]);
              }
            }
            if (surv.length === 0) continue;
            surv.sort((a, b) => b[0] - a[0]);
            const survU32 = new Uint32Array(surv.length * 4);
            for (let s = 0; s < surv.length; s++) {
              const j = surv[s][1];
              survU32[s * 4] = p.moves[j * 4];
              survU32[s * 4 + 1] = p.moves[j * 4 + 1];
              survU32[s * 4 + 2] = p.moves[j * 4 + 2];
              survU32[s * 4 + 3] = p.moves[j * 4 + 3];
            }
            verifyJobs.push({ ti: p.ti, ev, survBuf: survU32.buffer });
          }

          if (verifyJobs.length === 0) break;

          // Wave 3: 11-core CPU exact verification of survivors
          let nextV = 0;
          let doneV = 0;
          const improvedIndices = [];
          const runner3 = async (wi) => {
            while (!isCancelled()) {
              const idx = nextV++;
              if (idx >= verifyJobs.length) break;
              const job = verifyJobs[idx];
              const prevGt = job.ev.grandTotal;
              const msg = await callWorker(
                workers[wi],
                { type: 'applyUltra2OptSurvivors', ev: job.ev, survBuf: job.survBuf },
                null,
                [job.survBuf],
              );
              if (isCancelled()) break;
              if (msg && msg.ev && msg.ev.grandTotal > prevGt) {
                curEvs[job.ti] = msg.ev;
                improvedIndices.push(job.ti);
                if (msg.ev.grandTotal > globalBestScore) globalBestScore = msg.ev.grandTotal;
              }
              doneV++;
              const pct = rPct0 + (rPct1 - rPct0) * (doneV / verifyJobs.length);
              emitProgress(pct, stageLabel, `${workerCount} 核 ${activeBackend} 精确终审 GPU 存活 2-Opt（${doneV}/${verifyJobs.length} 组）`, doneV === verifyJobs.length);
            }
          };
          await Promise.all(workers.map((_, wi) => runner3(wi)));
          if (isCancelled()) return [];

          // If any team improved in round 0, export fresh 2-opt candidates for ONLY those improved teams!
          activeIndices = improvedIndices;
          if (round === 0 && activeIndices.length > 0) {
            let nextE = 0;
            const runnerE = async (wi) => {
              while (!isCancelled()) {
                const idx = nextE++;
                if (idx >= activeIndices.length) break;
                const ti = activeIndices[idx];
                const msg = await callWorker(workers[wi], {
                  type: 'exportUltra2OptCands',
                  ev: curEvs[ti],
                  teamSlotIdx: ti,
                });
                if (!isCancelled()) curCandBufs[ti] = (msg && msg.candBuf) || null;
              }
            };
            await Promise.all(workers.map((_, wi) => runnerE(wi)));
          }
        }

        usedWebGPU = true;
        return curEvs.filter(Boolean);
      } catch (_gpuUltraErr) {
        return runParallelEval(tasks, false, pctStart, pctEnd, stageLabel, true);
      }
    };

    // 3. Exhaustive C(N,3) Dual-Channel Full Chef-Space Scan (max tier!) + Archetype Synergy Seeding (Stage 2)
    let scanResults = [];
    let wideScanResults = [];
    if (isMax && plainCfg.enableFullAuras) {
      const chefPlan = await callWorker(workers[0], { type: 'getScanChefs', maxChefs: 0 });
      if (isCancelled()) return null;
      const chefList = (chefPlan && chefPlan.chefList) || [];
      const nScan = chefList.length;
      if (nScan >= 3) {
        const totalCombos = Math.floor((nScan * (nScan - 1) * (nScan - 2)) / 6);
        const step = 4;
        let gpuStage2Ok = false;

        if (gpuCtx && gpuCtx.supported && !gpuCtx.isLost()) {
          try {
            emitProgress(
              6,
              `阶段 2/${totalStages} · WebGPU 双通道全量 C(${nScan},3) 穷举`,
              `WebGPU[${gpuCtx.adapterLabel}]（绑定上限 ${gpuCtx.maxStorageMB}MB / 缓冲上限 ${gpuCtx.maxBufferMB}MB）构建零损双精度扫描载荷...`,
              true,
            );
            const payloadMsg = await callWorker(workers[0], {
              type: 'buildScanGpuPayloads',
              chefList,
              dualChannel: true,
            });
            if (isCancelled()) return null;
            if (payloadMsg && payloadMsg.payloadCh1 && payloadMsg.payloadCh2) {
              const runCpuOverflow = async (overflowShards, isWide) => {
                const extra = [];
                for (const sh of overflowShards) {
                  const s0 = sh * step;
                  const e0 = Math.min(nScan - 2, s0 + step);
                  const msg = await callWorker(workers[0], {
                    type: 'scanTriples',
                    chefList,
                    startI0: s0,
                    endI0: e0,
                    maxOut: 260,
                    dualChannel: isWide,
                    wideMaxOut: 260,
                  });
                  if (isCancelled()) return null;
                  const arr = isWide ? ((msg && msg.wideResults) || []) : ((msg && msg.results) || []);
                  for (let j = 0; j < arr.length; j++) extra.push(arr[j]);
                }
                return extra;
              };

              const ch1Out = await runChannelScanWebGPU(
                gpuCtx,
                payloadMsg.payloadCh1,
                260,
                step,
                (done, tot) => {
                  const pct = 6 + 4.5 * (done / tot);
                  emitProgress(
                    pct,
                    `阶段 2/${totalStages} · WebGPU 原通道 C(${nScan},3) 穷举`,
                    `WebGPU 64菜原通道（48位双浮点零损）：${done.toLocaleString()}/${tot.toLocaleString()} 组`,
                  );
                },
                isCancelled,
              );
              if (isCancelled()) return null;

              const ch2Out = await runChannelScanWebGPU(
                gpuCtx,
                payloadMsg.payloadCh2,
                260,
                step,
                (done, tot) => {
                  const pct = 10.5 + 4.5 * (done / tot);
                  emitProgress(
                    pct,
                    `阶段 2/${totalStages} · WebGPU 宽池通道 C(${nScan},3) 穷举`,
                    `WebGPU 128菜宽池通道（48位双浮点零损）：${done.toLocaleString()}/${tot.toLocaleString()} 组`,
                    done === tot,
                  );
                },
                isCancelled,
              );
              if (isCancelled()) return null;

              if (ch1Out && ch2Out) {
                scanResults = ch1Out.results;
                wideScanResults = ch2Out.results;
                if (ch1Out.overflowShards.length > 0) {
                  const ov1 = await runCpuOverflow(ch1Out.overflowShards, false);
                  if (isCancelled()) return null;
                  for (let j = 0; j < ov1.length; j++) scanResults.push(ov1[j]);
                }
                if (ch2Out.overflowShards.length > 0) {
                  const ov2 = await runCpuOverflow(ch2Out.overflowShards, true);
                  if (isCancelled()) return null;
                  for (let j = 0; j < ov2.length; j++) wideScanResults.push(ov2[j]);
                }
                gpuStage2Ok = true;
                usedWebGPU = true;
              }
            }
          } catch (_gpuErr) {
            // Transparent automatic fallback to N-core WASM·SIMD if WebGPU fails or loses device!
            gpuStage2Ok = false;
            usedWebGPU = false;
            activeBackend = 'WASM·SIMD';
            scanResults = [];
            wideScanResults = [];
          }
        }

        if (!gpuStage2Ok) {
          activeBackend = usingWasm ? 'WASM·SIMD' : 'JS';
          emitProgress(
            6,
            `阶段 2/${totalStages} · 双通道全量 C(${nScan},3) 厨师空间穷举`,
            `${workerCount} 核 ${activeBackend} 双通道穷举扫描全量 ${totalCombos.toLocaleString()} 组三厨组合（64菜原通道 ∪ 128菜宽池补录）...`,
            true,
          );
          // Dynamic work-stealing over small i0 ranges (balances triangular loop sizes across all cores!)
          const chunks = [];
          for (let s = 0; s < nScan - 2; s += step) {
            chunks.push([s, Math.min(nScan - 2, s + step)]);
          }
          let nextC = 0;
          let doneC = 0;
          const mergedScan = [];
          const mergedWideScan = [];
          const scanRunner = async (wi) => {
            while (!isCancelled()) {
              const ci = nextC++;
              if (ci >= chunks.length) break;
              const [s0, e0] = chunks[ci];
              const msg = await callWorker(workers[wi], {
                type: 'scanTriples',
                chefList,
                startI0: s0,
                endI0: e0,
                maxOut: 260,
                dualChannel: true,
                wideMaxOut: 260,
              });
              if (isCancelled()) break;
              const arr = (msg && msg.results) || [];
              for (let j = 0; j < arr.length; j++) mergedScan.push(arr[j]);
              const wArr = (msg && msg.wideResults) || [];
              for (let j = 0; j < wArr.length; j++) mergedWideScan.push(wArr[j]);
              doneC++;
              const pct = 6 + 9 * (doneC / chunks.length);
              emitProgress(
                pct,
                `阶段 2/${totalStages} · 双通道全量 C(${nScan},3) 厨师空间穷举`,
                `${workerCount} 核 ${activeBackend} 已扫描 ${doneC}/${chunks.length} 片（总计 ${totalCombos.toLocaleString()} 组）`,
                doneC === chunks.length,
              );
            }
          };
          await Promise.all(workers.map((_, wi) => scanRunner(wi)));
          if (isCancelled()) return null;
          scanResults = mergedScan;
          wideScanResults = mergedWideScan;
        }
      }
    }

    emitProgress(isMax ? 15 : 16, `阶段 2/${totalStages} · 流派协同初筛`, isMax ? '合并双通道 C(N,3) 顶级候选（1800原通道 ∪ 2000宽池补录）与流派种子...' : '生成 6 大技法与口味光环协同种子...', true);
    const seedPlan = await callWorker(workers[0], {
      type: 'planSeeds',
      baseBest,
      scanResults,
      wideScanResults,
      maxScanKeep: 1800,
      maxWideKeep: 2000,
    });
    if (isCancelled()) return null;

    const screenPool = [];
    let teamsScreened = 0;
    const initTasks = seedPlan.tasks || [];
    teamsScreened += initTasks.length;
    const initRes = await runParallelEval(initTasks, true, isMax ? 16 : 18, isMax ? 24 : 25, `阶段 2/${totalStages} · 流派协同初筛`);
    if (isCancelled()) return null;
    for (const r of initRes) screenPool.push(r);

    const stage0Seed = screenPool[0] || { grandTotal: baseBest.score, team: baseBest.chefs, rec9: baseBest.recipes };

    // 4. Parallel Beam Expansion (Stage 2B: 3 rounds for 极速/均衡, 4 diversity-aware rounds for max!)
    if (plainCfg.enableFullAuras && screenPool.length > 0) {
      const expandedKeys = new Set();
      const pickTopUnexpanded = (limit, forceIncludeFirst = null, diverse = false) => {
        screenPool.sort((a, b) => b.grandTotal - a.grandTotal);
        const picked = [];
        const pairCounts = new Map();
        const recordPairs = (team) => {
          const s = team.slice().sort((a, b) => a - b);
          for (const pk of [`${s[0]},${s[1]}`, `${s[0]},${s[2]}`, `${s[1]},${s[2]}`]) {
            pairCounts.set(pk, (pairCounts.get(pk) || 0) + 1);
          }
        };
        const sharesSaturatedPair = (team) => {
          const s = team.slice().sort((a, b) => a - b);
          for (const pk of [`${s[0]},${s[1]}`, `${s[0]},${s[2]}`, `${s[1]},${s[2]}`]) {
            if ((pairCounts.get(pk) || 0) >= 2) return true;
          }
          return false;
        };

        if (forceIncludeFirst) {
          const fk = forceIncludeFirst.team.slice().sort((a, b) => a - b).join(',');
          if (!expandedKeys.has(fk)) {
            expandedKeys.add(fk);
            picked.push(forceIncludeFirst);
            recordPairs(forceIncludeFirst.team);
          }
        }
        const pureQuota = diverse ? Math.ceil(limit * 0.5) : limit;
        for (const s of screenPool) {
          if (picked.length >= pureQuota) break;
          const k = s.team.slice().sort((a, b) => a - b).join(',');
          if (!expandedKeys.has(k)) {
            expandedKeys.add(k);
            picked.push(s);
            recordPairs(s.team);
          }
        }
        if (diverse && picked.length < limit) {
          for (const s of screenPool) {
            if (picked.length >= limit) break;
            const k = s.team.slice().sort((a, b) => a - b).join(',');
            if (expandedKeys.has(k) || sharesSaturatedPair(s.team)) continue;
            expandedKeys.add(k);
            picked.push(s);
            recordPairs(s.team);
          }
          for (const s of screenPool) {
            if (picked.length >= limit) break;
            const k = s.team.slice().sort((a, b) => a - b).join(',');
            if (!expandedKeys.has(k)) {
              expandedKeys.add(k);
              picked.push(s);
            }
          }
        }
        return picked;
      };

      const roundSpecs = isMax
        ? [
            { label: `阶段 3/${totalStages} · 第 1 轮极限广域扩展`, seeds: () => pickTopUnexpanded(14, stage0Seed, true), p0: 24, p1: 31 },
            { label: `阶段 3/${totalStages} · 第 2 轮极限广域扩展`, seeds: () => pickTopUnexpanded(12, null, true), p0: 31, p1: 37 },
            { label: `阶段 3/${totalStages} · 第 3 轮极限广域扩展`, seeds: () => pickTopUnexpanded(10, null, true), p0: 37, p1: 42 },
            { label: `阶段 3/${totalStages} · 第 4 轮极限广域扩展`, seeds: () => pickTopUnexpanded(8, null, true), p0: 42, p1: 46 },
            { label: `阶段 3/${totalStages} · 第 5 轮极限广域扩展`, seeds: () => pickTopUnexpanded(6, null, true), p0: 46, p1: 49 },
          ]
        : isBalanced
          ? [
              { label: `阶段 3/${totalStages} · 第 1 轮广域扩展`, seeds: () => pickTopUnexpanded(6, stage0Seed), p0: 25, p1: 40 },
              { label: `阶段 3/${totalStages} · 第 2 轮广域扩展`, seeds: () => pickTopUnexpanded(4), p0: 40, p1: 52 },
              { label: `阶段 3/${totalStages} · 第 3 轮广域扩展`, seeds: () => pickTopUnexpanded(3), p0: 52, p1: 62 },
            ]
          : [
              { label: `阶段 3/${totalStages} · 第 1 轮跨厨师扩展`, seeds: () => pickTopUnexpanded(4, stage0Seed), p0: 25, p1: 40 },
              { label: `阶段 3/${totalStages} · 第 2 轮跨厨师扩展`, seeds: () => pickTopUnexpanded(3), p0: 40, p1: 52 },
              { label: `阶段 3/${totalStages} · 第 3 轮跨厨师扩展`, seeds: () => pickTopUnexpanded(2), p0: 52, p1: 62 },
            ];

      for (const rs of roundSpecs) {
        const chosen = rs.seeds();
        if (chosen.length === 0) continue;
        const plan = await callWorker(workers[0], { type: 'planExpand', seeds: chosen });
        if (isCancelled()) return null;
        const tasks = plan.tasks || [];
        teamsScreened += tasks.length;
        const roundRes = await runParallelEval(tasks, true, rs.p0, rs.p1, rs.label);
        if (isCancelled()) return null;
        for (const r of roundRes) screenPool.push(r);
      }
    }

    // 5. Dynamic Work-Stealing Deep Full Polish (Top-300 in max, Top-48 in balanced, Top-20 in fast!)
    screenPool.sort((a, b) => b.grandTotal - a.grandTotal);
    const deepTasks = [];
    const deepDone = new Set();
    const deepLimit = plainCfg.enableFullAuras
      ? (isMax ? 300 : isBalanced ? 48 : 20)
      : (isMax ? 24 : isBalanced ? 8 : 6);

    if (isMax && plainCfg.enableFullAuras) {
      // Reserve Top-180 purely by score + up to 120 diverse 2-chef-core teams from Top-1500
      const pureDeep = Math.min(180, deepLimit);
      const pairCounts = new Map();
      const recordPairs = (team) => {
        const s = team.slice().sort((a, b) => a - b);
        for (const pk of [`${s[0]},${s[1]}`, `${s[0]},${s[2]}`, `${s[1]},${s[2]}`]) {
          pairCounts.set(pk, (pairCounts.get(pk) || 0) + 1);
        }
      };
      const isDiverse = (team) => {
        const s = team.slice().sort((a, b) => a - b);
        for (const pk of [`${s[0]},${s[1]}`, `${s[0]},${s[2]}`, `${s[1]},${s[2]}`]) {
          if ((pairCounts.get(pk) || 0) >= 3) return false;
        }
        return true;
      };
      for (let i = 0; i < screenPool.length && deepTasks.length < pureDeep; i++) {
        const cand = screenPool[i];
        const key = cand.team.slice().sort((a, b) => a - b).join(',');
        if (deepDone.has(key)) continue;
        deepDone.add(key);
        recordPairs(cand.team);
        deepTasks.push({ team: cand.team, rec9: cand.rec9 });
      }
      for (let i = 0; i < Math.min(screenPool.length, 1500) && deepTasks.length < deepLimit; i++) {
        const cand = screenPool[i];
        const key = cand.team.slice().sort((a, b) => a - b).join(',');
        if (deepDone.has(key) || !isDiverse(cand.team)) continue;
        deepDone.add(key);
        recordPairs(cand.team);
        deepTasks.push({ team: cand.team, rec9: cand.rec9 });
      }
      for (let i = 0; i < screenPool.length && deepTasks.length < deepLimit; i++) {
        const cand = screenPool[i];
        const key = cand.team.slice().sort((a, b) => a - b).join(',');
        if (deepDone.has(key)) continue;
        deepDone.add(key);
        deepTasks.push({ team: cand.team, rec9: cand.rec9 });
      }
    } else {
      for (let i = 0; i < screenPool.length && deepTasks.length < deepLimit; i++) {
        const cand = screenPool[i];
        const key = usingWasm ? cand.team.slice().sort((a, b) => a - b).join(',') : cand.team.join(',');
        if (deepDone.has(key)) continue;
        deepDone.add(key);
        deepTasks.push({ team: cand.team, rec9: cand.rec9 });
      }
    }

    // Strict-Superset Reserve Slots (S_deep_new = S_deep_old ∪ S_reserve):
    // Appends extra deep-polish slots AFTER all original Top-K teams are secured,
    // rescuing under-screened PerSkill / SameSkill / PerRank / Multi-Green-席丰陨 teams without evicting any original team!
    if (plainCfg.enableFullAuras && underScreenedSet.size > 0) {
      const reserveQuota = isMax ? 40 : isBalanced ? 12 : 4;
      const pureResQuota = isMax ? 20 : reserveQuota;
      const scanCap = Math.min(screenPool.length, isMax ? 3000 : 500);
      let addedRes = 0;
      const resPair = new Map();
      const recRP = (t) => {
        const s = t.slice().sort((a, b) => a - b);
        for (const pk of [`${s[0]},${s[1]}`, `${s[0]},${s[2]}`, `${s[1]},${s[2]}`]) {
          resPair.set(pk, (resPair.get(pk) || 0) + 1);
        }
      };
      const isRDiv = (t) => {
        const s = t.slice().sort((a, b) => a - b);
        for (const pk of [`${s[0]},${s[1]}`, `${s[0]},${s[2]}`, `${s[1]},${s[2]}`]) {
          if ((resPair.get(pk) || 0) >= 2) return false;
        }
        return true;
      };
      for (let i = 0; i < scanCap && addedRes < pureResQuota; i++) {
        const cand = screenPool[i];
        if (!hasUnderScreenedChef(cand.team)) continue;
        const key = usingWasm ? cand.team.slice().sort((a, b) => a - b).join(',') : cand.team.join(',');
        if (deepDone.has(key)) continue;
        deepDone.add(key);
        recRP(cand.team);
        deepTasks.push({ team: cand.team, rec9: cand.rec9 });
        addedRes++;
      }
      if (addedRes < reserveQuota) {
        for (let i = 0; i < scanCap && addedRes < reserveQuota; i++) {
          const cand = screenPool[i];
          if (!hasUnderScreenedChef(cand.team) || !isRDiv(cand.team)) continue;
          const key = usingWasm ? cand.team.slice().sort((a, b) => a - b).join(',') : cand.team.join(',');
          if (deepDone.has(key)) continue;
          deepDone.add(key);
          recRP(cand.team);
          deepTasks.push({ team: cand.team, rec9: cand.rec9 });
          addedRes++;
        }
        for (let i = 0; i < scanCap && addedRes < reserveQuota; i++) {
          const cand = screenPool[i];
          if (!hasUnderScreenedChef(cand.team)) continue;
          const key = usingWasm ? cand.team.slice().sort((a, b) => a - b).join(',') : cand.team.join(',');
          if (deepDone.has(key)) continue;
          deepDone.add(key);
          deepTasks.push({ team: cand.team, rec9: cand.rec9 });
          addedRes++;
        }
      }
      if (isMax) {
        // Extra +20 diverse reserve slots in max tier from widened screenPool[0..3000]
        let addedDiv = 0;
        const exPair = new Map();
        for (let i = 0; i < scanCap && addedDiv < 20; i++) {
          const cand = screenPool[i];
          const key = cand.team.slice().sort((a, b) => a - b).join(',');
          if (deepDone.has(key)) continue;
          const s = cand.team.slice().sort((a, b) => a - b);
          const pks = [`${s[0]},${s[1]}`, `${s[0]},${s[2]}`, `${s[1]},${s[2]}`];
          if (pks.some(pk => (exPair.get(pk) || 0) >= 2)) continue;
          for (const pk of pks) exPair.set(pk, (exPair.get(pk) || 0) + 1);
          deepDone.add(key);
          deepTasks.push({ team: cand.team, rec9: cand.rec9 });
          addedDiv++;
        }
      }
    }

    // Adaptive Tight-Margin Expansion (max tier): in tight-competition rules, automatically pull
    // any remaining contenders within 95% of top screened score (up to +80 extra slots, 0 overhead on runaway rules!)
    if (isMax && plainCfg.enableFullAuras && screenPool.length > 0) {
      const sThreshold = Math.floor(screenPool[0].grandTotal * 0.95);
      const adaptCap = 80;
      const scanCap = Math.min(screenPool.length, 3000);
      let addedAd = 0;
      const adPair = new Map();
      for (let i = 0; i < scanCap && addedAd < adaptCap; i++) {
        const cand = screenPool[i];
        if (cand.grandTotal < sThreshold) break;
        const key = cand.team.slice().sort((a, b) => a - b).join(',');
        if (deepDone.has(key)) continue;
        const s = cand.team.slice().sort((a, b) => a - b);
        const pks = [`${s[0]},${s[1]}`, `${s[0]},${s[2]}`, `${s[1]},${s[2]}`];
        if (pks.some(pk => (adPair.get(pk) || 0) >= 3)) continue;
        for (const pk of pks) adPair.set(pk, (adPair.get(pk) || 0) + 1);
        deepDone.add(key);
        deepTasks.push({ team: cand.team, rec9: cand.rec9 });
        addedAd++;
      }
      for (let i = 0; i < scanCap && addedAd < adaptCap; i++) {
        const cand = screenPool[i];
        if (cand.grandTotal < sThreshold) break;
        const key = cand.team.slice().sort((a, b) => a - b).join(',');
        if (deepDone.has(key)) continue;
        deepDone.add(key);
        deepTasks.push({ team: cand.team, rec9: cand.rec9 });
        addedAd++;
      }
    }

    const deepPctStart = isMax ? 50 : 63;
    const deepPctEnd = isMax ? (plainCfg.enableFullAuras ? 68 : 72) : 99;
    const deepLabel = `阶段 4/${totalStages} · Top-${deepTasks.length} ${isMax ? '极限' : '深度'}精修`;
    emitProgress(
      deepPctStart,
      deepLabel,
      isMax
        ? `${workerCount} 核 ${activeBackend} 深度精修（含光环边际感知 + 精确目标心法/调料/厨具精修）...`
        : `${workerCount} 核 ${activeBackend} 精修（全3★厨具 + 多席丰陨 + 双起点 2-opt）...`,
      true,
    );
    const deepResults = await runParallelEval(deepTasks, false, deepPctStart, deepPctEnd, deepLabel);
    if (isCancelled()) return null;

    let totalDeepPolished = deepTasks.length;

    // 6. Stage 5 (max tier only): Champion 1-Chef + 2-Chef Simultaneous Neighbor Refinement!
    const stage5ExpandedKeys = new Set();
    if (isMax && plainCfg.enableFullAuras && deepResults.length > 0) {
      deepResults.sort((a, b) => b.grandTotal - a.grandTotal);
      const champSeeds8 = deepResults.slice(0, 8).map(r => ({ team: r.team, rec9: r.rec9 }));
      for (const s of champSeeds8) {
        stage5ExpandedKeys.add(s.team.slice().sort((a, b) => a - b).join(','));
      }
      const champSeeds4 = champSeeds8.slice(0, 4);
      emitProgress(69, `阶段 5/${totalStages} · 冠军单/双厨邻域复核`, '围绕 Top-8 冠军穷举未测单厨与双厨同时替换邻域...', true);
      const champPlan1 = await callWorker(workers[0], { type: 'planExpand', seeds: champSeeds8 });
      if (isCancelled()) return null;
      const champPlan2 = await callWorker(workers[0], { type: 'planExpand2', seeds: champSeeds4 });
      if (isCancelled()) return null;
      const champTasks = [...(champPlan1.tasks || []), ...(champPlan2.tasks || [])];
      if (champTasks.length > 0) {
        teamsScreened += champTasks.length;
        const champScreen = await runParallelEval(champTasks, true, 69, 75, `阶段 5/${totalStages} · 冠军单/双厨邻域初筛`);
        if (isCancelled()) return null;
        champScreen.sort((a, b) => b.grandTotal - a.grandTotal);
        const extraDeep = [];
        for (let i = 0; i < champScreen.length && extraDeep.length < 48; i++) {
          const cand = champScreen[i];
          const key = cand.team.slice().sort((a, b) => a - b).join(',');
          if (deepDone.has(key)) continue;
          deepDone.add(key);
          extraDeep.push({ team: cand.team, rec9: cand.rec9 });
        }
        // Strict-Superset Stage 5 Reserve: +12 extra under-screened champion neighbor slots
        if (underScreenedSet.size > 0) {
          let addedS5 = 0;
          for (let i = 0; i < Math.min(champScreen.length, 400) && addedS5 < 12; i++) {
            const cand = champScreen[i];
            if (!hasUnderScreenedChef(cand.team)) continue;
            const key = cand.team.slice().sort((a, b) => a - b).join(',');
            if (deepDone.has(key)) continue;
            deepDone.add(key);
            extraDeep.push({ team: cand.team, rec9: cand.rec9 });
            addedS5++;
          }
        }
        if (extraDeep.length > 0) {
          totalDeepPolished += extraDeep.length;
          const extraRes = await runParallelEval(
            extraDeep,
            false,
            75,
            82,
            `阶段 5/${totalStages} · 冠军邻域 Top-${extraDeep.length} 深度精修`,
          );
          if (isCancelled()) return null;
          for (const r of extraRes) deepResults.push(r);
        }
      }
    }

    // 7. Stage 6 (max tier only): Top-48 Diversity-Reserved Ultra Global Polish!
    if (isMax && deepResults.length > 0) {
      deepResults.sort((a, b) => b.grandTotal - a.grandTotal);
      const ultraLimit = plainCfg.enableFullAuras ? 48 : 12;
      const ultraTasks = [];
      const ultraSeen = new Set();
      if (plainCfg.enableFullAuras) {
        const pureUltra = 32;
        const uPairCounts = new Map();
        const recUP = (t) => {
          const s = t.slice().sort((a, b) => a - b);
          for (const pk of [`${s[0]},${s[1]}`, `${s[0]},${s[2]}`, `${s[1]},${s[2]}`]) {
            uPairCounts.set(pk, (uPairCounts.get(pk) || 0) + 1);
          }
        };
        const isUDiv = (t) => {
          const s = t.slice().sort((a, b) => a - b);
          for (const pk of [`${s[0]},${s[1]}`, `${s[0]},${s[2]}`, `${s[1]},${s[2]}`]) {
            if ((uPairCounts.get(pk) || 0) >= 3) return false;
          }
          return true;
        };
        for (let i = 0; i < deepResults.length && ultraTasks.length < pureUltra; i++) {
          const cand = deepResults[i];
          const key = cand.team.slice().sort((a, b) => a - b).join(',');
          if (ultraSeen.has(key)) continue;
          ultraSeen.add(key);
          recUP(cand.team);
          ultraTasks.push({ team: cand.team, rec9: cand.rec9 });
        }
        for (let i = 0; i < Math.min(deepResults.length, 140) && ultraTasks.length < ultraLimit; i++) {
          const cand = deepResults[i];
          const key = cand.team.slice().sort((a, b) => a - b).join(',');
          if (ultraSeen.has(key) || !isUDiv(cand.team)) continue;
          ultraSeen.add(key);
          recUP(cand.team);
          ultraTasks.push({ team: cand.team, rec9: cand.rec9 });
        }
      }
      for (let i = 0; i < deepResults.length && ultraTasks.length < ultraLimit; i++) {
        const cand = deepResults[i];
        const key = cand.team.slice().sort((a, b) => a - b).join(',');
        if (ultraSeen.has(key)) continue;
        ultraSeen.add(key);
        ultraTasks.push({ team: cand.team, rec9: cand.rec9 });
      }
      // Strict-Superset Ultra Reserve: append +16 extra slots for under-screened synergy/multi-green teams
      if (plainCfg.enableFullAuras && underScreenedSet.size > 0) {
        let uAdded = 0;
        for (let i = 0; i < Math.min(deepResults.length, 240) && uAdded < 16; i++) {
          const cand = deepResults[i];
          if (!hasUnderScreenedChef(cand.team)) continue;
          const key = cand.team.slice().sort((a, b) => a - b).join(',');
          if (ultraSeen.has(key)) continue;
          ultraSeen.add(key);
          ultraTasks.push({ team: cand.team, rec9: cand.rec9 });
          uAdded++;
        }
      }
      // Adaptive Tight-Margin Ultra Expansion: pull any remaining deep-polished contenders within 97% of
      // top deep score (up to +32 extra Ultra slots; 0 extra work when top group leads clearly!)
      if (deepResults.length > 0) {
        const uThreshold = Math.floor(deepResults[0].grandTotal * 0.97);
        const uAdaptCap = plainCfg.enableFullAuras ? 32 : 8;
        let uAdAdded = 0;
        const uaPair = new Map();
        for (let i = 0; i < deepResults.length && uAdAdded < uAdaptCap; i++) {
          const cand = deepResults[i];
          if (cand.grandTotal < uThreshold) break;
          const key = cand.team.slice().sort((a, b) => a - b).join(',');
          if (ultraSeen.has(key)) continue;
          const s = cand.team.slice().sort((a, b) => a - b);
          const pks = [`${s[0]},${s[1]}`, `${s[0]},${s[2]}`, `${s[1]},${s[2]}`];
          if (pks.some(pk => (uaPair.get(pk) || 0) >= 3)) continue;
          for (const pk of pks) uaPair.set(pk, (uaPair.get(pk) || 0) + 1);
          ultraSeen.add(key);
          ultraTasks.push({ team: cand.team, rec9: cand.rec9 });
          uAdAdded++;
        }
        for (let i = 0; i < deepResults.length && uAdAdded < uAdaptCap; i++) {
          const cand = deepResults[i];
          if (cand.grandTotal < uThreshold) break;
          const key = cand.team.slice().sort((a, b) => a - b).join(',');
          if (ultraSeen.has(key)) continue;
          ultraSeen.add(key);
          ultraTasks.push({ team: cand.team, rec9: cand.rec9 });
          uAdAdded++;
        }
      }
      if (ultraTasks.length > 0) {
        const uPctStart = plainCfg.enableFullAuras ? 82 : 73;
        const uLabel = `阶段 ${totalStages}/${totalStages} · Top-${ultraTasks.length} 终极冲榜精算`;
        emitProgress(
          uPctStart,
          uLabel,
          `${workerCount} 核 ${activeBackend} 终极精算（厨具原型 + 调料集群 + 14轮ILS + 全组合席丰陨 + 精确280/2-opt）...`,
          true,
        );
        const ultraRes = await runUltraWithWebGPU(ultraTasks, uPctStart, 96, uLabel);
        if (isCancelled()) return null;
        for (const r of ultraRes) deepResults.push(r);
      }

      // Stage 6B (Ultra Champion Rebound): if Ultra upset produced any new Top-3 champion that was NOT
      // expanded in Stage 5, immediately sweep its 1-chef (+ Top-1 2-chef) neighborhood and Ultra-polish top hits!
      if (plainCfg.enableFullAuras && deepResults.length > 0) {
        deepResults.sort((a, b) => b.grandTotal - a.grandTotal);
        const reboundSeeds = [];
        const seenTop = new Set();
        for (let i = 0; i < deepResults.length && seenTop.size < 3; i++) {
          const r = deepResults[i];
          const key = r.team.slice().sort((a, b) => a - b).join(',');
          if (seenTop.has(key)) continue;
          seenTop.add(key);
          if (!stage5ExpandedKeys.has(key)) {
            stage5ExpandedKeys.add(key);
            reboundSeeds.push({ team: r.team, rec9: r.rec9 });
          }
        }
        if (reboundSeeds.length > 0) {
          emitProgress(96, `阶段 ${totalStages}/${totalStages} · 新冠军邻域回马枪`, `检测到 ${reboundSeeds.length} 组 Ultra 逆袭新冠军，补扫其单/双厨邻域...`, true);
          const rbPlan1 = await callWorker(workers[0], { type: 'planExpand', seeds: reboundSeeds });
          if (isCancelled()) return null;
          const rbPlan2 = await callWorker(workers[0], { type: 'planExpand2', seeds: reboundSeeds.slice(0, 1) });
          if (isCancelled()) return null;
          const rbTasks = [...(rbPlan1.tasks || []), ...(rbPlan2.tasks || [])];
          if (rbTasks.length > 0) {
            teamsScreened += rbTasks.length;
            const rbScreen = await runParallelEval(rbTasks, true, 96, 97, `阶段 ${totalStages}/${totalStages} · 新冠军邻域初筛`);
            if (isCancelled()) return null;
            rbScreen.sort((a, b) => b.grandTotal - a.grandTotal);
            const rbDeep = [];
            for (let i = 0; i < rbScreen.length && rbDeep.length < 16; i++) {
              const cand = rbScreen[i];
              const key = cand.team.slice().sort((a, b) => a - b).join(',');
              if (deepDone.has(key)) continue;
              deepDone.add(key);
              rbDeep.push({ team: cand.team, rec9: cand.rec9 });
            }
            if (rbDeep.length > 0) {
              totalDeepPolished += rbDeep.length;
              const rbDeepRes = await runParallelEval(rbDeep, false, 97, 98, `阶段 ${totalStages}/${totalStages} · 新冠军邻域精修`);
              if (isCancelled()) return null;
              for (const r of rbDeepRes) deepResults.push(r);
              rbDeepRes.sort((a, b) => b.grandTotal - a.grandTotal);
              const rbUltra = [];
              const curTopScore = deepResults[0].grandTotal;
              for (let i = 0; i < rbDeepRes.length && rbUltra.length < 6; i++) {
                const cand = rbDeepRes[i];
                const key = cand.team.slice().sort((a, b) => a - b).join(',');
                if (ultraSeen.has(key)) continue;
                if (i >= 2 && cand.grandTotal < Math.floor(curTopScore * 0.96)) break;
                ultraSeen.add(key);
                rbUltra.push({ team: cand.team, rec9: cand.rec9 });
              }
              if (rbUltra.length > 0) {
                const rbUltraRes = await runUltraWithWebGPU(rbUltra, 98, 99, `阶段 ${totalStages}/${totalStages} · 新冠军邻域终极精算`);
                if (isCancelled()) return null;
                for (const r of rbUltraRes) deepResults.push(r);
              }
            }
          }
        }
      }
    }

    let bestFormatted = null;
    for (const r of deepResults) {
      if (r.formatted && (!bestFormatted || r.formatted.score > bestFormatted.score)) {
        bestFormatted = r.formatted;
      }
    }

    const elapsedMs = +(nowMs() - tStart).toFixed(1);
    if (!bestFormatted) return null;

    bestFormatted.meta.elapsedMs = elapsedMs;
    bestFormatted.meta.baseV3Score = baseBest.score;
    bestFormatted.meta.workersUsed = workerCount;
    bestFormatted.meta.teamsScreened = teamsScreened;
    bestFormatted.meta.deepPolished = totalDeepPolished;
    bestFormatted.meta.backend = usedWebGPU ? gpuTag : activeBackend;
    bestFormatted.meta.usedWebGPU = usedWebGPU;
    if (usedWebGPU && gpuCtx) {
      bestFormatted.meta.gpuLimits = {
        maxStorageMB: gpuCtx.maxStorageMB,
        maxBufferMB: gpuCtx.maxBufferMB,
        adapterLabel: gpuCtx.adapterLabel,
      };
    }

    globalBestScore = bestFormatted.score;
    emitProgress(100, '计算完成', `${workerCount} 核 ${activeBackend} · 初筛 ${teamsScreened} 组 · 精修 ${totalDeepPolished} 组 · 耗时 ${elapsedMs}ms`, true);
    return [bestFormatted];
  } finally {
    if (runToken === activeRunToken) {
      for (let i = 0; i < workers.length; i++) {
        try { workers[i].terminate(); } catch (_) {}
      }
      activeWorkers = [];
    }
  }
}
