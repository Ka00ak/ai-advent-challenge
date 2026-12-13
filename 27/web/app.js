/* Day 26 · local LLM budget lab — Alpine state + WebSocket streaming + Chart.js */

// Remove x-cloak before Alpine starts: app.js is loaded before alpine.min.js.
document.querySelectorAll('[x-cloak]').forEach((el) => el.removeAttribute('x-cloak'));

window.addEventListener('error', (e) => {
  const box = document.createElement('div');
  box.className = 'js-error';
  box.textContent = 'JS error: ' + (e.message || e.error || 'unknown');
  document.body.appendChild(box);
});
window.addEventListener('unhandledrejection', (e) => {
  const box = document.createElement('div');
  box.className = 'js-error';
  box.textContent = 'JS rejection: ' + (e.reason && (e.reason.message || e.reason));
  document.body.appendChild(box);
});

const TITLES = {
  overview: 'Обзор',
  model: 'Модель',
  chat: 'Запросы',
  sweeps: 'Свипы и границы',
  results: 'Результаты',
};

const PRESETS = {
  short: 'Скажи одним предложением, что такое квантование LLM.',
  medium: 'Объясни в 5 пунктах разницу между MoE и dense моделью, приведи примеры.',
  long:
    'Ниже текст. Прочитай и кратко перескажи в 3 пунктах.\n\n' +
    'RAG-система ищет релевантные чанки в индексе. '.repeat(100),
};

function ctxLabel(n) {
  n = Number(n);
  return n >= 1024 ? Math.round(n / 1024) + 'k' : String(n);
}

function shortModel(key) {
  return String(key || '')
    .replace(/^qwen\//, '')
    .replace(/^lmstudio-community\//, '');
}

function lab() {
  return {
    tab: 'overview',
    tabTitle: 'Обзор',
    models: [],
    loaded: [],
    results: [],
    hw: {},
    lmUp: false,
    busy: false,
    running: false,
    err: '',
    model: '',
    ctx: 4096,
    gpu: 'max',
    ttl: 1800,
    prompt: PRESETS.short,
    maxTokens: 256,
    think: false,
    loadInfo: '',
    loadLog: '',
    currentText: '',
    currentReasoning: '',
    currentRun: null,
    lastRun: null,
    runLabel: '—',
    job: null,
    jobRunning: false,
    jobLog: [],
    ctxList: [2048, 4096, 8192, 16384, 32768],
    ratioList: [0, 0.25, 0.5, 1],
    sizeList: [1000, 2000, 3500, 5000],
    ctxSweep: [],
    offloadSweep: [],
    ws: null,
    wsOk: false,
    pending: {},
    charts: {},
    _loadedKey: null,
    _loadedIdent: null,
    _refreshTimer: null,

    // ── lifecycle ───────────────────────────────────────────

    init() {
      const boot = window.__INITIAL__ || {};
      if (boot.hardware) this.hw = boot.hardware;
      if (typeof boot.lmUp === 'boolean') this.lmUp = boot.lmUp;
      if (Array.isArray(boot.models)) {
        this.models = boot.models;
        const pref = this.models.find((m) => /1\.7b/i.test(m.key)) || this.models[0];
        if (pref) this.model = pref.key;
      }
      if (Array.isArray(boot.loaded)) this.loaded = boot.loaded;
      if (Array.isArray(boot.results)) {
        this.results = boot.results;
        this.ctxSweep = this.results
          .filter((r) => r.kind === 'ctx' && !r.error)
          .sort((a, b) => a.ctx - b.ctx);
        this.offloadSweep = this.results.filter((r) => r.kind === 'offload' && !r.error);
      }
      const wanted = new URLSearchParams(location.search).get('tab');
      if (wanted && TITLES[wanted]) {
        this.tab = wanted;
        this.tabTitle = TITLES[wanted];
      }
      if (this.tab === 'sweeps') {
        this.redrawCharts();
        setTimeout(() => this.redrawCharts(), 250);
      }
      const sel = document.getElementById('model-select');
      if (sel && sel.value) this.model = sel.value;
      this.connect();
      this.refreshState();
      this.refreshResults();
      this._refreshTimer = setInterval(() => this.refreshState(), 5000);
    },

    setTab(t) {
      this.tab = t;
      this.tabTitle = TITLES[t] || t;
      if (t === 'sweeps') setTimeout(() => this.redrawCharts(), 80);
      if (t === 'results') this.refreshResults();
    },

    connect() {
      const proto = location.protocol === 'https:' ? 'wss' : 'ws';
      const ws = new WebSocket(`${proto}://${location.host}/ws`);
      this.ws = ws;
      ws.onopen = () => {
        this.wsOk = true;
        this.pushJobLog('websocket подключён');
      };
      ws.onclose = () => {
        this.wsOk = false;
        Object.values(this.pending).forEach((p) => {
          try { p.reject(new Error('соединение с сервером потеряно')); } catch (e) {}
        });
        this.pending = {};
        this.running = false;
        if (this.ws === ws) setTimeout(() => this.connect(), 1500);
      };
      ws.onerror = () => { this.wsOk = false; };
      ws.onmessage = (ev) => {
        try { this.onEvent(JSON.parse(ev.data)); } catch (e) { console.warn(e); }
      };
    },

    send(obj) {
      if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
        throw new Error('нет соединения с сервером (websocket)');
      }
      this.ws.send(JSON.stringify(obj));
    },

    // ── state ───────────────────────────────────────────────

    async refreshState() {
      try {
        const s = await fetch('/api/state').then((r) => r.json());
        this.hw = s.hardware || {};
        this.models = s.models || [];
        this.loaded = s.loaded || [];
        this.lmUp = !!s.lmUp;
        this.busy = !!s.busy;
        if (!this.model || !this.models.some((m) => m.key === this.model)) {
          const pref = this.models.find((m) => /1\.7b/i.test(m.key)) || this.models[0];
          if (pref) this.model = pref.key;
        }
      } catch (e) {
        this.lmUp = false;
      }
    },

    async refreshResults() {
      try {
        const rs = await fetch('/api/results').then((r) => r.json());
        this.results = Array.isArray(rs) ? rs : [];
        this.ctxSweep = this.results
          .filter((r) => r.kind === 'ctx' && !r.error)
          .sort((a, b) => a.ctx - b.ctx);
        this.offloadSweep = this.results.filter((r) => r.kind === 'offload' && !r.error);
        if (this.tab === 'sweeps') this.redrawCharts();
      } catch (e) { /* ignore */ }
    },

    refreshPanels() {
      if (window.htmx) {
        htmx.ajax('GET', '/partials/results', { target: '#results-panel' });
        htmx.ajax('GET', '/partials/models', { target: '#models-panel' });
      }
    },

    // ── event stream ────────────────────────────────────────

    onEvent(ev) {
      switch (ev.type) {
        case 'hw':
          this.hw = ev.hardware || this.hw;
          break;
        case 'log':
          this.pushJobLog(ev.line);
          break;
        case 'job': {
          const j = ev.job || {};
          this.job = j;
          this.jobRunning = j.status === 'running';
          if (j.message) this.pushJobLog(j.message);
          if (j.status === 'done') {
            this.pushJobLog('задача завершена');
            this.collectJobResults(j);
            this._loadedKey = null;
            this._loadedIdent = null;
            this.refreshResults();
            this.refreshState();
            this.refreshPanels();
          } else if (j.status === 'failed') {
            this.pushJobLog('ошибка: ' + (j.error || 'unknown'));
            this.err = j.error || 'задача завершилась ошибкой';
            this.refreshResults();
          }
          break;
        }
        case 'result_added':
          /* final table is refreshed on run_done / job done */
          break;
        case 'run_start':
          this.runLabel = 'генерация…';
          this.pushJobLog('run ' + ev.id);
          break;
        case 'token': {
          if (!this.currentRun || ev.id !== this.currentRun.id) break;
          if (ev.channel === 'reasoning') this.currentReasoning += ev.text;
          else this.currentText += ev.text;
          this.scrollOut();
          break;
        }
        case 'run_done': {
          this.lastRun = ev.result;
          this.runLabel = 'готово · ' + Number(ev.result.tokPerSec).toFixed(1) + ' tok/s';
          this.running = false;
          const p = this.pending[ev.id];
          if (p) { delete this.pending[ev.id]; p.resolve(ev.result); }
          this.refreshResults();
          this.refreshPanels();
          break;
        }
        case 'run_error': {
          this.err = ev.message || 'ошибка генерации';
          this.runLabel = 'ошибка';
          this.running = false;
          this.lastRun = ev.result || this.lastRun;
          const p = this.pending[ev.id];
          if (p) { delete this.pending[ev.id]; p.reject(new Error(this.err)); }
          this.refreshResults();
          this.refreshPanels();
          break;
        }
        default:
          break;
      }
    },

    collectJobResults(job) {
      const rs = (job.result && job.result.results) || [];
      if (!rs.length) return;
      const kinds = new Set(rs.map((r) => r.kind));
      if (kinds.has('ctx')) this.ctxSweep = rs.filter((r) => r.kind === 'ctx' && !r.error);
      if (kinds.has('offload')) this.offloadSweep = rs.filter((r) => r.kind === 'offload' && !r.error);
      setTimeout(() => this.redrawCharts(), 80);
    },

    pushJobLog(msg) {
      if (!msg) return;
      const line = String(msg).trim();
      if (!line) return;
      if (this.jobLog[this.jobLog.length - 1] === line) return;
      this.jobLog.push(line);
      if (this.jobLog.length > 200) this.jobLog = this.jobLog.slice(-200);
    },

    scrollOut() {
      const el = document.getElementById('out-content');
      if (el) el.scrollTop = el.scrollHeight;
    },

    // ── model lifecycle ─────────────────────────────────────

    loadKey() {
      return `${this.model}|${this.ctx}|${this.gpu}`;
    },

    async ensureLoaded() {
      const key = this.loadKey();
      if (this._loadedKey === key && this._loadedIdent) {
        return { identifier: this._loadedIdent, model: this.model };
      }
      const r = await fetch('/api/load', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          model: this.model,
          context: Number(this.ctx),
          gpu: this.gpu,
          ttl: Number(this.ttl),
        }),
      }).then((x) => x.json());
      if (!r.ok) throw new Error(r.error || 'не удалось загрузить модель');
      this._loadedKey = key;
      this._loadedIdent = r.identifier;
      this.loadInfo = r.alreadyLoaded ? 'уже загружена' : `${r.loadMs} мс`;
      this.loadLog = r.log || '';
      await this.refreshState();
      return { identifier: r.identifier, model: this.model };
    },

    async loadModel() {
      if (this.running || this.busy) return;
      this.running = true;
      this.err = '';
      this.loadInfo = 'загрузка…';
      this.loadLog = '';
      this.pushJobLog(`load ${this.model} · ctx ${this.ctx} · gpu ${this.gpu}`);
      try {
        const r = await fetch('/api/load', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            model: this.model,
            context: Number(this.ctx),
            gpu: this.gpu,
            ttl: Number(this.ttl),
          }),
        }).then((x) => x.json());
        if (!r.ok) throw new Error(r.error || 'load failed');
        this._loadedKey = this.loadKey();
        this._loadedIdent = r.identifier;
        this.loadInfo = r.alreadyLoaded ? 'уже загружена · 0 мс' : `${r.loadMs} мс`;
        this.loadLog = r.log || '';
        this.pushJobLog(this.loadLog || this.loadInfo);
        await this.refreshState();
        this.refreshPanels();
      } catch (e) {
        this.err = e.message || String(e);
        this.loadInfo = 'ошибка';
        this.pushJobLog(this.err);
      } finally {
        this.running = false;
      }
    },

    async unloadAll() {
      if (this.running || this.busy) return;
      this.running = true;
      try {
        const r = await fetch('/api/unload', { method: 'POST' }).then((x) => x.json());
        this._loadedKey = null;
        this._loadedIdent = null;
        this.loadInfo = r.ok ? 'выгружено' : (r.error || 'ошибка');
        this.pushJobLog('unload --all → ' + this.loadInfo);
        await this.refreshState();
        this.refreshPanels();
      } catch (e) {
        this.err = e.message || String(e);
      } finally {
        this.running = false;
      }
    },

    // ── runs ────────────────────────────────────────────────

    usePreset(name) {
      this.prompt = PRESETS[name] || this.prompt;
      this.setTab('chat');
    },

    async runPreset(name) {
      this.prompt = PRESETS[name] || this.prompt;
      return this.runOnce(name);
    },

    async runManual() {
      return this.runOnce('manual');
    },

    async runThree() {
      if (this.running) return;
      try {
        await this.runPreset('short');
        await this.runPreset('medium');
        await this.runPreset('long');
      } catch (e) {
        /* error is already surfaced in this.err */
      }
    },

    async runOnce(name) {
      if (this.running) throw new Error('дождитесь завершения текущего запроса');
      this.running = true;
      this.err = '';
      this.currentText = '';
      this.currentReasoning = '';
      this.currentRun = null;
      this.runLabel = 'загрузка модели…';
      try {
        const load = await this.ensureLoaded();
        const id = 'r' + Date.now().toString(36) + Math.random().toString(36).slice(2, 6);
        this.currentRun = { id };
        this.currentText = '';
        this.currentReasoning = '';
        this.runLabel = 'генерация…';
        const done = new Promise((resolve, reject) => {
          this.pending[id] = { resolve, reject };
        });
        this.send({
          action: 'run',
          id,
          identifier: load.identifier,
          model: this.model,
          prompt: this.prompt,
          promptName: name,
          maxTokens: Number(this.maxTokens),
          ctx: Number(this.ctx),
          gpu: this.gpu,
          think: this.think,
        });
        return await done;
      } catch (e) {
        this.err = e.message || String(e);
        this.runLabel = 'ошибка';
        this.running = false;
        throw e;
      } finally {
        if (!this.currentRun) this.running = false;
      }
    },

    // ── sweeps & boundaries ─────────────────────────────────

    async postJob(url, body) {
      const r = await fetch(url, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
      }).then((x) => x.json());
      if (!r.jobId) throw new Error(r.error || 'не удалось создать задачу');
      this.jobRunning = true;
      this.jobLog = [];
      this.job = null;
      this.err = '';
      this.pushJobLog('job ' + r.jobId);
      return r.jobId;
    },

    async sweepContext() {
      if (this.jobRunning) return;
      const contexts = this.ctxList.map(Number).sort((a, b) => a - b);
      if (!contexts.length) { this.err = 'выберите хотя бы один контекст'; return; }
      try {
        await this.postJob('/api/sweep/context', {
          model: this.model,
          contexts,
          gpu: this.gpu,
          prompt: this.prompt || '',
          maxTokens: Number(this.maxTokens),
        });
      } catch (e) { this.err = e.message; this.jobRunning = false; }
    },

    async sweepOffload() {
      if (this.jobRunning) return;
      const ratios = this.ratioList.map(Number);
      if (!ratios.length) { this.err = 'выберите хотя бы один режим'; return; }
      try {
        await this.postJob('/api/sweep/offload', {
          model: this.model,
          ratios,
          ctx: Number(this.ctx),
          maxTokens: Number(this.maxTokens),
        });
      } catch (e) { this.err = e.message; this.jobRunning = false; }
    },

    async boundaryContext() {
      if (this.jobRunning) return;
      const sizes = this.sizeList.map(Number).sort((a, b) => a - b);
      try {
        await this.postJob('/api/boundary/context', {
          model: this.model,
          ctx: Number(this.ctx),
          sizes,
        });
      } catch (e) { this.err = e.message; this.jobRunning = false; }
    },

    async boundaryBigModel() {
      if (this.jobRunning) return;
      const big =
        this.models.find((m) => /35b|32b|14b/i.test(m.key)) ||
        this.models.find((m) => Number(m.sizeBytes) > 8e9) ||
        this.models[0];
      if (!big) { this.err = 'нет моделей'; return; }
      try {
        await this.postJob('/api/boundary/model', { model: big.key, ctx: 4096, gpu: 'max' });
      } catch (e) { this.err = e.message; this.jobRunning = false; }
    },

    async clearResults() {
      if (!confirm('Очистить все сохранённые замеры?')) return;
      try {
        await fetch('/api/results', { method: 'DELETE' });
        this.results = [];
        this.ctxSweep = [];
        this.offloadSweep = [];
        this.lastRun = null;
        this.refreshPanels();
        this.redrawCharts();
      } catch (e) { this.err = e.message; }
    },

    // ── charts ──────────────────────────────────────────────

    chartOptions() {
      return {
        responsive: true,
        maintainAspectRatio: false,
        animation: { duration: 250 },
        plugins: { legend: { display: false } },
        scales: {
          x: { grid: { color: 'rgba(148,163,184,0.08)' }, ticks: { color: '#6f7f99', font: { size: 11 } } },
          y: { grid: { color: 'rgba(148,163,184,0.08)' }, ticks: { color: '#6f7f99', font: { size: 11 } }, beginAtZero: true },
        },
      };
    },

    redrawCharts() {
      if (this.tab !== 'sweeps' || !window.Chart) return;
      this.drawCtxChart();
      this.drawOffloadChart();
    },

    drawCtxChart() {
      const el = document.getElementById('ctx-chart');
      if (!el) return;
      const rows = this.ctxSweep.slice().sort((a, b) => a.ctx - b.ctx);
      if (this.charts.ctx) this.charts.ctx.destroy();
      const base = this.chartOptions();
      this.charts.ctx = new Chart(el, {
        type: 'line',
        data: {
          labels: rows.map((r) => ctxLabel(r.ctx)),
          datasets: [
            {
              label: 'tok/s',
              data: rows.map((r) => Number(Number(r.tokPerSec).toFixed(1))),
              borderColor: '#63e6be',
              backgroundColor: 'rgba(99,230,190,0.12)',
              pointBackgroundColor: '#63e6be',
              fill: true,
              tension: 0.32,
              pointRadius: 3,
              yAxisID: 'y',
            },
            {
              label: 'VRAM, МБ',
              data: rows.map((r) => Number(r.vramPeakMb)),
              borderColor: '#60a5fa',
              backgroundColor: 'rgba(96,165,250,0.08)',
              borderDash: [5, 4],
              pointRadius: 2,
              fill: false,
              tension: 0.28,
              yAxisID: 'y1',
            },
          ],
        },
        options: {
          ...base,
          plugins: {
            legend: { display: true, labels: { color: '#a9b6cc', boxWidth: 10, font: { size: 11 } } },
          },
          scales: {
            ...base.scales,
            y1: {
              position: 'right',
              beginAtZero: true,
              grid: { drawOnChartArea: false },
              ticks: { color: '#60a5fa', font: { size: 11 } },
            },
          },
        },
      });
    },

    drawOffloadChart() {
      const el = document.getElementById('offload-chart');
      if (!el) return;
      const rows = this.offloadSweep.slice();
      const order = { off: 0, '0': 0, '0.25': 1, '0.5': 2, '0.75': 3, '1': 4, max: 5 };
      rows.sort((a, b) => (order[a.gpu] || 0) - (order[b.gpu] || 0));
      if (this.charts.off) this.charts.off.destroy();
      this.charts.off = new Chart(el, {
        type: 'bar',
        data: {
          labels: rows.map((r) => (r.gpu === 'max' ? '100%' : r.gpu === 'off' ? 'CPU' : Math.round(Number(r.gpu) * 100) + '%')),
          datasets: [
            {
              label: 'tok/s',
              data: rows.map((r) => Number(Number(r.tokPerSec).toFixed(1))),
              backgroundColor: 'rgba(96,165,250,0.55)',
              borderColor: '#60a5fa',
              borderWidth: 1,
              borderRadius: 6,
              yAxisID: 'y',
            },
            {
              type: 'line',
              label: 'TTFT, мс',
              data: rows.map((r) => Number(r.ttftMs)),
              borderColor: '#fb7185',
              backgroundColor: 'rgba(251,113,133,0.08)',
              pointBackgroundColor: '#fb7185',
              tension: 0.3,
              pointRadius: 3,
              yAxisID: 'y1',
            },
          ],
        },
        options: {
          ...this.chartOptions(),
          plugins: {
            legend: { display: true, labels: { color: '#a9b6cc', boxWidth: 10, font: { size: 11 } } },
          },
          scales: {
            ...this.chartOptions().scales,
            y1: {
              position: 'right',
              beginAtZero: true,
              grid: { drawOnChartArea: false },
              ticks: { color: '#fb7185', font: { size: 11 } },
            },
          },
        },
      });
    },

    // ── computed ────────────────────────────────────────────

    get vramPct() {
      const t = Number(this.hw.vramTotalMb || 0);
      return t ? Math.min(100, (Number(this.hw.vramUsedMb || 0) / t) * 100) : 0;
    },

    get ramPct() {
      const t = Number(this.hw.ramTotalMb || 0);
      return t ? Math.min(100, (Number(this.hw.ramUsedMb || 0) / t) * 100) : 0;
    },

    get vramLabel() {
      const u = Number(this.hw.vramUsedMb || 0);
      const t = Number(this.hw.vramTotalMb || 0);
      if (!t) return 'VRAM —';
      return `VRAM ${(u / 1024).toFixed(1)} / ${(t / 1024).toFixed(0)} GiB`;
    },

    get ramValue() {
      const u = Number(this.hw.ramUsedMb || 0);
      const t = Number(this.hw.ramTotalMb || 0);
      return t ? `${(u / 1024).toFixed(1)} / ${(t / 1024).toFixed(0)} GiB` : '—';
    },

    get ramSub() {
      return this.hw.cpuName ? `${this.hw.cpuName} · ${this.hw.threads} потоков` : '—';
    },

    get ramLabel() {
      const u = Number(this.hw.ramUsedMb || 0);
      const t = Number(this.hw.ramTotalMb || 0);
      return t ? `RAM ${(u / 1024).toFixed(1)} / ${(t / 1024).toFixed(0)} GiB` : 'RAM —';
    },

    get hwGpuShort() {
      const raw = String(this.hw.gpuName || 'GPU');
      const m = raw.match(/Radeon\s+([^/\]]+)/i);
      if (m) return m[1].trim();
      return raw.replace(/\(rev.*?\)/i, '').replace(/^.*?\]\s*/, '').trim();
    },

    get lmLabel() {
      return this.lmUp ? 'LM Studio online' : 'LM Studio offline';
    },

    get wsLabel() {
      return this.wsOk ? 'live' : 'нет связи';
    },

    get busyLabel() {
      if (this.running) return 'generating';
      if (this.jobRunning) return 'job';
      return this.busy ? 'busy' : 'idle';
    },

    get loadedModelLabel() {
      const l = this.loaded[0];
      if (!l) return 'не загружена';
      const m = this.models.find((x) => x.key === l.modelKey);
      return m ? m.display : shortModel(l.modelKey);
    },

    get loadedCtxLabel() {
      const l = this.loaded[0];
      if (!l) return '—';
      const id = l.identifier || 'default';
      const short = id.length > 26 ? id.slice(0, 26) + '…' : id;
      return `${short} · ctx ${ctxLabel(l.contextLength)} · ${l.status}`;
    },

    get lastTokLabel() {
      const r = this.lastRun || (this.results.length ? this.results[0] : null);
      return r ? `${Number(r.tokPerSec).toFixed(1)} tok/s` : '—';
    },

    get lastTtftLabel() {
      const r = this.lastRun || (this.results.length ? this.results[0] : null);
      if (!r) return '—';
      return `TTFT ${r.ttftMs} мс · ${r.completionTokens} токенов`;
    },

    get totalRunsLabel() {
      return String(this.results.length);
    },

    get bestTokLabel() {
      const xs = this.results.filter((r) => Number(r.tokPerSec) > 0 && Number(r.completionTokens) >= 32);
      if (!xs.length) return '—';
      return Number(Math.max(...xs.map((r) => Number(r.tokPerSec)))).toFixed(1);
    },

    get failuresLabel() {
      return String(this.results.filter((r) => r.error).length);
    },

    get boundaryCtxLabel() {
      const xs = this.results.filter((r) => !r.error && Number(r.ctx) > 0);
      if (!xs.length) return '—';
      return ctxLabel(Math.max(...xs.map((r) => Number(r.ctx))));
    },

    get boundarySummary() {
      if (!this.results.length) {
        return 'Запусти свип контекста и тест большой модели, чтобы увидеть реальную границу.';
      }
      const ok = this.results.filter((r) => !r.error);
      const fails = this.results.length - ok.length;
      const solid = ok.filter((r) => Number(r.completionTokens) >= 32);
      const best = solid.length ? Math.max(...solid.map((r) => Number(r.tokPerSec))) : 0;
      const maxCtx = ok.length ? Math.max(...ok.map((r) => Number(r.ctx))) : 0;
      return `Лучший результат ${best.toFixed(1)} tok/s, максимум ${ctxLabel(maxCtx)} контекста, отказов: ${fails}.`;
    },

    get jobStatus() {
      if (!this.job) return 'нет активной задачи';
      const pct = Math.round(Number(this.job.progress || 0) * 100);
      return `${this.job.status} · ${pct}% · ${this.job.message || ''}`;
    },

    get jobLogText() {
      return this.jobLog.length ? this.jobLog.join('\n') : 'лог появится здесь';
    },
  };
}

window.lab = lab;

document.addEventListener('alpine:init', () => {
  Alpine.data('lab', lab);
});
