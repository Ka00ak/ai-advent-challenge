/* Day 29 · local LLM optimization matrix — live benchmark, memory, charts */

function ui() {
  return {
    tab: 'run',
    ws: null,
    wsOk: false,
    reconnectTimer: null,
    _hello: false,
    tick: Date.now(),
    tickTimer: null,

    lmUp: false,
    models: [],
    plan: [],
    loaded: [],
    hardware: {},
    index: null,

    maxTokens: 220,
    topK: 5,
    ramBudgetGb: 8,
    questions: 10,
    profile: 'full',

    bench: defaultBench(),
    liveAnswer: '',
    liveTok: 0,
    liveStart: 0,
    liveFirstToken: 0,
    liveQId: 0,
    liveVariantKey: '',
    liveTtft: 0,
    liveTps: 0,
    liveBaselineRam: 0,
    liveBaselineVram: 0,

    charts: { quality: null, speed: null },

    errorMsg: '',
    errorTimer: null,

    init() {
      window.app = this;
      const b = document.body;
      this.maxTokens = numberOr(b.dataset.maxTokens, 220);
      this.topK = numberOr(b.dataset.topK, 5);
      this.ramBudgetGb = numberOr(b.dataset.ramBudget, 8192) / 1024;
      this.questions = numberOr(b.dataset.questions, 10);
      this.connect();
      this.$watch('tab', (v) => {
        if (v === 'run') setTimeout(() => this.redrawCharts(), 80);
      });
      window.addEventListener('beforeunload', () => { if (this.ws) this.ws.close(); });
      this.tickTimer = setInterval(() => {
        this.tick = Date.now();
      }, 1000);
    },

    // ── connection ──────────────────────────────────────────
    connect() {
      const proto = location.protocol === 'https:' ? 'wss' : 'ws';
      const ws = new WebSocket(`${proto}://${location.host}/ws`);
      this.ws = ws;
      ws.onopen = () => {
        this.wsOk = true;
        this.log('ws', 'WebSocket подключён');
      };
      ws.onclose = () => {
        this.wsOk = false;
        this.log('ws', 'WebSocket закрыт');
        if (this.ws === ws) {
          clearTimeout(this.reconnectTimer);
          this.reconnectTimer = setTimeout(() => this.connect(), 1200);
        }
      };
      ws.onerror = () => { this.wsOk = false; };
      ws.onmessage = (ev) => {
        try { this.onEvent(JSON.parse(ev.data)); } catch (e) { console.warn(e); }
      };
    },

    sendWs(obj) {
      if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
        this.showError('Нет соединения с сервером');
        return false;
      }
      this.ws.send(JSON.stringify(obj));
      return true;
    },

    // ── events ──────────────────────────────────────────────
    onEvent(ev) {
      switch (ev.type) {
        case 'hello': {
          this.lmUp = !!ev.lmUp;
          this.models = ev.models || [];
          this.plan = ev.plan || [];
          this.loaded = ev.loaded || [];
          this.hardware = ev.hardware || {};
          this.index = ev.index || null;
          this.bench = normalizeBench(ev.bench);
          if (!this.bench.report && ev.lastReport) {
            this.bench.report = ev.lastReport;
            this.bench.status = 'done';
            this.bench.phase = 'done';
            this.bench.total = (ev.lastReport.variants || []).reduce((a, v) => a + Number((v.summary || {}).questions || 0), 0);
            this.bench.progress = this.bench.total;
            this.bench.message = 'загружен последний отчёт с диска';
            this.bench.finished = ev.lastReport.at || null;
          }
          if (!this._hello) {
            this._hello = true;
            const d = ev.defaults || {};
            this.maxTokens = Number(d.maxTokens != null ? d.maxTokens : this.maxTokens);
            this.topK = Number(d.topK != null ? d.topK : this.topK);
            this.ramBudgetGb = Number(d.ramBudgetMb != null ? d.ramBudgetMb : this.ramBudgetGb * 1024) / 1024;
            this.questions = Number(d.questions != null ? d.questions : this.questions);
            this.profile = d.profile || this.profile;
          }
          this.log('ws', `подключено · вариантов ${this.plan.length}`);
          this.afterBench();
          break;
        }

        case 'state':
          this.lmUp = !!ev.lmUp;
          this.loaded = ev.loaded || [];
          this.hardware = ev.hardware || {};
          break;

        case 'models':
          this.models = ev.models || [];
          if (ev.plan) this.plan = ev.plan;
          break;

        case 'bench_state':
          this.bench = normalizeBench(ev.bench);
          this.afterBench();
          if (this.bench.running) {
            this.liveQId = Number(this.bench.questionId || 0);
            this.liveVariantKey = this.bench.variantKey || '';
          }
          break;

        case 'question_start':
          this.liveAnswer = '';
          this.liveTok = 0;
          this.liveStart = performance.now();
          this.liveFirstToken = 0;
          this.liveQId = Number(ev.questionId || 0);
          this.liveVariantKey = ev.variantKey || '';
          this.liveTtft = 0;
          this.liveTps = 0;
          this.log('q', `Q${ev.questionId}: ${String(ev.question || '').slice(0, 90)}`);
          break;

        case 'token':
          if (ev.variantKey !== this.liveVariantKey || Number(ev.questionId) !== this.liveQId) {
            this.liveAnswer = '';
            this.liveTok = 0;
            this.liveStart = performance.now();
            this.liveFirstToken = 0;
            this.liveQId = Number(ev.questionId || 0);
            this.liveVariantKey = ev.variantKey || '';
          }
          if (this.liveFirstToken === 0) {
            this.liveFirstToken = performance.now();
            this.liveTtft = Math.max(0, Math.round(this.liveFirstToken - this.liveStart));
          }
          if (ev.channel === 'content' && ev.text) {
            this.liveTok += 1;
            this.liveAnswer = (this.liveAnswer + ev.text).slice(-5000);
            const dt = Math.max(1, (performance.now() - this.liveFirstToken) / 1000);
            this.liveTps = this.liveTok / dt;
          }
          break;

        case 'mem':
          if (ev.hardware) {
            this.hardware = ev.hardware;
            if (ev.phase === 'baseline') {
              this.liveVariantKey = ev.variantKey || this.liveVariantKey;
              this.liveBaselineRam = Number(ev.hardware.ramUsedMb || 0);
              this.liveBaselineVram = Number(ev.hardware.vramUsedMb || 0);
            }
          }
          break;

        case 'load_progress':
          this.log('load', ev.line || '');
          break;

        case 'load_done':
          this.log('load', `модель загружена за ${ev.loadMs} мс`);
          this.bench.message = `загружено: ${ev.label || ev.model}`;
          break;

        case 'unloaded':
          this.log('unload', ev.message || 'модели выгружены');
          break;

        case 'cancelled':
          this.log('cancel', `остановлено задач: ${ev.jobs || 0}`);
          break;

        case 'event':
          if (ev.kind && ev.text) this.log(ev.kind, ev.text);
          break;

        case 'protocol_error':
        case 'send_error':
          this.showError(ev.message || 'ошибка протокола');
          break;

        default:
          break;
      }
    },

    afterBench() {
      if (this.bench.status === 'done' || this.bench.phase === 'variant-done') {
        setTimeout(() => this.redrawCharts(), 60);
      }
      if (this.bench.status === 'done') {
        this.liveAnswer = '';
      }
    },

    // ── actions ──────────────────────────────────────────────
    runAll() {
      if (this.bench.running) { this.showError('Прогон уже выполняется'); return; }
      if (!this.wsOk) { this.showError('Нет соединения с сервером'); return; }
      if (!this.lmUp) { this.showError('LM Studio не запущен на 127.0.0.1:1234'); return; }
      this.tab = 'run';
      const q = this.profile === 'quick' ? 3 : 10;
      const ok = this.sendWs({
        action: 'benchmark',
        profile: this.profile,
        questions: q,
        maxTokens: Number(this.maxTokens || 220),
        topK: Number(this.topK || 5),
        gpu: 'max',
        ramBudgetMb: Math.round(Number(this.ramBudgetGb || 8) * 1024),
        selected: [],
      });
      if (ok) this.log('bench', `запуск всех вариантов · ${q} вопросов`);
    },

    runQuick() {
      this.profile = 'quick';
      this.runAll();
    },

    cancelJob() {
      this.sendWs({ action: 'cancel' });
      this.log('cancel', 'запрошена остановка');
    },

    loadRecommended() {
      const key = this.bench.report && this.bench.report.recommendation
        ? this.bench.report.recommendation.key
        : (this.plan.find((p) => p.available) || {}).key;
      if (!key) { this.showError('Нет доступного варианта'); return; }
      this.sendWs({ action: 'load', key });
      this.log('load', `загрузка ${key}`);
    },

    loadSelected() {
      this.loadRecommended();
    },

    unloadModel() {
      this.sendWs({ action: 'unload' });
      this.log('unload', 'выгрузка поставлена в очередь');
    },

    refresh() {
      this.sendWs({ action: 'refresh' });
      this.log('models', 'обновляю список моделей');
    },

    downloadMissing() {
      const missing = this.plan.filter((p) => !p.available && p.modelKey);
      if (!missing.length) { this.showError('Все варианты уже на диске'); return; }
      if (!confirm(`Скачать ${missing.length} вариант(ов) через lms get? Это может занять время.`)) return;
      this.sendWs({ action: 'download' });
      this.log('download', `скачивание ${missing.length} вариантов`);
    },

    resetBench() {
      if (!confirm('Сбросить состояние и результаты прогона?')) return;
      this.sendWs({ action: 'reset' });
      this.liveAnswer = '';
      this.liveTok = 0;
    },

    showPlan() { this.tab = 'plan'; },
    showError(msg) {
      this.errorMsg = msg;
      clearTimeout(this.errorTimer);
      this.errorTimer = setTimeout(() => { this.errorMsg = ''; }, 12000);
    },
    hideError() { this.errorMsg = ''; },

    log(kind, text) {
      const el = document.getElementById('lifecycle');
      if (!el) return;
      const time = new Date().toLocaleTimeString('ru-RU', { hour12: false });
      el.textContent += `[${time}] ${kind}: ${text}\n`;
      const lines = el.textContent.split('\n');
      if (lines.length > 260) el.textContent = lines.slice(-260).join('\n');
      el.scrollTop = el.scrollHeight;
    },

    // ── computed ────────────────────────────────────────────
    get wsLabel() { return this.wsOk ? 'live' : 'переподключение…'; },
    get connLabel() { return this.wsLabel; },
    get lmLabel() { return this.lmUp ? 'LM Studio online' : 'LM Studio offline'; },

    get variants() {
      const rep = this.bench.report;
      if (rep && rep.variants && rep.variants.length) return rep.variants;
      return this.plan.map(fakeVariant);
    },

    get progressPill() {
      const b = this.bench;
      if (!b.total) return '0%';
      return `${Math.round(100 * b.progress / b.total)}%`;
    },

    get ramPill() {
      const u = Number(this.hardware.ramUsedMb || 0);
      const t = Number(this.hardware.ramTotalMb || 0);
      return t ? `RAM ${(u / 1024).toFixed(1)} / ${(t / 1024).toFixed(0)} GiB` : 'RAM —';
    },

    get modelPill() {
      const l = this.loaded[0];
      if (!l) return 'модель не загружена';
      return `${shortModel(l.modelKey)} · ${ctxLabel(l.contextLength)}`;
    },

    get loadedLabel() {
      const l = this.loaded[0];
      if (!l) return 'не загружена';
      const m = this.models.find((x) => x.key === l.modelKey);
      return m ? m.display : shortModel(l.modelKey);
    },

    get loadedCtxLabel() {
      const l = this.loaded[0];
      if (!l) return '—';
      return `${shortModel(l.identifier || 'default')} · ctx ${ctxLabel(l.contextLength)} · ${l.status}`;
    },

    get loadedPill() {
      const l = this.loaded[0];
      return l ? `${shortModel(l.modelKey)} · ctx ${ctxLabel(l.contextLength)}` : 'модель не загружена';
    },

    get vramLabel() {
      const u = Number(this.hardware.vramUsedMb || 0);
      const t = Number(this.hardware.vramTotalMb || 0);
      return t ? `VRAM ${(u / 1024).toFixed(1)} / ${(t / 1024).toFixed(0)} GiB` : 'VRAM —';
    },

    get ramLabel() {
      const u = Number(this.hardware.ramUsedMb || 0);
      const t = Number(this.hardware.ramTotalMb || 0);
      return t ? `RAM ${(u / 1024).toFixed(1)} / ${(t / 1024).toFixed(0)} GiB` : 'RAM —';
    },

    get ramNowLabel() {
      const u = Number(this.hardware.ramUsedMb || 0);
      const t = Number(this.hardware.ramTotalMb || 0);
      return t ? `${(u / 1024).toFixed(1)} / ${(t / 1024).toFixed(0)} GiB` : '—';
    },

    get vramNowLabel() {
      const u = Number(this.hardware.vramUsedMb || 0);
      const t = Number(this.hardware.vramTotalMb || 0);
      return t ? `${(u / 1024).toFixed(1)} / ${(t / 1024).toFixed(0)} GiB` : '—';
    },

    get ramPct() {
      const t = Number(this.hardware.ramTotalMb || 0);
      return t ? Math.min(100, 100 * Number(this.hardware.ramUsedMb || 0) / t) : 0;
    },

    get vramPct() {
      const t = Number(this.hardware.vramTotalMb || 0);
      return t ? Math.min(100, 100 * Number(this.hardware.vramUsedMb || 0) / t) : 0;
    },

    get liveMemExtra() {
      const ram = Number(this.hardware.ramUsedMb || 0);
      const d = Math.max(0, ram - this.liveBaselineRam);
      return `ΔRAM ${(d / 1024).toFixed(1)} GiB · пик по варианту`;
    },

    get stageLine() {
      const b = this.bench;
      if (b.status === 'idle') return 'готов к запуску';
      const parts = [];
      if (b.variantLabel) parts.push(b.variantLabel);
      if (b.questionId) parts.push(`Q${b.questionId}`);
      if (b.phase) parts.push(b.phase);
      return parts.join(' · ');
    },

    get elapsedLabel() {
      if (!this.bench.started) return '';
      const start = new Date(this.bench.started).getTime();
      if (isNaN(start)) return '';
      const end = this.bench.finished ? new Date(this.bench.finished).getTime() : this.tick;
      const s = Math.max(0, Math.round((end - start) / 1000));
      return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
    },

    get runHint() {
      return this.profile === 'quick' ? 'быстрый режим: 3 вопроса, включая ловушку' : 'полный режим: все 10 контрольных вопросов';
    },

    get liveTtftLabel() { return `TTFT ${this.liveTtft ? this.liveTtft + ' мс' : '—'}`; },
    get liveTpsLabel() { return `tok/s ${this.liveTps ? this.liveTps.toFixed(0) : '—'}`; },
    get liveTokLabel() { return `токены ${this.liveTok || '—'}`; },

    get recoCorrect() {
      const r = this.bench.report && this.bench.report.recommendation;
      return r ? `${r.correct}/${r.questions} верных` : '';
    },
    get recoRam() {
      const r = this.bench.report && this.bench.report.recommendation;
      return r ? `ΔRAM ${gib(r.ramMb)}` : '';
    },
    get recoTps() {
      const r = this.bench.report && this.bench.report.recommendation;
      return r ? `${Math.round(r.tokPerSec)} tok/s` : '';
    },
    get recoTtft() {
      const r = this.bench.report && this.bench.report.recommendation;
      return r ? `TTFT ${Math.round(r.ttftMs)} мс` : '';
    },

    get indexLine() {
      if (!this.index) return '—';
      if (this.index.error) return 'ошибка индекса';
      const parts = (this.index.strategies || []).map((s) => `${s.name} ${s.chunks}`);
      return `${parts.join(' · ')} · ${this.index.loadMs} мс`;
    },

    // ── formatting ──────────────────────────────────────────
    groupLabel(g) {
      const m = { base: 'базовая', quant: 'квантование', size: 'размер', context: 'контекст', prompt: 'prompt' };
      return m[g] || g || '—';
    },

    statusLabel(s) {
      const m = { pending: 'ожидает', running: 'идёт', done: 'готово', error: 'ошибка', cancelled: 'стоп' };
      return m[s] || s || '—';
    },

    statusClass(s) {
      if (s === 'done') return 'status-done';
      if (s === 'running') return 'status-run';
      if (s === 'error' || s === 'cancelled') return 'status-error';
      return 'status-idle';
    },

    timeLabel(iso) {
      const d = new Date(iso);
      return isNaN(d.getTime()) ? '' : d.toLocaleTimeString('ru-RU', { hour12: false });
    },

    // ── charts ──────────────────────────────────────────────
    redrawCharts() {
      if (this.tab !== 'run' || !window.Chart) return;
      const rep = this.bench.report;
      if (!rep || !rep.variants || !rep.variants.length) return;
      clearTimeout(this.chartTimer);
      const grid = document.querySelector('.charts-grid');
      if (grid && !grid.offsetParent) {
        this.chartTimer = setTimeout(() => this.redrawCharts(), 120);
        return;
      }
      this.chartTimer = setTimeout(() => {
        this.drawQualityChart(rep.variants);
        this.drawSpeedChart(rep.variants);
      }, 50);
    },

    chartOptions() {
      return {
        responsive: true,
        maintainAspectRatio: false,
        animation: false,
        plugins: {
          legend: { display: true, labels: { color: '#a9b6cc', boxWidth: 10, font: { size: 11 } } },
          tooltip: { backgroundColor: 'rgba(9,16,28,0.95)', borderColor: 'rgba(148,163,184,0.25)', borderWidth: 1, titleColor: '#e6edf7', bodyColor: '#a9b6cc' },
        },
        scales: {
          x: { grid: { color: 'rgba(148,163,184,0.08)' }, ticks: { color: '#6f7f99', font: { size: 11 } } },
          y: { grid: { color: 'rgba(148,163,184,0.08)' }, ticks: { color: '#6f7f99', font: { size: 11 } }, beginAtZero: true },
        },
      };
    },

    drawQualityChart(variants) {
      const el = document.getElementById('chart-quality');
      if (!el || !el.isConnected) return;
      const ctx = el.getContext('2d');
      if (!ctx) return;
      const rows = variants.filter((v) => v.status === 'done' && v.summary && v.summary.questions > 0);
      if (!rows.length) return;
      if (this.charts.quality) {
        try { this.charts.quality.destroy(); } catch (e) { /* stale canvas */ }
        this.charts.quality = null;
      }
      const colors = { base: '#63e6be', quant: '#60a5fa', size: '#f59e0b', context: '#a78bfa', prompt: '#fb7185' };
      const groups = ['base', 'quant', 'size', 'context', 'prompt'];
      const datasets = groups.map((g) => ({
        label: this.groupLabel(g),
        data: rows.filter((v) => v.plan.group === g).map((v) => ({
          x: Number((v.ramDeltaMb / 1024).toFixed(2)),
          y: v.summary.correct,
          label: shortModel(v.plan.label),
          tps: Math.round(v.summary.avgTokPerSec),
        })),
        backgroundColor: colors[g],
        borderColor: colors[g],
        pointRadius: 7,
        pointHoverRadius: 9,
      })).filter((d) => d.data.length);
      try {
      this.charts.quality = new Chart(el, {
        type: 'scatter',
        data: { datasets },
        options: {
          ...this.chartOptions(),
          plugins: {
            ...this.chartOptions().plugins,
            tooltip: {
              ...this.chartOptions().plugins.tooltip,
              callbacks: {
                label: (ctx) => {
                  const p = ctx.raw;
                  return `${p.label}: ${p.y}/10 · ΔRAM ${p.x} GiB · ${p.tps} tok/s`;
                },
              },
            },
          },
          scales: {
            ...this.chartOptions().scales,
            x: { ...this.chartOptions().scales.x, title: { display: true, text: 'ΔRAM, GiB', color: '#6f7f99' } },
            y: { ...this.chartOptions().scales.y, title: { display: true, text: 'верных ответов из 10', color: '#6f7f99' }, suggestedMax: 10 },
          },
        },
      });
      } catch (e) {
        this.charts.quality = null;
        (window.__chartErrors = window.__chartErrors || []).push('quality: ' + (e && (e.stack || e.message) || e));
        console.warn('quality chart:', e);
      }
    },

    drawSpeedChart(variants) {
      const el = document.getElementById('chart-speed');
      if (!el || !el.isConnected) return;
      const ctx = el.getContext('2d');
      if (!ctx) return;
      const rows = variants.filter((v) => v.status === 'done' && v.summary && v.summary.questions > 0);
      if (!rows.length) return;
      if (this.charts.speed) {
        try { this.charts.speed.destroy(); } catch (e) { /* stale canvas */ }
        this.charts.speed = null;
      }
      const labels = rows.map((v) => shortModel(v.plan.label));
      try {
      this.charts.speed = new Chart(el, {
        type: 'bar',
        data: {
          labels,
          datasets: [
            {
              label: 'tok/s',
              data: rows.map((v) => Number(v.summary.avgTokPerSec.toFixed(1))),
              backgroundColor: 'rgba(99,230,190,0.55)',
              borderColor: '#63e6be',
              borderWidth: 1,
              borderRadius: 5,
              yAxisID: 'y',
            },
            {
              type: 'line',
              label: 'TTFT, мс',
              data: rows.map((v) => Math.round(v.summary.avgTtftMs)),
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
          scales: {
            ...this.chartOptions().scales,
            x: { ...this.chartOptions().scales.x, ticks: { color: '#6f7f99', font: { size: 9 }, maxRotation: 35, minRotation: 0 } },
            y1: { position: 'right', beginAtZero: true, grid: { drawOnChartArea: false }, ticks: { color: '#fb7185', font: { size: 11 } } },
          },
        },
      });
      } catch (e) {
        this.charts.speed = null;
        (window.__chartErrors = window.__chartErrors || []).push('speed: ' + (e && (e.stack || e.message) || e));
        console.warn('speed chart:', e);
      }
    },
  };
}

function numberOr(v, d) {
  const n = Number(v);
  return Number.isFinite(n) ? n : d;
}

function defaultBench() {
  return {
    status: 'idle', phase: 'idle', progress: 0, total: 0,
    message: 'готов к запуску', variantKey: '', variantLabel: '',
    questionId: 0, question: '', liveAnswer: '', liveTtftMs: 0,
    report: null, error: null, started: null, finished: null,
    running: false,
  };
}

function normalizeBench(b) {
  if (!b) return defaultBench();
  return {
    ...defaultBench(),
    ...b,
    running: b.status === 'running',
    report: b.report || null,
    status: b.status || 'idle',
    progress: Number(b.progress || 0),
    total: Number(b.total || 0),
    questionId: Number(b.questionId || 0),
  };
}

function fakeVariant(p) {
  return {
    key: p.key,
    plan: p,
    status: 'pending',
    loadMs: 0,
    runMs: 0,
    baselineRamMb: 0,
    ramPeakMb: 0,
    ramDeltaMb: 0,
    baselineVramMb: 0,
    vramPeakMb: 0,
    vramDeltaMb: 0,
    summary: { correct: 0, questions: 0, traps: 0, trapsCorrect: 0, hallucinations: 0, refusals: 0, errors: 0, avgTtftMs: 0, avgTokPerSec: 0, avgPromptTokens: 0, avgCompletionTokens: 0, avgLatencyMs: 0 },
    rows: [],
    error: null,
  };
}

function gib(mb) {
  const n = Number(mb || 0);
  return `${(n / 1024).toFixed(1)} GiB`;
}

function shortModel(key) {
  return String(key || '')
    .replace(/^qwen\//, '')
    .replace(/^lmstudio-community\//, '')
    .replace(/@/g, ' @');
}

function ctxLabel(n) {
  n = Number(n);
  return n >= 1024 ? Math.round(n / 1024) + 'k' : String(n);
}

window.ui = ui;
document.addEventListener('alpine:init', () => {
  Alpine.data('ui', ui);
});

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
