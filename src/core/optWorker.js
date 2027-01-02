import { OptimizedGodInference } from './optEngine.js';
import { WasmSolverBridge } from './wasmBridge.js';

let engine = null;
let wasmBridge = null;
let testedTeams = new Set();

function resolveSearchTier(depth) {
  if (depth === 'max') return 2;
  if (depth === 'balanced' || depth === 'extreme') return 1;
  return 0;
}

function hydrateOfficialData(raw) {
  const skillMap = new Map();
  const skills = raw.skills || [];
  for (let i = 0; i < skills.length; i++) {
    skillMap.set(skills[i].skillId, skills[i]);
  }
  return {
    ...raw,
    skillHashMap: skillMap,
    getSkill(id) {
      return skillMap.get(id);
    },
  };
}

self.onmessage = async (event) => {
  const msg = event.data || {};
  const { type, reqId } = msg;

  try {
    if (type === 'init') {
      testedTeams = new Set();
      wasmBridge = null;
      const official = hydrateOfficialData(msg.officialData);
      engine = new OptimizedGodInference(official, msg.myData, msg.rule, msg.calConfig);
      const ctx = engine.initContext();

      let backend = 'JS';
      if (ctx && msg.wasmBytes) {
        try {
          const bridge = await WasmSolverBridge.createFromBytes(msg.wasmBytes);
          const searchTier = resolveSearchTier(msg.calConfig && msg.calConfig.searchDepth);
          if (bridge.initFromEngine(engine, searchTier)) {
            wasmBridge = bridge;
            backend = 'WASM·SIMD';
          }
        } catch (_wasmErr) {
          // Graceful automatic fallback to pure JS engine (e.g. old browsers without SIMD128)
          wasmBridge = null;
          backend = 'JS';
        }
      }

      self.postMessage({
        type: 'initDone',
        reqId,
        ok: !!ctx,
        anyCoupledSystem: !!(ctx && ctx.anyCoupledSystem),
        enableFullAuras: !!(ctx && ctx.enableFullAuras),
        underScreenedChefs: ctx && ctx.enableFullAuras ? engine.getUnderScreenedReserveChefs() : [],
        backend,
      });
      return;
    }

    if (type === 'stage01') {
      const t0 = performance.now();
      let baseBest = null;
      const anyCoupledSystem = !!(engine._ctx && engine._ctx.anyCoupledSystem);

      if (wasmBridge) {
        baseBest = wasmBridge.runStage0And1();
      } else {
        const res = engine.runStage0And1();
        baseBest = res ? res.baseBest : null;
      }

      if (!baseBest) {
        self.postMessage({ type: 'stage01Done', reqId, ok: false });
        return;
      }

      const elapsedMs = +(performance.now() - t0).toFixed(1);
      const basicResult = !anyCoupledSystem
        ? engine._formatBasicResult(engine._ctx.prob, baseBest, elapsedMs)
        : null;
      if (basicResult && basicResult.meta) {
        basicResult.meta.backend = wasmBridge ? 'WASM·SIMD' : 'JS';
      }

      self.postMessage({
        type: 'stage01Done',
        reqId,
        ok: true,
        anyCoupledSystem,
        basicResult,
        baseBest: {
          score: baseBest.score,
          chefs: baseBest.chefs,
          recipes: Array.from(baseBest.recipes),
          elites: (baseBest.elites || []).slice(0, 12).map(e => ({
            score: e.score,
            chefs: e.chefs,
            recipes: Array.from(e.recipes),
          })),
        },
      });
      return;
    }

    if (type === 'getScanChefs') {
      const chefList = engine.getScanChefList(msg.maxChefs ?? 0);
      self.postMessage({ type: 'scanChefsDone', reqId, chefList });
      return;
    }

    if (type === 'buildScanGpuPayloads') {
      const p0 = wasmBridge ? wasmBridge.buildScanGpuPayload(0, msg.chefList) : null;
      const p1 = (wasmBridge && msg.dualChannel) ? wasmBridge.buildScanGpuPayload(1, msg.chefList) : null;
      const transfer = [];
      if (p0) transfer.push(p0);
      if (p1) transfer.push(p1);
      self.postMessage({ type: 'scanGpuPayloadsDone', reqId, payloadCh1: p0, payloadCh2: p1 }, transfer);
      return;
    }

    if (type === 'scanTriples') {
      const results = wasmBridge
        ? wasmBridge.scanTriplesRange(msg.chefList, msg.startI0, msg.endI0, msg.maxOut || 320)
        : [];
      const wideResults = (wasmBridge && msg.dualChannel)
        ? wasmBridge.scanTriplesWideRange(msg.chefList, msg.startI0, msg.endI0, msg.wideMaxOut || msg.maxOut || 260)
        : [];
      self.postMessage({ type: 'scanDone', reqId, results, wideResults });
      return;
    }

    if (type === 'planSeeds') {
      testedTeams = new Set();
      const exhaustTasks = (msg.scanResults && msg.scanResults.length > 0)
        ? engine.mergeExhaustiveScanSeeds(msg.scanResults, msg.baseBest, testedTeams, msg.maxScanKeep || 1800)
        : [];
      const archTasks = engine.getArchetypeSeeds(msg.baseBest, testedTeams);
      const wideTasks = (msg.wideScanResults && msg.wideScanResults.length > 0)
        ? engine.mergeWideRescueSeeds(msg.wideScanResults, msg.baseBest, testedTeams, msg.maxWideKeep || 2000)
        : [];
      self.postMessage({ type: 'planDone', reqId, tasks: [...exhaustTasks, ...archTasks, ...wideTasks] });
      return;
    }

    if (type === 'planExpand') {
      const tasks = engine.expandBatchFromSeeds(msg.seeds, testedTeams);
      self.postMessage({ type: 'planDone', reqId, tasks });
      return;
    }

    if (type === 'planExpand2') {
      const tasks = engine.expandTwoChefNeighbors(msg.seeds, testedTeams);
      self.postMessage({ type: 'planDone', reqId, tasks });
      return;
    }

    if (type === 'exportGpuStaticTables') {
      const buf = wasmBridge ? wasmBridge.exportGpuStaticTables() : null;
      const transfer = buf ? [buf] : [];
      self.postMessage({ type: 'gpuStaticTablesDone', reqId, buffer: buf }, transfer);
      return;
    }

    if (type === 'evalDeepPhase1') {
      const t = msg.task;
      const res = wasmBridge ? wasmBridge.evalTeamDeepPhase1(t.team, t.rec9) : null;
      let headBuf = null;
      let upgBuf = null;
      const transfer = [];
      if (res && !res.fallback && msg.exportGpuEquip) {
        if (res.head) {
          headBuf = wasmBridge.exportEquipDiskGpuItems(res.head);
          if (headBuf) transfer.push(headBuf);
        }
        if (res.upg) {
          upgBuf = wasmBridge.exportEquipDiskGpuItems(res.upg);
          if (upgBuf) transfer.push(upgBuf);
        }
      }
      self.postMessage({ type: 'deepPhase1Done', reqId, res, headBuf, upgBuf }, transfer);
      return;
    }

    if (type === 'evalDeepPolishWl') {
      const results = [];
      const items = msg.items || [];
      for (let i = 0; i < items.length; i++) {
        const it = items[i];
        let best = wasmBridge.evalTeamDeepPolishWl(it.head, false, it.headWl);
        if (it.upg) {
          const uPol = wasmBridge.evalTeamDeepPolishWl(it.upg, true, it.upgWl);
          if (uPol && (!best || uPol.grandTotal > best.grandTotal)) best = uPol;
        }
        if (best) results.push(best);
      }
      self.postMessage({ type: 'deepPolishDone', reqId, results });
      return;
    }

    if (type === 'evalUltraPrep') {
      const t = msg.task;
      const ev = wasmBridge ? wasmBridge.evalTeamUltra(t.team, t.rec9, true) : null;
      let candBuf = null;
      const transfer = [];
      if (ev && msg.exportGpu2Opt) {
        candBuf = wasmBridge.exportUltra2OptGpuCands(ev, msg.teamSlotIdx >>> 0);
        if (candBuf) transfer.push(candBuf);
      }
      self.postMessage({ type: 'ultraPrepDone', reqId, ev, candBuf }, transfer);
      return;
    }

    if (type === 'exportUltra2OptCands') {
      const candBuf = wasmBridge ? wasmBridge.exportUltra2OptGpuCands(msg.ev, msg.teamSlotIdx >>> 0) : null;
      const transfer = candBuf ? [candBuf] : [];
      self.postMessage({ type: 'ultra2OptCandsDone', reqId, candBuf }, transfer);
      return;
    }

    if (type === 'applyUltra2OptSurvivors') {
      const survU32 = msg.survBuf ? new Uint32Array(msg.survBuf) : null;
      const ev = wasmBridge ? wasmBridge.applyUltra2OptGpuSurvivors(msg.ev, survU32) : msg.ev;
      self.postMessage({ type: 'ultra2OptDone', reqId, ev });
      return;
    }

    if (type === 'evalBatch') {
      const emitBatchProg = (done, total, localBest) => {
        self.postMessage({
          type: 'batchProgress',
          reqId,
          done,
          total,
          localBest,
        });
      };

      let results;
      if (wasmBridge) {
        if (msg.fastMode) {
          results = wasmBridge.evalBatchFast(msg.tasks, emitBatchProg);
        } else {
          results = [];
          let localBest = 0;
          let lastEmit = performance.now();
          const tasks = msg.tasks || [];
          const useUltra = !!msg.ultraMode;
          for (let i = 0; i < tasks.length; i++) {
            const t = tasks[i];
            const r = useUltra
              ? wasmBridge.evalTeamUltra(t.team, t.rec9)
              : wasmBridge.evalTeamDeep(t.team, t.rec9);
            if (r) {
              if (r.grandTotal > localBest) localBest = r.grandTotal;
              results.push(r);
            }
            const now = performance.now();
            if (now - lastEmit >= 150 || i === tasks.length - 1) {
              lastEmit = now;
              emitBatchProg(i + 1, tasks.length, localBest);
            }
          }
        }
      } else {
        results = engine.evaluateBatch(msg.tasks, !!msg.fastMode, emitBatchProg);
      }

      self.postMessage({ type: 'evalDone', reqId, results });
      return;
    }
  } catch (err) {
    self.postMessage({
      type: 'error',
      reqId,
      message: err && err.message ? err.message : String(err),
    });
  }
};
