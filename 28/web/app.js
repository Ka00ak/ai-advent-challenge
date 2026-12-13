/* Day 28 · fully local RAG — retrieval, strict schema, retries, API log, benchmark */

function ui() {
  return {
    // navigation / connection
    tab: 'rag',
    ws: null,
    wsOk: false,
    reconnectTimer: null,
    _hello: false,

    // runtime state
    lmUp: false,
    models: [],
    loaded: [],
    hardware: {},
    index: null,
    cloudConfigured: false,
    cloudModel: '',
    cloudBase: '',

    // model
    model: '',
    ctx: 4096,
    gpu: 'max',

    // RAG settings
    strategy: 'structural',
    topK: 5,
    mode: 'full',
    maxTokens: 700,
    strict: true,
    maxRetries: 2,
    provider: 'local',

    // RAG request state
    question: '',
    busy: false,
    currentJobId: null,
    stageMessage: '',
    stageDetail: '',
    results: [],

    // API log
    logs: [],
    logFilter: 'all',
    openLogs: {},

    // benchmark
    bench: defaultBench(),

    // retrieval explorer
    searchQuery: 'маршрутизация MCP инструментов',
    searchResults: [],
    searchInfo: '',

    // model loading
    loadVisible: false,
    loadPhaseLabel: '',
    loadLine: '',

    // errors
    errorMsg: '',
    errorTimer: null,

    init() {
      window.app = this;
      const body = document.body;
      this.cloudConfigured = body.dataset.cloud === '1';
      this.cloudModel = body.dataset.cloudModel || '';
      this.cloudBase = body.dataset.cloudBase || '';
      if (!this.cloudConfigured) this.provider = 'local';
      const sel = document.getElementById('model-select');
      if (sel && sel.value) this.model = sel.value;
      this.connect();
      window.addEventListener('beforeunload', () => {
        if (this.ws) this.ws.close();
      });
      const input = document.getElementById('question');
      if (input) setTimeout(() => input.focus(), 100);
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
        this.busy = false;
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
          this.loaded = ev.loaded || [];
          this.hardware = ev.hardware || {};
          this.index = ev.index || null;
          this.logs = ev.logs || [];
          this.bench = normalizeBench(ev.bench);
          if (ev.cloud) {
            this.cloudConfigured = !!ev.cloud.configured;
            this.cloudModel = ev.cloud.model || '';
            this.cloudBase = ev.cloud.base || '';
          }
          if (!this._hello) {
            this._hello = true;
            const d = ev.defaults || {};
            this.strategy = d.strategy || this.strategy;
            this.topK = Number(d.topK || this.topK);
            this.mode = d.mode || this.mode;
            this.maxTokens = Number(d.maxTokens || this.maxTokens);
            this.strict = d.strict !== false;
            this.maxRetries = Number(d.maxRetries != null ? d.maxRetries : this.maxRetries);
            this.provider = d.provider || this.provider;
          }
          if (!this.cloudConfigured) this.provider = 'local';
          if (!this.model && this.models.length) this.model = this.models[0].key;
          this.log('ws', 'подключено к серверу');
          break;
        }

        case 'state':
          if (this.lmUp !== !!ev.lmUp) this.log('state', ev.lmUp ? 'LM Studio online' : 'LM Studio offline');
          this.lmUp = !!ev.lmUp;
          this.loaded = ev.loaded || [];
          this.hardware = ev.hardware || {};
          break;

        case 'models':
          this.models = ev.models || [];
          break;

        case 'api_log':
          if (ev.entry) {
            this.logs = [ev.entry, ...this.logs].slice(0, 300);
          }
          break;

        case 'api_cleared':
          this.logs = [];
          this.openLogs = {};
          this.log('api', 'API-журнал очищен');
          break;

        case 'rag_start':
          this.busy = true;
          this.currentJobId = ev.jobId || null;
          this.stageMessage = 'подготовка RAG…';
          this.stageDetail = '';
          this.hideError();
          this.log('rag', ev.question ? ev.question.slice(0, 100) : 'запрос');
          break;

        case 'rag_stage':
          this.stageMessage = ev.message || '';
          this.stageDetail = this.formatDetail(ev.detail);
          this.log('rag', (ev.stage ? ev.stage + ': ' : '') + (ev.message || ''));
          break;

        case 'rag_result':
          this.busy = false;
          this.currentJobId = null;
          if (ev.result) {
            this.results = [ev.result, ...this.results];
            const r = ev.result;
            this.log('done', `RAG · ${r.provider} · ${r.latencyMs} мс · попыток ${r.attempts} · ретраев ${r.retries}`);
            if (r.error) this.showError(r.error);
            const box = document.querySelector('.main-body');
            if (box) box.scrollTop = 0;
          }
          break;

        case 'rag_error':
          this.busy = false;
          this.currentJobId = null;
          if (ev.error && !/остановлено/i.test(ev.error)) this.showError(ev.error);
          this.log('error', ev.error || 'ошибка RAG');
          break;

        case 'bench_state':
          this.bench = normalizeBench(ev.bench);
          break;

        case 'bench_started':
          this.log('bench', 'бенчмарк запущен');
          break;

        case 'search_result':
          if (ev.ok) {
            this.searchResults = ev.hits || [];
            this.searchInfo = `найдено ${this.searchResults.length} · ${ev.elapsedMs} мс`;
            this.log('search', `${this.searchQuery} · ${this.searchResults.length} хитов`);
          } else {
            this.searchResults = [];
            this.searchInfo = ev.error || 'ошибка поиска';
            this.showError(ev.error || 'ошибка поиска');
          }
          break;

        case 'load_start':
          this.loadVisible = true;
          this.loadPhaseLabel = `Загрузка ${ev.display || ev.model || 'модели'}…`;
          this.loadLine = '';
          this.log('load', `загрузка ${ev.display || ev.model} · ctx ${ev.ctx}`);
          break;

        case 'load_progress':
          this.loadLine = ev.line || '';
          if (ev.elapsedMs != null) this.loadPhaseLabel = `Загрузка модели… ${(ev.elapsedMs / 1000).toFixed(1)} с`;
          break;

        case 'load_done':
          this.loadVisible = false;
          this.log('load', `модель загружена за ${ev.loadMs} мс`);
          break;

        case 'load_error':
          this.loadVisible = false;
          this.showError('Не удалось загрузить модель: ' + (ev.error || 'неизвестная ошибка'));
          this.log('error', 'load_error: ' + (ev.error || ''));
          break;

        case 'unloaded':
          this.log('unload', ev.message || 'модели выгружены');
          break;

        case 'cancelled':
          this.busy = false;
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

    // ── RAG actions ─────────────────────────────────────────

    ask() {
      const q = (this.question || '').trim();
      if (!q) return;
      if (this.busy) { this.showError('Дождитесь завершения текущего запроса'); return; }
      if (this.bench.running) { this.showError('Сначала дождитесь завершения бенчмарка'); return; }
      if (!this.wsOk) { this.showError('Нет соединения с сервером'); return; }
      if (this.provider === 'local' && !this.lmUp) { this.showError('LM Studio не запущен'); return; }
      const ok = this.sendWs({
        action: 'rag',
        question: q,
        provider: this.provider,
        model: this.model,
        ctx: Number(this.ctx),
        gpu: this.gpu,
        strategy: this.strategy,
        topK: Number(this.topK),
        mode: this.mode,
        maxTokens: Number(this.maxTokens),
        strict: !!this.strict,
        maxRetries: Number(this.maxRetries),
        tag: '',
      });
      if (ok) this.log('send', q.slice(0, 100));
    },

    runBench(mode) {
      if (this.bench.running) { this.showError('Бенчмарк уже выполняется'); return; }
      if (this.busy) { this.showError('Дождитесь завершения RAG-запроса'); return; }
      if (!this.wsOk) { this.showError('Нет соединения с сервером'); return; }
      if (mode === 'local' && !this.lmUp) { this.showError('LM Studio не запущен'); return; }
      if (mode !== 'local' && !this.cloudConfigured) { this.showError('Облако не настроено: задайте DEEPSEEK_API_KEY'); return; }
      this.tab = 'bench';
      this.sendWs({
        action: 'benchmark',
        mode,
        model: this.model,
        ctx: Number(this.ctx),
        gpu: this.gpu,
        strategy: this.strategy,
        topK: Number(this.topK),
        maxTokens: Number(this.maxTokens),
        strict: !!this.strict,
        maxRetries: Number(this.maxRetries),
      });
      this.log('bench', `запуск: ${mode}`);
    },

    searchIndex() {
      const q = (this.searchQuery || '').trim();
      if (!q) return;
      this.sendWs({ action: 'search', query: q, strategy: this.strategy, topK: Number(this.topK) });
    },

    loadModel() {
      if (!this.model) { this.showError('Выберите модель'); return; }
      this.sendWs({ action: 'load', model: this.model, ctx: Number(this.ctx), gpu: this.gpu });
      this.log('load', 'загрузка поставлена в очередь');
    },

    unloadModel() {
      this.sendWs({ action: 'unload' });
      this.log('unload', 'выгрузка поставлена в очередь');
    },

    cancelJob() {
      this.sendWs({ action: 'cancel' });
      this.log('cancel', 'запрошена остановка');
    },

    clearLogs() {
      if (!confirm('Очистить API-журнал?')) return;
      this.sendWs({ action: 'clearLog' });
    },

    clearResults() {
      this.results = [];
      this.log('rag', 'ответы очищены');
    },

    example() {
      this.tab = 'rag';
      this.question = 'Как маршрутизируются инструменты с одинаковыми именами из разных MCP-серверов?';
      const input = document.getElementById('question');
      if (input) input.focus();
    },

    useSuggestion(text) {
      this.tab = 'rag';
      this.question = text;
      const input = document.getElementById('question');
      if (input) input.focus();
    },

    showApi() { this.tab = 'api'; },
    showBench() { this.tab = 'bench'; },

    toggleLog(id) {
      this.openLogs = { ...this.openLogs, [id]: !this.openLogs[id] };
    },

    showError(msg) {
      this.errorMsg = msg;
      clearTimeout(this.errorTimer);
      this.errorTimer = setTimeout(() => { this.errorMsg = ''; }, 12000);
    },

    hideError() {
      this.errorMsg = '';
    },

    log(kind, text) {
      const el = document.getElementById('lifecycle');
      if (!el) return;
      const time = new Date().toLocaleTimeString('ru-RU', { hour12: false });
      el.textContent += `[${time}] ${kind}: ${text}\n`;
      const lines = el.textContent.split('\n');
      if (lines.length > 240) el.textContent = lines.slice(-240).join('\n');
      el.scrollTop = el.scrollHeight;
    },

    // ── formatting / computed ───────────────────────────────

    get filteredLogs() {
      const xs = this.logs || [];
      switch (this.logFilter) {
        case 'local': return xs.filter((e) => e.provider === 'local');
        case 'cloud': return xs.filter((e) => e.provider === 'cloud');
        case 'invalid': return xs.filter((e) => !(e.validation && e.validation.ok));
        case 'retry': return xs.filter((e) => Number(e.attempt) > 1);
        default: return xs;
      }
    },

    get lmLabel() { return this.lmUp ? 'LM Studio online' : 'LM Studio offline'; },
    get connLabel() { return this.wsOk ? 'live' : 'переподключение…'; },
    get logPill() { return `API: ${this.logs.length}`; },
    get cloudPill() { return this.cloudConfigured ? `cloud · ${this.cloudModel}` : 'cloud off'; },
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
      const id = l.identifier || 'default';
      const short = id.length > 30 ? id.slice(0, 30) + '…' : id;
      return `${short} · ctx ${ctxLabel(l.contextLength)} · ${l.status}`;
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
    get indexLine() {
      if (!this.index) return '—';
      if (this.index.error) return 'ошибка индекса';
      const parts = (this.index.strategies || []).map((s) => `${s.name} ${s.chunks}`);
      return `${parts.join(' · ')} · ${this.index.loadMs} мс`;
    },

    budgetLine() {
      const ctx = Number(this.ctx || 4096);
      const mt = Number(this.maxTokens || 700);
      const tokens = Math.max(256, ctx - mt - 700);
      return `ctx ${ctx} · ответ ${mt} · бюджет ≈${tokens} токенов / ${tokens * 3} символов`;
    },

    contextLine(c) {
      if (!c) return '—';
      const parts = [];
      if (c.usedChunks != null) parts.push(`чанков ${c.usedChunks}/${c.requestedChunks}`);
      if (c.tokensEst != null) parts.push(`≈${c.tokensEst} ток. (бюджет ${c.budgetTokens})`);
      if (c.chars != null) parts.push(`${c.chars} симв. из ${c.rawChars}`);
      if (c.fits != null) parts.push(c.fits ? 'влезает' : 'НЕ влезает');
      if (c.contextLimit) parts.push(`ctx ${c.contextLimit}`);
      if (c.compressed) parts.push('сжато/обрезано');
      if (c.note) parts.push(c.note);
      return parts.join(' · ');
    },

    formatDetail(d) {
      if (!d) return '';
      if (typeof d === 'object') {
        if (d.usedChunks != null || d.requestedChunks != null || d.budgetTokens != null) return this.contextLine(d);
        return JSON.stringify(d);
      }
      return String(d);
    },

    timeLabel(iso) {
      const d = new Date(iso);
      if (isNaN(d.getTime())) return '';
      return d.toLocaleTimeString('ru-RU', { hour12: false });
    },

    highlight(value) {
      const text = typeof value === 'string' ? value : JSON.stringify(value, null, 2);
      const safe = escapeHtml(text == null ? '' : text);
      return safe.replace(
        /("(\\u[a-fA-F0-9]{4}|\\[^u]|[^\\"])*"(\s*:)?|\b(true|false|null)\b|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)/g,
        (match) => {
          let cls = 'j-num';
          if (/^"/.test(match)) cls = /:\s*$/.test(match) ? 'j-key' : 'j-str';
          else if (/true|false/.test(match)) cls = 'j-bool';
          else if (/null/.test(match)) cls = 'j-null';
          return `<span class="${cls}">${match}</span>`;
        }
      );
    },
  };
}

function defaultBench() {
  return {
    status: 'idle',
    progress: 0,
    total: 0,
    message: 'готов к запуску',
    report: null,
    error: null,
    started: null,
    finished: null,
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
  };
}

function shortModel(key) {
  return String(key || '')
    .replace(/^qwen\//, '')
    .replace(/^lmstudio-community\//, '');
}

function ctxLabel(n) {
  n = Number(n);
  return n >= 1024 ? Math.round(n / 1024) + 'k' : String(n);
}

function escapeHtml(text) {
  return String(text)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;');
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
