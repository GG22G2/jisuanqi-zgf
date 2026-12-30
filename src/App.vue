<template>
  <div class="app-shell">
    <div class="app-layout">
    <TabGroup :selected-index="selectedTabIndex" @change="onTabChange">
      <TabList class="tab-header">
        <Tab v-for="tab in tabs" :key="tab.key" as="template" v-slot="{ selected }">
          <button type="button" class="tab-button" :class="{ active: selected }">
            {{ tab.label }}
          </button>
        </Tab>
      </TabList>

      <TabPanels class="tab-content-wrap">
        <TabPanel class="tab-panel">
        <div class="panel-card form-card">
          <div class="form-row">
            <label class="form-label">计算引擎</label>
            <select v-model="calPreset" class="control" @change="applyCalPreset(calPreset)">
              <option v-for="item in presetOptions" :key="item.value" :value="item.value">
                {{ item.label }}
              </option>
            </select>
          </div>

          <div v-if="!calConfig.useLegacyEngine" class="form-row">
            <label class="form-label">搜索强度</label>
            <select v-model="calConfig.searchDepth" class="control">
              <option value="fast">极速</option>
              <option value="balanced">均衡</option>
              <option value="max">max</option>
            </select>
          </div>

          <div class="form-row">
            <label class="form-label">数据范围</label>
            <select v-model="dataScope" class="control" @change="onDataScopeChange">
              <option v-for="item in dataScopeOptions" :key="item.value" :value="item.value">
                {{ item.label }}
              </option>
            </select>
          </div>

          <div class="form-row toggles-row">
            <label class="toggle-chip">
              <input v-model="calConfig.enableFullAuras" type="checkbox" :disabled="calConfig.useLegacyEngine" />
              <span>全跨厨师光环/减耗</span>
            </label>
            <label class="toggle-chip">
              <input v-model="calConfig.enableEquip" type="checkbox" :disabled="calConfig.useLegacyEngine" @change="calConfig.useEquip = calConfig.enableEquip" />
              <span>3星厨具</span>
            </label>
            <label class="toggle-chip">
              <input v-model="calConfig.enableDiskAmber" type="checkbox" :disabled="calConfig.useLegacyEngine" />
              <span>满级突破心法盘+附魔三件套</span>
            </label>
            <label class="toggle-chip">
              <input v-model="calConfig.enableCondiment" type="checkbox" :disabled="calConfig.useLegacyEngine" />
              <span>3星调料</span>
            </label>
            <label v-if="calConfig.enableCondiment && !calConfig.useLegacyEngine" class="toggle-chip">
              <input v-model="calConfig.uniqueCondiment" type="checkbox" />
              <span>3厨调料不重复</span>
            </label>
          </div>

          <div class="form-row">
            <label class="form-label">候选厨师最低星级</label>
            <select v-model.number="calConfig.chefMinRarity" class="control">
              <option v-for="item in 5" :key="item" :value="item">{{ item }}星</option>
            </select>
          </div>

          <div v-if="calConfig.useLegacyEngine && !simpleCal" class="form-row">
            <label class="form-label">候选菜谱数量(旧版参数)</label>
            <input
              v-model.number="calConfig.recipeLimit"
              class="control"
              type="number"
              min="10"
              max="200"
              step="10"
            />
          </div>

          <div v-if="calConfig.useLegacyEngine && !simpleCal" class="form-row">
            <label class="form-label">低分过滤比例(旧版参数)</label>
            <input
              v-model.number="calConfig.filterScoreRate"
              class="control"
              type="number"
              min="0.7"
              max="0.99"
              step="0.01"
            />
          </div>

          <div class="form-row action-row">
            <select v-model="currentRule" class="control rule-select">
              <option :value="''" disabled>请选择厨神计算器</option>
              <option v-for="item in ruleList" :key="item.value" :value="item.value">
                {{ item.label }}
              </option>
            </select>
            <button
              type="button"
              class="btn-primary"
              :disabled="currentRule === '' || isCalculating"
              @click="calculator"
            >
              {{ isCalculating ? '计算中...' : '计算' }}
            </button>
            <button
              v-if="isCalculating && !calConfig.useLegacyEngine"
              type="button"
              class="btn-cancel"
              @click="cancelCalc"
            >
              取消
            </button>
          </div>
        </div>

        <div v-if="isCalculating" class="progress-card">
          <div class="progress-head">
            <span class="progress-stage">{{ progressInfo.stage }}</span>
            <span class="progress-nums">
              <span v-if="progressInfo.workers > 1 || progressInfo.backend" class="progress-worker-pill">
                {{ progressInfo.workers }}核 {{ progressInfo.backend || '并行' }}
              </span>
              <span>{{ progressInfo.percent }}%</span>
              <span class="progress-time">{{ (progressInfo.elapsedMs / 1000).toFixed(1) }}s</span>
            </span>
          </div>
          <div class="progress-track">
            <div class="progress-fill" :style="{ width: progressInfo.percent + '%' }"></div>
          </div>
          <div class="progress-foot">
            <span class="progress-detail">{{ progressInfo.detail }}</span>
            <span v-if="progressInfo.bestScore > 0" class="progress-live-best">
              当前最优 <strong>{{ progressInfo.bestScore }}</strong>
            </span>
          </div>
        </div>

        <div v-if="topScore !== null" class="top-score-card">
          <div class="top-score-meta">
            <span class="top-score-label">当前最高分</span>
            <span class="top-score-tip">
              <template v-if="resultMeta">
                用时 {{ resultMeta.elapsedMs }}ms
                <template v-if="resultMeta.backend || resultMeta.workersUsed > 1">
                  · {{ resultMeta.workersUsed || 1 }}核 {{ resultMeta.backend || '并行' }}
                </template>
                <template v-if="resultMeta.teamsScreened"> · 初筛 {{ resultMeta.teamsScreened }} 组 / 精修 {{ resultMeta.deepPolished }} 组</template>
                <template v-if="resultMeta.diskGain"> · 心法盘/遗玉 +{{ resultMeta.diskGain }}</template>
                <template v-if="resultMeta.condimentGain"> · 调料 +{{ resultMeta.condimentGain }}</template>
              </template>
              <template v-else>基于当前规则与筛选参数</template>
            </span>
          </div>
          <span class="top-score-value">{{ topScore }}</span>
        </div>

        <div v-else-if="!isCalculating" class="empty-result-card">
          <div class="empty-result-title">还没有计算结果</div>
          <div class="empty-result-desc">选择规则后点击"计算"，结果会在这里展示。</div>
        </div>

        <div v-if="topChefs.length" class="top-chef-grid">
          <div
            v-for="(topChef, index) in topChefs"
            :key="`${topChef.chef}-${index}`"
            class="chef-card"
          >
            <div class="chef-top-bar">
              <div class="chef-rank">#{{ index + 1 }}</div>
              <div v-if="topChef.auraDesc && topChef.auraDesc.length" class="chef-aura-tag">
                光环: {{ topChef.auraDesc.join('；') }}
              </div>
            </div>
            <div class="chef-head">
              <div class="chef-name">{{ topChef.chef }}</div>
              <div class="chef-equip">
                厨具：{{ topChef.equip || '未佩戴' }}
                <template v-if="topChef.condiment"> · 调料：{{ topChef.condiment }}</template>
              </div>
            </div>
            <div v-if="topChef.disk" class="chef-disk-box">
              <div class="disk-header">
                <span>心法盘 Lv.{{ topChef.disk.level }}<template v-if="topChef.disk.effLevel > topChef.disk.level">(强化→Lv.{{ topChef.disk.effLevel }})</template></span>
                <span class="disk-suit-badge">{{ topChef.disk.suit }} 3件套</span>
              </div>
              <div class="disk-slots">
                <span v-for="(amb, aIdx) in topChef.disk.ambers" :key="aIdx" class="disk-slot-pill">
                  {{ topChef.disk.slotColors[aIdx] || '槽' }}:{{ amb }}
                </span>
              </div>
            </div>
            <div class="chef-columns">
              <div class="chef-column">
                <div class="chef-column-title">菜谱 / 调料</div>
                <div class="chef-recipes">
                  <div v-for="(recipe, recipeIndex) in topChef.recipes || []" :key="recipeIndex" class="recipe-line">
                    <span>{{ recipe.recipe }}</span>
                    <span v-if="recipe.condiment" class="condiment-badge">{{ recipe.condiment }}</span>
                  </div>
                </div>
              </div>
              <div class="chef-column">
                <div class="chef-column-title">份数 / 单价</div>
                <div class="chef-values">
                  <div v-for="(recipe, recipeIndex) in topChef.recipes || []" :key="recipeIndex">
                    x{{ recipe.count }} · {{ recipe.singlePrice }}
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
        </TabPanel>

        <TabPanel class="tab-panel">
        <div class="panel-card form-card">
          <div class="form-row">
            <button type="button" class="btn-primary" @click="reloadGameData">加载游戏数据</button>
          </div>
          <div class="tips-text">
            说明: [加载游戏数据] 是从图鉴网拿最新的厨师，菜谱等数据。只需要在图鉴网数据更新后重新加载一次即可。
          </div>

          <div class="form-row">
            <span>官方数据导入（厨子满级满阶才会导入）</span>
          </div>

          <div class="form-row action-row">
            <input
              v-model="dataCode"
              class="control"
              type="text"
              placeholder="在游戏设置页面获取校验码"
            />
            <button type="button" class="btn-primary" @click="saveRecipesAndChefsData">
              导入数据
            </button>
          </div>
        </div>
        </TabPanel>

        <TabPanel class="tab-panel desc-panel">
        <div class="panel-card">
          <p>奖励倍数取自白采菊花，游戏数据取自图鉴网。</p>
          <p>已升级至 Rust WASM（SIMD128 + 栈上零分配）+ 多核 Web Worker 动态任务窃取引擎（多目标束搜索 + 280无序划分 + 非满份数精确分支定界 + 强化双起点 2-opt）。</p>
          <p>已支持：全跨厨师光环（Partial / Next 自动最优座次 / PerRank / SameSkill / PerSkill）、食材减耗技能（解鲁/雷恩/泳舞鸥/绛/冬花）、全量 3 星厨具、满级突破心法盘（真实红/绿/蓝颜色槽 + 第4万能槽 + 品级至上/全技法/强化玉 3 件套 + 多席丰陨提上限）、1厨1调料 3 星调料。</p>
          <p>支持「极速」「均衡」「max」三档搜索强度（默认均衡；max 档面向极限冲榜，集成全量 C(N,3) 厨师空间穷举扫描、条件光环边际感知、Top-300 多样性精修、厨具原型多起点、调料集群换菜、2 轮闭环 14 轮破坏重构 ILS、全组合席丰陨穷举与精确目标 280 划分/2-opt 精修），并保留「原版旧引擎」同场对照。</p>
        </div>
        </TabPanel>
      </TabPanels>
    </TabGroup>
    </div>
  </div>

  <div class="toast-stack">
    <div
      v-for="item in notifications"
      :key="item.id"
      class="toast-item"
      :class="`toast-${item.type}`"
    >
      <div class="toast-title">{{ item.title }}</div>
      <div class="toast-message">{{ item.message }}</div>
    </div>
  </div>
</template>

<script>
import { TabGroup, TabList, Tab, TabPanels, TabPanel } from '@headlessui/vue'
import { CalConfig } from './core/core.js'
import { parseData, Task } from './core/task.js'
import { cancelActiveSolve } from './core/optPool.js'
import { markRaw, toRaw } from 'vue'

export default {
  components: {
    TabGroup,
    TabList,
    Tab,
    TabPanels,
    TabPanel,
  },
  data() {
    // 获取URL参数
    // http://localhost:4173/jisuanqi-zgf?useAll=true
    const urlParams = new URLSearchParams(window.location.search)
    const useAll = urlParams.get('useAll') === 'true'
    const dataScopeOptions = [
      { label: '个人真实存档（自有厨师与菜谱，按实际修炼/专精）', value: 'archive' },
      { label: '自有厨师全修炼（限定已有厨师满修炼 + 全菜谱满专精）', value: 'owned_max' },
      { label: '全图鉴理论极限（全官方厨师满修炼 + 全菜谱满专精，无需存档）', value: 'all_max' },
    ]
    const initialDataScope = useAll ? 'all_max' : 'archive'

    // 没有进度条机制，所以手机端计算简单一点
    const isMobile = this.isMobile()

    const presetOptions = [
      { label: '新版引擎（支持下方系统开关自由组合）', value: 'v3' },
      { label: '原版旧引擎（保留对照）', value: 'legacy' },
    ]
    const presetConfigs = {
      v3: {
        useLegacyEngine: false,
        enableFullAuras: true,
        enableEquip: true,
        enableDiskAmber: true,
        enableCondiment: true,
        uniqueEquip: true,
        uniqueCondiment: false,
        beamWidth: isMobile ? 140 : 200,
        maxGroupsKeep: isMobile ? 400 : 550,
        lnsRounds: 4,
        searchDepth: isMobile ? 'fast' : 'balanced',
      },
      legacy: {
        useLegacyEngine: true,
        deepLimit: [1, 7, 6, 4, 3, 3, 3, 3, 5, 10],
        recipeLimit: 120,
        filterScoreRate: 0.92,
        ownChefTopK: 5,
        baseOwnChefTopK: 3,
        recipePerturbRuns: 4,
        recipeCandidateExpandRate: 1.35,
        recipeCandidateExpandMax: 60,
        estimatedCandidateKeepRate: 1.12,
        maxEstimatedCandidateExtra: 800,
        useEquip: false,
        enableFullAuras: false,
        enableEquip: false,
        enableDiskAmber: false,
        enableCondiment: false,
      },
    }
    const defaultPreset = 'v3'
    const calConfig = new CalConfig([1, 7, 6, 4, 3, 3, 3, 3, 5, 10], 120, 5, 0.92, false, useAll)
    const applyPresetConfig = (config, presetKey) => {
      const preset = presetConfigs[presetKey] || presetConfigs.v3
      config.useLegacyEngine = !!preset.useLegacyEngine
      config.enableFullAuras = !!preset.enableFullAuras
      config.enableEquip = !!preset.enableEquip
      config.useEquip = !!preset.enableEquip
      config.enableDiskAmber = !!preset.enableDiskAmber
      config.enableCondiment = !!preset.enableCondiment
      config.uniqueEquip = preset.uniqueEquip !== false
      config.uniqueCondiment = !!preset.uniqueCondiment
      if (preset.searchDepth) config.searchDepth = preset.searchDepth
      if (preset.beamWidth) config.beamWidth = preset.beamWidth
      if (preset.maxGroupsKeep) config.maxGroupsKeep = preset.maxGroupsKeep
      if (preset.lnsRounds) config.lnsRounds = preset.lnsRounds
      if (preset.deepLimit) config.deepLimit = preset.deepLimit.slice()
      if (preset.recipeLimit) config.recipeLimit = preset.recipeLimit
      if (preset.filterScoreRate) config.filterScoreRate = preset.filterScoreRate
    }
    applyPresetConfig(calConfig, defaultPreset)
    return {
      tabs: [
        { key: 'calculator', label: '计算器' },
        { key: 'data', label: '数据' },
        { key: 'desc', label: '说明' },
      ],
      activeTab: 'calculator',
      notifications: [],
      nextNotificationId: 1,
      simpleCal: isMobile,
      calPreset: defaultPreset,
      presetOptions,
      presetConfigs,
      dataScope: initialDataScope,
      dataScopeOptions,
      calConfig,
      percentage: 0,
      showPercentage: false,
      isCalculating: false,
      calcCancelled: false,
      progressInfo: {
        percent: 0,
        stage: '准备中...',
        detail: '',
        bestScore: 0,
        workers: 1,
        backend: '',
        elapsedMs: 0,
      },
      dataCode: '',
      currentRule: '',
      ruleList: [],
      curWeekRule: null,
      topChefs: [],
      topScore: null,
      resultMeta: null,
    }
  },
  computed: {
    selectedTabIndex() {
      const index = this.tabs.findIndex((tab) => tab.key === this.activeTab)
      return index >= 0 ? index : 0
    },
  },
  async created() {
    this.init()
    window.onmessage = (event) => {
      const pct = Math.round(event.data)
      if (!Number.isNaN(pct)) {
        this.percentage = pct
        if (this.isCalculating && this.calConfig.useLegacyEngine) {
          this.progressInfo.percent = Math.max(0, Math.min(100, pct))
          this.progressInfo.stage = '原版旧引擎计算中...'
          this.progressInfo.detail = `旧版 DFS / GPU 枚举进度 ${this.progressInfo.percent}%`
        }
      }
    }
  },
  methods: {
    onTabChange(index) {
      const tab = this.tabs[index]
      if (tab) {
        this.activeTab = tab.key
      }
    },
    isMobile() {
      return navigator.userAgent.match(
        /(phone|pad|pod|iPhone|iPod|ios|iPad|Android|Mobile|BlackBerry|IEMobile|MQQBrowser|JUC|Fennec|wOSBrowser|BrowserNG|WebOS|Symbian|Windows Phone)/i,
      )
    },
    onDataScopeChange() {
      this.calConfig.useAll = this.dataScope === 'all_max'
      // 切换到自有厨师全修炼 / 全图鉴理论极限时，若当前是旧版或未开全系统，自动保持/切换极限满配更顺手
      // 数据范围与下方系统开关完全正交；若需算光环/厨具/心法盘/调料，保持新版引擎即可
    },
    applyCalPreset(presetKey) {
      const preset = this.presetConfigs[presetKey] || this.presetConfigs.v3
      if (!preset) return
      this.calConfig.useLegacyEngine = !!preset.useLegacyEngine
      this.calConfig.enableFullAuras = !!preset.enableFullAuras
      this.calConfig.enableEquip = !!preset.enableEquip
      this.calConfig.useEquip = !!preset.enableEquip
      this.calConfig.enableDiskAmber = !!preset.enableDiskAmber
      this.calConfig.enableCondiment = !!preset.enableCondiment
      this.calConfig.uniqueEquip = preset.uniqueEquip !== false
      this.calConfig.uniqueCondiment = !!preset.uniqueCondiment
      if (preset.searchDepth) this.calConfig.searchDepth = preset.searchDepth
      if (preset.beamWidth) this.calConfig.beamWidth = preset.beamWidth
      if (preset.maxGroupsKeep) this.calConfig.maxGroupsKeep = preset.maxGroupsKeep
      if (preset.lnsRounds) this.calConfig.lnsRounds = preset.lnsRounds
      if (preset.deepLimit) this.calConfig.deepLimit = preset.deepLimit.slice()
      if (preset.recipeLimit) this.calConfig.recipeLimit = preset.recipeLimit
      if (preset.filterScoreRate) this.calConfig.filterScoreRate = preset.filterScoreRate
    },
    cancelCalc() {
      this.calcCancelled = true
      cancelActiveSolve()
      this.isCalculating = false
      this.showPercentage = false
      this.errorNotify('已取消计算', '已中止所有后台计算线程', 'info')
    },
    async calculator() {
      this.topChefs.length = 0
      this.topScore = null
      this.resultMeta = null
      this.calcCancelled = false

      const { officialGameData, myGameData } = await this.loadData()
      if (myGameData == null || officialGameData == null) {
        const msg = this.dataScope === 'owned_max'
          ? '「自有厨师全修炼」需要读取你的已有厨师列表，请先在【数据】页导入个人存档（校验码）'
          : '缺少数据，请先在【数据】页导入个人存档，或切换数据范围为「全图鉴理论极限」'
        this.errorNotify('无法计算', msg, 'error')
        return
      }

      this.percentage = 0
      this.showPercentage = true
      this.isCalculating = true
      this.progressInfo = {
        percent: 2,
        stage: this.calConfig.useLegacyEngine ? '原版旧引擎启动中...' : '准备多核计算...',
        detail: '正在拉取或解析比赛规则...',
        bestScore: 0,
        workers: 1,
        backend: '',
        elapsedMs: 0,
      }

      let ruleStr = null
      try {
        if (this.currentRule === -1) {
          ruleStr = toRaw(this.curWeekRule)
        } else {
          ruleStr = markRaw(await this.getRule(this.currentRule))
        }
      } catch (e) {
        // 忽略后续统一处理 ruleStr 为空
      }
      if (ruleStr == null) {
        this.isCalculating = false
        this.showPercentage = false
        this.errorNotify('获取规则失败', '', 'error')
        return
      }

      try {
        const topResult = await Task.main(officialGameData, myGameData, ruleStr, this.calConfig, (p) => {
          if (!this.isCalculating) return
          this.percentage = p.percent
          this.progressInfo = p
        })
        if (this.calcCancelled) return
        if (topResult == null || !topResult[0]) {
          this.errorNotify('无法计算', '规则不符合预期', 'error')
          this.deleteRule(this.currentRule)
          return
        }
        this.topChefs = topResult[0].chefs
        this.topScore = topResult[0].score
        this.resultMeta = topResult[0].meta || null
      } catch (err) {
        if (!this.calcCancelled) {
          console.error(err)
          this.errorNotify('计算异常', err && err.message ? err.message : String(err), 'error')
        }
      } finally {
        this.isCalculating = false
        this.showPercentage = false
      }
    },
    errorNotify(title, message, type) {
      const id = this.nextNotificationId
      this.nextNotificationId += 1
      this.notifications.push({
        id,
        title,
        message,
        type: type || 'info',
      })
      setTimeout(() => {
        this.notifications = this.notifications.filter((item) => item.id !== id)
      }, 2800)
    },
    async getRule(ruleTime) {
      const oldRule = localStorage.getItem(ruleTime)
      if (oldRule) {
        return JSON.parse(oldRule)
      }
      // ruleTime = '2026-01-06T5:00:00.000Z';   //2026-01-02 13:00:00
      const requestTime = new Date(ruleTime).toISOString()
      const ruleStr = await (await fetch(`https://i.baochaojianghu.com/api/get_rule?time=${requestTime}`)).json()
      localStorage.setItem(ruleTime, JSON.stringify(ruleStr))
      return ruleStr
    },
    deleteRule(ruleTime) {
      localStorage.removeItem(ruleTime)
    },
    async init() {
      await this.initRuleSelected()
    },
    async loadData() {
      let gameData = await this.getOfficeGameData()
      if (gameData == null) {
        return {
          officialGameData: null,
          myGameData: null,
        }
      }

      if (this.dataScope === 'all_max' || this.calConfig.useAll) {
        // 全图鉴模式：不依赖个人存档，全官方厨师满修炼 + 全菜谱满专精
        this.calConfig.useAll = true
        const syntheticMyData = {
          chefs: gameData.chefs.map((c) => ({ id: c.chefId, got: '是', ult: '是' })),
          recipes: gameData.recipes.map((r) => ({ id: r.recipeId, got: '是', ex: '是' })),
        }
        return parseData(gameData, syntheticMyData, this.calConfig)
      }

      let myGameData = localStorage.getItem('myGameData')
      if (myGameData == null) {
        return {
          officialGameData: null,
          myGameData: null,
        }
      }

      myGameData = JSON.parse(myGameData)
      this.calConfig.useAll = false

      if (this.dataScope === 'owned_max') {
        // 自有厨师全修炼：仅保留存档中已拥有的厨师并全部设为满修炼 + 全官方菜谱满专精
        const ownedChefsMax = (myGameData.chefs || [])
          .filter((c) => c.got === '是')
          .map((c) => ({ id: c.id, got: '是', ult: '是' }))
        const allRecipesMax = gameData.recipes.map((r) => ({ id: r.recipeId, got: '是', ex: '是' }))
        return parseData(gameData, { chefs: ownedChefsMax, recipes: allRecipesMax }, this.calConfig)
      }

      return parseData(gameData, myGameData, this.calConfig)
    },
    async initRuleSelected() {
      const data = await (await fetch('https://i.baochaojianghu.com/api/get_etc_rule')).json()
      // 如果是周五下午到周日22点，则尝试获取本周的厨神数据
      const curWeekRuleResult = await this.getCurrentWeekRule()

      this.ruleList = []
      const ruleList = this.ruleList
      if (curWeekRuleResult) {
        this.ruleList.push({
          label: '本周御前',
          value: -1,
        })
      }
      for (const item of data) {
        ruleList.push({
          label: item.tag,
          value: item.start_time,
        })
      }
    },
    async getCurrentWeekRule() {
      // 获得今天日期时间
      const curData = new Date()
      const curTime = curData.getTime()
      // 设置时间为下午13:00:00
      curData.setHours(13, 0, 0, 0)
      // 获得今天与星期五的日差
      const week = 5 - (curData.getDay() ? curData.getDay() : 7)
      // 当天下午13:00:00的时间戳加上今天与周五的日差得到结果时间戳
      const startTime = curData.getTime() + week * 86400000
      // 周日22点
      const endTime = startTime + 205200000
      let curWeekRule = null
      if (curTime >= startTime && curTime <= endTime) {
        curWeekRule = await (await fetch('https://i.baochaojianghu.com/api/get_rule')).json()
        this.curWeekRule = curWeekRule
        return true
      }
      return false
    },
    async loadMyData(code) {
      const data = await (
        await fetch(`https://yx518.com/api/archive.do?token=${code}&_=${new Date().getTime()}`)
      ).json()
      return data.msg
    },
    async saveRecipesAndChefsData() {
      const data = await this.loadMyData(this.dataCode)
      if (data != null && data !== '' && data !== '数据过期') {
        this.errorNotify('加载成功', '加载个人成功', 'success')
        localStorage.setItem('myGameData', JSON.stringify(data))
      } else {
        this.errorNotify('加载失败', data, 'error')
      }
    },
    async getOfficeGameData() {
      let gameData = localStorage.getItem('gameData')

      if (gameData != null) {
        try {
          const parsed = JSON.parse(gameData)
          // 如果本地缓存的旧数据中 chef 还在使用旧的 ultimateSkill 字段（或数据不全），自动升级为最新官方数据
          if (!parsed.chefs || parsed.chefs.length < 800 || !parsed.chefs[0].ultimateSkillList || !parsed.disks || !parsed.condiments) {
            console.log('[GameData] 检测到本地缓存为旧版官方数据，自动更新至最新数据...')
            gameData = await this.reloadGameData()
          }
        } catch (e) {
          gameData = await this.reloadGameData()
        }
      } else {
        gameData = await this.reloadGameData()
      }

      if (gameData != null) {
        gameData = JSON.parse(gameData)
        return gameData
      }
      return null
    },
    async reloadGameData() {
      const data = await (
        await fetch(`https://h5.baochaojianghu.com/data/data.min.json?v=${new Date().getTime()}`)
      ).json()
      const dateStr = JSON.stringify(data)
      localStorage.setItem('gameData', dateStr)
      this.errorNotify('加载成功', '加载游戏数据成功', 'success')
      return dateStr
    },
  },
}
</script>

<style scoped>
.app-shell {
  width: 100%;
  max-width: 1140px;
  margin: 0 auto;
  padding: 12px 16px 16px;
  text-align: left;
  box-sizing: border-box;
  min-height: 100dvh;
  max-height: 100dvh;
  overflow: hidden;
}

.app-layout {
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  min-height: 0;
}

.tab-header {
  display: flex;
  gap: 6px;
  align-items: center;
  margin-bottom: 8px;
}

.tab-button {
  border: 1px solid var(--color-border);
  background: var(--color-surface-soft);
  color: var(--color-text-muted);
  border-radius: 8px;
  padding: 8px 14px;
  cursor: pointer;
  font-size: 13px;
  line-height: 1.1;
  font-weight: 500;
  transition: all 0.2s ease;
}

.tab-button:hover {
  color: var(--color-primary);
  border-color: var(--color-border-strong);
  background: #f1f7f4;
}

.tab-button.active {
  color: var(--color-primary);
  background: var(--color-primary-soft);
  border-color: #b9d9ce;
  box-shadow: 0 6px 14px rgba(47, 138, 116, 0.14);
}

.tab-content-wrap {
  border: 1px solid var(--color-border);
  background: var(--color-surface);
  border-radius: 14px;
  padding: 14px;
  box-shadow: 0 14px 32px rgba(56, 81, 69, 0.08);
  flex: 1;
  min-height: 0;
  overflow: hidden;
}

.tab-panel {
  width: 100%;
  height: 100%;
  overflow-y: auto;
}

.panel-card {
  border: 1px solid var(--color-border);
  border-radius: 10px;
  padding: 12px 14px;
  background: var(--color-surface-soft);
}

.form-card {
  max-width: 760px;
}

.form-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 10px;
  margin: 0 0 10px;
}

.form-row:last-child {
  margin-bottom: 0;
}

.form-label {
  min-width: 220px;
  color: var(--color-text);
  font-size: 13px;
  line-height: 18px;
  font-weight: 500;
}

.control {
  height: 34px;
  min-width: 110px;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  padding: 0 10px;
  font-size: 13px;
  color: var(--color-text);
  background: var(--color-surface);
  outline: none;
  transition: border-color 0.2s ease, box-shadow 0.2s ease, background-color 0.2s ease;
  box-sizing: border-box;
}

.control:focus {
  border-color: var(--color-primary);
  box-shadow: 0 0 0 3px rgba(47, 138, 116, 0.15);
}

.rule-select {
  min-width: 320px;
}

.switch {
  position: relative;
  width: 46px;
  height: 26px;
  display: inline-block;
  cursor: pointer;
}

.switch-input {
  opacity: 0;
  width: 0;
  height: 0;
  position: absolute;
}

.switch-track {
  position: absolute;
  inset: 0;
  border-radius: 999px;
  border: 1px solid var(--color-border);
  background: #c7d5cd;
  transition: background-color 0.2s ease, border-color 0.2s ease;
}

.switch-track::after {
  content: '';
  position: absolute;
  top: 2px;
  left: 2px;
  width: 20px;
  height: 20px;
  border-radius: 50%;
  background: var(--color-surface);
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.15);
  transition: transform 0.2s ease;
}

.switch-input:checked + .switch-track {
  background: var(--color-primary);
  border-color: var(--color-primary);
}

.switch-input:checked + .switch-track::after {
  transform: translateX(20px);
}

.switch-input:focus-visible + .switch-track {
  outline: 2px solid rgba(47, 138, 116, 0.5);
  outline-offset: 2px;
}

.btn-primary {
  border: 1px solid var(--color-primary);
  background: var(--color-primary);
  color: #f7fffb;
  border-radius: 8px;
  height: 34px;
  padding: 0 16px;
  cursor: pointer;
  font-size: 13px;
  font-weight: 600;
  box-shadow: 0 6px 16px rgba(47, 138, 116, 0.24);
  transition: background-color 0.2s ease, border-color 0.2s ease, box-shadow 0.2s ease,
    transform 0.05s ease;
}

.btn-primary:not(:disabled):hover {
  background: var(--color-primary-hover);
  border-color: var(--color-primary-hover);
  box-shadow: 0 8px 18px rgba(37, 111, 94, 0.28);
}

.btn-primary:not(:disabled):active {
  background: #1f5f50;
  border-color: #1f5f50;
  box-shadow: 0 4px 10px rgba(31, 95, 80, 0.28);
  transform: translateY(1px);
}

.btn-primary:focus-visible {
  outline: 2px solid rgba(47, 138, 116, 0.45);
  outline-offset: 1px;
}

.btn-primary:disabled {
  background: #d8e2dd;
  border-color: #d8e2dd;
  color: #9aaba2;
  opacity: 1;
  cursor: not-allowed;
  box-shadow: none;
}

.btn-cancel {
  border: 1px solid #d7c7c7;
  background: #fff5f5;
  color: #b43c3c;
  border-radius: 8px;
  height: 34px;
  padding: 0 12px;
  cursor: pointer;
  font-size: 13px;
  font-weight: 600;
  transition: background-color 0.2s ease, border-color 0.2s ease;
}

.btn-cancel:hover {
  background: #ffe7e7;
  border-color: #e2a5a5;
}

.progress-card {
  margin: 12px 0 8px;
  padding: 12px 14px;
  border-radius: 10px;
  background: #f5fbf8;
  border: 1px solid #c5dfd3;
  max-width: 760px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.progress-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  font-size: 13px;
}

.progress-stage {
  font-weight: 600;
  color: var(--color-text);
}

.progress-nums {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
  font-weight: 600;
  color: var(--color-primary);
}

.progress-worker-pill {
  background: #dff3ea;
  color: #1d6452;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 11px;
}

.progress-time {
  color: var(--color-muted);
  font-weight: 500;
  min-width: 34px;
  text-align: right;
}

.progress-track {
  width: 100%;
  height: 8px;
  border-radius: 999px;
  background: #dcebe4;
  overflow: hidden;
}

.progress-fill {
  height: 100%;
  border-radius: 999px;
  background: linear-gradient(90deg, #2f8a74, #4db397);
  transition: width 0.16s ease-out;
}

.progress-foot {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  font-size: 12px;
  color: var(--color-muted);
  flex-wrap: wrap;
}

.progress-live-best {
  color: #1d6452;
}

.progress-live-best strong {
  font-size: 13px;
  color: #145343;
}

.top-score-card {
  margin: 12px 0 8px;
  padding: 10px 14px;
  border-radius: 10px;
  background: linear-gradient(130deg, var(--color-primary-soft), #f0faf6);
  border: 1px solid #b8dacc;
  color: var(--color-text);
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 18px;
  max-width: 760px;
}

.top-score-meta {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.top-score-label {
  font-size: 12px;
  color: var(--color-text-muted);
}

.top-score-tip {
  font-size: 11px;
  color: #799185;
}

.top-score-value {
  font-size: 22px;
  font-weight: 700;
  letter-spacing: 0.01em;
  color: var(--color-primary);
}

.empty-result-card {
  margin: 12px 0 8px;
  padding: 12px;
  border-radius: 10px;
  border: 1px dashed var(--color-border-strong);
  background: #f7fbf8;
  max-width: 760px;
}

.empty-result-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--color-text);
}

.empty-result-desc {
  margin-top: 4px;
  font-size: 12px;
  color: var(--color-text-muted);
}

.top-chef-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(320px, 1fr));
  gap: 14px;
  margin-top: 8px;
}

.chef-card {
  border: 1px solid var(--color-border);
  border-radius: 12px;
  padding: 14px;
  display: flex;
  flex-direction: column;
  gap: 12px;
  font-size: 14px;
  color: var(--color-text);
  background: var(--color-surface);
  box-shadow: 0 8px 20px rgba(48, 76, 63, 0.08);
}

.chef-rank {
  width: fit-content;
  font-size: 12px;
  line-height: 1;
  padding: 6px 8px;
  border-radius: 999px;
  background: var(--color-primary-soft);
  color: var(--color-primary);
  font-weight: 700;
}

.chef-head {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  align-items: baseline;
}

.chef-name {
  font-weight: 700;
  font-size: 16px;
}

.chef-equip {
  color: var(--color-text-muted);
  font-size: 13px;
}

.chef-columns {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 12px;
}

.chef-column {
  border: 1px solid var(--color-border);
  border-radius: 10px;
  padding: 10px;
  background: #fbfdfb;
}

.chef-column-title {
  font-size: 12px;
  color: #779185;
  margin-bottom: 8px;
  font-weight: 600;
}

.chef-recipes,
.chef-values {
  display: flex;
  flex-direction: column;
  gap: 7px;
  font-size: 13px;
}

.chef-values {
  color: var(--color-text-muted);
}

.toggles-row {
  gap: 8px;
}

.toggle-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 5px 10px;
  border-radius: 999px;
  border: 1px solid var(--color-border);
  background: var(--color-surface);
  font-size: 12px;
  color: var(--color-text);
  cursor: pointer;
  user-select: none;
}

.toggle-chip input {
  accent-color: var(--color-primary);
}

.toggle-chip-highlight {
  background: #e9f7f2;
  border-color: #9ed2c0;
  color: #1c5f4d;
  font-weight: 600;
}

.chef-top-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}

.chef-aura-tag {
  font-size: 11px;
  color: #1f6b57;
  background: #e7f6f0;
  border: 1px solid #bfe3d5;
  padding: 3px 8px;
  border-radius: 6px;
}

.chef-disk-box {
  background: #f4faf7;
  border: 1px solid #cde4da;
  border-radius: 8px;
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.disk-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-size: 12px;
  font-weight: 600;
  color: #255a4b;
}

.disk-suit-badge {
  background: var(--color-primary);
  color: #fff;
  padding: 2px 7px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
}

.disk-slots {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
}

.disk-slot-pill {
  font-size: 11px;
  padding: 2px 6px;
  border-radius: 6px;
  background: #fff;
  border: 1px solid #d5e6de;
  color: #36564a;
}

.recipe-line {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}

.condiment-badge {
  font-size: 11px;
  padding: 1px 6px;
  border-radius: 5px;
  background: #fff4df;
  border: 1px solid #f0d39a;
  color: #8c5a08;
  white-space: nowrap;
}

.tips-text {
  color: var(--color-text-muted);
  font-size: 14px;
  line-height: 1.6;
  margin-bottom: 14px;
  background: #eff6f2;
  border: 1px solid var(--color-border);
  border-radius: 10px;
  padding: 10px 12px;
}

.desc-panel p {
  margin: 8px 0;
  color: var(--color-text-muted);
  line-height: 1.6;
}

.toast-stack {
  position: fixed;
  top: 16px;
  right: 16px;
  display: flex;
  flex-direction: column;
  gap: 12px;
  z-index: 9999;
}

.toast-item {
  min-width: 260px;
  max-width: 360px;
  border-radius: 10px;
  padding: 12px;
  color: #fff;
  border: 1px solid rgba(255, 255, 255, 0.26);
  box-shadow: 0 10px 20px rgba(28, 43, 35, 0.2);
}

.toast-title {
  font-size: 14px;
  font-weight: 700;
}

.toast-message {
  font-size: 13px;
  margin-top: 4px;
  word-break: break-word;
  line-height: 1.5;
}

.toast-success {
  background: var(--color-success);
}

.toast-error {
  background: var(--color-error);
}

.toast-info {
  background: var(--color-info);
}

@media (max-width: 768px) {
  .app-shell {
    padding: 8px 8px 12px;
    min-height: 100dvh;
    max-height: none;
    overflow: visible;
  }

  .app-layout {
    height: auto;
    min-height: auto;
  }

  .tab-header {
    gap: 4px;
    margin-bottom: 6px;
  }

  .tab-button {
    padding: 6px 10px;
    font-size: 12px;
    border-radius: 6px;
  }

  .tab-content-wrap {
    padding: 10px;
    border-radius: 10px;
    flex: none;
    overflow: visible;
  }

  .tab-panel {
    overflow: visible;
  }

  .panel-card {
    padding: 10px 8px;
    border-radius: 8px;
  }

  .form-card {
    max-width: 100%;
  }

  .form-row {
    gap: 8px;
    margin: 0 0 8px;
  }

  .form-label {
    min-width: 100%;
    font-size: 12px;
    margin-bottom: 2px;
  }

  .control {
    height: 36px;
    font-size: 14px;
    min-width: auto;
  }

  .rule-select {
    min-width: 100%;
    width: 100%;
    flex: 1;
  }

  .action-row {
    flex-direction: column;
    gap: 8px;
  }

  .action-row .control {
    width: 100%;
    height: 40px !important;
    min-height: 40px;
    line-height: 38px;
    padding: 0 10px;
  }

  .action-row .btn-primary {
    width: 100%;
    height: 40px;
  }

  .btn-primary {
    height: 36px;
    padding: 0 14px;
    font-size: 14px;
  }

  .top-score-card {
    padding: 10px 12px;
    margin: 8px 0 6px;
    border-radius: 8px;
  }

  .top-score-label {
    font-size: 11px;
  }

  .top-score-tip {
    font-size: 10px;
  }

  .top-score-value {
    font-size: 20px;
  }

  .empty-result-card {
    padding: 10px;
    margin: 8px 0 6px;
    border-radius: 8px;
  }

  .empty-result-title {
    font-size: 12px;
  }

  .empty-result-desc {
    font-size: 11px;
    margin-top: 3px;
  }

  .top-chef-grid {
    grid-template-columns: 1fr;
    gap: 10px;
    margin-top: 6px;
  }

  .chef-card {
    padding: 10px;
    border-radius: 10px;
    gap: 8px;
  }

  .chef-rank {
    font-size: 11px;
    padding: 4px 6px;
  }

  .chef-name {
    font-size: 14px;
  }

  .chef-equip {
    font-size: 12px;
  }

  .chef-head {
    flex-direction: row;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
  }

  .chef-columns {
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }

  .chef-column {
    padding: 8px;
    border-radius: 8px;
  }

  .chef-column-title {
    font-size: 11px;
    margin-bottom: 6px;
  }

  .chef-recipes,
  .chef-values {
    font-size: 12px;
    gap: 5px;
  }

  .tips-text {
    font-size: 12px;
    padding: 8px 10px;
    margin-bottom: 10px;
  }

  .desc-panel p {
    margin: 6px 0;
    font-size: 12px;
  }
}
</style>
