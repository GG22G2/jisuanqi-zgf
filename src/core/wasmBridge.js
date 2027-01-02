// Zero-dependency binary bridge between JS OptimizedGodInference and Rust WASM (bcjh_opt.wasm)

const MAGIC = 0x42434A48; // "BCJH"

const OP_TECH_ADD = 0;
const OP_TECH_PCT = 1;
const OP_USE_TECH = 2;
const OP_USE_FLAVOR = 3;
const OP_USE_TAG = 4;
const OP_BASE_PRICE_PCT = 5;
const OP_BASE_PRICE_ABS = 6;
const OP_BASE_TECH = 7;
const OP_BASE_FLAVOR = 8;
const OP_BASE_TAG = 9;
const OP_RARITY_PCT = 10;
const OP_BASE_RARITY_PCT = 11;
const OP_BASE_RARITY_ABS = 12;
const OP_SELF_MAX_LIMIT = 13;
const OP_EXCESS_RANK = 14;
const OP_BASE_EXCESS_RANK = 15;
const OP_EXCESS_NUM = 16;
const OP_FEWER_NUM = 17;
const OP_BASE_FEWER_NUM = 18;

const FLAVOR_TO_IDX = {
  Tasty: 0,
  Salty: 1,
  Spicy: 2,
  Sweet: 3,
  Bitter: 4,
  Sour: 5,
};

const TECH_TO_IDX = {
  Bake: 0,
  Boil: 1,
  Stirfry: 2,
  Knife: 3,
  Fry: 4,
  Steam: 5,
};

// PerSkill game conditionValue (1..6) -> internal tech axis (0=Bake,1=Boil,2=Stirfry,3=Knife,4=Fry,5=Steam)
const PER_SKILL_COND_TO_AXIS = {
  1: 2, // stirfry
  2: 4, // fry
  3: 0, // bake
  4: 5, // steam
  5: 1, // boil
  6: 3, // knife
};

const SUIT_NAMES = ['品级至上', '全技法', '强化玉'];
const SLOT_COLOR_NAME = { 0: '万能', 1: '红', 2: '绿', 3: '蓝' };
const AMBER_ID_XIFENG = 65534;
const AMBER_ID_NONE = 65535;

class BinWriter {
  constructor(initialCap = 262144) {
    this.buf = new ArrayBuffer(initialCap);
    this.u8 = new Uint8Array(this.buf);
    this.dv = new DataView(this.buf);
    this.pos = 0;
  }
  ensure(extra) {
    if (this.pos + extra <= this.buf.byteLength) return;
    let next = this.buf.byteLength * 2;
    while (next < this.pos + extra) next *= 2;
    const nb = new ArrayBuffer(next);
    new Uint8Array(nb).set(this.u8.subarray(0, this.pos));
    this.buf = nb;
    this.u8 = new Uint8Array(nb);
    this.dv = new DataView(nb);
  }
  u8v(v) { this.ensure(1); this.u8[this.pos++] = v & 0xff; }
  i8v(v) { this.ensure(1); this.dv.setInt8(this.pos++, v); }
  u16v(v) { this.ensure(2); this.dv.setUint16(this.pos, v, true); this.pos += 2; }
  i16v(v) { this.ensure(2); this.dv.setInt16(this.pos, v, true); this.pos += 2; }
  u32v(v) { this.ensure(4); this.dv.setUint32(this.pos, v >>> 0, true); this.pos += 4; }
  i32v(v) { this.ensure(4); this.dv.setInt32(this.pos, v | 0, true); this.pos += 4; }
  u64v(lo, hi) { this.ensure(8); this.dv.setUint32(this.pos, lo >>> 0, true); this.dv.setUint32(this.pos + 4, hi >>> 0, true); this.pos += 8; }
  f32v(v) { this.ensure(4); this.dv.setFloat32(this.pos, v, true); this.pos += 4; }
  f64v(v) { this.ensure(8); this.dv.setFloat64(this.pos, v, true); this.pos += 8; }
  writeOp(op) {
    this.u8v(op.kind);
    this.u8v(op.isPct);
    this.u8v(op.condVal || 0);
    this.i16v(op.param);
    this.u64v(op.tagLo, op.tagHi);
    this.f64v(op.rawVal);
  }
  finish() {
    return this.u8.subarray(0, this.pos);
  }
}

function getTagBit(tagMap, tagId) {
  let b = tagMap.get(tagId);
  if (b === undefined) {
    b = tagMap.size;
    tagMap.set(tagId, b);
  }
  return b;
}

function encodeTagMask(tagMap, tagList) {
  let lo = 0, hi = 0;
  if (!tagList || tagList.length === 0) return [0, 0];
  for (let i = 0; i < tagList.length; i++) {
    const bit = getTagBit(tagMap, tagList[i]);
    if (bit < 32) lo |= (1 << bit);
    else if (bit < 64) hi |= (1 << (bit - 32));
  }
  return [lo >>> 0, hi >>> 0];
}

function serializeSkillEffectToOps(se) {
  const ops = [];
  const push = (kind, param, val) => {
    if (val === 0) return;
    ops.push({ kind, isPct: 0, param, tagLo: 0, tagHi: 0, rawVal: val });
  };
  push(OP_TECH_ADD, 0, se.bake || 0);
  push(OP_TECH_ADD, 1, se.boil || 0);
  push(OP_TECH_ADD, 2, se.stirfry || 0);
  push(OP_TECH_ADD, 3, se.knife || 0);
  push(OP_TECH_ADD, 4, se.fry || 0);
  push(OP_TECH_ADD, 5, se.steam || 0);

  push(OP_TECH_PCT, 0, se.bakePercent || 0);
  push(OP_TECH_PCT, 1, se.boilPercent || 0);
  push(OP_TECH_PCT, 2, se.stirfryPercent || 0);
  push(OP_TECH_PCT, 3, se.knifePercent || 0);
  push(OP_TECH_PCT, 4, se.fryPercent || 0);
  push(OP_TECH_PCT, 5, se.steamPercent || 0);

  push(OP_USE_TECH, 0, se.usebake || 0);
  push(OP_USE_TECH, 1, se.useboil || 0);
  push(OP_USE_TECH, 2, se.usestirfry || 0);
  push(OP_USE_TECH, 3, se.useknife || 0);
  push(OP_USE_TECH, 4, se.usefry || 0);
  push(OP_USE_TECH, 5, se.usesteam || 0);

  push(OP_USE_FLAVOR, 0, se.useTasty || 0);
  push(OP_USE_FLAVOR, 1, se.useSalty || 0);
  push(OP_USE_FLAVOR, 2, se.useSpicy || 0);
  push(OP_USE_FLAVOR, 3, se.useSweet || 0);
  push(OP_USE_FLAVOR, 4, se.useBitter || 0);
  push(OP_USE_FLAVOR, 5, se.useSour || 0);

  push(OP_USE_TAG, 0, se.usecreation || 0);
  push(OP_USE_TAG, 1, se.usemeat || 0);
  push(OP_USE_TAG, 2, se.usevegetable || 0);
  push(OP_USE_TAG, 3, se.usefish || 0);

  push(OP_BASE_PRICE_PCT, 0, se.basePrice || 0);
  push(OP_BASE_PRICE_ABS, 0, se.basePriceAbs || 0);

  push(OP_BASE_TECH, 0, se.basicPriceUseBake || 0);
  push(OP_BASE_TECH, 1, se.basicPriceUseBoil || 0);
  push(OP_BASE_TECH, 2, se.basicPriceUseStirfry || 0);
  push(OP_BASE_TECH, 3, se.basicPriceUseKnife || 0);
  push(OP_BASE_TECH, 4, se.basicPriceUseFry || 0);
  push(OP_BASE_TECH, 5, se.basicPriceUseSteam || 0);

  push(OP_BASE_FLAVOR, 0, se.basicPriceUseTasty || 0);
  push(OP_BASE_FLAVOR, 1, se.basicPriceUseSalty || 0);
  push(OP_BASE_FLAVOR, 2, se.basicPriceUseSpicy || 0);
  push(OP_BASE_FLAVOR, 3, se.basicPriceUseSweet || 0);
  push(OP_BASE_FLAVOR, 4, se.basicPriceUseBitter || 0);
  push(OP_BASE_FLAVOR, 5, se.basicPriceUseSour || 0);

  push(OP_BASE_TAG, 0, se.basicPriceUseCreation || 0);
  push(OP_BASE_TAG, 1, se.basicPriceUseMeat || 0);
  push(OP_BASE_TAG, 2, se.basicPriceUseVegetable || 0);
  push(OP_BASE_TAG, 3, se.basicPriceUseFish || 0);

  for (let r = 1; r <= 5; r++) {
    push(OP_RARITY_PCT, r, (se.rarity && se.rarity[r]) || 0);
    push(OP_BASE_RARITY_PCT, r, (se.baseRarity && se.baseRarity[r]) || 0);
    push(OP_BASE_RARITY_ABS, r, (se.baseRarityAbs && se.baseRarityAbs[r]) || 0);
    push(OP_SELF_MAX_LIMIT, r, (se.selfMaxEquipLimit && se.selfMaxEquipLimit[r]) || 0);
  }
  for (const [rk, v] of (se.excessRank || [])) push(OP_EXCESS_RANK, rk, v);
  for (const [rk, v] of (se.baseExcessRank || [])) push(OP_BASE_EXCESS_RANK, rk, v);
  for (const [cnt, v] of (se.excessCookbookNum || [])) push(OP_EXCESS_NUM, cnt, v);
  for (const [cnt, v] of (se.fewerCookbookNum || [])) push(OP_FEWER_NUM, cnt, v);
  for (const [cnt, v] of (se.baseFewerCookbookNum || [])) push(OP_BASE_FEWER_NUM, cnt, v);
  return ops;
}

/**
 * Compile a raw JS effect object (for Partial/Next/PerRank/SameSkill/PerSkill/Equip)
 * into 0 or more EffectOps matching ObjectDesc.js partialEffect() / effect() 100%.
 */
function compileJsEffectToOps(ef, tagMap, isConditionalAura = false, condVal = 0) {
  const ops = [];
  if (!ef || ef.type === 'Gold_Gain' || ef.type === 'MutiEquipmentSkill' || ef.type === 'AmberDiskLevel' || ef.type === 'MaterialReduce') {
    return ops;
  }
  const isPct = ef.cal === 'Percent' ? 1 : 0;
  const ct = isConditionalAura ? null : ef.conditionType;
  const [tagLo, tagHi] = (ct === 'ChefTag') ? encodeTagMask(tagMap, ef.conditionValueList) : [0, 0];
  const push = (kind, pctFlag, param, rawVal = ef.value) => {
    ops.push({ kind, isPct: pctFlag, condVal, param, tagLo, tagHi, rawVal });
  };

  switch (ef.type) {
    case 'Bake': push(isPct ? OP_TECH_PCT : OP_TECH_ADD, isPct, 0); break;
    case 'Boil': push(isPct ? OP_TECH_PCT : OP_TECH_ADD, isPct, 1); break;
    case 'Stirfry': push(isPct ? OP_TECH_PCT : OP_TECH_ADD, isPct, 2); break;
    case 'Knife': push(isPct ? OP_TECH_PCT : OP_TECH_ADD, isPct, 3); break;
    case 'Fry': push(isPct ? OP_TECH_PCT : OP_TECH_ADD, isPct, 4); break;
    case 'Steam': push(isPct ? OP_TECH_PCT : OP_TECH_ADD, isPct, 5); break;

    case 'UseBake': push(OP_USE_TECH, 1, 0); break;
    case 'UseBoil': push(OP_USE_TECH, 1, 1); break;
    case 'UseStirfry': push(OP_USE_TECH, 1, 2); break;
    case 'UseKnife': push(OP_USE_TECH, 1, 3); break;
    case 'UseFry': push(OP_USE_TECH, 1, 4); break;
    case 'UseSteam': push(OP_USE_TECH, 1, 5); break;

    case 'UseTasty': push(OP_USE_FLAVOR, 1, 0); break;
    case 'UseSalty': push(OP_USE_FLAVOR, 1, 1); break;
    case 'UseSpicy': push(OP_USE_FLAVOR, 1, 2); break;
    case 'UseSweet': push(OP_USE_FLAVOR, 1, 3); break;
    case 'UseBitter': push(OP_USE_FLAVOR, 1, 4); break;
    case 'UseSour': push(OP_USE_FLAVOR, 1, 5); break;

    case 'UseCreation': push(OP_USE_TAG, 1, 0); break;
    case 'UseMeat': push(OP_USE_TAG, 1, 1); break;
    case 'UseVegetable': push(OP_USE_TAG, 1, 2); break;
    case 'UseFish': push(OP_USE_TAG, 1, 3); break;

    case 'BasicPriceUseBake': if (isPct) push(OP_BASE_TECH, 1, 0); break;
    case 'BasicPriceUseBoil': if (isPct) push(OP_BASE_TECH, 1, 1); break;
    case 'BasicPriceUseStirfry': if (isPct) push(OP_BASE_TECH, 1, 2); break;
    case 'BasicPriceUseKnife': if (isPct) push(OP_BASE_TECH, 1, 3); break;
    case 'BasicPriceUseFry': if (isPct) push(OP_BASE_TECH, 1, 4); break;
    case 'BasicPriceUseSteam': if (isPct) push(OP_BASE_TECH, 1, 5); break;

    case 'BasicPriceUseTasty': if (isPct) push(OP_BASE_FLAVOR, 1, 0); break;
    case 'BasicPriceUseSalty': if (isPct) push(OP_BASE_FLAVOR, 1, 1); break;
    case 'BasicPriceUseSpicy': if (isPct) push(OP_BASE_FLAVOR, 1, 2); break;
    case 'BasicPriceUseSweet': if (isPct) push(OP_BASE_FLAVOR, 1, 3); break;
    case 'BasicPriceUseBitter': if (isPct) push(OP_BASE_FLAVOR, 1, 4); break;
    case 'BasicPriceUseSour': if (isPct) push(OP_BASE_FLAVOR, 1, 5); break;

    case 'BasicPriceUseCreation': if (isPct) push(OP_BASE_TAG, 1, 0); break;
    case 'BasicPriceUseMeat': if (isPct) push(OP_BASE_TAG, 1, 1); break;
    case 'BasicPriceUseVegetable': if (isPct) push(OP_BASE_TAG, 1, 2); break;
    case 'BasicPriceUseFish': if (isPct) push(OP_BASE_TAG, 1, 3); break;

    case 'BasicPrice': {
      if (ct === 'CookbookRarity') {
        for (const r of (ef.conditionValueList || [])) {
          push(isPct ? OP_BASE_RARITY_PCT : OP_BASE_RARITY_ABS, isPct, r);
        }
      } else if (ct === 'Rank') {
        push(OP_BASE_EXCESS_RANK, isPct, ef.conditionValue);
      } else if (ct === 'FewerCookbookNum') {
        push(OP_BASE_FEWER_NUM, isPct, ef.conditionValue);
      } else if (ct === 'ChefTag' || ct == null) {
        push(isPct ? OP_BASE_PRICE_PCT : OP_BASE_PRICE_ABS, isPct, 0);
      }
      break;
    }
    case 'CookbookPrice': {
      if (!isPct) break;
      if (ct === 'CookbookRarity') {
        for (const r of (ef.conditionValueList || [])) {
          push(OP_RARITY_PCT, 1, r);
        }
      } else if (ct === 'ExcessCookbookNum') {
        push(OP_EXCESS_NUM, 1, ef.conditionValue);
      } else if (ct === 'FewerCookbookNum') {
        push(OP_FEWER_NUM, 1, ef.conditionValue);
      } else if (ct === 'Rank') {
        push(OP_EXCESS_RANK, 1, ef.conditionValue);
      } else if (ct === 'ChefTag' || ct == null) {
        push(OP_RARITY_PCT, 1, 0); // 0 = all 1..5
      }
      break;
    }
    case 'MaxEquipLimit': {
      if (ef.rarity >= 1 && ef.rarity <= 5) {
        push(OP_SELF_MAX_LIMIT, 0, ef.rarity);
      }
      break;
    }
    default:
      break;
  }
  return ops;
}

function encodeContextFromEngine(engine, searchTier = 1) {
  const ctx = engine.initContext();
  if (!ctx) return null;

  const tier = typeof searchTier === 'number' ? searchTier : (searchTier ? 1 : 0);
  const {
    prob, ownChefs, activeRecipes, calculator, specialCache,
    nakedSkillEffects, equipProtos, compactEquipPool, fastEquipPool,
    amberCatalog, condimentData, diskMap,
    enableFullAuras, enableEquip, enableDiskAmber, enableCondiment,
    uniqueEquip, uniqueCondiment, allowPartialQty, beamWidth, maxGroupsKeep, lnsRounds,
  } = ctx;

  const tagMap = new Map();
  const w = new BinWriter(512 * 1024);

  // Header
  w.u32v(MAGIC);
  const flags =
    (enableFullAuras ? 1 : 0) |
    (enableEquip ? 2 : 0) |
    (enableDiskAmber ? 4 : 0) |
    (enableCondiment ? 8 : 0) |
    (uniqueEquip ? 16 : 0) |
    (uniqueCondiment ? 32 : 0) |
    (allowPartialQty ? 64 : 0) |
    (tier >= 1 ? 128 : 0) |
    (tier >= 2 ? 256 : 0);
  w.u32v(flags);
  w.u16v(beamWidth);
  w.u16v(maxGroupsKeep);
  w.u16v(lnsRounds);
  w.u16v(0);

  // 47 materials
  for (let m = 0; m < 47; m++) w.i32v(prob.materials[m] || 0);
  // useAll[0..6]
  for (let r = 0; r < 6; r++) w.f64v((calculator.useAll && calculator.useAll[r]) || 0);

  // Recipes
  const R = activeRecipes.length;
  w.u32v(R);
  for (let r = 0; r < R; r++) {
    const rec = activeRecipes[r];
    w.i32v(rec.bake || 0);
    w.i32v(rec.boil || 0);
    w.i32v(rec.stirfry || 0);
    w.i32v(rec.knife || 0);
    w.i32v(rec.fry || 0);
    w.i32v(rec.steam || 0);
    w.u8v(FLAVOR_TO_IDX[rec.condiment] ?? 255);
    const tags = rec.tags || [0, 0, 0, 0];
    const tm = (tags[0] ? 1 : 0) | (tags[1] ? 2 : 0) | (tags[2] ? 4 : 0) | (tags[3] ? 8 : 0);
    w.u8v(tm);
    w.u8v(rec.rarity || 1);
    const ml = prob.matLen[r];
    w.u8v(ml);
    w.f64v(rec.price);
    const basePlusReward = calculator.base + (calculator.recipeReward[rec.recipeId] || 0);
    w.f64v(basePlusReward);
    w.i32v(prob.maxLimit[r]);
    w.i32v(prob.recipeBaseCap[r]);
    for (let j = 0; j < 6; j++) w.u8v(j < ml ? prob.matIds[r * 6 + j] : 0);
    for (let j = 0; j < 6; j++) w.i16v(j < ml ? prob.matQtys[r * 6 + j] : 0);
  }

  // Chefs
  const C = ownChefs.length;
  w.u32v(C);
  for (let c = 0; c < C; c++) {
    const ch = ownChefs[c];
    w.f64v(ch.bake || 0);
    w.f64v(ch.boil || 0);
    w.f64v(ch.stirfry || 0);
    w.f64v(ch.knife || 0);
    w.f64v(ch.fry || 0);
    w.f64v(ch.steam || 0);
    const [tLo, tHi] = encodeTagMask(tagMap, ch.tags);
    w.u64v(tLo, tHi);
    let sexAdd = 0;
    if (ch.tags && ch.tags.length > 0) {
      for (let i = 0; i < ch.tags.length; i++) {
        if (ch.tags[i] <= 2) sexAdd += calculator.sexReward[ch.tags[i] - 1] || 0;
      }
    }
    w.f64v(sexAdd);
    w.u8v(ch.rarity || 1);
    w.u8v(0);
    w.f64v(ch.equipMult || (ch.doubleEquip ? 2.0 : 1.0));
    w.i16v(ch.amberLevelBonus || 0);
    const dObj = diskMap.get(ch.disk);
    const maxLv = dObj ? dObj.maxLevel : (ch.rarity >= 5 ? 5 : ch.rarity === 4 ? 4 : 3);
    const info = dObj ? dObj.info : [1, 3, 3];
    w.i16v(maxLv);
    w.u8v(info[0] ?? 1);
    w.u8v(info[1] ?? 3);
    w.u8v(info[2] ?? 3);
    w.u8v(0);

    const writeOpList = (ops) => {
      w.u16v(ops.length);
      for (let i = 0; i < ops.length; i++) w.writeOp(ops[i]);
    };

    writeOpList(serializeSkillEffectToOps(ch.skillEffect));
    writeOpList(serializeSkillEffectToOps(nakedSkillEffects[c]));

    const sp = specialCache[c] || {
      partials: [], nexts: [], perRanks: [], sameSkills: [], perSkills: [],
      selfMatReduce: new Int8Array(47), partialMatReduce: new Int8Array(47),
    };
    const partialsOps = [];
    for (const ef of sp.partials) partialsOps.push(...compileJsEffectToOps(ef, tagMap, false));
    const nextsOps = [];
    for (const ef of sp.nexts) nextsOps.push(...compileJsEffectToOps(ef, tagMap, false));
    const selfPerRankOps = [];
    const partialPerRankOps = [];
    for (const ef of sp.perRanks) {
      const rankMin = (ef.conditionValue >= 1 && ef.conditionValue <= 5) ? ef.conditionValue : 4;
      const compiled = compileJsEffectToOps(ef, tagMap, true, rankMin);
      if (ef.condition === 'Self') selfPerRankOps.push(...compiled);
      else if (ef.condition === 'Partial') partialPerRankOps.push(...compiled);
    }
    const sameSkillOps = [];
    for (const ef of sp.sameSkills) {
      if (ef.condition === 'Partial') sameSkillOps.push(...compileJsEffectToOps(ef, tagMap, true, 0));
    }
    const perSkillOps = [];
    for (const ef of sp.perSkills) {
      if (ef.condition === 'Partial') {
        const axis = PER_SKILL_COND_TO_AXIS[ef.conditionValue] ?? 5;
        perSkillOps.push(...compileJsEffectToOps(ef, tagMap, true, axis));
      }
    }

    writeOpList(partialsOps);
    writeOpList(nextsOps);
    writeOpList(selfPerRankOps);
    writeOpList(partialPerRankOps);
    writeOpList(sameSkillOps);
    writeOpList(perSkillOps);

    const smrList = [];
    const pmrList = [];
    for (let m = 1; m < 47; m++) {
      if (sp.selfMatReduce[m] > 0) smrList.push([m, sp.selfMatReduce[m]]);
      if (sp.partialMatReduce[m] > 0) pmrList.push([m, sp.partialMatReduce[m]]);
    }
    w.u8v(smrList.length);
    for (const [m, v] of smrList) { w.u8v(m); w.i8v(v); }
    w.u8v(pmrList.length);
    for (const [m, v] of pmrList) { w.u8v(m); w.i8v(v); }
  }

  // Equips
  const compactSet = new Set(compactEquipPool.map(e => e.id));
  const fastSet = new Set(fastEquipPool.map(e => e.id));
  w.u32v(equipProtos.length);
  for (let i = 0; i < equipProtos.length; i++) {
    const ep = equipProtos[i];
    w.i32v(ep.id);
    w.i16v(ep.count);
    const pf = (compactSet.has(ep.id) ? 1 : 0) | (fastSet.has(ep.id) ? 2 : 0);
    w.u8v(pf);
    w.u8v(0);
    const eqOps = [];
    for (const ef of ep.effects) eqOps.push(...compileJsEffectToOps(ef, tagMap, false));
    w.u16v(eqOps.length);
    for (const op of eqOps) w.writeOp(op);
  }

  // Ambers (assign dense amberId -> name lookup table returned to JS!)
  const amberNames = [];
  const priceAmberList = [];
  const skillAmberList = [];
  if (amberCatalog) {
    for (const color of [1, 2, 3]) {
      for (const a of (amberCatalog.byColorPrice[color] || [])) {
        const amberId = amberNames.length;
        amberNames.push(a.name);
        priceAmberList.push({ amberId, color, entry: a });
      }
    }
    for (const a of (amberCatalog.redSkillPercent || [])) {
      const amberId = amberNames.length;
      amberNames.push(a.name);
      skillAmberList.push({ amberId, entry: a });
    }
  }

  w.u32v(priceAmberList.length);
  for (const { amberId, color, entry } of priceAmberList) {
    w.u16v(amberId);
    w.u8v(color);
    const effs = entry.effs.slice(0, 2);
    w.u8v(effs.length);
    w.f64v(entry.amp || 0);
    for (const ef of effs) {
      let kind = 255, mask = 0;
      if (ef.type.startsWith('Use')) {
        const rest = ef.type.slice(3);
        if (TECH_TO_IDX[rest] !== undefined) {
          kind = 0;
          mask = 1 << TECH_TO_IDX[rest];
        } else if (FLAVOR_TO_IDX[rest] !== undefined) {
          kind = 1;
          mask = 1 << FLAVOR_TO_IDX[rest];
        }
      } else if (ef.type === 'CookbookPrice' && ef.conditionType === 'CookbookRarity') {
        kind = 2;
        for (const r of (ef.conditionValueList || [])) {
          if (r >= 1 && r <= 5) mask |= (1 << r);
        }
      }
      w.u8v(kind);
      w.u8v(mask);
      w.f64v(ef.value || 0);
    }
  }

  w.u32v(skillAmberList.length);
  for (const { amberId, entry } of skillAmberList) {
    let techMask = 0;
    const techVal = [0, 0, 0, 0, 0, 0];
    for (const ef of entry.effs) {
      const ti = TECH_TO_IDX[ef.type];
      if (ti !== undefined) {
        techMask |= (1 << ti);
        techVal[ti] += ef.value || 0;
      }
    }
    w.u16v(amberId);
    w.u8v(techMask);
    w.u8v(0);
    w.f64v(entry.amp || 0);
    for (let a = 0; a < 6; a++) w.f64v(techVal[a]);
  }

  // Condiments (f64 to prevent f32 rounding drift at exact ceil boundaries!)
  if (condimentData && condimentData.K > 0) {
    w.u32v(condimentData.K);
    for (let i = 0; i < condimentData.K * R; i++) w.f64v(condimentData.bonus[i]);
    for (let r = 0; r < R; r++) w.f64v(condimentData.bestBonusForRecipe[r]);
  } else {
    w.u32v(0);
    for (let r = 0; r < R; r++) w.f64v(0);
  }

  return { bytes: w.finish(), amberNames };
}

export class WasmSolverBridge {
  constructor(instance) {
    this.instance = instance;
    this.ex = instance.exports;
    this.amberNames = [];
    this._engine = null;
    this._equipNameById = new Map();
    // Persistent scratch allocations in WASM memory
    this._stage01OutPtr = this.ex.wasm_alloc(256 * 4);
    this._deepRecPtr = this.ex.wasm_alloc(9 * 2);
    this._deepOutPtr = this.ex.wasm_alloc(128 * 4);
    this._fastCap = 0;
    this._fastInPtr = 0;
    this._fastOutPtr = 0;
  }

  static async createFromBytes(wasmBytes) {
    const { instance } = await WebAssembly.instantiate(wasmBytes, {});
    return new WasmSolverBridge(instance);
  }

  static async createFromUrl(url) {
    const resp = await fetch(url);
    if (!resp.ok) throw new Error(`Failed to fetch WASM (${resp.status}): ${url}`);
    const bytes = await resp.arrayBuffer();
    return WasmSolverBridge.createFromBytes(bytes);
  }

  initFromEngine(engine, searchTier = 1) {
    this._engine = engine;
    const encoded = encodeContextFromEngine(engine, searchTier);
    if (!encoded) return false;
    const { bytes, amberNames } = encoded;
    this.amberNames = amberNames;
    this._equipNameById.clear();
    const ctx = engine.initContext();
    for (const ep of (ctx.equipProtos || [])) {
      this._equipNameById.set(ep.id, ep.name);
    }

    const ptr = this.ex.wasm_alloc(bytes.length);
    new Uint8Array(this.ex.memory.buffer, ptr, bytes.length).set(bytes);
    const rc = this.ex.init_context(ptr, bytes.length);
    this.ex.wasm_free(ptr, bytes.length);
    if (rc !== 1) throw new Error(`WASM init_context failed with code ${rc}`);
    return true;
  }

  testSinglePrice(chefIdx, recIdx, qty) {
    return this.ex.test_single_price(chefIdx, recIdx, qty);
  }

  testOptimizeQty(chefs9, recs9, maxNodes = 3500, allowPartial = true) {
    const cPtr = this.ex.wasm_alloc(9 * 4);
    const rPtr = this.ex.wasm_alloc(9 * 4);
    const qPtr = this.ex.wasm_alloc(9 * 4);
    new Int32Array(this.ex.memory.buffer, cPtr, 9).set(chefs9);
    new Int32Array(this.ex.memory.buffer, rPtr, 9).set(recs9);
    const sc = this.ex.test_optimize_qty(cPtr, rPtr, maxNodes, allowPartial ? 1 : 0, qPtr);
    const qty = Int32Array.from(new Int32Array(this.ex.memory.buffer, qPtr, 9));
    this.ex.wasm_free(cPtr, 36);
    this.ex.wasm_free(rPtr, 36);
    this.ex.wasm_free(qPtr, 36);
    return { score: sc, qty };
  }

  runStage0And1() {
    const ok = this.ex.run_stage01(this._stage01OutPtr);
    if (ok !== 1) return null;
    const out = new Int32Array(this.ex.memory.buffer, this._stage01OutPtr, 256);
    const score = out[0];
    const chefs = [out[1], out[2], out[3]];
    const recipes = new Int32Array(9);
    const qty = new Int32Array(9);
    for (let i = 0; i < 9; i++) {
      recipes[i] = out[4 + i];
      qty[i] = out[13 + i];
    }
    const nElites = out[22];
    const elites = [];
    let off = 23;
    for (let e = 0; e < nElites; e++) {
      const eRecs = new Int32Array(9);
      for (let i = 0; i < 9; i++) eRecs[i] = out[off + 4 + i];
      elites.push({
        score: out[off],
        chefs: [out[off + 1], out[off + 2], out[off + 3]],
        recipes: eRecs,
      });
      off += 13;
    }
    return { score, chefs, recipes, qty, elites };
  }

  _ensureFastBuffers(n) {
    if (n <= this._fastCap) return;
    if (this._fastInPtr) this.ex.wasm_free(this._fastInPtr, this._fastCap * 12 * 2);
    if (this._fastOutPtr) this.ex.wasm_free(this._fastOutPtr, this._fastCap * 13 * 4);
    this._fastCap = Math.max(n, 64);
    this._fastInPtr = this.ex.wasm_alloc(this._fastCap * 12 * 2);
    this._fastOutPtr = this.ex.wasm_alloc(this._fastCap * 13 * 4);
  }

  evalBatchFast(tasks, onProgress = null) {
    const total = tasks.length;
    if (total === 0) return [];
    const CHUNK = 32;
    this._ensureFastBuffers(CHUNK);

    const results = [];
    let localBest = 0;
    let lastEmit = performance.now();

    for (let start = 0; start < total; start += CHUNK) {
      const len = Math.min(CHUNK, total - start);
      const inArr = new Uint16Array(this.ex.memory.buffer, this._fastInPtr, len * 12);
      for (let i = 0; i < len; i++) {
        const t = tasks[start + i];
        const b = i * 12;
        inArr[b] = t.team[0];
        inArr[b + 1] = t.team[1];
        inArr[b + 2] = t.team[2];
        for (let j = 0; j < 9; j++) inArr[b + 3 + j] = t.rec9[j];
      }
      const written = this.ex.eval_batch_fast(this._fastInPtr, len, this._fastOutPtr);
      const outArr = new Int32Array(this.ex.memory.buffer, this._fastOutPtr, written * 13);
      for (let i = 0; i < written; i++) {
        const ob = i * 13;
        const gt = outArr[ob];
        if (gt > localBest) localBest = gt;
        results.push({
          grandTotal: gt,
          team: [outArr[ob + 1], outArr[ob + 2], outArr[ob + 3]],
          rec9: [
            outArr[ob + 4], outArr[ob + 5], outArr[ob + 6],
            outArr[ob + 7], outArr[ob + 8], outArr[ob + 9],
            outArr[ob + 10], outArr[ob + 11], outArr[ob + 12],
          ],
        });
      }
      if (onProgress) {
        const now = performance.now();
        const done = start + len;
        if (now - lastEmit >= 150 || done === total) {
          lastEmit = now;
          onProgress(done, total, localBest);
        }
      }
    }
    return results;
  }

  evalTeamDeep(team, rec9) {
    const rIn = new Uint16Array(this.ex.memory.buffer, this._deepRecPtr, 9);
    for (let i = 0; i < 9; i++) rIn[i] = rec9[i];
    const ok = this.ex.eval_team_deep(team[0], team[1], team[2], this._deepRecPtr, this._deepOutPtr);
    if (ok !== 1) return null;
    return this._decodeFullTeamOut(this._deepOutPtr);
  }

  evalTeamDeepPhase1(team, rec9) {
    if (!this.ex.eval_team_deep_phase1) {
      const r = this.evalTeamDeep(team, rec9);
      return r ? { head: r, upg: null, fallback: true } : null;
    }
    const rIn = new Uint16Array(this.ex.memory.buffer, this._deepRecPtr, 9);
    for (let i = 0; i < 9; i++) rIn[i] = rec9[i];
    const out2Ptr = this.ex.wasm_alloc(128 * 4);
    try {
      const mask = this.ex.eval_team_deep_phase1(team[0], team[1], team[2], this._deepRecPtr, this._deepOutPtr, out2Ptr);
      if (mask <= 0) return null;
      const head = (mask & 1) ? this._decodeFullTeamOut(this._deepOutPtr) : null;
      const upg = (mask & 2) ? this._decodeFullTeamOut(out2Ptr) : null;
      return { head, upg, fallback: false };
    } finally {
      this.ex.wasm_free(out2Ptr, 128 * 4);
    }
  }

  evalTeamDeepPolishWl(ev, isUpgraded, whitelist3) {
    if (!this.ex.eval_team_deep_polish_wl) return ev;
    const rIn = new Uint16Array(this.ex.memory.buffer, this._deepRecPtr, 9);
    for (let i = 0; i < 9; i++) rIn[i] = ev.rec9[i];
    let wlPtr = 0;
    let wlTotal = 0;
    if (whitelist3 && whitelist3.length === 3) {
      const l0 = whitelist3[0].length;
      const l1 = whitelist3[1].length;
      const l2 = whitelist3[2].length;
      wlTotal = 3 + l0 + l1 + l2;
      wlPtr = this.ex.wasm_alloc(wlTotal * 4);
      const arr = new Int32Array(this.ex.memory.buffer, wlPtr, wlTotal);
      arr[0] = l0; arr[1] = l1; arr[2] = l2;
      let off = 3;
      for (let i = 0; i < l0; i++) arr[off++] = whitelist3[0][i];
      for (let i = 0; i < l1; i++) arr[off++] = whitelist3[1][i];
      for (let i = 0; i < l2; i++) arr[off++] = whitelist3[2][i];
    }
    try {
      const ok = this.ex.eval_team_deep_polish_wl(
        ev.team[0], ev.team[1], ev.team[2],
        this._deepRecPtr, isUpgraded ? 1 : 0,
        wlPtr, wlTotal, this._deepOutPtr,
      );
      if (ok !== 1) return ev;
      const polished = this._decodeFullTeamOut(this._deepOutPtr);
      return polished && polished.grandTotal > ev.grandTotal ? polished : ev;
    } finally {
      if (wlPtr) this.ex.wasm_free(wlPtr, wlTotal * 4);
    }
  }

  evalTeamUltra(team, rec9, skipExact2Opt = false) {
    const rIn = new Uint16Array(this.ex.memory.buffer, this._deepRecPtr, 9);
    for (let i = 0; i < 9; i++) rIn[i] = rec9[i];
    const ok = (skipExact2Opt && this.ex.eval_team_ultra_ex)
      ? this.ex.eval_team_ultra_ex(team[0], team[1], team[2], this._deepRecPtr, 1, this._deepOutPtr)
      : this.ex.eval_team_ultra(team[0], team[1], team[2], this._deepRecPtr, this._deepOutPtr);
    if (ok !== 1) return null;
    return this._decodeFullTeamOut(this._deepOutPtr);
  }

  exportGpuStaticTables() {
    if (!this.ex.export_gpu_static_tables) return null;
    const lenPtr = this.ex.wasm_alloc(4);
    let bufPtr = 0;
    let byteLen = 0;
    try {
      bufPtr = this.ex.export_gpu_static_tables(lenPtr);
      byteLen = new Uint32Array(this.ex.memory.buffer, lenPtr, 1)[0];
      if (!bufPtr || byteLen < 200) return null;
      const copy = new Uint8Array(byteLen);
      copy.set(new Uint8Array(this.ex.memory.buffer, bufPtr, byteLen));
      return copy.buffer;
    } finally {
      if (bufPtr && byteLen) this.ex.wasm_free(bufPtr, byteLen);
      this.ex.wasm_free(lenPtr, 4);
    }
  }

  exportEquipDiskGpuItems(ev) {
    if (!this.ex.export_equip_disk_gpu_items || !ev) return null;
    const rPtr = this.ex.wasm_alloc(9 * 2);
    const qPtr = this.ex.wasm_alloc(9 * 4);
    const eqPtr = this.ex.wasm_alloc(3 * 4);
    const uxPtr = this.ex.wasm_alloc(3 * 4);
    const usPtr = this.ex.wasm_alloc(3 * 4);
    const lenPtr = this.ex.wasm_alloc(4);
    let bufPtr = 0;
    let byteLen = 0;
    try {
      const rArr = new Uint16Array(this.ex.memory.buffer, rPtr, 9);
      const qArr = new Int32Array(this.ex.memory.buffer, qPtr, 9);
      for (let i = 0; i < 9; i++) { rArr[i] = ev.rec9[i]; qArr[i] = ev.qty9[i]; }
      new Int32Array(this.ex.memory.buffer, eqPtr, 3).set(ev.equipIds);
      new Int32Array(this.ex.memory.buffer, uxPtr, 3).set(ev.usedX);
      new Int32Array(this.ex.memory.buffer, usPtr, 3).set(ev.usedSuit);
      bufPtr = this.ex.export_equip_disk_gpu_items(
        ev.team[0], ev.team[1], ev.team[2], rPtr, qPtr, eqPtr, uxPtr, usPtr, lenPtr,
      );
      byteLen = new Uint32Array(this.ex.memory.buffer, lenPtr, 1)[0];
      if (!bufPtr || byteLen < 20) return null;
      const copy = new Uint8Array(byteLen);
      copy.set(new Uint8Array(this.ex.memory.buffer, bufPtr, byteLen));
      return copy.buffer;
    } finally {
      if (bufPtr && byteLen) this.ex.wasm_free(bufPtr, byteLen);
      this.ex.wasm_free(rPtr, 9 * 2);
      this.ex.wasm_free(qPtr, 9 * 4);
      this.ex.wasm_free(eqPtr, 3 * 4);
      this.ex.wasm_free(uxPtr, 3 * 4);
      this.ex.wasm_free(usPtr, 3 * 4);
      this.ex.wasm_free(lenPtr, 4);
    }
  }

  exportUltra2OptGpuCands(ev, teamSlotIdx) {
    if (!this.ex.export_ultra_2opt_gpu_cands || !ev) return null;
    const rPtr = this.ex.wasm_alloc(9 * 2);
    const eqPtr = this.ex.wasm_alloc(3 * 4);
    const uxPtr = this.ex.wasm_alloc(3 * 4);
    const usPtr = this.ex.wasm_alloc(3 * 4);
    const lenPtr = this.ex.wasm_alloc(4);
    let bufPtr = 0;
    let byteLen = 0;
    try {
      const rArr = new Uint16Array(this.ex.memory.buffer, rPtr, 9);
      for (let i = 0; i < 9; i++) rArr[i] = ev.rec9[i];
      new Int32Array(this.ex.memory.buffer, eqPtr, 3).set(ev.equipIds);
      new Int32Array(this.ex.memory.buffer, uxPtr, 3).set(ev.usedX);
      new Int32Array(this.ex.memory.buffer, usPtr, 3).set(ev.usedSuit);
      bufPtr = this.ex.export_ultra_2opt_gpu_cands(
        ev.team[0], ev.team[1], ev.team[2],
        rPtr, eqPtr, uxPtr, usPtr,
        ev.grandTotal | 0, teamSlotIdx >>> 0, lenPtr,
      );
      byteLen = new Uint32Array(this.ex.memory.buffer, lenPtr, 1)[0];
      if (!bufPtr || byteLen < 38 * 4) return null;
      const copy = new Uint8Array(byteLen);
      copy.set(new Uint8Array(this.ex.memory.buffer, bufPtr, byteLen));
      return copy.buffer;
    } finally {
      if (bufPtr && byteLen) this.ex.wasm_free(bufPtr, byteLen);
      this.ex.wasm_free(rPtr, 9 * 2);
      this.ex.wasm_free(eqPtr, 3 * 4);
      this.ex.wasm_free(uxPtr, 3 * 4);
      this.ex.wasm_free(usPtr, 3 * 4);
      this.ex.wasm_free(lenPtr, 4);
    }
  }

  applyUltra2OptGpuSurvivors(ev, survMovesU32) {
    if (!this.ex.apply_ultra_2opt_gpu_survivors || !ev) return ev;
    const survCnt = survMovesU32 ? (survMovesU32.length >>> 2) : 0;
    if (survCnt === 0) return ev;
    const rPtr = this.ex.wasm_alloc(9 * 2);
    const eqPtr = this.ex.wasm_alloc(3 * 4);
    const uxPtr = this.ex.wasm_alloc(3 * 4);
    const usPtr = this.ex.wasm_alloc(3 * 4);
    const sPtr = this.ex.wasm_alloc(survCnt * 4 * 4);
    try {
      const rArr = new Uint16Array(this.ex.memory.buffer, rPtr, 9);
      for (let i = 0; i < 9; i++) rArr[i] = ev.rec9[i];
      new Int32Array(this.ex.memory.buffer, eqPtr, 3).set(ev.equipIds);
      new Int32Array(this.ex.memory.buffer, uxPtr, 3).set(ev.usedX);
      new Int32Array(this.ex.memory.buffer, usPtr, 3).set(ev.usedSuit);
      new Uint32Array(this.ex.memory.buffer, sPtr, survCnt * 4).set(survMovesU32);
      const ok = this.ex.apply_ultra_2opt_gpu_survivors(
        ev.team[0], ev.team[1], ev.team[2],
        rPtr, eqPtr, uxPtr, usPtr, sPtr, survCnt, this._deepOutPtr,
      );
      if (ok !== 1) return ev;
      const outEv = this._decodeFullTeamOut(this._deepOutPtr);
      return outEv && outEv.grandTotal > ev.grandTotal ? outEv : ev;
    } finally {
      this.ex.wasm_free(rPtr, 9 * 2);
      this.ex.wasm_free(eqPtr, 3 * 4);
      this.ex.wasm_free(uxPtr, 3 * 4);
      this.ex.wasm_free(usPtr, 3 * 4);
      this.ex.wasm_free(sPtr, survCnt * 4 * 4);
    }
  }

  scanTriplesRange(chefList, startI0, endI0, maxOut = 320) {
    const n = chefList.length;
    if (n < 3 || startI0 >= endI0) return [];
    const inBytes = n * 2;
    const outCap = (maxOut + n) * 4;
    const outBytes = outCap * 4;
    const inPtr = this.ex.wasm_alloc(inBytes);
    const outPtr = this.ex.wasm_alloc(outBytes);
    try {
      const inArr = new Uint16Array(this.ex.memory.buffer, inPtr, n);
      for (let i = 0; i < n; i++) inArr[i] = chefList[i];
      const written = this.ex.scan_triples_range(inPtr, n, startI0, endI0, maxOut, outPtr);
      const outArr = new Uint32Array(this.ex.memory.buffer, outPtr, written * 4);
      const res = new Array(written);
      for (let i = 0; i < written; i++) {
        const b = i * 4;
        res[i] = {
          score: outArr[b] | 0,
          team: [outArr[b + 1], outArr[b + 2], outArr[b + 3]],
        };
      }
      return res;
    } finally {
      this.ex.wasm_free(inPtr, inBytes);
      this.ex.wasm_free(outPtr, outBytes);
    }
  }

  scanTriplesWideRange(chefList, startI0, endI0, maxOut = 260) {
    const n = chefList.length;
    if (n < 3 || startI0 >= endI0 || !this.ex.scan_triples_wide_range) return [];
    const inBytes = n * 2;
    const outCap = (maxOut + n) * 4;
    const outBytes = outCap * 4;
    const inPtr = this.ex.wasm_alloc(inBytes);
    const outPtr = this.ex.wasm_alloc(outBytes);
    try {
      const inArr = new Uint16Array(this.ex.memory.buffer, inPtr, n);
      for (let i = 0; i < n; i++) inArr[i] = chefList[i];
      const written = this.ex.scan_triples_wide_range(inPtr, n, startI0, endI0, maxOut, outPtr);
      const outArr = new Uint32Array(this.ex.memory.buffer, outPtr, written * 4);
      const res = new Array(written);
      for (let i = 0; i < written; i++) {
        const b = i * 4;
        res[i] = {
          score: outArr[b] | 0,
          team: [outArr[b + 1], outArr[b + 2], outArr[b + 3]],
        };
      }
      return res;
    } finally {
      this.ex.wasm_free(inPtr, inBytes);
      this.ex.wasm_free(outPtr, outBytes);
    }
  }

  buildScanGpuPayload(channel, chefList) {
    const n = chefList.length;
    if (n < 3 || !this.ex.build_scan_gpu_payload) return null;
    const inBytes = n * 2;
    const inPtr = this.ex.wasm_alloc(inBytes);
    const lenPtr = this.ex.wasm_alloc(4);
    let bufPtr = 0;
    let byteLen = 0;
    try {
      const inArr = new Uint16Array(this.ex.memory.buffer, inPtr, n);
      for (let i = 0; i < n; i++) inArr[i] = chefList[i];
      bufPtr = this.ex.build_scan_gpu_payload(channel ? 1 : 0, inPtr, n, lenPtr);
      byteLen = new Uint32Array(this.ex.memory.buffer, lenPtr, 1)[0];
      if (!bufPtr || byteLen < 64) return null;
      // Copy out of WASM linear memory so it can be transferred cleanly from Worker to main thread
      const copy = new Uint8Array(byteLen);
      copy.set(new Uint8Array(this.ex.memory.buffer, bufPtr, byteLen));
      return copy.buffer;
    } finally {
      if (bufPtr && byteLen) this.ex.wasm_free(bufPtr, byteLen);
      this.ex.wasm_free(inPtr, inBytes);
      this.ex.wasm_free(lenPtr, 4);
    }
  }

  _decodeFullTeamOut(outPtr = this._deepOutPtr) {
    const out = new Int32Array(this.ex.memory.buffer, outPtr, 128);
    const grandTotal = out[0];
    const scoreAfterDisk = out[1];
    const scoreAfterEquip = out[2];
    const condimentGain = out[3];
    const outTeam = [out[4], out[5], out[6]];
    const outRec9 = new Int32Array(9);
    const outQty9 = new Int32Array(9);
    const dishPreCond9 = new Int32Array(9);
    const condGains9 = new Int32Array(9);
    for (let i = 0; i < 9; i++) {
      outRec9[i] = out[7 + i];
      outQty9[i] = out[16 + i];
      dishPreCond9[i] = out[28 + i];
      condGains9[i] = out[40 + i];
    }

    const ctx = this._engine._ctx;
    const { ownChefs, activeRecipes, specialCache, condimentData, enableFullAuras, enableEquip, enableDiskAmber, enableCondiment } = ctx;
    const conds = condimentData ? condimentData.conds : [];

    const chefsOut = [0, 1, 2].map(k => {
      const ci = outTeam[k];
      const cObj = ownChefs[ci];
      const eqId = out[25 + k];
      const eqName = eqId >= 0 ? (this._equipNameById.get(eqId) || '') : (enableEquip ? '无厨具' : (cObj.remark || '自带/无厨具'));
      const cCid = out[37 + k];
      const cName = cCid >= 0 && conds[cCid] ? conds[cCid].name : '';

      let diskObj = null;
      if (out[49 + k] === 1) {
        const base = 52 + k * 16;
        const suitId = out[base];
        const maxLv = out[base + 1];
        const effLv = out[base + 2];
        const amberPriceGain = out[base + 3];
        const slotLen = out[base + 4];
        const slotColors = [];
        const ambers = [];
        for (let s = 0; s < slotLen; s++) {
          slotColors.push(SLOT_COLOR_NAME[out[base + 5 + s]] || '');
          const aid = out[base + 9 + s];
          if (aid === AMBER_ID_XIFENG) ambers.push(`席丰陨(+${effLv}份)`);
          else if (aid === AMBER_ID_NONE) ambers.push('无');
          else ambers.push(this.amberNames[aid] || '无');
        }
        diskObj = {
          level: maxLv,
          effLevel: effLv,
          suit: SUIT_NAMES[suitId] || '品级至上',
          slotColors,
          ambers,
          amberPriceGain,
        };
      }

      const recipes = [0, 1, 2].map(j => {
        const idx = k * 3 + j;
        const rObj = activeRecipes[outRec9[idx]];
        const q = outQty9[idx];
        const cGain = condGains9[idx];
        const finalTotal = dishPreCond9[idx] + cGain;
        return {
          recipe: rObj.name,
          count: q,
          singlePrice: Math.round(finalTotal / q),
          totalPrice: finalTotal,
          condiment: cGain > 0 ? cName : '',
          condimentGain: cGain,
        };
      });

      return {
        chef: cObj.name,
        equip: eqName,
        condiment: cName,
        auraDesc: (specialCache[ci] && specialCache[ci].auraDesc) || [],
        disk: diskObj,
        recipes,
      };
    });

    const formatted = {
      chefs: chefsOut,
      score: grandTotal,
      meta: {
        elapsedMs: 0,
        baseV3Score: 0,
        scoreAfterEquip,
        scoreAfterDisk,
        condimentGain,
        diskGain: scoreAfterDisk - scoreAfterEquip,
        mode: { enableFullAuras, enableEquip, enableDiskAmber, enableCondiment },
        backend: 'WASM·SIMD',
      },
    };

    return {
      grandTotal,
      team: outTeam,
      rec9: Array.from(outRec9),
      qty9: Array.from(outQty9),
      equipIds: [out[25], out[26], out[27]],
      usedX: [out[100], out[101], out[102]],
      usedSuit: [out[103], out[104], out[105]],
      formatted,
    };
  }
}
