import { OptimizedGodInference } from './optEngine.js';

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
  return Math.min(8, Math.max(2, hc - 1));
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
    searchDepth: cfg.searchDepth || 'extreme',
  };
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

function callWorker(worker, payload, onProgress) {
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
    worker.postMessage({ ...payload, reqId });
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

    // 1. Parallel Worker Initialization (each Worker instantiates its own ~487KB WASM instance)
    const initResults = await Promise.all(
      workers.map(w => callWorker(w, {
        type: 'init',
        officialData: plainOfficial,
        myData: plainMy,
        rule: plainRule,
        calConfig: plainCfg,
        wasmBytes,
      }))
    );
    if (isCancelled()) return null;
    if (!initResults[0] || !initResults[0].ok) return null;

    const usingWasm = initResults.every(r => r && r.backend === 'WASM·SIMD');
    activeBackend = usingWasm ? 'WASM·SIMD' : 'JS';
    const isExtreme = usingWasm && plainCfg.searchDepth === 'extreme';

    // 2. Stage 0 + Stage 1 on Worker 0 (non-blocking UI!)
    emitProgress(10, '阶段 1/4 · 基础排布搜索', `${activeBackend} 多目标 Beam + 280 划分 + LNS 求解...`, true);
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
    const runParallelEval = async (tasks, fastMode, pctStart, pctEnd, stageLabel) => {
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
        // Dynamic 1-task-at-a-time work-stealing queue for deep polish (balances uneven team runtimes!)
        let nextIdx = 0;
        let finished = 0;
        const merged = [];
        const runner = async (wi) => {
          while (!isCancelled()) {
            const idx = nextIdx++;
            if (idx >= total) break;
            const msg = await callWorker(workers[wi], { type: 'evalBatch', tasks: [tasks[idx]], fastMode: false });
            if (isCancelled()) break;
            const resArr = msg.results || [];
            for (const r of resArr) {
              merged.push(r);
              if (r.grandTotal > globalBestScore) globalBestScore = r.grandTotal;
            }
            finished++;
            const pct = pctStart + (pctEnd - pctStart) * (finished / total);
            emitProgress(pct, stageLabel, `${workerCount} 核 ${activeBackend} 深度精修（含双起点 2-opt）${finished}/${total} 组`, finished === total);
          }
        };
        await Promise.all(workers.map((_, wi) => runner(wi)));
        return merged;
      }
    };

    // 3. Archetype Synergy Seeding (Stage 2A)
    emitProgress(20, '阶段 2/4 · 流派协同初筛', '生成 6 大技法与口味光环协同种子...', true);
    const seedPlan = await callWorker(workers[0], { type: 'planSeeds', baseBest });
    if (isCancelled()) return null;

    const screenPool = [];
    let teamsScreened = 0;
    const initTasks = seedPlan.tasks || [];
    teamsScreened += initTasks.length;
    const initRes = await runParallelEval(initTasks, true, 22, 30, '阶段 2/4 · 流派协同初筛');
    if (isCancelled()) return null;
    for (const r of initRes) screenPool.push(r);

    const stage0Seed = screenPool[0] || { grandTotal: baseBest.score, team: baseBest.chefs, rec9: baseBest.recipes };

    // 4. 3-Round Parallel Beam Expansion (Stage 2B)
    if (plainCfg.enableFullAuras && screenPool.length > 0) {
      const expandedKeys = new Set();
      const pickTopUnexpanded = (limit, forceIncludeFirst = null) => {
        screenPool.sort((a, b) => b.grandTotal - a.grandTotal);
        const picked = [];
        if (forceIncludeFirst) {
          const fk = forceIncludeFirst.team.slice().sort((a, b) => a - b).join(',');
          if (!expandedKeys.has(fk)) { expandedKeys.add(fk); picked.push(forceIncludeFirst); }
        }
        for (const s of screenPool) {
          if (picked.length >= limit) break;
          const k = s.team.slice().sort((a, b) => a - b).join(',');
          if (!expandedKeys.has(k)) { expandedKeys.add(k); picked.push(s); }
        }
        return picked;
      };

      const roundSpecs = isExtreme
        ? [
            { label: '阶段 3/4 · 第 1 轮广域扩展', seeds: () => pickTopUnexpanded(6, stage0Seed), p0: 30, p1: 44 },
            { label: '阶段 3/4 · 第 2 轮广域扩展', seeds: () => pickTopUnexpanded(4), p0: 44, p1: 54 },
            { label: '阶段 3/4 · 第 3 轮广域扩展', seeds: () => pickTopUnexpanded(3), p0: 54, p1: 62 },
          ]
        : [
            { label: '阶段 3/4 · 第 1 轮跨厨师扩展', seeds: () => pickTopUnexpanded(4, stage0Seed), p0: 30, p1: 44 },
            { label: '阶段 3/4 · 第 2 轮跨厨师扩展', seeds: () => pickTopUnexpanded(3), p0: 44, p1: 54 },
            { label: '阶段 3/4 · 第 3 轮跨厨师扩展', seeds: () => pickTopUnexpanded(2), p0: 54, p1: 62 },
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

    // 5. Dynamic Work-Stealing Deep Full Polish (Top-48 in WASM extreme, Top-20 in standard!)
    screenPool.sort((a, b) => b.grandTotal - a.grandTotal);
    const deepTasks = [];
    const deepDone = new Set();
    const deepLimit = plainCfg.enableFullAuras ? (isExtreme ? 48 : 20) : (isExtreme ? 8 : 6);
    for (let i = 0; i < screenPool.length && deepTasks.length < deepLimit; i++) {
      const cand = screenPool[i];
      // WASM eval_team_deep auto-tests all Next-aura seatings & reverse multi-start, so deduplicate by unordered team!
      const key = usingWasm ? cand.team.slice().sort((a, b) => a - b).join(',') : cand.team.join(',');
      if (deepDone.has(key)) continue;
      deepDone.add(key);
      deepTasks.push({ team: cand.team, rec9: cand.rec9 });
    }

    emitProgress(63, `阶段 4/4 · Top-${deepTasks.length} 深度精修`, `${workerCount} 核 ${activeBackend} 精修（全3★厨具 + 多席丰陨 + 双起点 2-opt）...`, true);
    const deepResults = await runParallelEval(deepTasks, false, 63, 99, `阶段 4/4 · Top-${deepTasks.length} 深度精修`);
    if (isCancelled()) return null;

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
    bestFormatted.meta.deepPolished = deepTasks.length;
    bestFormatted.meta.backend = activeBackend;

    globalBestScore = bestFormatted.score;
    emitProgress(100, '计算完成', `${workerCount} 核 ${activeBackend} · 初筛 ${teamsScreened} 组 · 精修 ${deepTasks.length} 组 · 耗时 ${elapsedMs}ms`, true);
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
