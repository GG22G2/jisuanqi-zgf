import { Calculator } from './calculator.js';
import { CalRecipe, Chef, SkillEffect } from './ObjectDesc.js';
import { GlobalAddition } from './globalAddition.js';
import { getMaterialCount, IngredientLimit } from './ingredientLimit.js';

// ============================================================================
// 1. Precomputed 280 Unordered 3x3 Partitions (6x faster than 1680 ordered!)
// ============================================================================
const PARTITIONS_280 = (() => {
  const res = [];
  const buckets = [[], [], []];
  function dfs(idx) {
    if (idx === 9) {
      res.push(Uint8Array.from([
        buckets[0][0], buckets[0][1], buckets[0][2],
        buckets[1][0], buckets[1][1], buckets[1][2],
        buckets[2][0], buckets[2][1], buckets[2][2],
      ]));
      return;
    }
    for (let b = 0; b < 3; b++) {
      if (buckets[b].length === 3) continue;
      const wasEmpty = buckets[b].length === 0;
      buckets[b].push(idx);
      dfs(idx + 1);
      buckets[b].pop();
      if (wasEmpty) break;
    }
  }
  dfs(0);
  return res;
})();

const PERMS_6 = [
  [0, 1, 2], [0, 2, 1], [1, 0, 2],
  [1, 2, 0], [2, 0, 1], [2, 1, 0],
];

const MATERIAL_TAG = [
  '留空',
  '肉', '鱼', '肉', '肉', '肉', '菜', '肉', '肉', '肉', '菜',
  '面', '肉', '菜', '菜', '菜', '菜', '菜', '菜', '菜', '面',
  '面', '菜', '菜', '鱼', '菜', '肉', '肉', '肉', '面', '菜',
  '菜', '鱼', '菜', '面', '面', '菜', '鱼', '肉', '肉', '肉',
  '鱼', '鱼', '肉', '肉', '菜', '菜',
];

const IGNORED_EFFECT_TYPES = new Set([
  'GuestApearRate', 'GuestAntiqueDropRate', 'InvitationApearRate', 'SpecialInvitationRate',
  'OpenTime', 'ExploreTime', 'Material_Gain', 'Material_Creation', 'Material_Fish',
  'Material_Vegetable', 'Material_Meat', 'Vegetable', 'Meat', 'Fish', 'Creation',
  'Rejuvenation', 'GuestDropCount', 'Sour', 'Sweet', 'Bitter', 'Salty', 'Spicy', 'Tasty',
  'Condiment_Gain', 'ChanceAdd',
]);

const SLOT_COLOR_NAME = { 0: '万能', 1: '红', 2: '绿', 3: '蓝' };

function nowMs() {
  return typeof performance !== 'undefined' && performance.now ? performance.now() : Date.now();
}

function cloneSkillEffect(se) {
  const copy = Object.assign(new SkillEffect(), se);
  copy.rarity = se.rarity.slice();
  copy.baseRarity = se.baseRarity.slice();
  copy.baseRarityAbs = se.baseRarityAbs ? se.baseRarityAbs.slice() : [0, 0, 0, 0, 0, 0];
  copy.excessCookbookNum = se.excessCookbookNum.slice();
  copy.fewerCookbookNum = se.fewerCookbookNum.slice();
  copy.excessRank = se.excessRank.slice();
  copy.baseExcessRank = se.baseExcessRank.slice();
  copy.baseFewerCookbookNum = se.baseFewerCookbookNum ? se.baseFewerCookbookNum.slice() : [];
  copy.selfMaxEquipLimit = se.selfMaxEquipLimit ? se.selfMaxEquipLimit.slice() : [0, 0, 0, 0, 0, 0];
  return copy;
}

function applyPartialEffectFixed(se, ef, targetChef) {
  se.partialEffect(ef, null, targetChef);
}

/**
 * Enhanced single price calculator (100% identical to Calculator.calSinglePrice,
 * plus exact support for basePriceAbs & baseExcessRank like 美乐蒂/露西).
 */
function calSinglePriceEnhanced(calculator, chef, recipe, extraBuff = 0) {
  const se = chef.skillEffect;
  const qualityAddQ = calculator.qualityAddNoEquip(chef, se, recipe);
  if (qualityAddQ < 0) return 0;

  let qualityAddS = 0;
  let sexAdd = 0;
  const tags = chef.tags;
  if (tags != null && tags.length > 0) {
    for (let i = 0; i < tags.length; i++) {
      const sexTag = tags[i];
      if (sexTag <= 2) sexAdd += calculator.sexReward[sexTag - 1];
    }
  }

  if (se.excessRank.length > 0) {
    const arr = se.excessRank;
    for (let j = 0; j < arr.length; j++) {
      if (calculator.qualityAdd[arr[j][0]] <= qualityAddQ) qualityAddS += arr[j][1];
    }
  }
  if (se.excessCookbookNum.length > 0) {
    const arr = se.excessCookbookNum;
    for (let j = 0; j < arr.length; j++) {
      if (recipe.count >= arr[j][0]) qualityAddS += arr[j][1];
    }
  }
  if (se.fewerCookbookNum.length > 0) {
    const arr = se.fewerCookbookNum;
    for (let j = 0; j < arr.length; j++) {
      if (recipe.count <= arr[j][0]) qualityAddS += arr[j][1];
    }
  }

  qualityAddS += calculator.skillAdd(se, recipe);

  let price = recipe.price;
  if (se.basePriceAbs) {
    price += se.basePriceAbs;
  }
  if (se.baseRarityAbs && se.baseRarityAbs[recipe.rarity]) {
    price += se.baseRarityAbs[recipe.rarity];
  }
  let basePriceAdd = calculator.basePriceAdd(se, recipe) + se.baseRarity[recipe.rarity];
  if (se.baseExcessRank && se.baseExcessRank.length > 0) {
    for (let j = 0; j < se.baseExcessRank.length; j++) {
      if (calculator.qualityAdd[se.baseExcessRank[j][0]] <= qualityAddQ) {
        basePriceAdd += se.baseExcessRank[j][1];
      }
    }
  }
  if (se.baseFewerCookbookNum && se.baseFewerCookbookNum.length > 0) {
    for (let j = 0; j < se.baseFewerCookbookNum.length; j++) {
      if (recipe.count <= se.baseFewerCookbookNum[j][0]) {
        basePriceAdd += se.baseFewerCookbookNum[j][1];
      }
    }
  }
  if (basePriceAdd !== 0) {
    price = Math.floor(price * (1 + basePriceAdd) + 1e-9);
  }

  const mult = calculator.base
    + calculator.recipeReward[recipe.recipeId]
    + sexAdd
    + qualityAddQ
    + qualityAddS
    + calculator.useAll[recipe.rarity]
    + se.rarity[recipe.rarity]
    + extraBuff;
  return Math.ceil(price * mult - 1e-9) | 0;
}

function getEffectiveBasePrice(calculator, chef, recipe, qualityAddQ) {
  const se = chef.skillEffect;
  let price = recipe.price;
  if (se.basePriceAbs) price += se.basePriceAbs;
  if (se.baseRarityAbs && se.baseRarityAbs[recipe.rarity]) price += se.baseRarityAbs[recipe.rarity];
  let basePriceAdd = calculator.basePriceAdd(se, recipe) + se.baseRarity[recipe.rarity];
  if (se.baseExcessRank && se.baseExcessRank.length > 0) {
    for (let j = 0; j < se.baseExcessRank.length; j++) {
      if (calculator.qualityAdd[se.baseExcessRank[j][0]] <= qualityAddQ) {
        basePriceAdd += se.baseExcessRank[j][1];
      }
    }
  }
  if (se.baseFewerCookbookNum && se.baseFewerCookbookNum.length > 0) {
    for (let j = 0; j < se.baseFewerCookbookNum.length; j++) {
      if (recipe.count <= se.baseFewerCookbookNum[j][0]) {
        basePriceAdd += se.baseFewerCookbookNum[j][1];
      }
    }
  }
  if (basePriceAdd !== 0) price = Math.floor(price * (1 + basePriceAdd) + 1e-9);
  return price;
}

function applyEquipEffectScaled(se, ef, sk, chef, mult) {
  if (!ef) return;
  if (Math.abs(mult - 1) < 1e-9) {
    se.effect(ef, sk, chef);
  } else {
    se.effect({ ...ef, value: ef.value * mult }, sk, chef);
  }
}

function buildChefSkillEffect(officialGameData, chef, includeSelfEquip = true) {
  const se = new SkillEffect();
  let mutiEquipPct = 0;
  let amberLevelBonus = 0;

  const scanEffects = (sk) => {
    if (!sk || !sk.effect) return;
    for (let i = 0; i < sk.effect.length; i++) {
      const ef = sk.effect[i];
      if (ef.type === 'MutiEquipmentSkill') mutiEquipPct += (ef.value || 100);
      else if (ef.type === 'AmberDiskLevel') amberLevelBonus += ef.value;
      se.effect(ef, sk, chef);
    }
  };

  scanEffects(officialGameData.getSkill(chef.skill));
  if (chef.ult) {
    const ultSkills = chef.ultimateSkillList || (chef.ultimateSkill ? [chef.ultimateSkill] : []);
    for (let k = 0; k < ultSkills.length; k++) {
      const sk = officialGameData.getSkill(ultSkills[k]);
      if (ultSkills[k] === 528 && (!sk || !sk.effect || !sk.effect.some(e => e.type === 'MutiEquipmentSkill'))) {
        mutiEquipPct += 100;
      }
      scanEffects(sk);
    }
  }
  const equipMult = 1 + mutiEquipPct / 100;
  if (includeSelfEquip && chef.selfEquipSkillIds) {
    for (let i = 0; i < chef.selfEquipSkillIds.length; i++) {
      const sk = officialGameData.getSkill(chef.selfEquipSkillIds[i]);
      if (sk && sk.effect) {
        for (let j = 0; j < sk.effect.length; j++) {
          applyEquipEffectScaled(se, sk.effect[j], sk, chef, equipMult);
        }
      }
    }
  }
  chef.equipMult = equipMult;
  chef.doubleEquip = equipMult > 1.0001;
  chef.amberLevelBonus = amberLevelBonus;
  return se;
}

function extractChefSpecialSkills(officialGameData, chef) {
  const partials = [];
  const nexts = [];
  const perRanks = [];     // e.g. 黑小虎(烤基+15%/神), 寻岚(炒基+15%/神), 黛马(蒸基+10%/神), 艾琳/特图图/汤圆
  const sameSkills = [];   // e.g. 南飞, 年糕, 泉映月
  const perSkills = [];    // e.g. 小乔(每蒸技菜全场基+4%)
  const selfMatReduce = new Int8Array(47);
  const partialMatReduce = new Int8Array(47);
  const auraDesc = [];

  const sids = [chef.skill];
  if (chef.ult) {
    const ults = chef.ultimateSkillList || (chef.ultimateSkill ? [chef.ultimateSkill] : []);
    for (let i = 0; i < ults.length; i++) sids.push(ults[i]);
  }
  for (let i = 0; i < sids.length; i++) {
    const sk = officialGameData.getSkill(sids[i]);
    if (!sk || !sk.effect) continue;
    let addedDesc = false;
    for (let j = 0; j < sk.effect.length; j++) {
      const ef = sk.effect[j];
      if (IGNORED_EFFECT_TYPES.has(ef.type)) continue;
      if (ef.type === 'MaterialReduce') {
        const list = ef.conditionValueList || [];
        for (let k = 0; k < list.length; k++) {
          if (ef.condition === 'Self') selfMatReduce[list[k]] += ef.value;
          else if (ef.condition === 'Partial') partialMatReduce[list[k]] += ef.value;
        }
        if (!addedDesc && sk.desc) { auraDesc.push(sk.desc); addedDesc = true; }
      } else if (ef.conditionType === 'PerRank') {
        perRanks.push(ef);
        if (!addedDesc && sk.desc) { auraDesc.push(sk.desc); addedDesc = true; }
      } else if (ef.conditionType === 'SameSkill') {
        sameSkills.push(ef);
        if (!addedDesc && sk.desc) { auraDesc.push(sk.desc); addedDesc = true; }
      } else if (ef.conditionType === 'PerSkill') {
        perSkills.push(ef);
        if (!addedDesc && sk.desc) { auraDesc.push(sk.desc); addedDesc = true; }
      } else if (ef.condition === 'Partial') {
        partials.push(ef);
        if (!addedDesc && sk.desc) { auraDesc.push(sk.desc); addedDesc = true; }
      } else if (ef.condition === 'Next') {
        nexts.push(ef);
        if (!addedDesc && sk.desc) { auraDesc.push(sk.desc); addedDesc = true; }
      }
    }
  }
  let hasMatReduce = false;
  for (let m = 1; m < 47; m++) {
    if (selfMatReduce[m] > 0 || partialMatReduce[m] > 0) { hasMatReduce = true; break; }
  }
  return { partials, nexts, perRanks, sameSkills, perSkills, selfMatReduce, partialMatReduce, hasMatReduce, auraDesc };
}

function applyScaledEffect(se, ef, count, targetChef) {
  if (count <= 0) return;
  const scaled = { ...ef, value: ef.value * count, conditionType: null };
  se.partialEffect(scaled, null, targetChef);
}

function modifyChefValue(chefs, globalAddition) {
  for (let i = 0; i < chefs.length; i++) {
    const chef = chefs[i];
    chef.bake += globalAddition.bake;
    chef.boil += globalAddition.boil;
    chef.stirfry += globalAddition.stirfry;
    chef.steam += globalAddition.steam;
    chef.fry += globalAddition.fry;
    chef.knife += globalAddition.knife;
    const tags = chef.tags;
    if (tags != null && tags.length > 0) {
      for (let j = 0; j < tags.length; j++) {
        let value = 0;
        if (tags[j] === Chef.SEX_MAN) value = globalAddition.manfill;
        else if (tags[j] === Chef.SEX_WOMAN) value = globalAddition.womanfill;
        chef.bake += value;
        chef.boil += value;
        chef.stirfry += value;
        chef.steam += value;
        chef.fry += value;
        chef.knife += value;
      }
    }
  }
}

function buildRecipeTags(recipes) {
  for (let i = 0; i < recipes.length; i++) {
    const r = recipes[i];
    const tags = [0, 0, 0, 0];
    for (let j = 0; j < r.materials.length; j++) {
      switch (MATERIAL_TAG[r.materials[j].material]) {
        case '面': tags[0] = 1; break;
        case '肉': tags[1] = 1; break;
        case '菜': tags[2] = 1; break;
        case '鱼': tags[3] = 1; break;
      }
    }
    r.tags = tags;
  }
}

// ============================================================================
// 2. Equip Prototypes, Condiment Bonus Matrix, Heart Disk + 25 Amber Prototypes
// ============================================================================
function buildEquipPrototypes(officialGameData) {
  const eq3 = (officialGameData.equips || []).filter(e => e.rarity === 3);
  const sigMap = new Map();
  const protos = [];
  for (let i = 0; i < eq3.length; i++) {
    const eq = eq3[i];
    const effects = [];
    for (const sid of (eq.skill || [])) {
      const sk = officialGameData.getSkill(sid);
      if (!sk || !sk.effect) continue;
      for (const ef of sk.effect) {
        if (IGNORED_EFFECT_TYPES.has(ef.type)) continue;
        effects.push(ef);
      }
    }
    if (effects.length === 0) continue;
    const sig = effects
      .map(e => `${e.condition}:${e.type}:${e.cal}:${e.value}:${e.conditionType || ''}:${e.conditionValue || ''}:${JSON.stringify(e.conditionValueList || '')}`)
      .sort().join('|');
    const prev = sigMap.get(sig);
    if (prev) {
      prev.names.push(eq.name);
      prev.count++;
    } else {
      const p = { id: protos.length, name: eq.name, names: [eq.name], count: 1, effects };
      sigMap.set(sig, p);
      protos.push(p);
    }
  }
  return protos;
}

function buildCondimentData(officialGameData, activeRecipes) {
  const cond3 = (officialGameData.condiments || []).filter(c => c.rarity === 3);
  const R = activeRecipes.length;
  const K = cond3.length;
  const bonus = new Float64Array(K * R);
  const bestCondForRecipe = new Int16Array(R).fill(-1);
  const bestBonusForRecipe = new Float64Array(R);

  for (let k = 0; k < K; k++) {
    const se = new SkillEffect();
    for (const sid of (cond3[k].skill || [])) {
      const sk = officialGameData.getSkill(sid);
      if (!sk || !sk.effect) continue;
      for (const ef of sk.effect) se.effect(ef, sk, {});
    }
    for (let r = 0; r < R; r++) {
      const rec = activeRecipes[r];
      let add = 0;
      if (rec.bake > 0) add += se.usebake;
      if (rec.boil > 0) add += se.useboil;
      if (rec.stirfry > 0) add += se.usestirfry;
      if (rec.knife > 0) add += se.useknife;
      if (rec.fry > 0) add += se.usefry;
      if (rec.steam > 0) add += se.usesteam;
      if (rec.condiment === 'Tasty') add += se.useTasty;
      else if (rec.condiment === 'Salty') add += se.useSalty;
      else if (rec.condiment === 'Spicy') add += se.useSpicy;
      else if (rec.condiment === 'Sweet') add += se.useSweet;
      else if (rec.condiment === 'Bitter') add += se.useBitter;
      else if (rec.condiment === 'Sour') add += se.useSour;
      const tags = rec.tags || [0, 0, 0, 0];
      add += se.usecreation * tags[0] + se.usemeat * tags[1] + se.usevegetable * tags[2] + se.usefish * tags[3];
      add += se.rarity[rec.rarity] || 0;
      bonus[k * R + r] = add;
      if (add > bestBonusForRecipe[r]) {
        bestBonusForRecipe[r] = add;
        bestCondForRecipe[r] = k;
      }
    }
  }
  return { conds: cond3, K, bonus, bestCondForRecipe, bestBonusForRecipe };
}

function solveCondimentMatching(weight9xK, K) {
  const activeColsSet = new Set();
  for (let i = 0; i < 9; i++) {
    const row = [];
    const base = i * K;
    for (let k = 0; k < K; k++) {
      const w = weight9xK[base + k];
      if (w > 0) row.push([w, k]);
    }
    row.sort((a, b) => b[0] - a[0]);
    for (let t = 0; t < Math.min(9, row.length); t++) activeColsSet.add(row[t][1]);
  }
  const activeCols = Array.from(activeColsSet);
  const M = activeCols.length;
  if (M === 0) return { gain: 0, assigned: new Int16Array(9).fill(-1) };

  const N = 9;
  const cols = Math.max(N, M);
  const cost = new Float64Array((N + 1) * (cols + 1));
  let maxW = 0;
  for (let i = 0; i < N; i++) {
    for (let j = 0; j < M; j++) {
      const w = weight9xK[i * K + activeCols[j]];
      if (w > maxW) maxW = w;
    }
  }
  for (let i = 1; i <= N; i++) {
    for (let j = 1; j <= cols; j++) {
      const w = j <= M ? weight9xK[(i - 1) * K + activeCols[j - 1]] : 0;
      cost[i * (cols + 1) + j] = maxW - w;
    }
  }

  const u = new Float64Array(N + 1);
  const v = new Float64Array(cols + 1);
  const p = new Int32Array(cols + 1);
  const way = new Int32Array(cols + 1);

  for (let i = 1; i <= N; i++) {
    p[0] = i;
    let j0 = 0;
    const minv = new Float64Array(cols + 1).fill(Infinity);
    const used = new Uint8Array(cols + 1);
    do {
      used[j0] = 1;
      const i0 = p[j0];
      let delta = Infinity;
      let j1 = 0;
      const rowOff = i0 * (cols + 1);
      for (let j = 1; j <= cols; j++) {
        if (!used[j]) {
          const cur = cost[rowOff + j] - u[i0] - v[j];
          if (cur < minv[j]) { minv[j] = cur; way[j] = j0; }
          if (minv[j] < delta) { delta = minv[j]; j1 = j; }
        }
      }
      for (let j = 0; j <= cols; j++) {
        if (used[j]) { u[p[j]] += delta; v[j] -= delta; }
        else minv[j] -= delta;
      }
      j0 = j1;
    } while (p[j0] !== 0);
    do {
      const j1 = way[j0];
      p[j0] = p[j1];
      j0 = j1;
    } while (j0 !== 0);
  }

  const assigned = new Int16Array(9).fill(-1);
  let gain = 0;
  for (let j = 1; j <= M; j++) {
    if (p[j] > 0 && p[j] <= 9) {
      const rIdx = p[j] - 1;
      const colId = activeCols[j - 1];
      const w = weight9xK[rIdx * K + colId];
      if (w > 0) { assigned[rIdx] = colId; gain += w; }
    }
  }
  return { gain: Math.round(gain), assigned };
}

/**
 * Extract all 25 cooking-relevant 3-star amber prototypes grouped by color:
 * - type 1 (Red): 6 skill-price + 7 skill-percent (6 single + 全能陨)
 * - type 2 (Green): 5 rarity-price (壹火陨..伍炎焱陨) + 席丰陨 (MaxEquipLimit)
 * - type 3 (Blue): 6 flavor-price
 */
function buildAmberCatalog(officialGameData) {
  const amb3 = (officialGameData.ambers || []).filter(a => a.rarity === 3);
  const byColorPrice = { 1: [], 2: [], 3: [] };
  const redSkillPercent = []; // e.g., 炽地陨, 立断陨, 全能陨...
  let limitAmber = null;      // 席丰陨
  const seen = new Set();

  for (let i = 0; i < amb3.length; i++) {
    const a = amb3[i];
    const effs = [];
    for (const sid of (a.skill || [])) {
      const sk = officialGameData.getSkill(sid);
      if (!sk || !sk.effect) continue;
      for (const ef of sk.effect) {
        if (IGNORED_EFFECT_TYPES.has(ef.type)) continue;
        effs.push(ef);
      }
    }
    if (effs.length === 0) continue;
    const sig = `t${a.type}|a${a.amplification}|` + effs.map(e => `${e.type}:${e.value}:${e.conditionType || ''}:${JSON.stringify(e.conditionValueList || '')}`).join('+');
    if (seen.has(sig)) continue;
    seen.add(sig);

    const entry = { name: a.name, type: a.type, amp: a.amplification || 0, effs };
    if (effs[0].type === 'MaxEquipLimit') {
      limitAmber = entry;
    } else if (['Bake', 'Boil', 'Stirfry', 'Knife', 'Fry', 'Steam'].includes(effs[0].type)) {
      redSkillPercent.push(entry);
    } else {
      if (byColorPrice[a.type]) byColorPrice[a.type].push(entry);
    }
  }
  return { byColorPrice, redSkillPercent, limitAmber };
}

function evalPriceAmberGainPerDish(entry, effLv, recipes3, baseScores3, out3, outPct3 = null) {
  let gain = 0;
  for (let e = 0; e < entry.effs.length; e++) {
    const ef = entry.effs[e];
    const pct = (ef.value + entry.amp * (effLv - 1)) / 100;
    for (let d = 0; d < 3; d++) {
      const rec = recipes3[d];
      let hit = false;
      switch (ef.type) {
        case 'UseBake': hit = rec.bake > 0; break;
        case 'UseBoil': hit = rec.boil > 0; break;
        case 'UseStirfry': hit = rec.stirfry > 0; break;
        case 'UseKnife': hit = rec.knife > 0; break;
        case 'UseFry': hit = rec.fry > 0; break;
        case 'UseSteam': hit = rec.steam > 0; break;
        case 'UseTasty': hit = rec.condiment === 'Tasty'; break;
        case 'UseSalty': hit = rec.condiment === 'Salty'; break;
        case 'UseSpicy': hit = rec.condiment === 'Spicy'; break;
        case 'UseSweet': hit = rec.condiment === 'Sweet'; break;
        case 'UseBitter': hit = rec.condiment === 'Bitter'; break;
        case 'UseSour': hit = rec.condiment === 'Sour'; break;
        case 'CookbookPrice':
          if (ef.conditionType === 'CookbookRarity') {
            hit = (ef.conditionValueList || []).includes(rec.rarity);
          }
          break;
      }
      if (hit) {
        const g = baseScores3[d] * pct;
        gain += g;
        if (out3) out3[d] += g;
        if (outPct3) outPct3[d] += pct;
      }
    }
  }
  return gain;
}

/**
 * Exact Heart Method Disk + 3-Star Ambers + 3-Piece Suit Optimizer for 1 chef on 3 recipes!
 * Uses real chef.disk color slots + breakthrough 4th wild slot (0) + star-capped maxLevel (5/4/3).
 * Evaluates all 3 scoring suits: 品级至上 (Rank), 全技法 (+15% all skills), 强化玉 (+2 disk level).
 */
function optimizeDiskForSingleChef(calculator, chefWithEquip, diskInfo, maxLevel, recObjs3, qty3, amberCatalog, includeWildSlot = true, forcedSuitId = null, extraLevelBonus = 0) {
  const calR3 = [
    new CalRecipe(recObjs3[0], qty3[0]),
    new CalRecipe(recObjs3[1], qty3[1]),
    new CalRecipe(recObjs3[2], qty3[2]),
  ];
  const slots = includeWildSlot ? [...diskInfo, 0] : diskInfo.slice();

  const allSuits = [
    { id: 'rank', name: '品级至上', lvBonus: 0 },
    { id: 'allSkill', name: '全技法', lvBonus: 0 },
    { id: 'enhance', name: '强化玉', lvBonus: 2 },
  ];
  const suits = forcedSuitId ? allSuits.filter(s => s.id === forcedSuitId) : allSuits;

  let bestResult = null;

  for (let si = 0; si < suits.length; si++) {
    const suit = suits[si];
    const effLv = maxLevel + suit.lvBonus + extraLevelBonus;
    const se = cloneSkillEffect(chefWithEquip.skillEffect);

    if (suit.id === 'rank') {
      se.excessRank.push([3, 0.15], [4, 0.15], [5, 0.20]);
    } else if (suit.id === 'allSkill') {
      se.bakePercent += 0.15;
      se.boilPercent += 0.15;
      se.stirfryPercent += 0.15;
      se.knifePercent += 0.15;
      se.fryPercent += 0.15;
      se.steamPercent += 0.15;
    }

    const tmpChef = { ...chefWithEquip, skillEffect: se };
    // Helper: score 3 dishes + fill all slots with optimal price-type ambers
    function scoreWithSkillAmbers(skillAmberSlots) {
      const seTest = cloneSkillEffect(se);
      const usedMask = new Uint8Array(slots.length);
      const chosenNames = new Array(slots.length);
      for (const { slotIdx, amber } of skillAmberSlots) {
        usedMask[slotIdx] = 1;
        chosenNames[slotIdx] = amber.name;
        for (const ef of amber.effs) {
          const valPct = (ef.value + amber.amp * (effLv - 1)) / 100;
          if (ef.type === 'Bake') seTest.bakePercent += valPct;
          else if (ef.type === 'Boil') seTest.boilPercent += valPct;
          else if (ef.type === 'Stirfry') seTest.stirfryPercent += valPct;
          else if (ef.type === 'Knife') seTest.knifePercent += valPct;
          else if (ef.type === 'Fry') seTest.fryPercent += valPct;
          else if (ef.type === 'Steam') seTest.steamPercent += valPct;
        }
      }
      const cTest = { ...chefWithEquip, skillEffect: seTest };
      let baseTotal = 0;
      const baseScores3 = [0, 0, 0];
      const dishBaseTotals3 = [0, 0, 0];
      let anySubMaxRank = false;
      for (let d = 0; d < 3; d++) {
        const qAdd = calculator.qualityAddNoEquip(cTest, seTest, calR3[d]);
        if (qAdd < 0) return null;
        if (qAdd < 1.0) anySubMaxRank = true;
        const sp = calSinglePriceEnhanced(calculator, cTest, calR3[d]);
        const dt = sp * qty3[d];
        baseTotal += dt;
        dishBaseTotals3[d] = dt;
        baseScores3[d] = getEffectiveBasePrice(calculator, cTest, calR3[d], qAdd) * qty3[d];
      }

      // Fill remaining slots with best price amber matching slot color
      let amberPriceGain = 0;
      const bestByColor = {};
      for (const color of [1, 2, 3]) {
        let bestG = 0, bestN = null, bestEntry = null;
        const list = amberCatalog.byColorPrice[color];
        for (let i = 0; i < list.length; i++) {
          const g = evalPriceAmberGainPerDish(list[i], effLv, recObjs3, baseScores3, null);
          if (g > bestG) { bestG = g; bestN = list[i].name; bestEntry = list[i]; }
        }
        bestByColor[color] = { gain: bestG, name: bestN, entry: bestEntry };
      }
      // Best for wild slot (0): max across colors 1, 2, 3
      let bestWild = bestByColor[1];
      if (bestByColor[2].gain > bestWild.gain) bestWild = bestByColor[2];
      if (bestByColor[3].gain > bestWild.gain) bestWild = bestByColor[3];

      const amberPct3 = [0, 0, 0];
      for (let s = 0; s < slots.length; s++) {
        if (usedMask[s]) continue;
        const col = slots[s];
        const pick = col === 0 ? bestWild : bestByColor[col];
        chosenNames[s] = pick.name || '无';
        if (pick.entry) evalPriceAmberGainPerDish(pick.entry, effLv, recObjs3, baseScores3, null, amberPct3);
      }
      const dishTotals3 = [0, 0, 0];
      for (let d = 0; d < 3; d++) {
        const spAmb = calSinglePriceEnhanced(calculator, cTest, calR3[d], amberPct3[d]);
        dishTotals3[d] = spAmb * qty3[d];
      }
      const totalScore = dishTotals3[0] + dishTotals3[1] + dishTotals3[2];

      return {
        totalScore,
        baseTotal,
        amberPriceGain: totalScore - baseTotal,
        suitName: suit.name,
        maxLevel,
        effLv,
        slots,
        ambers: chosenNames,
        baseScores3,
        dishTotals3,
        amberPct3,
        finalChef: cTest,
        anySubMaxRank,
      };
    }

    // 1. Evaluate pure price ambers first
    const pureRes = scoreWithSkillAmbers([]);
    if (pureRes && (!bestResult || pureRes.totalScore > bestResult.totalScore)) {
      bestResult = pureRes;
    }

    // 2. If any dish is below 传级 (qualityAddQ < 1.0), test putting 1 or 2 skill-% red ambers into red/wild slots!
    if (!pureRes || pureRes.anySubMaxRank) {
      const redOrWildSlots = [];
      for (let s = 0; s < slots.length; s++) {
        if (slots[s] === 1 || slots[s] === 0) redOrWildSlots.push(s);
      }
      if (redOrWildSlots.length > 0) {
        // Test 1 skill-% amber
        for (let a = 0; a < amberCatalog.redSkillPercent.length; a++) {
          const r1 = scoreWithSkillAmbers([{ slotIdx: redOrWildSlots[0], amber: amberCatalog.redSkillPercent[a] }]);
          if (r1 && (!bestResult || r1.totalScore > bestResult.totalScore)) bestResult = r1;
        }
        // Test 2 skill-% ambers (same type or pair if 2+ red/wild slots)
        if (redOrWildSlots.length >= 2) {
          for (let a = 0; a < amberCatalog.redSkillPercent.length; a++) {
            const r2 = scoreWithSkillAmbers([
              { slotIdx: redOrWildSlots[0], amber: amberCatalog.redSkillPercent[a] },
              { slotIdx: redOrWildSlots[1], amber: amberCatalog.redSkillPercent[a] },
            ]);
            if (r2 && (!bestResult || r2.totalScore > bestResult.totalScore)) bestResult = r2;
          }
        }
      }
    }
  }
  return bestResult;
}

// ============================================================================
// 3. Exact Quantity Optimizer (supports non-full optimal qty + MaterialReduce + 席丰陨 limit boost!)
// ============================================================================
function optimizeQuantities(prob, chefs9, recipes9, outQty, maxNodes = 3500, allowPartial = true, matReduceBySlot = null, limitBonusBySlot = null) {
  const { maxLimit, matLen, matIds, matQtys, materials: B, exactSinglePrice, chefCountDep, P, R } = prob;

  const need = new Int32Array(47);
  const unitP = new Int32Array(9);
  const lim = new Int32Array(9);
  const effA = new Int16Array(9 * 6);
  let hasCountDep = false;

  for (let i = 0; i < 9; i++) {
    const r = recipes9[i];
    const c = chefs9[i];
    const ml = matLen[r];
    const base = r * 6;
    const red = matReduceBySlot ? matReduceBySlot[i] : null;
    const lBonus = limitBonusBySlot ? limitBonusBySlot[i] : 0;

    // Effective recipe limit (base recipe limit + global + 席丰陨, capped by materials with MaterialReduce!)
    const rawCap = prob.recipeBaseCap[r] + lBonus;
    let l = rawCap;
    for (let j = 0; j < ml; j++) {
      const mId = matIds[base + j];
      let mq = matQtys[base + j];
      if (red && red[mId] > 0) mq = Math.max(1, mq - red[mId]);
      effA[i * 6 + j] = mq;
      const avail = (B[mId] / mq) | 0;
      if (avail < l) l = avail;
    }
    if (l <= 0) return -1;
    lim[i] = l;
    if (chefCountDep[c]) hasCountDep = true;
    const sp = exactSinglePrice(c, r, l);
    if (sp <= 0 && !chefCountDep[c]) return -1;
    unitP[i] = sp;
    for (let j = 0; j < ml; j++) need[matIds[base + j]] += effA[i * 6 + j] * l;
  }

  const bottleMats = [];
  for (let m = 1; m < 47; m++) if (need[m] > B[m]) bottleMats.push(m);

  if (bottleMats.length === 0) {
    let total = 0;
    for (let i = 0; i < 9; i++) {
      const c = chefs9[i], r = recipes9[i], l = lim[i];
      if (!chefCountDep[c]) {
        outQty[i] = l;
        total += unitP[i] * l;
      } else {
        let bestQ = l, bestS = 0;
        for (let q = 1; q <= l; q++) {
          const s = exactSinglePrice(c, r, q) * q;
          if (s > bestS) { bestS = s; bestQ = q; }
        }
        if (bestS <= 0) return -1;
        outQty[i] = bestQ;
        total += bestS;
      }
    }
    return total;
  }

  const isBottle = new Uint8Array(47);
  for (let k = 0; k < bottleMats.length; k++) isBottle[bottleMats[k]] = 1;

  const coupled = [];
  let fixedScore = 0;
  const remB = new Int32Array(B);

  for (let i = 0; i < 9; i++) {
    const r = recipes9[i];
    const ml = matLen[r];
    const base = r * 6;
    let touches = false;
    for (let j = 0; j < ml; j++) if (isBottle[matIds[base + j]]) { touches = true; break; }
    if (!touches) {
      const c = chefs9[i], l = lim[i];
      let bestQ = l, bestS = unitP[i] * l;
      if (chefCountDep[c]) {
        bestS = 0;
        for (let q = 1; q <= l; q++) {
          const s = exactSinglePrice(c, r, q) * q;
          if (s > bestS) { bestS = s; bestQ = q; }
        }
      }
      if (bestS <= 0) return -1;
      outQty[i] = bestQ;
      fixedScore += bestS;
      for (let j = 0; j < ml; j++) remB[matIds[base + j]] -= effA[i * 6 + j] * bestQ;
    } else {
      coupled.push(i);
    }
  }

  const K = coupled.length;
  const Mb = bottleMats.length;
  const minNeed = new Int32Array(47);
  for (let idx = 0; idx < K; idx++) {
    const slot = coupled[idx];
    const r = recipes9[slot];
    const ml = matLen[r];
    for (let j = 0; j < ml; j++) minNeed[matIds[r * 6 + j]] += effA[slot * 6 + j];
  }
  for (let mIdx = 0; mIdx < Mb; mIdx++) {
    if (minNeed[bottleMats[mIdx]] > remB[bottleMats[mIdx]]) return -1;
  }

  const A = new Int16Array(K * Mb);
  const cap = new Int32Array(Mb);
  for (let mIdx = 0; mIdx < Mb; mIdx++) cap[mIdx] = remB[bottleMats[mIdx]];

  const cLim = new Int32Array(K);
  const cPrice = new Int32Array(K);
  const cMetric = new Float64Array(K);
  for (let idx = 0; idx < K; idx++) {
    const slot = coupled[idx];
    const r = recipes9[slot];
    cLim[idx] = lim[slot];
    cPrice[idx] = P[chefs9[slot] * R + r];
    const ml = matLen[r];
    let sc = 0;
    for (let j = 0; j < ml; j++) {
      const mId = matIds[r * 6 + j];
      const q = effA[slot * 6 + j];
      for (let mIdx = 0; mIdx < Mb; mIdx++) {
        if (bottleMats[mIdx] === mId) {
          A[idx * Mb + mIdx] = q;
          sc += q / Math.max(1, cap[mIdx]);
          break;
        }
      }
    }
    cMetric[idx] = cPrice[idx] / Math.max(1e-9, sc);
  }

  const order = Array.from({ length: K }, (_, i) => i).sort((a, b) => cMetric[b] - cMetric[a]);
  const oA = new Int16Array(K * Mb);
  const oLim = new Int32Array(K);
  const oPrice = new Int32Array(K);
  const oSlot = new Int32Array(K);
  const suffixMinNeed = new Int32Array((K + 1) * Mb);
  for (let i = 0; i < K; i++) {
    const src = order[i];
    oLim[i] = cLim[src];
    oPrice[i] = cPrice[src];
    oSlot[i] = coupled[src];
    for (let m = 0; m < Mb; m++) oA[i * Mb + m] = A[src * Mb + m];
  }
  for (let i = K - 1; i >= 0; i--) {
    for (let m = 0; m < Mb; m++) suffixMinNeed[i * Mb + m] = suffixMinNeed[(i + 1) * Mb + m] + oA[i * Mb + m];
  }

  const ratioOrder = [];
  for (let m = 0; m < Mb; m++) {
    const arr = [];
    for (let i = 0; i < K; i++) if (oA[i * Mb + m] > 0) arr.push(i);
    arr.sort((a, b) => (oPrice[b] / oA[b * Mb + m]) - (oPrice[a] / oA[a * Mb + m]));
    ratioOrder.push(arr);
  }

  let bestCoupled = -1;
  const bestQ = new Int32Array(K);
  const curQ = new Int32Array(K);
  const curCap = new Int32Array(cap);

  function evalItem(idx, q) {
    if (!hasCountDep) return oPrice[idx] * q;
    const slot = oSlot[idx];
    return exactSinglePrice(chefs9[slot], recipes9[slot], q) * q;
  }

  if (!allowPartial) {
    const tc = new Int32Array(cap);
    for (let m = 0; m < Mb; m++) tc[m] -= suffixMinNeed[m];
    let sc = 0;
    for (let i = 0; i < K; i++) {
      let addMax = oLim[i] - 1;
      for (let m = 0; m < Mb; m++) {
        const w = oA[i * Mb + m];
        if (w > 0) {
          const av = (tc[m] / w) | 0;
          if (av < addMax) addMax = av;
        }
      }
      const q = 1 + Math.max(0, addMax);
      bestQ[i] = q;
      sc += evalItem(i, q);
      for (let m = 0; m < Mb; m++) tc[m] -= oA[i * Mb + m] * (q - 1);
    }
    for (let i = 0; i < K; i++) outQty[oSlot[i]] = bestQ[i];
    return fixedScore + sc;
  }

  let nodes = 0;
  function bb(d, curScore) {
    if (d === K) {
      if (curScore > bestCoupled) {
        bestCoupled = curScore;
        for (let i = 0; i < K; i++) bestQ[i] = curQ[i];
      }
      return;
    }
    if (++nodes > maxNodes) return;

    let sumMaxFeas = 0;
    const itemMax = new Int32Array(K);
    for (let i = d; i < K; i++) {
      let qMax = oLim[i];
      for (let m = 0; m < Mb; m++) {
        const w = oA[i * Mb + m];
        if (w > 0) {
          const reserve = suffixMinNeed[d * Mb + m] - w;
          const av = ((curCap[m] - reserve) / w) | 0;
          if (av < qMax) qMax = av;
        }
      }
      if (qMax < 1) return;
      itemMax[i] = qMax;
      sumMaxFeas += oPrice[i] * qMax;
    }
    if (curScore + sumMaxFeas <= bestCoupled) return;

    let minUB = sumMaxFeas;
    for (let m = 0; m < Mb; m++) {
      let rem = curCap[m];
      let ub = 0;
      for (let i = d; i < K; i++) {
        const w = oA[i * Mb + m];
        if (w === 0) ub += oPrice[i] * itemMax[i];
        else { rem -= w; ub += oPrice[i]; }
      }
      if (rem < 0) return;
      const rOrd = ratioOrder[m];
      for (let p = 0; p < rOrd.length && rem > 0; p++) {
        const i = rOrd[p];
        if (i < d) continue;
        const w = oA[i * Mb + m];
        const extraMax = itemMax[i] - 1;
        if (extraMax <= 0) continue;
        const maxC = w * extraMax;
        if (rem >= maxC) { rem -= maxC; ub += oPrice[i] * extraMax; }
        else { ub += Math.floor((rem * oPrice[i]) / w); rem = 0; break; }
      }
      if (ub < minUB) {
        minUB = ub;
        if (curScore + minUB <= bestCoupled) return;
      }
    }

    for (let q = itemMax[d]; q >= 1; q--) {
      curQ[d] = q;
      for (let m = 0; m < Mb; m++) curCap[m] -= oA[d * Mb + m] * q;
      bb(d + 1, curScore + evalItem(d, q));
      for (let m = 0; m < Mb; m++) curCap[m] += oA[d * Mb + m] * q;
      if (nodes > maxNodes) return;
    }
  }

  bb(0, 0);
  if (bestCoupled < 0) return -1;
  for (let i = 0; i < K; i++) outQty[oSlot[i]] = bestQ[i];
  return fixedScore + bestCoupled;
}

function fastCanBeatTarget(prob, chefs9, recipes9, targetScore) {
  const { maxLimit, matLen, matIds, matQtys, materials: B, P, R } = prob;
  let sumMax = 0;
  for (let i = 0; i < 9; i++) {
    const r = recipes9[i];
    const sp = P[chefs9[i] * R + r];
    if (sp <= 0) return false;
    sumMax += sp * maxLimit[r];
  }
  if (sumMax <= targetScore) return false;

  const need = new Int32Array(47);
  const minNeed = new Int32Array(47);
  for (let i = 0; i < 9; i++) {
    const r = recipes9[i];
    const l = maxLimit[r];
    const ml = matLen[r];
    const base = r * 6;
    for (let j = 0; j < ml; j++) {
      const m = matIds[base + j];
      const q = matQtys[base + j];
      need[m] += q * l;
      minNeed[m] += q;
    }
  }
  for (let m = 1; m < 47; m++) {
    if (minNeed[m] > B[m]) return false;
    if (need[m] > B[m]) {
      let rem = B[m] - minNeed[m];
      let ub = 0;
      const items = [];
      for (let i = 0; i < 9; i++) {
        const r = recipes9[i];
        const sp = P[chefs9[i] * R + r];
        const ml = matLen[r];
        const base = r * 6;
        let w = 0;
        for (let j = 0; j < ml; j++) if (matIds[base + j] === m) { w = matQtys[base + j]; break; }
        if (w === 0) ub += sp * maxLimit[r];
        else {
          ub += sp;
          if (maxLimit[r] > 1) items.push({ ratio: sp / w, sp, w, extra: maxLimit[r] - 1 });
        }
      }
      if (items.length > 1) items.sort((a, b) => b.ratio - a.ratio);
      for (let k = 0; k < items.length && rem > 0; k++) {
        const it = items[k];
        const maxU = it.w * it.extra;
        if (rem >= maxU) { rem -= maxU; ub += it.sp * it.extra; }
        else { ub += Math.floor((rem * it.sp) / it.w); rem = 0; break; }
      }
      if (ub <= targetScore) return false;
    }
  }
  return true;
}

function bestAssign9To3Chefs(prob, c0, c1, c2, recipes9, qty9) {
  const { exactSinglePrice } = prob;
  const chefs = [c0, c1, c2];
  const S = new Int32Array(27);
  for (let k = 0; k < 3; k++) {
    const c = chefs[k];
    for (let i = 0; i < 9; i++) {
      const sp = exactSinglePrice(c, recipes9[i], qty9[i]);
      S[k * 9 + i] = sp > 0 ? sp * qty9[i] : -1000000000;
    }
  }
  let bestScore = -1, bestP = null, bestPerm = 0;
  for (let p = 0; p < 280; p++) {
    const pt = PARTITIONS_280[p];
    const g00 = S[pt[0]] + S[pt[1]] + S[pt[2]];
    const g01 = S[pt[3]] + S[pt[4]] + S[pt[5]];
    const g02 = S[pt[6]] + S[pt[7]] + S[pt[8]];
    const g10 = S[9 + pt[0]] + S[9 + pt[1]] + S[9 + pt[2]];
    const g11 = S[9 + pt[3]] + S[9 + pt[4]] + S[9 + pt[5]];
    const g12 = S[9 + pt[6]] + S[9 + pt[7]] + S[9 + pt[8]];
    const g20 = S[18 + pt[0]] + S[18 + pt[1]] + S[18 + pt[2]];
    const g21 = S[18 + pt[3]] + S[18 + pt[4]] + S[18 + pt[5]];
    const g22 = S[18 + pt[6]] + S[18 + pt[7]] + S[18 + pt[8]];
    let s;
    s = g00 + g11 + g22; if (s > bestScore) { bestScore = s; bestP = pt; bestPerm = 0; }
    s = g00 + g12 + g21; if (s > bestScore) { bestScore = s; bestP = pt; bestPerm = 1; }
    s = g01 + g10 + g22; if (s > bestScore) { bestScore = s; bestP = pt; bestPerm = 2; }
    s = g01 + g12 + g20; if (s > bestScore) { bestScore = s; bestP = pt; bestPerm = 3; }
    s = g02 + g10 + g21; if (s > bestScore) { bestScore = s; bestP = pt; bestPerm = 4; }
    s = g02 + g11 + g20; if (s > bestScore) { bestScore = s; bestP = pt; bestPerm = 5; }
  }
  if (bestScore <= 0 || bestP == null) return null;
  const perm = PERMS_6[bestPerm];
  const assignedRecipes = new Int32Array(9);
  const assignedQty = new Int32Array(9);
  for (let k = 0; k < 3; k++) {
    const b = perm[k];
    for (let j = 0; j < 3; j++) {
      const idx = bestP[b * 3 + j];
      assignedRecipes[k * 3 + j] = recipes9[idx];
      assignedQty[k * 3 + j] = qty9[idx];
    }
  }
  return { score: bestScore, recipes: assignedRecipes, qty: assignedQty };
}

// ============================================================================
// 4. Universal Compact 3-Star Equip Pool (Zero Stale Cache!)
//    Keeps ALL BasicPrice equips + top non-dominated skill/flavor/rarity/tech equips (~95 total)
// ============================================================================
function buildCompactEquipPool(equipProtos) {
  // Always keep every equip that has BasicPrice* (they multiply base + 品级至上 + 遗玉 + 调料!)
  // For other equips (pure Use* / CookbookPrice / Tech), keep top-2 highest-value per effect-signature key.
  const keep = [];
  const buckets = new Map();

  for (let i = 0; i < equipProtos.length; i++) {
    const ep = equipProtos[i];
    let hasBasicPrice = false;
    let scoreSum = 0;
    const keys = [];
    for (let j = 0; j < ep.effects.length; j++) {
      const ef = ep.effects[j];
      if (ef.type.startsWith('BasicPrice')) hasBasicPrice = true;
      if (ef.type === 'Gold_Gain') continue;
      const isTech = ['Bake', 'Boil', 'Stirfry', 'Knife', 'Fry', 'Steam'].includes(ef.type);
      const val = isTech ? (ef.cal === 'Percent' ? ef.value * 4 : ef.value * 0.6) : ef.value;
      scoreSum += val;
      keys.push(`${ef.type}:${ef.cal}:${ef.conditionType || ''}:${JSON.stringify(ef.conditionValueList || '')}`);
    }
    if (scoreSum <= 0 && !hasBasicPrice) continue;
    if (hasBasicPrice) {
      keep.push(ep);
      continue;
    }
    const bKey = keys.sort().join('+');
    let arr = buckets.get(bKey);
    if (!arr) { arr = []; buckets.set(bKey, arr); }
    arr.push({ ep, scoreSum });
  }

  for (const arr of buckets.values()) {
    arr.sort((a, b) => b.scoreSum - a.scoreSum);
    for (let k = 0; k < Math.min(2, arr.length); k++) keep.push(arr[k].ep);
  }
  return keep;
}

function buildFastEquipPool(compactPool) {
  // Super-fast ~42-equip pool for Stage-2 fastMode screening:
  // Keeps top-1 equip per single effect type/signature (full equipProtos is still searched exhaustively in deep polish!)
  const bestByTag = new Map();
  for (let i = 0; i < compactPool.length; i++) {
    const ep = compactPool[i];
    let primaryTag = '';
    let score = 0;
    for (let j = 0; j < ep.effects.length; j++) {
      const ef = ep.effects[j];
      if (ef.type === 'Gold_Gain') continue;
      if (ef.type.startsWith('BasicPrice')) {
        primaryTag = ef.type;
        score += ef.value * 3;
      } else {
        if (!primaryTag) primaryTag = ef.type + (ef.conditionType ? ':' + JSON.stringify(ef.conditionValueList || ef.conditionValue) : '');
        const isTech = ['Bake', 'Boil', 'Stirfry', 'Knife', 'Fry', 'Steam'].includes(ef.type);
        score += isTech ? (ef.cal === 'Percent' ? ef.value * 2 : ef.value * 0.25) : ef.value;
      }
    }
    if (!primaryTag || score <= 0) continue;
    const prev = bestByTag.get(primaryTag);
    if (!prev || score > prev.score) bestByTag.set(primaryTag, { ep, score });
  }
  return Array.from(bestByTag.values()).map(x => x.ep);
}

// ============================================================================
// 5. Main Entry: Unified V3 + Full-Systems Engine (Browser & Node compatible)
// ============================================================================
export class OptimizedGodInference {
  constructor(officialGameData, myGameData, rule, calConfig = {}) {
    this.officialGameData = officialGameData;
    this.myGameData = myGameData;
    this.rule = rule;
    this.calConfig = calConfig;
  }

  initContext() {
    if (this._ctx) return this._ctx;
    const cfg = this.calConfig || {};
    const enableFullAuras = cfg.enableFullAuras === true;
    const enableEquip = cfg.useEquip === true || cfg.enableEquip === true;
    const enableDiskAmber = cfg.enableDiskAmber === true;
    const enableCondiment = cfg.enableCondiment === true;
    const uniqueEquip = cfg.uniqueEquip !== false;         // default: 3 chefs don't reuse same 1-copy equip
    const uniqueCondiment = cfg.uniqueCondiment === true;  // default: false (no inventory limit)
    const allowPartialQty = cfg.allowPartialQty !== false; // default: true
    const beamWidth = cfg.beamWidth || 240;
    const maxGroupsKeep = cfg.maxGroupsKeep || 650;
    const lnsRounds = cfg.lnsRounds || 4;

    const officialGameData = this.officialGameData;
    const myGameData = this.myGameData;
    const rule = this.rule;

    const globalAddition = new GlobalAddition(myGameData.chefs, officialGameData.skills);
    const mustChefs = cfg.mustChefs || ['二郎神'];
    const chefMinRarity = cfg.chefMinRarity ?? 5;

    // Include ANY aura / MaterialReduce / double-equip / AmberDiskLevel / Self MaxEquipLimit chef of ANY rarity when FullAuras is ON!
    const hasSpecialScoringSkill = (c) => {
      if (!enableFullAuras) return false;
      const sids = [c.skill];
      if (c.ult) {
        const ults = c.ultimateSkillList || (c.ultimateSkill ? [c.ultimateSkill] : []);
        for (let i = 0; i < ults.length; i++) sids.push(ults[i]);
      }
      for (let i = 0; i < sids.length; i++) {
        const sk = officialGameData.getSkill(sids[i]);
        if (!sk || !sk.effect) continue;
        for (let j = 0; j < sk.effect.length; j++) {
          const ef = sk.effect[j];
          if (IGNORED_EFFECT_TYPES.has(ef.type) || ef.type === 'Gold_Gain') continue;
          if (ef.condition === 'Partial' || ef.condition === 'Next' || ef.type === 'MaterialReduce'
            || ef.type === 'MutiEquipmentSkill' || ef.type === 'AmberDiskLevel'
            || (ef.condition === 'Self' && ef.type === 'MaxEquipLimit')
            || ef.conditionType === 'PerRank' || ef.conditionType === 'SameSkill' || ef.conditionType === 'PerSkill') {
            return true;
          }
        }
      }
      return false;
    };
    const isMaxDepth = cfg.searchDepth === 'max';
    const rawRecipes = myGameData.recipes;
    buildRecipeTags(rawRecipes);

    const materials = getMaterialCount(rule.materialCount);
    const calculator = new Calculator(globalAddition.useall, rule.recipeReward, rule.sexReward);
    const maxEquipLimit = globalAddition.maxequiplimit;

    const ownChefs = [];
    const leftover4Star = [];
    for (let i = 0; i < myGameData.chefs.length; i++) {
      const c = myGameData.chefs[i];
      if (mustChefs.indexOf(c.name) !== -1 || c.rarity >= chefMinRarity || hasSpecialScoringSkill(c)) {
        ownChefs.push(c);
      } else if (isMaxDepth && chefMinRarity >= 5 && c.rarity === 4) {
        leftover4Star.push(c);
      }
    }

    // In max tier: rescue Top-15 rule-specialized 4★ solo-DPS carries so niche high-multiplier rules never miss a 4★ carry!
    if (leftover4Star.length > 0) {
      const cookableR = [];
      for (let i = 0; i < rawRecipes.length; i++) {
        const r = rawRecipes[i];
        const baseCap = r.limit + maxEquipLimit[r.rarity];
        const limit = IngredientLimit.cookingQuantity(r.materials, baseCap, materials);
        if (limit > 0) cookableR.push({ calR: new CalRecipe(r, limit), limit });
      }
      if (cookableR.length >= 3) {
        const scored4 = [];
        for (let i = 0; i < leftover4Star.length; i++) {
          const orig = leftover4Star[i];
          const tmp = { ...orig };
          tmp.skillEffect = buildChefSkillEffect(officialGameData, tmp, !enableEquip);
          modifyChefValue([tmp], globalAddition);
          let t0 = 0, t1 = 0, t2 = 0;
          for (let j = 0; j < cookableR.length; j++) {
            const { calR, limit } = cookableR[j];
            const sp = calSinglePriceEnhanced(calculator, tmp, calR);
            if (sp <= 0) continue;
            const v = sp * limit;
            if (v > t0) { t2 = t1; t1 = t0; t0 = v; }
            else if (v > t1) { t2 = t1; t1 = v; }
            else if (v > t2) { t2 = v; }
          }
          const sum3 = t0 + t1 + t2;
          if (sum3 > 0) scored4.push({ orig, sum3 });
        }
        scored4.sort((a, b) => b.sum3 - a.sum3 || a.orig.chefId - b.orig.chefId);
        for (let i = 0; i < Math.min(15, scored4.length); i++) {
          ownChefs.push(scored4[i].orig);
        }
      }
    }
    ownChefs.sort((a, b) => a.chefId - b.chefId);

    // Build both archive-equipped SkillEffect (for Stage 0 / baseline compatibility) and naked SkillEffect (for free 3* equip opt)
    const nakedSkillEffects = [];
    for (let i = 0; i < ownChefs.length; i++) {
      const c = ownChefs[i];
      nakedSkillEffects.push(buildChefSkillEffect(officialGameData, c, false));
      c.skillEffect = buildChefSkillEffect(officialGameData, c, !enableEquip);
    }
    modifyChefValue(ownChefs, globalAddition);

    const C = ownChefs.length;
    const chefCountDep = new Uint8Array(C);
    for (let c = 0; c < C; c++) {
      const se = ownChefs[c].skillEffect;
      if ((se.excessCookbookNum && se.excessCookbookNum.length > 0) ||
          (se.fewerCookbookNum && se.fewerCookbookNum.length > 0) ||
          (se.baseFewerCookbookNum && se.baseFewerCookbookNum.length > 0)) {
        chefCountDep[c] = 1;
      }
    }

    // Active recipes (cookable >= 1 and positive score for at least 1 chef)
    const activeRecipes = [];
    const recipeLimits = [];
    const recipeBaseCaps = [];
    const tempUnitPrices = [];

    for (let i = 0; i < rawRecipes.length; i++) {
      const r = rawRecipes[i];
      const baseCap = r.limit + maxEquipLimit[r.rarity];
      const limit = IngredientLimit.cookingQuantity(r.materials, baseCap, materials);
      if (limit <= 0) continue;

      const calR = new CalRecipe(r, limit);
      let anyPos = false;
      const row = new Int32Array(C);
      for (let c = 0; c < C; c++) {
        let sp = calSinglePriceEnhanced(calculator, ownChefs[c], calR);
        if (chefCountDep[c]) {
          calR.count = 1;
          const sp1 = calSinglePriceEnhanced(calculator, ownChefs[c], calR);
          calR.count = limit;
          if (sp1 > sp) sp = sp1;
        }
        row[c] = sp;
        if (sp > 0) anyPos = true;
      }
      if (!anyPos) continue;
      activeRecipes.push(r);
      recipeLimits.push(limit);
      recipeBaseCaps.push(baseCap);
      tempUnitPrices.push(row);
    }

    const R = activeRecipes.length;
    if (C < 3 || R < 9) return null;

    const P = new Int32Array(C * R);
    const maxLimit = new Int32Array(R);
    const recipeBaseCap = new Int32Array(R);
    const matLen = new Uint8Array(R);
    const matIds = new Uint8Array(R * 6);
    const matQtys = new Int16Array(R * 6);

    for (let r = 0; r < R; r++) {
      maxLimit[r] = recipeLimits[r];
      recipeBaseCap[r] = recipeBaseCaps[r];
      const row = tempUnitPrices[r];
      for (let c = 0; c < C; c++) P[c * R + r] = row[c];
      const mats = activeRecipes[r].materials;
      matLen[r] = mats.length;
      for (let j = 0; j < mats.length; j++) {
        matIds[r * 6 + j] = mats[j].material;
        matQtys[r * 6 + j] = mats[j].quantity;
      }
    }

    const calRecipesCache = activeRecipes.map((r, idx) => new CalRecipe(r, maxLimit[idx]));
    const prob = {
      C, R, ownChefs, activeRecipes, maxLimit, recipeBaseCap, P, chefCountDep,
      matLen, matIds, matQtys, materials: new Int32Array(materials), calculator,
      exactSinglePrice: (c, r, q) => {
        if (!chefCountDep[c]) return P[c * R + r];
        const cr = calRecipesCache[r];
        cr.count = q;
        return calSinglePriceEnhanced(calculator, ownChefs[c], cr);
      },
    };

    const anyCoupledSystem = enableFullAuras || enableEquip || enableDiskAmber || enableCondiment;

    // =========================================================================
    // STAGE 2 Precomputation (shared across all evaluations & worker tasks)
    // =========================================================================
    const specialCache = anyCoupledSystem ? ownChefs.map(c => extractChefSpecialSkills(officialGameData, c)) : [];
    const diskMap = new Map((officialGameData.disks || []).map(d => [d.diskId, d]));
    const equipProtos = enableEquip ? buildEquipPrototypes(officialGameData) : [];
    const compactEquipPool = enableEquip ? buildCompactEquipPool(equipProtos) : [];
    const fastEquipPool = enableEquip ? buildFastEquipPool(compactEquipPool) : [];
    const amberCatalog = enableDiskAmber ? buildAmberCatalog(officialGameData) : null;
    const condimentData = enableCondiment ? buildCondimentData(officialGameData, activeRecipes) : null;

    // Fast full-system proxy multiplier per dish (品级至上 + 遗玉 + 调料) for equip & recipe selection!
    const approxPostMultForRecipe = (rIdx, qAdd, diskLevel) => {
      let extra = 0;
      if (enableDiskAmber) {
        // 品级至上 (+0.15/+0.30/+0.50) + ~3 price ambers (~3 * (8 + 3*(lv-1))% ≈ 0.50..0.60)
        if (qAdd >= 1.0) extra += 0.50;
        else if (qAdd >= 0.5) extra += 0.30;
        else if (qAdd >= 0.3) extra += 0.15;
        extra += 0.03 * (3 + 3 * (diskLevel - 1)) * 3; // conservative ~0.45..0.54
      }
      if (enableCondiment && condimentData) {
        extra += condimentData.bestBonusForRecipe[rIdx] || 0;
      }
      return extra;
    };

    const calFullProxySinglePrice = (chef, calR, rIdx, diskLevel) => {
      const sp = calSinglePriceEnhanced(calculator, chef, calR);
      if (sp <= 0) return 0;
      if (!enableDiskAmber && !enableCondiment) return sp;
      const qAdd = calculator.qualityAddNoEquip(chef, chef.skillEffect, calR);
      const effBase = getEffectiveBasePrice(calculator, chef, calR, qAdd);
      return sp + Math.round(effBase * approxPostMultForRecipe(rIdx, qAdd, diskLevel));
    };

    // Evaluate a 3-chef team with ALL enabled coupled systems!
    // Supports: static Partial/Next, conditional PerRank (0..3 own 神/传)/SameSkill/PerSkill,
    // MaterialReduce, Self MaxEquipLimit, multi-席丰陨 (green + wild slots + 强化玉 +2级),
    // team-specific 9-recipe reconstruction, Pareto 3* equips, and 3* condiments!
    const evaluateFullTeam = (c0, c1, c2, initRecs, fastMode = false) => {
      const team = [c0, c1, c2];

      // Helper to build coupled SkillEffects given conditional trigger counts
      // perRankStacks3: [[cnt_tier0..5], [cnt_tier0..5], [cnt_tier0..5]]
      // sameSkillCnt3: [cnt0, cnt1, cnt2] (number of shared techniques across the chef's 3 dishes)
      // skillDishCnt6: [bake, boil, stirfry, knife, fry, steam] counts across all 9 dishes
      const PER_SKILL_COND_TO_AXIS = { 1: 2, 2: 4, 3: 0, 4: 5, 5: 1, 6: 3 };
      const buildCoupledChefs = (perRankStacks3, sameSkillCnt3, skillDishCnt6) => {
        return team.map((ci, slot) => {
          const baseChef = ownChefs[ci];
          const se = cloneSkillEffect(enableEquip ? nakedSkillEffects[ci] : baseChef.skillEffect);
          // Apply Self PerRank (e.g. 汤圆: 每制作一种神级料理菜谱基础售价+5%)
          const selfSp = specialCache[ci];
          for (let j = 0; j < selfSp.perRanks.length; j++) {
            const ef = selfSp.perRanks[j];
            if (ef.condition === 'Self') {
              const tier = (ef.conditionValue >= 1 && ef.conditionValue <= 5) ? ef.conditionValue : 4;
              applyScaledEffect(se, ef, perRankStacks3[slot][tier], baseChef);
            }
          }
          if (enableFullAuras) {
            for (let other = 0; other < 3; other++) {
              const otherSp = specialCache[team[other]];
              // Static Partial (teammates only, own static Partial already in nakedSkillEffects)
              if (other !== slot) {
                for (let j = 0; j < otherSp.partials.length; j++) applyPartialEffectFixed(se, otherSp.partials[j], baseChef);
                if (slot === other + 1) {
                  for (let j = 0; j < otherSp.nexts.length; j++) applyPartialEffectFixed(se, otherSp.nexts[j], baseChef);
                }
              }
              // Conditional Partial PerRank (e.g. 黑小虎/寻岚/黛马/艾琳/特图图 -> applies to ALL 3 chefs on field!)
              for (let j = 0; j < otherSp.perRanks.length; j++) {
                const ef = otherSp.perRanks[j];
                if (ef.condition === 'Partial') {
                  const tier = (ef.conditionValue >= 1 && ef.conditionValue <= 5) ? ef.conditionValue : 4;
                  applyScaledEffect(se, ef, perRankStacks3[other][tier], baseChef);
                }
              }
              // Conditional Partial SameSkill (南飞/年糕/泉映月 -> stacks per shared technique!)
              if (sameSkillCnt3[other] > 0) {
                for (let j = 0; j < otherSp.sameSkills.length; j++) {
                  const ef = otherSp.sameSkills[j];
                  if (ef.condition === 'Partial') applyScaledEffect(se, ef, sameSkillCnt3[other], baseChef);
                }
              }
              // Conditional Partial PerSkill (dynamic by conditionValue across all 9 dishes)
              for (let j = 0; j < otherSp.perSkills.length; j++) {
                const ef = otherSp.perSkills[j];
                if (ef.condition === 'Partial') {
                  const axis = PER_SKILL_COND_TO_AXIS[ef.conditionValue] ?? 5;
                  const cnt = skillDishCnt6[axis] || 0;
                  if (cnt > 0) applyScaledEffect(se, ef, cnt, baseChef);
                }
              }
            }
          }
          return { ...baseChef, skillEffect: se };
        });
      };

      // Optimistic initial triggers for recipe construction (3神/传 per PerRank chef; verified strictly below!)
      const hasAnyCondAura = team.some(ci => {
        const sc = specialCache[ci];
        return sc.perRanks.length > 0 || sc.sameSkills.length > 0 || sc.perSkills.length > 0;
      });
      const hasAnyPerRank = team.some(ci => specialCache[ci].perRanks.length > 0);
      let coupledChefs = buildCoupledChefs(
        [[3, 3, 3, 3, 3, 3], [3, 3, 3, 3, 3, 3], [3, 3, 3, 3, 3, 3]],
        [1, 1, 1],
        [4, 4, 4, 4, 4, 4],
      );

      // MaterialReduce per slot (supports Self & Partial team reduce like 解鲁/冬花!)
      const teamMatRed = new Int8Array(47);
      let anyMatRed = false;
      if (enableFullAuras) {
        for (let k = 0; k < 3; k++) {
          const pmr = specialCache[team[k]].partialMatReduce;
          for (let m = 1; m < 47; m++) if (pmr[m] > 0) { teamMatRed[m] += pmr[m]; anyMatRed = true; }
        }
      }
      const chefMatRed = [0, 1, 2].map(k => {
        const arr = Int8Array.from(teamMatRed);
        const smr = specialCache[team[k]].selfMatReduce;
        for (let m = 1; m < 47; m++) if (smr[m] > 0) { arr[m] += smr[m]; anyMatRed = true; }
        return arr;
      });
      const matReduceBySlot = anyMatRed
        ? [chefMatRed[0], chefMatRed[0], chefMatRed[0], chefMatRed[1], chefMatRed[1], chefMatRed[1], chefMatRed[2], chefMatRed[2], chefMatRed[2]]
        : null;

      // Heart disk metadata & selfMaxEquipLimit (e.g. 糕苏苏 +3)
      const chefDisks = team.map(ci => {
        const c = ownChefs[ci];
        const d = diskMap.get(c.disk);
        const maxLevel = d ? d.maxLevel : (c.rarity >= 5 ? 5 : c.rarity === 4 ? 4 : 3);
        const info = d ? d.info : [1, 3, 3];
        const greenCnt = info.filter(col => col === 2).length;
        const extraLv = c.amberLevelBonus || 0;
        return { maxLevel, info, greenCnt, maxXifeng: greenCnt + 1, extraLv };
      });

      const baseSelfLimitBonus = (slotK, rIdx) => {
        const se = coupledChefs[slotK].skillEffect;
        const rar = activeRecipes[rIdx].rarity;
        return (se.selfMaxEquipLimit && se.selfMaxEquipLimit[rar]) ? se.selfMaxEquipLimit[rar] : 0;
      };

      // 2. Build exact 3xR price matrix under team auras
      const teamP = new Int32Array(3 * R);
      for (let r = 0; r < R; r++) {
        const calR = calRecipesCache[r];
        calR.count = maxLimit[r];
        for (let k = 0; k < 3; k++) teamP[k * R + r] = calSinglePriceEnhanced(calculator, coupledChefs[k], calR);
      }
      const vProb = {
        ...prob, C: 3, P: teamP, ownChefs: coupledChefs,
        chefCountDep: new Uint8Array([chefCountDep[c0], chefCountDep[c1], chefCountDep[c2]]),
        exactSinglePrice: (k, r, q) => {
          if (!chefCountDep[team[k]]) return teamP[k * R + r];
          const cr = calRecipesCache[r];
          cr.count = q;
          return calSinglePriceEnhanced(calculator, coupledChefs[k], cr);
        },
      };

      const chefs9 = new Int32Array([0, 0, 0, 1, 1, 1, 2, 2, 2]);
      const qty9 = new Int32Array(9);
      let rec9 = Int32Array.from(initRecs);

      // Helper: build fresh 9 recipes tailored directly to this team's coupled prices + limits! (~0.15ms!)
      const construct9ForTeam = (pMat, xifengBonusPerChef) => {
        const remMat = Int32Array.from(prob.materials);
        const usedR = new Uint8Array(R);
        const slotCnt = [0, 0, 0];
        const out = new Int32Array(9);
        // Pre-rank top 70 recipes per chef slot
        const topLists = [0, 1, 2].map(k => {
          const arr = [];
          const xBon = xifengBonusPerChef ? xifengBonusPerChef[k] : 0;
          for (let r = 0; r < R; r++) {
            const sp = pMat[k * R + r];
            if (sp <= 0) continue;
            const estLim = Math.min(prob.recipeBaseCap[r] + xBon + baseSelfLimitBonus(k, r), 60);
            arr.push({ r, est: sp * estLim });
          }
          arr.sort((a, b) => b.est - a.est);
          return arr.slice(0, 70);
        });
        for (let step = 0; step < 9; step++) {
          let bestVal = -1, bK = -1, bR = -1, bQ = 0;
          for (let k = 0; k < 3; k++) {
            if (slotCnt[k] >= 3) continue;
            const list = topLists[k];
            const red = chefMatRed[k];
            const xBon = xifengBonusPerChef ? xifengBonusPerChef[k] : 0;
            for (let i = 0; i < list.length; i++) {
              const r = list[i].r;
              if (usedR[r]) continue;
              let q = prob.recipeBaseCap[r] + xBon + baseSelfLimitBonus(k, r);
              const ml = matLen[r];
              const base = r * 6;
              for (let j = 0; j < ml; j++) {
                const mId = matIds[base + j];
                const mq = anyMatRed && red[mId] > 0 ? Math.max(1, matQtys[base + j] - red[mId]) : matQtys[base + j];
                const av = (remMat[mId] / mq) | 0;
                if (av < q) { q = av; if (q === 0) break; }
              }
              if (q <= 0) continue;
              const v = pMat[k * R + r] * q;
              if (v > bestVal) { bestVal = v; bK = k; bR = r; bQ = q; }
            }
          }
          if (bR < 0) return null;
          usedR[bR] = 1;
          out[bK * 3 + slotCnt[bK]] = bR;
          slotCnt[bK]++;
          const red = chefMatRed[bK];
          const ml = matLen[bK === -1 ? 0 : bR];
          const base = bR * 6;
          for (let j = 0; j < ml; j++) {
            const mId = matIds[base + j];
            const mq = anyMatRed && red[mId] > 0 ? Math.max(1, matQtys[base + j] - red[mId]) : matQtys[base + j];
            remMat[mId] -= mq * bQ;
          }
        }
        return out;
      };

      const selfLimBonus9 = new Int32Array(9);
      const fillSelfLim = (rArr, extraPerChef) => {
        for (let i = 0; i < 9; i++) {
          const k = (i / 3) | 0;
          selfLimBonus9[i] = baseSelfLimitBonus(k, rArr[i]) + (extraPerChef ? extraPerChef[k] : 0);
        }
      };

      // Compare Stage-0 initRecs vs fresh team-specific 9-recipe construction (both normal & with 席丰陨 limit awareness!)
      const qNodes = fastMode ? 450 : 2000;
      fillSelfLim(rec9, null);
      let sc = optimizeQuantities(vProb, chefs9, rec9, qty9, qNodes, allowPartialQty, matReduceBySlot, selfLimBonus9);
      const re0 = sc > 0 ? bestAssign9To3Chefs(vProb, 0, 1, 2, rec9, qty9) : null;
      if (re0 && re0.score > sc) {
        rec9 = re0.recipes;
        fillSelfLim(rec9, null);
        sc = optimizeQuantities(vProb, chefs9, rec9, qty9, qNodes, allowPartialQty, matReduceBySlot, selfLimBonus9);
      }

      const freshRec = construct9ForTeam(teamP, null);
      if (freshRec) {
        const qFresh = new Int32Array(9);
        fillSelfLim(freshRec, null);
        const scFresh = optimizeQuantities(vProb, chefs9, freshRec, qFresh, qNodes, allowPartialQty, matReduceBySlot, selfLimBonus9);
        if (scFresh > sc) {
          sc = scFresh;
          rec9 = freshRec;
          qty9.set(qFresh);
        }
      }
      // Also test fresh construction assuming green-slot chefs use 席丰陨!
      if (enableDiskAmber && !fastMode) {
        const xHint = chefDisks.map(d => d.greenCnt > 0 ? d.greenCnt * d.maxLevel : 0);
        if (xHint[0] + xHint[1] + xHint[2] > 0) {
          const freshX = construct9ForTeam(teamP, xHint);
          if (freshX) {
            const qFX = new Int32Array(9);
            fillSelfLim(freshX, xHint);
            const scFX = optimizeQuantities(vProb, chefs9, freshX, qFX, 1500, allowPartialQty, matReduceBySlot, selfLimBonus9);
            if (scFX > sc * 1.03) {
              sc = scFX;
              rec9 = freshX;
              qty9.set(qFX);
            }
          }
        }
      }
      if (sc <= 0) return null;

      // 3. Optimize 3-Star Equips (Zero stale cache! Full-system proxy aware of 品级至上 + 遗玉 + 调料!)
      const pickEquips = (curCoupledChefs, curRec9, curQty9, exhaustive = false) => {
        if (!enableEquip) {
          return {
            equips: team.map((ci, k) => ({ id: -1, name: ownChefs[ci].remark || '自带/无厨具', copies: 99, se: curCoupledChefs[k].skillEffect })),
            totalScore: sc,
          };
        }
        const eqList = exhaustive ? equipProtos : fastEquipPool;
        const calR9 = Array.from({ length: 9 }, (_, i) => new CalRecipe(activeRecipes[curRec9[i]], curQty9[i]));
        const top3 = [[], [], []];
        for (let k = 0; k < 3; k++) {
          const baseC = curCoupledChefs[k];
          const dLv = chefDisks[k].maxLevel + chefDisks[k].extraLv;
          const ri0 = curRec9[k * 3], ri1 = curRec9[k * 3 + 1], ri2 = curRec9[k * 3 + 2];
          const r0 = calR9[k * 3], r1 = calR9[k * 3 + 1], r2 = calR9[k * 3 + 2];
          const q0 = curQty9[k * 3], q1 = curQty9[k * 3 + 1], q2 = curQty9[k * 3 + 2];
          const baseS = calFullProxySinglePrice(baseC, r0, ri0, dLv) * q0
            + calFullProxySinglePrice(baseC, r1, ri1, dLv) * q1
            + calFullProxySinglePrice(baseC, r2, ri2, dLv) * q2;
          const best = [{ id: -1, name: '无厨具', score: baseS, copies: 99, se: baseC.skillEffect }];
          for (let eIdx = 0; eIdx < eqList.length; eIdx++) {
            const ep = eqList[eIdx];
            const se = cloneSkillEffect(baseC.skillEffect);
            const eqMult = baseC.equipMult || (baseC.doubleEquip ? 2 : 1);
            for (let j = 0; j < ep.effects.length; j++) {
              applyEquipEffectScaled(se, ep.effects[j], null, baseC, eqMult);
            }
            const tc = { ...baseC, skillEffect: se };
            const p0 = calFullProxySinglePrice(tc, r0, ri0, dLv); if (p0 <= 0) continue;
            const p1 = calFullProxySinglePrice(tc, r1, ri1, dLv); if (p1 <= 0) continue;
            const p2 = calFullProxySinglePrice(tc, r2, ri2, dLv); if (p2 <= 0) continue;
            const s = p0 * q0 + p1 * q1 + p2 * q2;
            if (s > best[best.length - 1].score || best.length < 3) {
              best.push({ id: ep.id, name: ep.name, score: s, copies: uniqueEquip ? ep.count : 99, se });
              best.sort((a, b) => b.score - a.score);
              if (best.length > 3) best.length = 3;
            }
          }
          top3[k] = best;
        }
        let bestTot = -1, bestCh = null;
        for (const a of top3[0]) {
          for (const b of top3[1]) {
            if (uniqueEquip && a.id >= 0 && b.id === a.id && a.copies < 2) continue;
            for (const c of top3[2]) {
              if (uniqueEquip && c.id >= 0) {
                const used = (c.id === a.id ? 1 : 0) + (c.id === b.id ? 1 : 0) + 1;
                if (used > c.copies) continue;
              }
              const tot = a.score + b.score + c.score;
              if (tot > bestTot) { bestTot = tot; bestCh = [a, b, c]; }
            }
          }
        }
        return { equips: bestCh, totalScore: bestTot };
      };

      let eqRes = pickEquips(coupledChefs, rec9, qty9, !fastMode);
      if (!eqRes.equips) return null;

      // Helper: Full-system-aware 1-recipe swap + 9-dish re-assignment (aware of 品级至上 + 遗玉 + 调料 + 席丰陨!)
      const runFullRecipeSwap = (curChefs, curRec9, curQty9, extraLimPerChef, maxPasses = 2) => {
        const eqP = new Int32Array(3 * R);
        for (let r = 0; r < R; r++) {
          const calR = calRecipesCache[r];
          calR.count = maxLimit[r];
          for (let k = 0; k < 3; k++) {
            const dLv = chefDisks[k].maxLevel + chefDisks[k].extraLv;
            eqP[k * R + r] = calFullProxySinglePrice(curChefs[k], calR, r, dLv);
          }
        }
        const eqProb = {
          ...vProb, P: eqP, ownChefs: curChefs,
          exactSinglePrice: (k, r, q) => {
            if (!chefCountDep[team[k]]) return eqP[k * R + r];
            const cr = calRecipesCache[r];
            cr.count = q;
            return calFullProxySinglePrice(curChefs[k], cr, r, chefDisks[k].maxLevel + chefDisks[k].extraLv);
          },
        };
        fillSelfLim(curRec9, extraLimPerChef);
        let eqScore = optimizeQuantities(eqProb, chefs9, curRec9, curQty9, 2500, allowPartialQty, matReduceBySlot, selfLimBonus9);
        if (eqScore <= 0) return eqScore;

        const inSet = new Uint8Array(R);
        for (let i = 0; i < 9; i++) inSet[curRec9[i]] = 1;
        const eqRanked = [0, 1, 2].map(k => {
          const xBon = extraLimPerChef ? extraLimPerChef[k] : 0;
          const list = [];
          for (let r = 0; r < R; r++) {
            const sp = eqP[k * R + r];
            if (sp > 0) list.push({ r, g: sp * (maxLimit[r] + xBon) });
          }
          list.sort((a, b) => b.g - a.g);
          return list;
        });
        const qTmp = new Int32Array(9);
        for (let pass = 0; pass < maxPasses; pass++) {
          let imp = false;
          for (let slot = 0; slot < 9; slot++) {
            const k = (slot / 3) | 0;
            const list = eqRanked[k];
            const oldR = curRec9[slot];
            const lim = Math.min(list.length, 75);
            let bestR = -1, bestSc = eqScore;
            inSet[oldR] = 0;
            for (let idx = 0; idx < lim; idx++) {
              const cr = list[idx].r;
              if (inSet[cr]) continue;
              curRec9[slot] = cr;
              fillSelfLim(curRec9, extraLimPerChef);
              if (!anyMatRed && selfLimBonus9[slot] === 0 && !fastCanBeatTarget(eqProb, chefs9, curRec9, bestSc)) continue;
              const s = optimizeQuantities(eqProb, chefs9, curRec9, qTmp, 1500, allowPartialQty, matReduceBySlot, selfLimBonus9);
              if (s > bestSc) { bestSc = s; bestR = cr; }
            }
            if (bestR >= 0) {
              curRec9[slot] = bestR;
              inSet[bestR] = 1;
              fillSelfLim(curRec9, extraLimPerChef);
              eqScore = optimizeQuantities(eqProb, chefs9, curRec9, curQty9, 2500, allowPartialQty, matReduceBySlot, selfLimBonus9);
              imp = true;
            } else {
              curRec9[slot] = oldR;
              inSet[oldR] = 1;
            }
          }
          // Try optimal 9-dish re-assignment across the 3 chefs!
          const re = bestAssign9To3Chefs(eqProb, 0, 1, 2, curRec9, curQty9);
          if (re && re.score > eqScore) {
            curRec9.set(re.recipes);
            fillSelfLim(curRec9, extraLimPerChef);
            const s2 = optimizeQuantities(eqProb, chefs9, curRec9, curQty9, 2500, allowPartialQty, matReduceBySlot, selfLimBonus9);
            if (s2 > eqScore) { eqScore = s2; imp = true; }
          }
          if (!imp) break;
        }

        // Bottleneck 2-Opt Swap (deep polish): simultaneously swap pairs of dishes sharing scarce/bottleneck ingredients!
        // Breaks 1-opt local optima where freeing a scarce ingredient requires replacing 2 dishes together.
        const usedMat = new Int32Array(47);
        for (let i = 0; i < 9; i++) {
          const r = curRec9[i];
          const ml = matLen[r];
          const base = r * 6;
          const red = matReduceBySlot ? matReduceBySlot[i] : null;
          for (let j = 0; j < ml; j++) {
            const mId = matIds[base + j];
            const mq = red && red[mId] > 0 ? Math.max(1, matQtys[base + j] - red[mId]) : matQtys[base + j];
            usedMat[mId] += mq * curQty9[i];
          }
        }
        const scarceMat = new Uint8Array(47);
        for (let m = 1; m < 47; m++) {
          if (prob.materials[m] > 0 && usedMat[m] >= prob.materials[m] * 0.72) scarceMat[m] = 1;
        }
        const slotScarceMask = new Array(9);
        const bottleneckSlots = [];
        for (let i = 0; i < 9; i++) {
          const r = curRec9[i];
          const ml = matLen[r];
          const base = r * 6;
          const sSet = [];
          for (let j = 0; j < ml; j++) {
            const mId = matIds[base + j];
            if (scarceMat[mId]) sSet.push(mId);
          }
          slotScarceMask[i] = sSet;
          if (sSet.length > 0) bottleneckSlots.push(i);
        }
        if (bottleneckSlots.length >= 2) {
          const pairs = [];
          for (let a = 0; a < bottleneckSlots.length; a++) {
            for (let b = a + 1; b < bottleneckSlots.length; b++) {
              const s1 = bottleneckSlots[a], s2 = bottleneckSlots[b];
              let share = false;
              for (const m1 of slotScarceMask[s1]) {
                if (slotScarceMask[s2].includes(m1)) { share = true; break; }
              }
              if (share) pairs.push([s1, s2]);
            }
          }
          // Cap to top 8 bottleneck pairs (fast & high-impact: ~3ms per team!)
          const maxPairs = Math.min(pairs.length, 8);
          for (let pi = 0; pi < maxPairs; pi++) {
            const [s1, s2] = pairs[pi];
            const k1 = (s1 / 3) | 0, k2 = (s2 / 3) | 0;
            const list1 = eqRanked[k1], list2 = eqRanked[k2];
            const lim1 = Math.min(list1.length, 15), lim2 = Math.min(list2.length, 15);
            const old1 = curRec9[s1], old2 = curRec9[s2];
            inSet[old1] = 0; inSet[old2] = 0;
            let bestR1 = -1, bestR2 = -1, bestSc = eqScore;
            for (let i1 = 0; i1 < lim1; i1++) {
              const r1 = list1[i1].r;
              if (inSet[r1]) continue;
              curRec9[s1] = r1;
              for (let i2 = 0; i2 < lim2; i2++) {
                const r2 = list2[i2].r;
                if (r2 === r1 || inSet[r2]) continue;
                curRec9[s2] = r2;
                fillSelfLim(curRec9, extraLimPerChef);
                if (!anyMatRed && selfLimBonus9[s1] === 0 && selfLimBonus9[s2] === 0 && !fastCanBeatTarget(eqProb, chefs9, curRec9, bestSc)) continue;
                const sc2 = optimizeQuantities(eqProb, chefs9, curRec9, qTmp, 900, allowPartialQty, matReduceBySlot, selfLimBonus9);
                if (sc2 > bestSc) { bestSc = sc2; bestR1 = r1; bestR2 = r2; }
              }
            }
            if (bestR1 >= 0 && bestR2 >= 0) {
              curRec9[s1] = bestR1; curRec9[s2] = bestR2;
              inSet[bestR1] = 1; inSet[bestR2] = 1;
              fillSelfLim(curRec9, extraLimPerChef);
              eqScore = optimizeQuantities(eqProb, chefs9, curRec9, curQty9, 2500, allowPartialQty, matReduceBySlot, selfLimBonus9);
              const re2 = bestAssign9To3Chefs(eqProb, 0, 1, 2, curRec9, curQty9);
              if (re2 && re2.score > eqScore) {
                curRec9.set(re2.recipes);
                fillSelfLim(curRec9, extraLimPerChef);
                const sRe = optimizeQuantities(eqProb, chefs9, curRec9, curQty9, 2500, allowPartialQty, matReduceBySlot, selfLimBonus9);
                if (sRe > eqScore) eqScore = sRe;
              }
            } else {
              curRec9[s1] = old1; curRec9[s2] = old2;
              inSet[old1] = 1; inSet[old2] = 1;
            }
          }
        }
        return eqScore;
      };

      // 4. Full-system-aware 1-recipe swap pass (before 席丰陨, AND again after 席丰陨 if !fastMode!)
      if (!fastMode) {
        const equippedChefs = team.map((ci, k) => ({ ...coupledChefs[k], skillEffect: eqRes.equips[k].se }));
        // Include optimistic 1-stone 席丰陨 hint for green/wild chefs during swap so recipes that benefit from +5/+7份 are picked!
        const xHintSwap = enableDiskAmber ? chefDisks.map(d => (d.greenCnt > 0 ? d.greenCnt : 1) * (d.maxLevel + d.extraLv)) : null;
        const recWithHint = Int32Array.from(rec9);
        const qtyWithHint = Int32Array.from(qty9);
        runFullRecipeSwap(equippedChefs, rec9, qty9, null, 2);
        if (xHintSwap) {
          const scHint = runFullRecipeSwap(equippedChefs, recWithHint, qtyWithHint, xHintSwap, 2);
          // Re-check both rec9 and recWithHint via exact disk+condiment below if different!
          let diff = false;
          for (let i = 0; i < 9; i++) if (recWithHint[i] !== rec9[i]) { diff = true; break; }
          if (diff && scHint > 0) {
            // Keep whichever gives higher true score after exact disk+席丰陨!
            // Store recWithHint to compare in step 5
            eqRes._altRec9 = recWithHint;
          }
        }
        eqRes = Object.assign(pickEquips(coupledChefs, rec9, qty9, true), { _altRec9: eqRes._altRec9 });
      }

      // STRICT VERIFICATION of conditional auras (PerRank by conditionValue, SameSkill popcount, PerSkill 6-axis)
      const countCondTriggers = (curRec9, curQty9, chefsToCheck) => {
        const actualPerRank = [[0, 0, 0, 0, 0, 0], [0, 0, 0, 0, 0, 0], [0, 0, 0, 0, 0, 0]];
        const actualSameSkill = [0, 0, 0];
        const actualSkillCnt = [0, 0, 0, 0, 0, 0];
        for (let k = 0; k < 3; k++) {
          let commonMask = 0b111111;
          for (let j = 0; j < 3; j++) {
            const rec = activeRecipes[curRec9[k * 3 + j]];
            const m = (rec.bake > 0 ? 1 : 0) | (rec.boil > 0 ? 2 : 0) | (rec.stirfry > 0 ? 4 : 0)
              | (rec.knife > 0 ? 8 : 0) | (rec.fry > 0 ? 16 : 0) | (rec.steam > 0 ? 32 : 0);
            for (let a = 0; a < 6; a++) {
              if (m & (1 << a)) actualSkillCnt[a]++;
            }
            commonMask &= m;
            const ratio = calculator.qualityRatioNoEquip(chefsToCheck[k], chefsToCheck[k].skillEffect, new CalRecipe(rec, curQty9[k * 3 + j]));
            for (let t = 1; t <= ratio; t++) actualPerRank[k][t]++;
          }
          let bits = 0;
          for (let a = 0; a < 6; a++) if (commonMask & (1 << a)) bits++;
          actualSameSkill[k] = bits;
        }
        return { actualPerRank, actualSameSkill, actualSkillCnt };
      };

      const verifyAndRebuildAuras = (curRec9, curQty9, curEqRes) => {
        if (!hasAnyCondAura) return { cChefs: coupledChefs, eRes: curEqRes };
        const tmpEqChefs = team.map((ci, k) => ({ ...coupledChefs[k], skillEffect: curEqRes.equips[k].se }));
        const { actualPerRank, actualSameSkill, actualSkillCnt } = countCondTriggers(curRec9, curQty9, tmpEqChefs);
        const cChefs = buildCoupledChefs(actualPerRank, actualSameSkill, actualSkillCnt);
        const eRes = pickEquips(cChefs, curRec9, curQty9, !fastMode);
        return { cChefs, eRes };
      };

      const altRec9Candidate = eqRes._altRec9 || null;
      const vMain = verifyAndRebuildAuras(rec9, qty9, eqRes);
      if (!vMain.eRes.equips) return null;
      coupledChefs = vMain.cChefs;
      eqRes = vMain.eRes;

      const evalFinalFromRecipes = (targetRec9, targetCoupled, targetEqRes) => {
        const fEqChefs = team.map((ci, k) => ({ ...targetCoupled[k], skillEffect: targetEqRes.equips[k].se }));
        const tQty9 = new Int32Array(9);
        const eqProbF = {
          ...vProb, ownChefs: fEqChefs,
          exactSinglePrice: (kk, rr, qq) => calSinglePriceEnhanced(calculator, fEqChefs[kk], new CalRecipe(activeRecipes[rr], qq)),
        };
        fillSelfLim(targetRec9, null);
        const baseQSc = optimizeQuantities(eqProbF, chefs9, targetRec9, tQty9, fastMode ? 1200 : 3000, allowPartialQty, matReduceBySlot, selfLimBonus9);
        if (baseQSc <= 0) return null;

        let dResOut = [null, null, null];
        let sAfterDisk = baseQSc;
        const bs9Out = new Float64Array(9);
        let usedX = [0, 0, 0];
        let usedSuit = [null, null, null];

        if (enableDiskAmber) {
          const evalDiskCfg = (testQ, xByC, sByC = null) => {
            let tot = 0;
            const dRes = [null, null, null];
            const bs9 = new Float64Array(9);
            for (let k = 0; k < 3; k++) {
              const { maxLevel, info, extraLv } = chefDisks[k];
              const recObjs3 = [activeRecipes[targetRec9[k * 3]], activeRecipes[targetRec9[k * 3 + 1]], activeRecipes[targetRec9[k * 3 + 2]]];
              const q3 = [testQ[k * 3], testQ[k * 3 + 1], testQ[k * 3 + 2]];
              const xCnt = xByC[k];
              let adjInfo = info.slice();
              let includeWild = true;
              if (xCnt > 0) {
                let rem = xCnt;
                adjInfo = adjInfo.filter(col => { if (col === 2 && rem > 0) { rem--; return false; } return true; });
                if (rem > 0) { includeWild = false; rem--; }
              }
              const dr = optimizeDiskForSingleChef(calculator, fEqChefs[k], adjInfo, maxLevel, recObjs3, q3, amberCatalog, includeWild, sByC ? sByC[k] : null, extraLv);
              if (!dr) return null;
              if (xCnt > 0) {
                const perStoneBonus = dr.effLv;
                for (let x = 0; x < xCnt; x++) {
                  dr.ambers.push(`席丰陨(+${perStoneBonus}份)`);
                  dr.slots.push(x < chefDisks[k].greenCnt ? 2 : 0);
                }
              }
              dRes[k] = dr;
              tot += dr.totalScore;
              bs9[k * 3] = dr.baseScores3[0];
              bs9[k * 3 + 1] = dr.baseScores3[1];
              bs9[k * 3 + 2] = dr.baseScores3[2];
            }
            return { tot, dRes, bs9, qty9: Int32Array.from(testQ) };
          };

          let bestPack = evalDiskCfg(tQty9, [0, 0, 0], null);
          const curX = [0, 0, 0];
          const curSuit = [null, null, null];
          const rounds = fastMode ? 1 : 2;
          for (let r = 0; r < rounds; r++) {
            let changed = false;
            for (let k = 0; k < 3; k++) {
              const maxX = chefDisks[k].maxXifeng;
              const xVals = fastMode
                ? (chefDisks[k].greenCnt > 0 ? [0, chefDisks[k].greenCnt] : [0, 1])
                : Array.from({ length: maxX + 1 }, (_, xi) => xi);
              for (const x of xVals) {
                const suitChoices = x === 0 ? [null] : (fastMode && chefDisks[k].greenCnt === 0 ? ['rank'] : ['rank', 'enhance']);
                for (const sChoice of suitChoices) {
                  if (x === curX[k] && sChoice === curSuit[k]) continue;
                  const testX = curX.slice(); testX[k] = x;
                  const testSuit = curSuit.slice(); testSuit[k] = sChoice;
                  const bonusPerChef = [0, 1, 2].map(kk => {
                    const effLv = chefDisks[kk].maxLevel + chefDisks[kk].extraLv + (testSuit[kk] === 'enhance' ? 2 : 0);
                    return testX[kk] * effLv;
                  });
                  fillSelfLim(targetRec9, bonusPerChef);
                  const qTest = new Int32Array(9);
                  const qSc = optimizeQuantities(eqProbF, chefs9, targetRec9, qTest, fastMode ? 400 : 2500, allowPartialQty, matReduceBySlot, selfLimBonus9);
                  if (qSc > 0) {
                    const pack = evalDiskCfg(qTest, testX, testSuit);
                    if (pack && (!bestPack || pack.tot > bestPack.tot)) {
                      bestPack = pack;
                      curX[k] = x;
                      curSuit[k] = sChoice;
                      changed = true;
                    }
                  }
                }
              }
            }
            if (!changed) break;
          }
          if (bestPack) {
            sAfterDisk = bestPack.tot;
            dResOut = bestPack.dRes;
            bs9Out.set(bestPack.bs9);
            tQty9.set(bestPack.qty9);
            usedX = curX;
            usedSuit = curSuit;
          }
        } else {
          for (let i = 0; i < 9; i++) {
            const k = (i / 3) | 0;
            const calR = new CalRecipe(activeRecipes[targetRec9[i]], tQty9[i]);
            const qAdd = calculator.qualityAddNoEquip(fEqChefs[k], fEqChefs[k].skillEffect, calR);
            bs9Out[i] = getEffectiveBasePrice(calculator, fEqChefs[k], calR, qAdd) * tQty9[i];
          }
        }

        // PerRank post-disk fixed-point closure (includes 全技法 suit & red skill% ambers)
        if (enableDiskAmber && hasAnyPerRank && dResOut[0] && dResOut[1] && dResOut[2]) {
          let prePr = countCondTriggers(targetRec9, tQty9, fEqChefs);
          for (let fp = 0; fp < 2; fp++) {
            const postChefs = [dResOut[0].finalChef, dResOut[1].finalChef, dResOut[2].finalChef];
            const postPr = countCondTriggers(targetRec9, tQty9, postChefs);
            let prChanged = false;
            for (let k = 0; k < 3; k++) {
              for (let t = 1; t <= 5; t++) {
                if (postPr.actualPerRank[k][t] !== prePr.actualPerRank[k][t]) { prChanged = true; break; }
              }
            }
            if (!prChanged) break;
            prePr = postPr;
            const rebuiltCoupled = buildCoupledChefs(postPr.actualPerRank, postPr.actualSameSkill, postPr.actualSkillCnt);
            for (let k = 0; k < 3; k++) {
              const eqId = targetEqRes.equips[k].id;
              const se = cloneSkillEffect(rebuiltCoupled[k].skillEffect);
              if (enableEquip && eqId >= 0) {
                const ep = equipProtos.find(e => e.id === eqId);
                if (ep) {
                  const eqMult = rebuiltCoupled[k].equipMult || (rebuiltCoupled[k].doubleEquip ? 2 : 1);
                  for (let j = 0; j < ep.effects.length; j++) applyEquipEffectScaled(se, ep.effects[j], null, rebuiltCoupled[k], eqMult);
                }
              }
              fEqChefs[k] = { ...rebuiltCoupled[k], skillEffect: se };
            }
            let tot = 0;
            for (let k = 0; k < 3; k++) {
              const { maxLevel, info, extraLv } = chefDisks[k];
              const recObjs3 = [activeRecipes[targetRec9[k * 3]], activeRecipes[targetRec9[k * 3 + 1]], activeRecipes[targetRec9[k * 3 + 2]]];
              const q3 = [tQty9[k * 3], tQty9[k * 3 + 1], tQty9[k * 3 + 2]];
              const xCnt = usedX[k];
              let adjInfo = info.slice();
              let includeWild = true;
              if (xCnt > 0) {
                let rem = xCnt;
                adjInfo = adjInfo.filter(col => { if (col === 2 && rem > 0) { rem--; return false; } return true; });
                if (rem > 0) { includeWild = false; rem--; }
              }
              const dr = optimizeDiskForSingleChef(calculator, fEqChefs[k], adjInfo, maxLevel, recObjs3, q3, amberCatalog, includeWild, usedSuit[k], extraLv);
              if (!dr) return null;
              if (xCnt > 0) {
                for (let x = 0; x < xCnt; x++) {
                  dr.ambers.push(`席丰陨(+${dr.effLv}份)`);
                  dr.slots.push(x < chefDisks[k].greenCnt ? 2 : 0);
                }
              }
              dResOut[k] = dr;
              tot += dr.totalScore;
              bs9Out[k * 3] = dr.baseScores3[0];
              bs9Out[k * 3 + 1] = dr.baseScores3[1];
              bs9Out[k * 3 + 2] = dr.baseScores3[2];
            }
            sAfterDisk = tot;
          }
        }

        // 6. 3-Star Condiments: STRICTLY 1 condiment per chef, exact buff-layer ceil scoring!
        let cGainTot = 0;
        const chConds = new Array(9).fill('');
        const chefCondiments = ['', '', ''];
        const cGains9 = new Int32Array(9);
        if (enableCondiment && condimentData && condimentData.K > 0) {
          const { K, bonus, conds } = condimentData;
          const topKConds = [[], [], []];
          for (let k = 0; k < 3; k++) {
            const r0 = targetRec9[k * 3], r1 = targetRec9[k * 3 + 1], r2 = targetRec9[k * 3 + 2];
            const bs0 = bs9Out[k * 3], bs1 = bs9Out[k * 3 + 1], bs2 = bs9Out[k * 3 + 2];
            const approxTop = [{ cid: -1, gain: 0 }];
            for (let cid = 0; cid < K; cid++) {
              const off = cid * R;
              const gSum = bs0 * bonus[off + r0] + bs1 * bonus[off + r1] + bs2 * bonus[off + r2];
              if (gSum > approxTop[approxTop.length - 1].gain || approxTop.length < 5) {
                approxTop.push({ cid, gain: gSum });
                approxTop.sort((a, b) => b.gain - a.gain);
                if (approxTop.length > 5) approxTop.length = 5;
              }
            }
            const dr = dResOut[k];
            const chefForCond = dr ? dr.finalChef : fEqChefs[k];
            const ambPct3 = dr ? dr.amberPct3 : [0, 0, 0];
            const pre3 = [0, 1, 2].map(j => {
              const idx = k * 3 + j;
              return dr ? dr.dishTotals3[j] : calSinglePriceEnhanced(calculator, chefForCond, new CalRecipe(activeRecipes[targetRec9[idx]], tQty9[idx])) * tQty9[idx];
            });
            const exactList = approxTop.map(({ cid }) => {
              if (cid < 0) return { cid: -1, gain: 0, g: [0, 0, 0] };
              const off = cid * R;
              const g = [0, 0, 0];
              let sum = 0;
              for (let j = 0; j < 3; j++) {
                const idx = k * 3 + j;
                const r = targetRec9[idx];
                const q = tQty9[idx];
                const cb = bonus[off + r];
                if (cb > 0) {
                  const spFinal = calSinglePriceEnhanced(calculator, chefForCond, new CalRecipe(activeRecipes[r], q), ambPct3[j] + cb);
                  const diff = spFinal * q - pre3[j];
                  if (diff > 0) { g[j] = diff; sum += diff; }
                }
              }
              return { cid, gain: sum, g };
            });
            exactList.sort((a, b) => b.gain - a.gain);
            topKConds[k] = exactList;
          }
          let chosen3 = [topKConds[0][0], topKConds[1][0], topKConds[2][0]];
          if (uniqueCondiment) {
            let bestSum = -1;
            for (const a of topKConds[0]) {
              for (const b of topKConds[1]) {
                if (a.cid >= 0 && b.cid === a.cid) continue;
                for (const c of topKConds[2]) {
                  if (c.cid >= 0 && (c.cid === a.cid || c.cid === b.cid)) continue;
                  const s = a.gain + b.gain + c.gain;
                  if (s > bestSum) { bestSum = s; chosen3 = [a, b, c]; }
                }
              }
            }
          }
          for (let k = 0; k < 3; k++) {
            const pick = chosen3[k];
            if (!pick || pick.cid < 0) continue;
            const cName = conds[pick.cid].name;
            chefCondiments[k] = cName;
            for (let j = 0; j < 3; j++) {
              const gInt = pick.g[j];
              if (gInt > 0) {
                cGains9[k * 3 + j] = gInt;
                chConds[k * 3 + j] = cName;
                cGainTot += gInt;
              }
            }
          }
        }

        return {
          grandTotal: sAfterDisk + cGainTot,
          scoreAfterDisk: sAfterDisk,
          scoreAfterEquip: baseQSc,
          condimentGain: cGainTot,
          team,
          rec9: Int32Array.from(targetRec9),
          qty9: Int32Array.from(tQty9),
          equips: targetEqRes.equips.map(e => e.name),
          finalEqChefs: fEqChefs,
          diskResults: dResOut,
          chefCondiments,
          chosenCondiments: chConds,
          condGains9: cGains9,
          auraBadges: team.map(ci => specialCache[ci].auraDesc),
          usedX,
          usedSuit,
        };
      };

      let bestEval = evalFinalFromRecipes(rec9, coupledChefs, eqRes);
      if (altRec9Candidate && !fastMode) {
        const altQty = new Int32Array(9);
        const altEq0 = pickEquips(coupledChefs, altRec9Candidate, qty9, true);
        if (altEq0.equips) {
          const vAlt = verifyAndRebuildAuras(altRec9Candidate, qty9, altEq0);
          if (vAlt.eRes.equips) {
            const altEval = evalFinalFromRecipes(altRec9Candidate, vAlt.cChefs, vAlt.eRes);
            if (altEval && (!bestEval || altEval.grandTotal > bestEval.grandTotal)) {
              bestEval = altEval;
              coupledChefs = vAlt.cChefs;
              eqRes = vAlt.eRes;
            }
          }
        }
      }
      // Second-pass joint polish in !fastMode: given the discovered 席丰陨 counts, run 1 more recipe swap + equip re-pick!
      if (bestEval && !fastMode && enableDiskAmber && (bestEval.usedX[0] + bestEval.usedX[1] + bestEval.usedX[2] > 0)) {
        const activeBonus = [0, 1, 2].map(kk => {
          const effLv = chefDisks[kk].maxLevel + chefDisks[kk].extraLv + (bestEval.usedSuit[kk] === 'enhance' ? 2 : 0);
          return bestEval.usedX[kk] * effLv;
        });
        const recP2 = Int32Array.from(bestEval.rec9);
        const qtyP2 = Int32Array.from(bestEval.qty9);
        runFullRecipeSwap(bestEval.finalEqChefs, recP2, qtyP2, activeBonus, 2);
        const eqP2 = pickEquips(coupledChefs, recP2, qtyP2, true);
        if (eqP2.equips) {
          const vP2 = verifyAndRebuildAuras(recP2, qtyP2, eqP2);
          if (vP2.eRes.equips) {
            const evalP2 = evalFinalFromRecipes(recP2, vP2.cChefs, vP2.eRes);
            if (evalP2 && evalP2.grandTotal > bestEval.grandTotal) bestEval = evalP2;
          }
        }
      }

      return bestEval;
    };

    // Candidate aura / PerRank / SameSkill / MaterialReduce / doubleEquip / Rank-BasicPrice chefs!
    const specialChefs = [];
    for (let c = 0; c < C; c++) {
      const sc = specialCache[c];
      if (!sc) continue;
      const ch = ownChefs[c];
      const hasUsefulAura = sc.partials.some(ef => !IGNORED_EFFECT_TYPES.has(ef.type) && ef.type !== 'Gold_Gain')
        || sc.nexts.length > 0
        || sc.perRanks.length > 0
        || sc.sameSkills.length > 0
        || sc.perSkills.length > 0;
      const isPowerChef = ch.doubleEquip || (ch.amberLevelBonus > 0)
        || (ch.skillEffect.baseExcessRank && ch.skillEffect.baseExcessRank.length > 0)
        || (ch.skillEffect.selfMaxEquipLimit && ch.skillEffect.selfMaxEquipLimit[5] > 0);
      if (hasUsefulAura || sc.hasMatReduce || isPowerChef) specialChefs.push(c);
    }

    // Build contest-driven axis map & ranked expandChefs ONCE
    const axisMap = {
      Bake: [], Boil: [], Stirfry: [], Knife: [], Fry: [], Steam: [],
      Salty: [], Sweet: [], Tasty: [], Spicy: [], Sour: [], Bitter: [],
      Generic: [],
    };
    const axisWeight = {};
    for (const k of Object.keys(axisMap)) axisWeight[k] = 0;
    const chefPowerScore = new Float64Array(C);

    if (anyCoupledSystem && enableFullAuras) {
      const topRecOrder = Array.from({ length: R }, (_, r) => {
        const rec = activeRecipes[r];
        const eff = calculator.recipeReward[rec.recipeId] || 0;
        return { r, w: rec.price * Math.max(0.2, 2 + eff) * maxLimit[r] };
      }).sort((a, b) => b.w - a.w).slice(0, 80);

      for (const { r, w } of topRecOrder) {
        const rec = activeRecipes[r];
        if (rec.bake > 0) axisWeight.Bake += w;
        if (rec.boil > 0) axisWeight.Boil += w;
        if (rec.stirfry > 0) axisWeight.Stirfry += w;
        if (rec.knife > 0) axisWeight.Knife += w;
        if (rec.fry > 0) axisWeight.Fry += w;
        if (rec.steam > 0) axisWeight.Steam += w;
        if (rec.condiment && axisWeight[rec.condiment] !== undefined) axisWeight[rec.condiment] += w;
      }

      const totalAxisWeight = Object.values(axisWeight).reduce((a, b) => a + b, 0) / 6 || 1e6;
      for (let i = 0; i < specialChefs.length; i++) {
        const c = specialChefs[i];
        const sc = specialCache[c];
        const ch = ownChefs[c];
        const allEffs = [...sc.partials, ...sc.perRanks, ...sc.sameSkills, ...sc.perSkills, ...sc.nexts];
        let maxW = 0;
        for (const ef of allEffs) {
          if (ef.value <= 0) continue;
          const mult = ef.conditionType === 'PerRank' ? 3 : ef.conditionType === 'PerSkill' ? 6 : 1;
          const strength = ef.value * mult * (ef.type.startsWith('BasicPrice') ? 2.5 : 1.0);
          let matched = false;
          for (const ax of ['Bake', 'Boil', 'Stirfry', 'Knife', 'Fry', 'Steam', 'Salty', 'Sweet', 'Tasty', 'Spicy', 'Sour', 'Bitter']) {
            if (ef.type.endsWith(ax)) {
              axisMap[ax].push({ c, str: strength });
              maxW += strength * (axisWeight[ax] || totalAxisWeight * 0.2);
              matched = true;
            }
          }
          if (!matched) {
            axisMap.Generic.push({ c, str: strength });
            maxW += strength * totalAxisWeight * 1.4;
          }
        }
        if (sc.hasMatReduce) {
          axisMap.Generic.push({ c, str: 120 });
          maxW += 120 * totalAxisWeight * 1.5;
        }
        if (ch.doubleEquip || ch.amberLevelBonus > 0 || (ch.skillEffect.baseExcessRank && ch.skillEffect.baseExcessRank.length > 0)) {
          axisMap.Generic.push({ c, str: 100 });
          maxW += 100 * totalAxisWeight * 1.4;
        }
        chefPowerScore[c] = maxW + (ch.rarity >= 5 ? totalAxisWeight : 0);
      }

      for (const k of Object.keys(axisMap)) {
        const seen = new Set();
        axisMap[k] = axisMap[k]
          .sort((a, b) => b.str - a.str)
          .filter(x => { if (seen.has(x.c)) return false; seen.add(x.c); return true; })
          .map(x => x.c);
      }
    }

    // Resolve search intensity tier: 0=极速(fast/standard), 1=均衡(balanced/extreme), 2=max
    const searchTier = cfg.searchDepth === 'max'
      ? 2
      : (cfg.searchDepth === 'balanced' || cfg.searchDepth === 'extreme' ? 1 : 0);

    // Top rule-specific Solo-DPS chefs (for max tier so non-aura high-multiplier carries can enter aura-core teams!)
    const topSoloDpsChefs = [];
    if (searchTier >= 2) {
      const soloScores = [];
      for (let c = 0; c < C; c++) {
        let t0 = 0, t1 = 0, t2 = 0;
        const pBase = c * R;
        for (let r = 0; r < R; r++) {
          const v = P[pBase + r] * maxLimit[r];
          if (v > t0) { t2 = t1; t1 = t0; t0 = v; }
          else if (v > t1) { t2 = t1; t1 = v; }
          else if (v > t2) { t2 = v; }
        }
        soloScores.push({ c, sum: t0 + t1 + t2 });
      }
      soloScores.sort((a, b) => b.sum - a.sum);
      for (let i = 0; i < Math.min(45, soloScores.length); i++) {
        if (soloScores[i].sum > 0) topSoloDpsChefs.push(soloScores[i].c);
      }
    }

    // Expanded pool: keep up to 110 (fast/standard), 100% of specialChefs (balanced/extreme),
    // or 100% of specialChefs + Top-45 rule Solo-DPS carries (max)
    const expandMax = searchTier >= 1 ? specialChefs.length : 110;
    const expandChefs = specialChefs
      .slice()
      .sort((a, b) => chefPowerScore[b] - chefPowerScore[a])
      .slice(0, Math.min(specialChefs.length, expandMax));
    if (searchTier >= 2 && topSoloDpsChefs.length > 0) {
      const inExpand = new Set(expandChefs);
      for (let i = 0; i < topSoloDpsChefs.length; i++) {
        const c = topSoloDpsChefs[i];
        if (!inExpand.has(c)) {
          inExpand.add(c);
          expandChefs.push(c);
        }
      }
    }

    // Top-24 contest-weighted chefs for Systematic 2-Chef Synergy Matrix & 2-Chef Champion Swap (max tier)
    const topPairCoreChefs = [];
    if (searchTier >= 2) {
      const seenCore = new Set();
      const addCore = (c) => {
        if (c === undefined || seenCore.has(c)) return;
        seenCore.add(c);
        topPairCoreChefs.push(c);
      };
      // Blend top aura/generic/material-reduce chefs + top solo-DPS carries
      for (let i = 0; i < Math.min(18, expandChefs.length); i++) addCore(expandChefs[i]);
      for (let i = 0; i < Math.min(10, topSoloDpsChefs.length); i++) addCore(topSoloDpsChefs[i]);
      for (let i = 18; i < expandChefs.length && topPairCoreChefs.length < 24; i++) addCore(expandChefs[i]);
      if (topPairCoreChefs.length > 24) topPairCoreChefs.length = 24;
    }

    this._ctx = {
      prob, ownChefs, activeRecipes, calculator, specialCache,
      nakedSkillEffects, equipProtos, compactEquipPool, fastEquipPool,
      amberCatalog, condimentData, diskMap,
      enableFullAuras, enableEquip, enableDiskAmber, enableCondiment, anyCoupledSystem,
      uniqueEquip, uniqueCondiment, allowPartialQty, beamWidth, maxGroupsKeep, lnsRounds,
      searchTier, topSoloDpsChefs, topPairCoreChefs,
      specialChefs, expandChefs, axisMap, axisWeight,
      evaluateFullTeam,
    };
    return this._ctx;
  }

  runStage0And1() {
    const ctx = this.initContext();
    if (!ctx) return null;
    const { prob, beamWidth, maxGroupsKeep, allowPartialQty, lnsRounds, anyCoupledSystem } = ctx;
    const elites = this._runStage0Beam(prob, { beamWidth, maxGroupsKeep, eliteKeep: 16 });
    if (elites.length === 0) return null;
    const baseBest = this._runStage1LNS(prob, elites, { allowPartialQty, lnsRounds });
    return { baseBest, anyCoupledSystem };
  }

  getUnderScreenedReserveChefs() {
    const { ownChefs, specialCache, diskMap } = this._ctx;
    const out = [];
    for (let c = 0; c < ownChefs.length; c++) {
      const sc = specialCache[c];
      const ch = ownChefs[c];
      const d = diskMap ? diskMap.get(ch.disk) : null;
      const greenCnt = d && d.info ? d.info.filter(x => x === 2).length : 0;
      const isUnderScreened =
        (sc && (
          sc.perSkills.length > 0
          || sc.sameSkills.length > 0
          || sc.perRanks.some(e => e.condition === 'Partial')
        ))
        || greenCnt >= 2;
      if (isUnderScreened) out.push(c);
    }
    return out;
  }

  getScanChefList(maxChefs = 0) {
    const { ownChefs, specialCache, prob } = this._ctx;
    const { C, R, P, maxLimit } = prob;
    const soloRev = new Int32Array(C);
    for (let c = 0; c < C; c++) {
      let t0 = 0, t1 = 0, t2 = 0;
      const base = c * R;
      for (let r = 0; r < R; r++) {
        const v = P[base + r] * maxLimit[r];
        if (v > t0) { t2 = t1; t1 = t0; t0 = v; }
        else if (v > t1) { t2 = t1; t1 = v; }
        else if (v > t2) { t2 = v; }
      }
      soloRev[c] = t0 + t1 + t2;
    }
    const outgoing = [];
    const soloOnly = [];
    for (let c = 0; c < C; c++) {
      const sc = specialCache[c];
      const hasOut = sc && (
        sc.partials.length > 0 || sc.nexts.length > 0 || sc.sameSkills.length > 0
        || sc.perSkills.length > 0 || sc.perRanks.some(e => e.condition === 'Partial')
        || sc.partialMatReduce.some(v => v > 0)
      );
      if (hasOut) outgoing.push(c);
      else soloOnly.push(c);
    }
    outgoing.sort((a, b) => soloRev[b] - soloRev[a]);
    soloOnly.sort((a, b) => soloRev[b] - soloRev[a]);
    // Place outgoing-aura chefs FIRST so Rust inner loop hits Fast Path 1/2 maximally!
    const combined = [...outgoing, ...soloOnly];
    return (maxChefs > 0 && combined.length > maxChefs) ? combined.slice(0, maxChefs) : combined;
  }

  mergeExhaustiveScanSeeds(scanResults, baseBest, testedTeams, maxKeep = 1800) {
    if (!scanResults || scanResults.length === 0) return [];
    const baseRecArr = Array.from(baseBest.recipes);
    scanResults.sort((a, b) => (
      b.score - a.score
      || a.team[0] - b.team[0]
      || a.team[1] - b.team[1]
      || a.team[2] - b.team[2]
    ));
    const tasks = [];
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
        if ((pairCounts.get(pk) || 0) >= 4) return false;
      }
      return true;
    };

    const pureQuota = Math.min(1100, maxKeep);
    for (let i = 0; i < scanResults.length && tasks.length < pureQuota; i++) {
      const [c0, c1, c2] = scanResults[i].team;
      if (c0 === c1 || c0 === c2 || c1 === c2) continue;
      const key = this.getTeamKey(c0, c1, c2);
      if (testedTeams.has(key)) continue;
      testedTeams.add(key);
      recordPairs([c0, c1, c2]);
      tasks.push({ team: [c0, c1, c2], rec9: baseRecArr });
    }
    for (let i = 0; i < scanResults.length && tasks.length < maxKeep; i++) {
      const [c0, c1, c2] = scanResults[i].team;
      if (c0 === c1 || c0 === c2 || c1 === c2) continue;
      const key = this.getTeamKey(c0, c1, c2);
      if (testedTeams.has(key) || !isDiverse([c0, c1, c2])) continue;
      testedTeams.add(key);
      recordPairs([c0, c1, c2]);
      tasks.push({ team: [c0, c1, c2], rec9: baseRecArr });
    }
    return tasks;
  }

  /**
   * Channel-2 Strict-Superset Wide Rescue Merge (S_seed_new = S_seed_old ∪ S_wide_extra).
   * Runs strictly AFTER Channel-1 `mergeExhaustiveScanSeeds` and `getArchetypeSeeds`,
   * appending up to `maxExtra` unseen dark-horse teams from the 128-recipe / top8 / full-席丰陨 scan.
   */
  mergeWideRescueSeeds(wideResults, baseBest, testedTeams, maxExtra = 2000) {
    if (!wideResults || wideResults.length === 0 || maxExtra <= 0) return [];
    const baseRecArr = Array.from(baseBest.recipes);
    wideResults.sort((a, b) => (
      b.score - a.score
      || a.team[0] - b.team[0]
      || a.team[1] - b.team[1]
      || a.team[2] - b.team[2]
    ));
    const tasks = [];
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

    const pureQuota = Math.min(Math.ceil(maxExtra * 0.5), maxExtra);
    for (let i = 0; i < wideResults.length && tasks.length < pureQuota; i++) {
      const [c0, c1, c2] = wideResults[i].team;
      if (c0 === c1 || c0 === c2 || c1 === c2) continue;
      const key = this.getTeamKey(c0, c1, c2);
      if (testedTeams.has(key)) continue;
      testedTeams.add(key);
      recordPairs([c0, c1, c2]);
      tasks.push({ team: [c0, c1, c2], rec9: baseRecArr });
    }
    for (let i = 0; i < wideResults.length && tasks.length < maxExtra; i++) {
      const [c0, c1, c2] = wideResults[i].team;
      if (c0 === c1 || c0 === c2 || c1 === c2) continue;
      const key = this.getTeamKey(c0, c1, c2);
      if (testedTeams.has(key) || !isDiverse([c0, c1, c2])) continue;
      testedTeams.add(key);
      recordPairs([c0, c1, c2]);
      tasks.push({ team: [c0, c1, c2], rec9: baseRecArr });
    }
    for (let i = 0; i < wideResults.length && tasks.length < maxExtra; i++) {
      const [c0, c1, c2] = wideResults[i].team;
      if (c0 === c1 || c0 === c2 || c1 === c2) continue;
      const key = this.getTeamKey(c0, c1, c2);
      if (testedTeams.has(key)) continue;
      testedTeams.add(key);
      tasks.push({ team: [c0, c1, c2], rec9: baseRecArr });
    }
    return tasks;
  }

  getTeamKey(c0, c1, c2) {
    const { specialCache } = this._ctx;
    const hasNext = (specialCache[c0]?.nexts.length > 0)
      || (specialCache[c1]?.nexts.length > 0)
      || (specialCache[c2]?.nexts.length > 0);
    return hasNext ? `${c0}>${c1}>${c2}` : [c0, c1, c2].sort((a, b) => a - b).join(',');
  }

  getArchetypeSeeds(baseBest, testedTeams) {
    const ctx = this._ctx;
    const { enableFullAuras, axisMap, axisWeight, searchTier, topSoloDpsChefs, topPairCoreChefs } = ctx;
    const isMax = searchTier >= 2;
    const tasks = [];
    const baseRecArr = Array.from(baseBest.recipes);

    const pushTask = (c0, c1, c2, recs) => {
      if (c0 === c1 || c0 === c2 || c1 === c2) return;
      const key = this.getTeamKey(c0, c1, c2);
      if (testedTeams.has(key)) return;
      testedTeams.add(key);
      tasks.push({ team: [c0, c1, c2], rec9: recs });
    };

    // Stage-0/1 elite seeds
    pushTask(baseBest.chefs[0], baseBest.chefs[1], baseBest.chefs[2], baseRecArr);
    for (const e of (baseBest.elites || []).slice(0, isMax ? 12 : 4)) {
      pushTask(e.chefs[0], e.chefs[1], e.chefs[2], Array.from(e.recipes));
    }

    if (enableFullAuras) {
      const techAxes = ['Bake', 'Boil', 'Stirfry', 'Knife', 'Fry', 'Steam'];
      const flavAxes = ['Salty', 'Sweet', 'Tasty', 'Spicy', 'Sour', 'Bitter']
        .sort((a, b) => axisWeight[b] - axisWeight[a]).slice(0, isMax ? 4 : 3);
      const topFlavChefs = flavAxes.flatMap(ax => axisMap[ax].slice(0, isMax ? 3 : 2));
      const topGenChefs = axisMap.Generic.slice(0, isMax ? 14 : 10);
      const topSolo = isMax ? (topSoloDpsChefs || []).slice(0, 10) : [];

      for (const ax of techAxes) {
        const core = axisMap[ax].slice(0, isMax ? 5 : 4);
        if (core.length >= 2) {
          if (core.length >= 3) pushTask(core[0], core[1], core[2], baseRecArr);
          const partners = [
            ...core.slice(2, isMax ? 5 : 4),
            ...topFlavChefs.slice(0, isMax ? 5 : 3),
            ...topGenChefs.slice(0, isMax ? 10 : 8),
            ...topSolo.slice(0, 4),
          ];
          for (const p of partners) pushTask(core[0], core[1], p, baseRecArr);
        }
        if (core.length >= 1 && topFlavChefs.length >= 1) {
          for (const g of topGenChefs.slice(0, isMax ? 6 : 4)) pushTask(core[0], topFlavChefs[0], g, baseRecArr);
        }
      }
      // Also seed pure top-Generic / MaterialReduce + Flavor cores (e.g. 冬花 + 孔布明 + 露西/小乔)
      if (topGenChefs.length >= 2 && topFlavChefs.length >= 1) {
        const iLim = Math.min(isMax ? 6 : 4, topGenChefs.length);
        const jLim = Math.min(isMax ? 8 : 6, topGenChefs.length);
        for (let i = 0; i < iLim; i++) {
          for (let j = i + 1; j < jLim; j++) {
            pushTask(topGenChefs[i], topGenChefs[j], topFlavChefs[0], baseRecArr);
            if (isMax && topFlavChefs.length >= 2) {
              pushTask(topGenChefs[i], topGenChefs[j], topFlavChefs[1], baseRecArr);
            }
          }
        }
      }
      // Upgrade #4 (Part 1): Systematic 2-Chef Synergy Matrix in max mode!
      // Covers ALL C(20, 2) = 190 top 2-chef pairs with Top-5 complementary 3rd partners so no 2-chef core is missed!
      if (isMax && topPairCoreChefs && topPairCoreChefs.length >= 3) {
        const pairPool = topPairCoreChefs.slice(0, 20);
        const thirdPartners = [];
        const addP = (c) => {
          if (c !== undefined && !thirdPartners.includes(c)) thirdPartners.push(c);
        };
        for (const c of topGenChefs.slice(0, 4)) addP(c);
        for (const c of topFlavChefs.slice(0, 2)) addP(c);
        for (const c of topSolo.slice(0, 2)) addP(c);
        const pLim = thirdPartners.slice(0, 6);
        for (let i = 0; i < pairPool.length; i++) {
          for (let j = i + 1; j < pairPool.length; j++) {
            for (let p = 0; p < pLim.length; p++) {
              pushTask(pairPool[i], pairPool[j], pLim[p], baseRecArr);
            }
          }
        }
      }
    }
    return tasks;
  }

  // Upgrade #4 (Part 2): 2-Chef Simultaneous Swap around Top Champions (max tier only!)
  expandTwoChefNeighbors(champSeeds, testedTeams) {
    const { topPairCoreChefs, specialCache } = this._ctx;
    if (!topPairCoreChefs || topPairCoreChefs.length < 3) return [];
    const pool = topPairCoreChefs.slice(0, 18);
    const tasks = [];
    const seenAnchors = new Set();

    for (let s = 0; s < champSeeds.length; s++) {
      const src = champSeeds[s];
      const baseRecs = Array.from(src.rec9);
      for (let pos = 0; pos < 3; pos++) {
        const anchor = src.team[pos];
        if (seenAnchors.has(anchor)) continue;
        seenAnchors.add(anchor);
        for (let i = 0; i < pool.length; i++) {
          const c1 = pool[i];
          if (c1 === anchor) continue;
          for (let j = i + 1; j < pool.length; j++) {
            const c2 = pool[j];
            if (c2 === anchor) continue;
            const t = [anchor, c1, c2];
            const hasNext = specialCache[t[0]].nexts.length > 0
              || specialCache[t[1]].nexts.length > 0
              || specialCache[t[2]].nexts.length > 0;
            let orders;
            if (hasNext) {
              const nextChefIdx = t.findIndex(ci => specialCache[ci].nexts.length > 0);
              const nc = t[nextChefIdx];
              const others = t.filter((_, idx) => idx !== nextChefIdx);
              orders = [
                [nc, others[0], others[1]],
                [nc, others[1], others[0]],
              ];
            } else {
              orders = [t];
            }
            for (const ord of orders) {
              const key = hasNext ? ord.join('>') : ord.slice().sort((a, b) => a - b).join(',');
              if (testedTeams.has(key)) continue;
              testedTeams.add(key);
              tasks.push({ team: ord, rec9: baseRecs });
            }
          }
        }
      }
    }
    return tasks;
  }

  expandBatchFromSeeds(seedResults, testedTeams) {
    const { expandChefs, specialCache } = this._ctx;
    const tasks = [];
    for (let s = 0; s < seedResults.length; s++) {
      const src = seedResults[s];
      const baseTeam = src.team;
      const baseRecs = Array.from(src.rec9);
      for (let pos = 0; pos < 3; pos++) {
        for (let i = 0; i < expandChefs.length; i++) {
          const ac = expandChefs[i];
          if (ac === baseTeam[0] || ac === baseTeam[1] || ac === baseTeam[2]) continue;
          const t = baseTeam.slice();
          t[pos] = ac;
          const hasNext = specialCache[t[0]].nexts.length > 0
            || specialCache[t[1]].nexts.length > 0
            || specialCache[t[2]].nexts.length > 0;
          let orders;
          if (hasNext) {
            // Generate all seatings where any Next-aura chef is NOT wasted in slot 2
            const nextChefIdx = t.findIndex(ci => specialCache[ci].nexts.length > 0);
            const nc = t[nextChefIdx];
            const others = t.filter((_, idx) => idx !== nextChefIdx);
            orders = [
              [nc, others[0], others[1]],
              [nc, others[1], others[0]],
            ];
            // If another chef also has Next, include remaining permutations
            if (t.filter(ci => specialCache[ci].nexts.length > 0).length >= 2) {
              orders.push(
                [others[0], nc, others[1]],
                [others[1], nc, others[0]],
                [others[0], others[1], nc],
                [others[1], others[0], nc],
              );
            }
          } else {
            orders = [t];
          }
          for (const ord of orders) {
            const key = hasNext ? ord.join('>') : ord.slice().sort((a, b) => a - b).join(',');
            if (testedTeams.has(key)) continue;
            testedTeams.add(key);
            tasks.push({ team: ord, rec9: baseRecs });
          }
        }
      }
    }
    return tasks;
  }

  evaluateBatch(tasks, fastMode, onProgress = null) {
    const { evaluateFullTeam } = this._ctx;
    const out = [];
    let localBest = 0;
    let lastEmit = nowMs();
    for (let i = 0; i < tasks.length; i++) {
      const { team, rec9 } = tasks[i];
      const res = evaluateFullTeam(team[0], team[1], team[2], Int32Array.from(rec9), fastMode);
      if (res) {
        if (res.grandTotal > localBest) localBest = res.grandTotal;
        if (fastMode) {
          out.push({ grandTotal: res.grandTotal, team: res.team, rec9: Array.from(res.rec9) });
        } else {
          out.push({
            grandTotal: res.grandTotal,
            team: res.team,
            rec9: Array.from(res.rec9),
            formatted: this.formatSingleFullResult(res, 0, 0, null),
          });
        }
      }
      if (onProgress) {
        const now = nowMs();
        if (now - lastEmit >= 150 || i === tasks.length - 1) {
          lastEmit = now;
          onProgress(i + 1, tasks.length, localBest);
        }
      }
    }
    return out;
  }

  formatSingleFullResult(bestFull, baseV3Score, elapsedMs, extraMeta = null) {
    const { ownChefs, activeRecipes, calculator, enableFullAuras, enableEquip, enableDiskAmber, enableCondiment } = this._ctx;
    const chefsOut = bestFull.team.map((ci, k) => {
      const cObj = ownChefs[ci];
      const dr = bestFull.diskResults[k];
      const recipes = [0, 1, 2].map(j => {
        const idx = k * 3 + j;
        const rObj = activeRecipes[bestFull.rec9[idx]];
        const q = bestFull.qty9[idx];
        const cGain = bestFull.condGains9[idx];
        // Use exact post-disk (品级至上 + 遗玉) total when disk is enabled so per-dish prices sum strictly to grandTotal!
        const dishPreCond = dr && dr.dishTotals3
          ? dr.dishTotals3[j]
          : calSinglePriceEnhanced(calculator, bestFull.finalEqChefs[k], new CalRecipe(rObj, q)) * q;
        const finalTotal = dishPreCond + cGain;
        return {
          recipe: rObj.name,
          count: q,
          singlePrice: Math.round(finalTotal / q),
          totalPrice: finalTotal,
          condiment: bestFull.chosenCondiments[idx] || '',
          condimentGain: cGain,
        };
      });
      return {
        chef: cObj.name,
        equip: bestFull.equips[k] || '',
        condiment: (bestFull.chefCondiments && bestFull.chefCondiments[k]) || '',
        auraDesc: bestFull.auraBadges[k] || [],
        disk: dr ? {
          level: dr.maxLevel,
          effLevel: dr.effLv,
          suit: dr.suitName,
          slotColors: dr.slots.map(s => SLOT_COLOR_NAME[s] || ''),
          ambers: dr.ambers,
          amberPriceGain: dr.amberPriceGain,
        } : null,
        recipes,
      };
    });

    return {
      chefs: chefsOut,
      score: bestFull.grandTotal,
      meta: {
        elapsedMs,
        baseV3Score,
        scoreAfterEquip: bestFull.scoreAfterEquip,
        scoreAfterDisk: bestFull.scoreAfterDisk,
        condimentGain: bestFull.condimentGain,
        diskGain: bestFull.scoreAfterDisk - bestFull.scoreAfterEquip,
        mode: { enableFullAuras, enableEquip, enableDiskAmber, enableCondiment },
        ...(extraMeta || {}),
      },
    };
  }

  solve() {
    const tStart = nowMs();
    const ctx = this.initContext();
    if (!ctx) return null;
    const st01 = this.runStage0And1();
    if (!st01) return null;
    const { baseBest, anyCoupledSystem } = st01;

    if (!anyCoupledSystem) {
      const elapsedMs = +(nowMs() - tStart).toFixed(1);
      return [this._formatBasicResult(ctx.prob, baseBest, elapsedMs)];
    }

    const testedTeams = new Set();
    const screenPool = [];
    let teamsScreened = 0;

    // 1. Seed teams (Stage-0 elites + All 6 technique & flavor archetype cores)
    const initTasks = this.getArchetypeSeeds(baseBest, testedTeams);
    const initRes = this.evaluateBatch(initTasks, true);
    teamsScreened += initTasks.length;
    for (const r of initRes) screenPool.push(r);

    // Ensure Stage-0 best is represented
    const stage0Seed = screenPool[0] || { grandTotal: baseBest.score, team: baseBest.chefs, rec9: Array.from(baseBest.recipes) };

    if (ctx.enableFullAuras && screenPool.length > 0) {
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

      // Round 1: Top-4 diverse seeds (Stage-0 + Top-3 archetype seeds)
      const r1Tasks = this.expandBatchFromSeeds(pickTopUnexpanded(4, stage0Seed), testedTeams);
      teamsScreened += r1Tasks.length;
      for (const r of this.evaluateBatch(r1Tasks, true)) screenPool.push(r);

      // Round 2: Top-3 new overall seeds
      const r2Tasks = this.expandBatchFromSeeds(pickTopUnexpanded(3), testedTeams);
      teamsScreened += r2Tasks.length;
      for (const r of this.evaluateBatch(r2Tasks, true)) screenPool.push(r);

      // Round 3: Top-2 new overall seeds
      const r3Tasks = this.expandBatchFromSeeds(pickTopUnexpanded(2), testedTeams);
      teamsScreened += r3Tasks.length;
      for (const r of this.evaluateBatch(r3Tasks, true)) screenPool.push(r);
    }

    // Deep full polish (Exhaustive 3* equips + Multi-席丰陨 + 1-opt + Bottleneck 2-opt) on Top-20 distinct teams!
    screenPool.sort((a, b) => b.grandTotal - a.grandTotal);
    const deepTasks = [];
    const deepDone = new Set();
    const deepLimit = ctx.enableFullAuras ? 20 : 6;
    for (let i = 0; i < screenPool.length && deepTasks.length < deepLimit; i++) {
      const cand = screenPool[i];
      const key = cand.team.join(',');
      if (deepDone.has(key)) continue;
      deepDone.add(key);
      deepTasks.push({ team: cand.team, rec9: cand.rec9 });
    }

    const deepResults = this.evaluateBatch(deepTasks, false);
    let bestFormatted = null;
    for (const r of deepResults) {
      if (r.formatted && (!bestFormatted || r.formatted.score > bestFormatted.score)) {
        bestFormatted = r.formatted;
      }
    }

    const elapsedMs = +(nowMs() - tStart).toFixed(1);
    if (!bestFormatted) return [this._formatBasicResult(ctx.prob, baseBest, elapsedMs)];
    bestFormatted.meta.elapsedMs = elapsedMs;
    bestFormatted.meta.baseV3Score = baseBest.score;
    bestFormatted.meta.workersUsed = 1;
    bestFormatted.meta.teamsScreened = teamsScreened;
    bestFormatted.meta.deepPolished = deepTasks.length;
    return [bestFormatted];
  }

  _runStage0Beam(prob, { beamWidth, maxGroupsKeep, eliteKeep }) {
    const { C, R, P, maxLimit, matLen, matIds, matQtys, materials: B } = prob;
    const recMaxSingle = new Int32Array(R);
    const recMaxTotal = new Int32Array(R);
    const recScarceEff = new Float64Array(R);

    for (let r = 0; r < R; r++) {
      let bestSp = 0;
      for (let c = 0; c < C; c++) {
        const sp = P[c * R + r];
        if (sp > bestSp) bestSp = sp;
      }
      recMaxSingle[r] = bestSp;
      recMaxTotal[r] = bestSp * maxLimit[r];
      let sc = 0;
      const ml = matLen[r];
      for (let j = 0; j < ml; j++) sc += matQtys[r * 6 + j] / Math.max(1, B[matIds[r * 6 + j]]);
      recScarceEff[r] = sc > 0 ? bestSp / sc : bestSp;
    }

    const candSet = new Set();
    const byTotal = Array.from({ length: R }, (_, r) => r).sort((a, b) => recMaxTotal[b] - recMaxTotal[a]);
    for (let i = 0; i < Math.min(150, byTotal.length); i++) candSet.add(byTotal[i]);
    const byScarce = Array.from({ length: R }, (_, r) => r).sort((a, b) => recScarceEff[b] - recScarceEff[a]);
    for (let i = 0; i < Math.min(50, byScarce.length); i++) candSet.add(byScarce[i]);

    const chefBest = Array.from({ length: C }, (_, c) => {
      let t0 = 0, t1 = 0, t2 = 0;
      const pBase = c * R;
      for (let r = 0; r < R; r++) {
        const v = P[pBase + r] * maxLimit[r];
        if (v > t0) { t2 = t1; t1 = t0; t0 = v; }
        else if (v > t1) { t2 = t1; t1 = v; }
        else if (v > t2) { t2 = v; }
      }
      return { c, sum: t0 + t1 + t2 };
    }).sort((a, b) => b.sum - a.sum);

    for (let ci = 0; ci < Math.min(28, C); ci++) {
      const c = chefBest[ci].c;
      const pBase = c * R;
      const topR = Array.from({ length: R }, (_, r) => r)
        .filter(r => P[pBase + r] > 0)
        .sort((a, b) => P[pBase + b] * maxLimit[b] - P[pBase + a] * maxLimit[a]);
      for (let i = 0; i < Math.min(12, topR.length); i++) candSet.add(topR[i]);
    }

    const candRecipes = Array.from(candSet).sort((a, b) => recMaxTotal[b] - recMaxTotal[a]);
    const CR = candRecipes.length;
    const crMatLen = new Uint8Array(CR);
    const crMatIds = new Uint8Array(CR * 6);
    const crMatQtys = new Int16Array(CR * 6);
    const crMaxSingle = new Int32Array(CR);
    const crMaxLim = new Int32Array(CR);
    for (let i = 0; i < CR; i++) {
      const r = candRecipes[i];
      crMaxSingle[i] = recMaxSingle[r];
      crMaxLim[i] = maxLimit[r];
      const ml = matLen[r];
      crMatLen[i] = ml;
      for (let j = 0; j < ml; j++) {
        crMatIds[i * 6 + j] = matIds[r * 6 + j];
        crMatQtys[i * 6 + j] = matQtys[r * 6 + j];
      }
    }

    const allFinalGroups = new Map();
    const beamFinalLists = [];

    const runBeam = (width, branchK, scarceW) => {
      const localFinal = [];
      let beam = [{ score: 0, rankScore: 0, picks: [], usedCi: [], remMat: Int32Array.from(B) }];
      for (let depth = 0; depth < 9; depth++) {
        const nextMap = new Map();
        const kExp = depth === 0 ? Math.min(20, CR) : (depth <= 2 ? branchK + 2 : branchK);
        const topC = new Int32Array(kExp), topQv = new Int32Array(kExp), topRv = new Int32Array(kExp);
        const topRk = new Float64Array(kExp);

        for (let bi = 0; bi < beam.length; bi++) {
          const st = beam[bi];
          const rem = st.remMat;
          const uCi = st.usedCi;
          const uLen = uCi.length;
          let tLen = 0, minRk = -1e18;

          for (let ci = 0; ci < CR; ci++) {
            let dup = false;
            for (let u = 0; u < uLen; u++) if (uCi[u] === ci) { dup = true; break; }
            if (dup) continue;
            let q = crMaxLim[ci];
            const ml = crMatLen[ci];
            const base = ci * 6;
            for (let j = 0; j < ml; j++) {
              const av = (rem[crMatIds[base + j]] / crMatQtys[base + j]) | 0;
              if (av < q) { q = av; if (q === 0) break; }
            }
            if (q <= 0) continue;
            const rawVal = crMaxSingle[ci] * q;
            let rkVal = rawVal;
            if (scarceW > 0) {
              let dynCost = 0;
              for (let j = 0; j < ml; j++) dynCost += (crMatQtys[base + j] * q) / Math.max(1, rem[crMatIds[base + j]]);
              rkVal = rawVal / (1 + scarceW * dynCost);
            }
            if (tLen < kExp) {
              let p = tLen++;
              while (p > 0 && rkVal > topRk[p - 1]) {
                topRk[p] = topRk[p - 1]; topRv[p] = topRv[p - 1]; topQv[p] = topQv[p - 1]; topC[p] = topC[p - 1]; p--;
              }
              topRk[p] = rkVal; topRv[p] = rawVal; topQv[p] = q; topC[p] = ci;
              if (tLen === kExp) minRk = topRk[kExp - 1];
            } else if (rkVal > minRk) {
              let p = kExp - 1;
              while (p > 0 && rkVal > topRk[p - 1]) {
                topRk[p] = topRk[p - 1]; topRv[p] = topRv[p - 1]; topQv[p] = topQv[p - 1]; topC[p] = topC[p - 1]; p--;
              }
              topRk[p] = rkVal; topRv[p] = rawVal; topQv[p] = q; topC[p] = ci;
              minRk = topRk[kExp - 1];
            }
          }

          for (let t = 0; t < tLen; t++) {
            const ci = topC[t], q = topQv[t];
            const newScore = st.score + topRv[t];
            const newRank = st.rankScore + topRk[t];
            const code = (candRecipes[ci] << 10) | q;
            const newPicks = st.picks.slice();
            let pos = newPicks.length;
            newPicks.push(code);
            while (pos > 0 && newPicks[pos - 1] > code) { newPicks[pos] = newPicks[pos - 1]; pos--; }
            newPicks[pos] = code;

            let key = '' + newPicks[0];
            for (let p = 1; p < newPicks.length; p++) key += ',' + newPicks[p];

            if (depth === 8) {
              if (!allFinalGroups.has(key)) {
                const entry = { score: newScore, pairs: newPicks };
                allFinalGroups.set(key, entry);
                localFinal.push(entry);
              }
              continue;
            }
            const ex = nextMap.get(key);
            if (ex) {
              if (newRank > ex.rankScore) { ex.rankScore = newRank; ex.score = newScore; }
              continue;
            }
            const newRem = Int32Array.from(rem);
            const ml = crMatLen[ci];
            const base = ci * 6;
            for (let j = 0; j < ml; j++) newRem[crMatIds[base + j]] -= crMatQtys[base + j] * q;
            const newUsed = uCi.slice();
            newUsed.push(ci);
            nextMap.set(key, { score: newScore, rankScore: newRank, picks: newPicks, usedCi: newUsed, remMat: newRem });
          }
        }
        if (depth < 8) {
          const arr = Array.from(nextMap.values()).sort((a, b) => b.rankScore - a.rankScore || b.score - a.score);
          if (arr.length > width) arr.length = width;
          beam = arr;
        }
      }
      localFinal.sort((a, b) => b.score - a.score);
      beamFinalLists.push(localFinal);
    };

    runBeam(beamWidth, 6, 0);
    runBeam((beamWidth * 0.55) | 0, 6, 0.35);
    runBeam((beamWidth * 0.4) | 0, 6, 0.90);

    const keptGroups = [];
    const quotas = [Math.floor(maxGroupsKeep * 0.65), Math.floor(maxGroupsKeep * 0.2), Math.floor(maxGroupsKeep * 0.15)];
    for (let b = 0; b < beamFinalLists.length; b++) {
      const list = beamFinalLists[b];
      for (let i = 0; i < Math.min(list.length, quotas[b]); i++) keptGroups.push(list[i]);
    }
    const keepN = keptGroups.length;
    if (keepN === 0) return [];

    // Compact items & sparse active triples
    const itemMap = new Map();
    const itemR = [], itemQ = [];
    const groupCompact = new Int32Array(keepN * 9);
    for (let g = 0; g < keepN; g++) {
      const pairs = keptGroups[g].pairs;
      for (let j = 0; j < 9; j++) {
        const code = pairs[j];
        let id = itemMap.get(code);
        if (id === undefined) {
          id = itemR.length;
          itemMap.set(code, id);
          itemR.push(code >>> 10);
          itemQ.push(code & 1023);
        }
        groupCompact[g * 9 + j] = id;
      }
      groupCompact.subarray(g * 9, g * 9 + 9).sort();
    }

    const M = itemR.length;
    const itemScore = new Int32Array(C * M);
    for (let c = 0; c < C; c++) {
      const base = c * M;
      for (let id = 0; id < M; id++) {
        const sp = prob.exactSinglePrice(c, itemR[id], itemQ[id]);
        itemScore[base + id] = sp > 0 ? sp * itemQ[id] : 0;
      }
    }

    const tripleMap = new Map();
    const tA = [], tB = [], tC = [];
    const groupPartTriples = new Int32Array(keepN * 280 * 3);
    for (let g = 0; g < keepN; g++) {
      const gBase = g * 9;
      for (let p = 0; p < 280; p++) {
        const pt = PARTITIONS_280[p];
        const outBase = (g * 280 + p) * 3;
        for (let b = 0; b < 3; b++) {
          const a = groupCompact[gBase + pt[b * 3]];
          const b1 = groupCompact[gBase + pt[b * 3 + 1]];
          const c1 = groupCompact[gBase + pt[b * 3 + 2]];
          const key = (a << 20) | (b1 << 10) | c1;
          let tid = tripleMap.get(key);
          if (tid === undefined) { tid = tA.length; tripleMap.set(key, tid); tA.push(a); tB.push(b1); tC.push(c1); }
          groupPartTriples[outBase + b] = tid;
        }
      }
    }

    const T = tA.length;
    const tScore = new Int32Array(T * 3);
    const tChef = new Int16Array(T * 3);
    for (let t = 0; t < T; t++) {
      const i0 = tA[t], i1 = tB[t], i2 = tC[t];
      let s0 = 0, s1 = 0, s2 = 0, c0 = -1, c1 = -1, c2 = -1;
      for (let c = 0; c < C; c++) {
        const base = c * M;
        const v0 = itemScore[base + i0]; if (v0 === 0) continue;
        const v1 = itemScore[base + i1]; if (v1 === 0) continue;
        const v2 = itemScore[base + i2]; if (v2 === 0) continue;
        const tot = v0 + v1 + v2;
        if (tot > s0) { s2 = s1; c2 = c1; s1 = s0; c1 = c0; s0 = tot; c0 = c; }
        else if (tot > s1) { s2 = s1; c2 = c1; s1 = tot; c1 = c; }
        else if (tot > s2) { s2 = tot; c2 = c; }
      }
      const tb = t * 3;
      tScore[tb] = s0; tScore[tb + 1] = s1; tScore[tb + 2] = s2;
      tChef[tb] = c0; tChef[tb + 1] = c1; tChef[tb + 2] = c2;
    }

    let globalMax = 0, minElite = 0;
    const elites = new Map();
    for (let g = 0; g < keepN; g++) {
      const gBase = g * 9;
      const pStart = g * 280;
      for (let p = 0; p < 280; p++) {
        const oBase = (pStart + p) * 3;
        const t0 = groupPartTriples[oBase] * 3;
        const t1 = groupPartTriples[oBase + 1] * 3;
        const t2 = groupPartTriples[oBase + 2] * 3;
        const b0 = tScore[t0], b1 = tScore[t1], b2 = tScore[t2];
        if (b0 === 0 || b1 === 0 || b2 === 0) continue;
        const threshold = elites.size < eliteKeep ? minElite : Math.max(minElite, (globalMax * 0.98) | 0);
        if (b0 + b1 + b2 <= threshold) continue;

        let bestMatch = threshold, bc0 = -1, bc1 = -1, bc2 = -1;
        for (let i = 0; i < 3; i++) {
          const s0 = tScore[t0 + i]; if (s0 === 0 || s0 + b1 + b2 <= bestMatch) break;
          const ch0 = tChef[t0 + i];
          for (let j = 0; j < 3; j++) {
            const s1 = tScore[t1 + j]; if (s1 === 0 || s0 + s1 + b2 <= bestMatch) break;
            const ch1 = tChef[t1 + j]; if (ch1 === ch0) continue;
            const s01 = s0 + s1;
            for (let k = 0; k < 3; k++) {
              const s2 = tScore[t2 + k]; if (s2 === 0 || s01 + s2 <= bestMatch) break;
              const ch2 = tChef[t2 + k]; if (ch2 === ch0 || ch2 === ch1) continue;
              bestMatch = s01 + s2; bc0 = ch0; bc1 = ch1; bc2 = ch2; break;
            }
          }
        }
        if (bc0 >= 0) {
          if (bestMatch > globalMax) globalMax = bestMatch;
          const key = [bc0, bc1, bc2].sort((a, b) => a - b).join(',');
          const prev = elites.get(key);
          if (!prev || bestMatch > prev.score) {
            const pt = PARTITIONS_280[p];
            const recs = new Int32Array(9), qtys = new Int32Array(9);
            for (let idx = 0; idx < 9; idx++) {
              const itemId = groupCompact[gBase + pt[idx]];
              recs[idx] = itemR[itemId]; qtys[idx] = itemQ[itemId];
            }
            elites.set(key, { score: bestMatch, chefs: [bc0, bc1, bc2], recipes: recs, qty: qtys });
            if (elites.size > eliteKeep) {
              let wk = null, ws = Infinity;
              for (const [ek, ev] of elites.entries()) if (ev.score < ws) { ws = ev.score; wk = ek; }
              elites.delete(wk);
              minElite = ws;
            }
          }
        }
      }
    }
    return Array.from(elites.values()).sort((a, b) => b.score - a.score);
  }

  _runStage1LNS(prob, elites, { allowPartialQty, lnsRounds }) {
    const { C, R, P, maxLimit } = prob;
    const chefRanked = Array.from({ length: C }, (_, c) => {
      const pBase = c * R;
      const list = [];
      for (let r = 0; r < R; r++) {
        const sp = P[pBase + r];
        if (sp > 0) list.push({ r, gross: sp * maxLimit[r], sp });
      }
      list.sort((a, b) => b.gross - a.gross || b.sp - a.sp);
      return list;
    });

    let bestScore = 0, bestChefs = null, bestRecipes = null, bestQty = null;
    const tmpChefs9 = new Int32Array(9), tmpQty9 = new Int32Array(9);

    const record = (c0, c1, c2, rec9, qty9, sc) => {
      if (sc > bestScore) {
        bestScore = sc;
        bestChefs = [c0, c1, c2];
        bestRecipes = Int32Array.from(rec9);
        bestQty = Int32Array.from(qty9);
      }
    };

    const evalExact = (c0, c1, c2, rec9, maxNodes = 3000) => {
      tmpChefs9[0] = c0; tmpChefs9[1] = c0; tmpChefs9[2] = c0;
      tmpChefs9[3] = c1; tmpChefs9[4] = c1; tmpChefs9[5] = c1;
      tmpChefs9[6] = c2; tmpChefs9[7] = c2; tmpChefs9[8] = c2;
      const sc = optimizeQuantities(prob, tmpChefs9, rec9, tmpQty9, maxNodes, allowPartialQty);
      if (sc <= 0) return null;
      const re = bestAssign9To3Chefs(prob, c0, c1, c2, rec9, tmpQty9);
      if (re && re.score > sc) {
        const sc2 = optimizeQuantities(prob, tmpChefs9, re.recipes, tmpQty9, maxNodes, allowPartialQty);
        if (sc2 > re.score) {
          record(c0, c1, c2, re.recipes, tmpQty9, sc2);
          return { score: sc2, recipes: Int32Array.from(re.recipes), qty: Int32Array.from(tmpQty9) };
        }
        record(c0, c1, c2, re.recipes, re.qty, re.score);
        return { score: re.score, recipes: Int32Array.from(re.recipes), qty: Int32Array.from(re.qty) };
      }
      record(c0, c1, c2, rec9, tmpQty9, sc);
      return { score: sc, recipes: Int32Array.from(rec9), qty: Int32Array.from(tmpQty9) };
    };

    const polishedSeeds = [];
    for (let i = 0; i < elites.length; i++) {
      const e = elites[i];
      record(e.chefs[0], e.chefs[1], e.chefs[2], e.recipes, e.qty, e.score);
      const pRes = evalExact(e.chefs[0], e.chefs[1], e.chefs[2], e.recipes, 3500);
      if (pRes && pRes.score >= e.score) polishedSeeds.push({ chefs: e.chefs.slice(), recipes: pRes.recipes, qty: pRes.qty, score: pRes.score });
      else polishedSeeds.push({ chefs: e.chefs.slice(), recipes: Int32Array.from(e.recipes), qty: Int32Array.from(e.qty), score: e.score });
    }

    polishedSeeds.sort((a, b) => b.score - a.score);
    const topSeeds = polishedSeeds.slice(0, 5);

    for (let sIdx = 0; sIdx < topSeeds.length; sIdx++) {
      let curChefs = topSeeds[sIdx].chefs.slice();
      let curRecs = Int32Array.from(topSeeds[sIdx].recipes);
      let curScore = topSeeds[sIdx].score;

      for (let round = 0; round < lnsRounds; round++) {
        let improved = false;
        const inSet = new Uint8Array(R);
        for (let i = 0; i < 9; i++) inSet[curRecs[i]] = 1;

        // 1-Recipe Swap
        for (let slot = 0; slot < 9; slot++) {
          const list = chefRanked[curChefs[(slot / 3) | 0]];
          const oldR = curRecs[slot];
          const lim = Math.min(list.length, 100);
          let bestR = -1, bestSc = curScore;
          tmpChefs9[0] = curChefs[0]; tmpChefs9[1] = curChefs[0]; tmpChefs9[2] = curChefs[0];
          tmpChefs9[3] = curChefs[1]; tmpChefs9[4] = curChefs[1]; tmpChefs9[5] = curChefs[1];
          tmpChefs9[6] = curChefs[2]; tmpChefs9[7] = curChefs[2]; tmpChefs9[8] = curChefs[2];
          inSet[oldR] = 0;
          for (let idx = 0; idx < lim; idx++) {
            const cr = list[idx].r;
            if (inSet[cr]) continue;
            curRecs[slot] = cr;
            if (!fastCanBeatTarget(prob, tmpChefs9, curRecs, bestSc)) continue;
            const sc = optimizeQuantities(prob, tmpChefs9, curRecs, tmpQty9, 2500, allowPartialQty);
            if (sc > bestSc) { bestSc = sc; bestR = cr; }
          }
          if (bestR >= 0) {
            curRecs[slot] = bestR; inSet[bestR] = 1;
            const pRes = evalExact(curChefs[0], curChefs[1], curChefs[2], curRecs, 4500);
            if (pRes && pRes.score > curScore) { curScore = pRes.score; curRecs = pRes.recipes; }
            improved = true;
          } else { curRecs[slot] = oldR; inSet[oldR] = 1; }
        }

        // 1-Chef Swap
        for (let pos = 0; pos < 3; pos++) {
          let bestC = -1, bestRecs = null, bestSc = curScore;
          const otherUsed = new Uint8Array(R);
          for (let i = 0; i < 9; i++) if (((i / 3) | 0) !== pos) otherUsed[curRecs[i]] = 1;

          for (let candChef = 0; candChef < C; candChef++) {
            if (candChef === curChefs[0] || candChef === curChefs[1] || candChef === curChefs[2]) continue;
            const cA = pos === 0 ? candChef : curChefs[0];
            const cB = pos === 1 ? candChef : curChefs[1];
            const cC = pos === 2 ? candChef : curChefs[2];

            let cookable = 0;
            for (let i = 0; i < 9; i++) if (P[candChef * R + curRecs[i]] > 0) cookable++;
            if (cookable >= 3) {
              const pA = evalExact(cA, cB, cC, curRecs, 1500);
              if (pA && pA.score > bestSc) { bestSc = pA.score; bestC = candChef; bestRecs = pA.recipes; }
            }
            const list = chefRanked[candChef];
            if (list.length < 3) continue;
            const tryRecs = Int32Array.from(curRecs);
            let picked = 0;
            for (let idx = 0; idx < list.length && picked < 3; idx++) {
              const r = list[idx].r;
              if (otherUsed[r]) continue;
              tryRecs[pos * 3 + picked] = r; picked++;
            }
            if (picked === 3) {
              tmpChefs9[0] = cA; tmpChefs9[1] = cA; tmpChefs9[2] = cA;
              tmpChefs9[3] = cB; tmpChefs9[4] = cB; tmpChefs9[5] = cB;
              tmpChefs9[6] = cC; tmpChefs9[7] = cC; tmpChefs9[8] = cC;
              if (fastCanBeatTarget(prob, tmpChefs9, tryRecs, bestSc)) {
                const pB = evalExact(cA, cB, cC, tryRecs, 2000);
                if (pB && pB.score > bestSc) { bestSc = pB.score; bestC = candChef; bestRecs = pB.recipes; }
              }
            }
          }
          if (bestC >= 0 && bestRecs) {
            curChefs[pos] = bestC; curRecs = bestRecs; curScore = bestSc; improved = true;
          }
        }
        if (!improved) break;
      }
      topSeeds[sIdx] = { chefs: curChefs, recipes: curRecs, score: curScore };
    }

    // Final exact polish
    if (bestChefs && bestRecipes) {
      tmpChefs9[0] = bestChefs[0]; tmpChefs9[1] = bestChefs[0]; tmpChefs9[2] = bestChefs[0];
      tmpChefs9[3] = bestChefs[1]; tmpChefs9[4] = bestChefs[1]; tmpChefs9[5] = bestChefs[1];
      tmpChefs9[6] = bestChefs[2]; tmpChefs9[7] = bestChefs[2]; tmpChefs9[8] = bestChefs[2];
      const fSc = optimizeQuantities(prob, tmpChefs9, bestRecipes, tmpQty9, 30000, allowPartialQty);
      if (fSc >= bestScore) { bestScore = fSc; bestQty = Int32Array.from(tmpQty9); }
    }

    topSeeds.sort((a, b) => b.score - a.score);
    return { score: bestScore, chefs: bestChefs, recipes: bestRecipes, qty: bestQty, elites: topSeeds };
  }

  _formatBasicResult(prob, res, elapsedMs) {
    const chefs = res.chefs.map((ci, k) => {
      const cObj = prob.ownChefs[ci];
      const recipes = [0, 1, 2].map(j => {
        const idx = k * 3 + j;
        const rObj = prob.activeRecipes[res.recipes[idx]];
        const q = res.qty[idx];
        const sp = prob.exactSinglePrice(ci, res.recipes[idx], q);
        return { recipe: rObj.name, count: q, singlePrice: sp, totalPrice: sp * q, condiment: '', condimentGain: 0 };
      });
      return { chef: cObj.name, equip: cObj.remark || '', auraDesc: [], disk: null, recipes };
    });
    return { chefs, score: res.score, meta: { elapsedMs, baseV3Score: res.score, mode: { basic: true } } };
  }
}
