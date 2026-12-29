import { OptimizedGodInference } from './optEngine.js';

let engine = null;
let testedTeams = new Set();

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

self.onmessage = (event) => {
  const msg = event.data || {};
  const { type, reqId } = msg;

  try {
    if (type === 'init') {
      testedTeams = new Set();
      const official = hydrateOfficialData(msg.officialData);
      engine = new OptimizedGodInference(official, msg.myData, msg.rule, msg.calConfig);
      const ctx = engine.initContext();
      self.postMessage({
        type: 'initDone',
        reqId,
        ok: !!ctx,
        anyCoupledSystem: !!(ctx && ctx.anyCoupledSystem),
        enableFullAuras: !!(ctx && ctx.enableFullAuras),
      });
      return;
    }

    if (type === 'stage01') {
      const t0 = performance.now();
      const res = engine.runStage0And1();
      if (!res) {
        self.postMessage({ type: 'stage01Done', reqId, ok: false });
        return;
      }
      const { baseBest, anyCoupledSystem } = res;
      const elapsedMs = +(performance.now() - t0).toFixed(1);
      const basicResult = !anyCoupledSystem
        ? engine._formatBasicResult(engine._ctx.prob, baseBest, elapsedMs)
        : null;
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
          elites: (baseBest.elites || []).slice(0, 4).map(e => ({
            score: e.score,
            chefs: e.chefs,
            recipes: Array.from(e.recipes),
          })),
        },
      });
      return;
    }

    if (type === 'planSeeds') {
      testedTeams = new Set();
      const tasks = engine.getArchetypeSeeds(msg.baseBest, testedTeams);
      self.postMessage({ type: 'planDone', reqId, tasks });
      return;
    }

    if (type === 'planExpand') {
      const tasks = engine.expandBatchFromSeeds(msg.seeds, testedTeams);
      self.postMessage({ type: 'planDone', reqId, tasks });
      return;
    }

    if (type === 'evalBatch') {
      const results = engine.evaluateBatch(msg.tasks, !!msg.fastMode, (done, total, localBest) => {
        self.postMessage({
          type: 'batchProgress',
          reqId,
          done,
          total,
          localBest,
        });
      });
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
