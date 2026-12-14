/* Day 30 · hybrid router — live run, deterministic checks, API journal */

function ui() {
  return {
    tab: 'run',
    ws: null,
    wsOk: false,
    reconnectTimer: null,
    tick: Date.now(),
    tickTimer: null,

    tasks: [],
    net: defaultNet(),
    local: defaultLocal(),
    cloud: defaultCloud(),
    run: defaultRun(),
    lastOnline: null,
    lastOffline: null,
    reportView: 'current',
    logs: [],
    logFilter: 'all',
    logSearch: '',
    openLog: null,
    expanded: 0,

    charts: { route: null, bytes: null },
    chartTimer: null,

    errorMsg: '',
    errorTimer: null,

    init() {
      window.app = this;
      const params = new URLSearchParams(location.search);
      const wanted = params.get('tab');
      if (wanted && ['run', 'tasks', 'api', 'report', 'rules'].includes(wanted)) this.tab = wanted;
      this.connect();
      this.$watch('tab', () => setTimeout(() => this.redrawCharts(), 50));
      this.$watch('reportView', () => setTimeout(() => this.redrawCharts(), 50));
      window.addEventListener('beforeunload', () => { if (this.ws) this.ws.close(); });
      this.tickTimer = setInterval(() => { this.tick = Date.now(); }, 1000);
      setTimeout(() => this.redrawCharts(), 300);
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
        case 'hello':
          this.tasks = ev.tasks || [];
          this.net = ev.net || defaultNet();
          this.local = ev.local || defaultLocal();
          this.cloud = ev.cloud || defaultCloud();
          this.lastOnline = ev.lastOnline || null;
          this.lastOffline = ev.lastOffline || null;
          this.logs = ev.logs || [];
          this.run = normalizeRun(ev.run);
          if (this.run.status === 'idle') {
            const rep = this.lastOnline || this.lastOffline;
            if (rep && rep.tasks) {
              this.run.report = rep;
              this.run.status = 'done';
              this.run.phase = 'done';
              this.run.progress = rep.tasks.length;
              this.run.total = rep.tasks.length;
              this.run.message = 'загружен последний отчёт с диска';
              this.run.mode = rep.mode;
              this.run.modeLabel = rep.modeLabel;
              this.run.finished = rep.at;
            }
          }
          this.log('ws', `подключено · запросов ${this.tasks.length}`);
          this.afterRun();
          break;

        case 'state':
          if (ev.net) this.net = ev.net;
          if (ev.local) this.local = ev.local;
          if (ev.run) this.run = normalizeRun(ev.run);
          break;

        case 'run_state':
          this.run = normalizeRun(ev.run);
          this.afterRun();
          break;

        case 'task_start':
          if (ev.task) {
            this.run.taskId = ev.task.id;
            this.run.taskTitle = ev.task.title;
          }
          if (ev.decision) this.run.taskDecision = ev.decision;
          this.log('task', `Q${ev.task ? ev.task.id : '?'}: ${ev.task ? ev.task.title : ''}`);
          break;

        case 'attempt':
          if (Number(ev.taskId) === Number(this.run.taskId)) {
            const a = ev.attempt || {};
            this.run.liveProvider = a.provider || '';
            this.run.liveAnswer = a.answer || a.error || '';
            this.run.liveChecks = a.checks || [];
            this.run.livePassed = !!a.passed;
          }
          if (ev.attempt && ev.attempt.checks) {
            this.log('check', `Q${ev.taskId}: ${ev.attempt.checks.filter(c => c.ok).length}/${ev.attempt.checks.length} проверок`);
          }
          break;

        case 'task_result':
          this.mergeResult(ev.result);
          this.log('result', `Q${ev.result.taskId}: ${ev.result.outcomeLabel}`);
          break;

        case 'api_log':
          if (ev.entry) {
            this.logs = [ev.entry, ...this.logs].slice(0, 300);
          }
          break;

        case 'api_cleared':
          this.logs = [];
          break;

        case 'net_result':
          if (ev.net) this.net = ev.net;
          break;

        case 'local':
          if (ev.local) this.local = ev.local;
          break;

        case 'load_progress':
          this.log('load', ev.line || '');
          break;

        case 'load_done':
          this.log('load', `модель загружена за ${ev.loadMs} мс`);
          break;

        case 'report_saved':
          this.log('store', `отчёт сохранён: ${ev.mode}`);
          break;

        case 'event':
          if (ev.kind && ev.text) this.log(ev.kind, ev.text);
          break;

        case 'protocol_error':
        case 'send_error':
          this.showError(ev.message || 'ошибка протокола');
          break;

        case 'cancelled':
          this.log('cancel', `остановлено задач: ${ev.jobs || 0}`);
          break;

        default:
          break;
      }
    },

    mergeResult(result) {
      if (!result) return;
      if (!this.run.report) return;
      const tasks = this.run.report.tasks || [];
      const idx = tasks.findIndex(r => Number(r.taskId) === Number(result.taskId));
      if (idx >= 0) tasks[idx] = result; else tasks.push(result);
      this.run.report.tasks = tasks;
    },

    afterRun() {
      if (!this.run.report) return;
      this.redrawCharts();
      if (this.run.status === 'done' && this.reportView === 'current') {
        this.lastOnline = this.run.report.mode === 'offline' ? this.lastOnline : this.run.report;
        this.lastOffline = this.run.report.mode === 'offline' ? this.run.report : this.lastOffline;
      }
    },

    // ── actions ──────────────────────────────────────────────
    runAll() {
      if (this.run.running) { this.showError('Прогон уже выполняется'); return; }
      if (!this.wsOk) { this.showError('Нет соединения с сервером'); return; }
      if (!this.local.up) { this.showError('LM Studio не запущен или локальная модель не загружена'); return; }
      this.tab = 'run';
      this.reportView = 'current';
      this.expanded = 0;
      this.sendWs({ action: 'run', scope: 'all' });
      this.log('run', 'запуск 20 запросов');
    },

    runQuick() {
      if (this.run.running) { this.showError('Прогон уже выполняется'); return; }
      if (!this.wsOk) { this.showError('Нет соединения с сервером'); return; }
      if (!this.local.up) { this.showError('LM Studio не запущен или локальная модель не загружена'); return; }
      this.tab = 'run';
      this.reportView = 'current';
      this.sendWs({ action: 'run', scope: 'quick' });
      this.log('run', 'быстрый прогон: 5 запросов');
    },

    cancelRun() {
      this.sendWs({ action: 'cancel' });
      this.log('cancel', 'запрошена остановка');
    },

    toggleOffline() {
      this.sendWs({ action: 'setOffline', offline: !this.net.forcedOffline });
      this.log('network', this.net.forcedOffline ? 'выключаю офлайн' : 'включаю симуляцию офлайна');
    },

    probe() {
      this.sendWs({ action: 'probe' });
      this.log('network', 'проверяю сеть и LM Studio');
    },

    loadLocal() {
      this.sendWs({ action: 'loadLocal' });
      this.log('load', 'загрузка локальной модели поставлена в очередь');
    },

    clearLog() {
      if (!confirm('Очистить API-журнал?')) return;
      this.sendWs({ action: 'clearLog' });
      this.logs = [];
    },

    resetRun() {
      if (!confirm('Сбросить состояние и последние отчёты в памяти?')) return;
      this.sendWs({ action: 'reset' });
      this.run = defaultRun();
      this.lastOnline = null;
      this.lastOffline = null;
    },

    expandRow(id) {
      this.expanded = this.expanded === id ? 0 : id;
    },

    toggleLog(id) {
      this.openLog = this.openLog === id ? null : id;
    },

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

    // ── mode / status ───────────────────────────────────────
    get connLabel() { return this.wsOk ? 'live' : 'переподключение…'; },
    get modeLabel() {
      if (this.net.forcedOffline || !this.net.online) return 'Офлайн · только локально';
      if (!this.net.keyConfigured) return 'Только локально · нет ключа';
      if (this.net.cloudOk) return 'Гибрид · локально + облако';
      return 'Локально · облако недоступно';
    },
    get modeDetail() {
      if (this.net.forcedOffline) return 'Симуляция офлайна: облако выключено, локальная часть продолжает работать.';
      if (!this.net.online) return `Реальная сеть недоступна: ${this.net.detail || 'нет соединения'}`;
      if (!this.net.keyConfigured) return 'DEEPSEEK_API_KEY не задан на сервере; облачный маршрут выключен.';
      if (this.net.cloudOk) return 'Сеть доступна, ключ принят. Облако — только fallback после провала проверки.';
      return this.net.detail || 'Облако недоступно.';
    },
    get modeClass() {
      if (this.net.forcedOffline || !this.net.online) return 'mode-offline';
      if (!this.net.keyConfigured) return 'mode-local';
      if (this.net.cloudOk) return 'mode-online';
      return 'mode-warn';
    },
    get modePillClass() { return { 'pill-off': this.net.forcedOffline || !this.net.online }; },
    get netLine() {
      const at = this.net.checkedAt ? ` · ${this.timeLabel(this.net.checkedAt)}` : '';
      return `Сеть: ${this.net.online ? 'онлайн' : 'офлайн'} · ${this.net.latencyMs || 0} мс${at}`;
    },
    get keyLine() { return `Ключ: ${this.net.keyConfigured ? 'на сервере' : 'не задан'}`; },
    get netLabel() { return `сеть: ${this.net.online ? 'онлайн' : 'офлайн'}`; },
    get cloudLabel() {
      if (this.net.forcedOffline) return 'облако: выключено офлайном';
      if (!this.net.keyConfigured) return 'облако: нет ключа';
      return `облако: ${this.net.cloudOk ? 'доступно' : 'недоступно'}`;
    },
    get keyLabel() { return `ключ: ${this.net.keyConfigured ? 'на сервере' : 'нет'}`; },
    get offlineToggleLabel() { return this.net.forcedOffline ? 'Выключить офлайн' : 'Симулировать офлайн'; },
    get offlineBtnClass() { return { 'danger': this.net.forcedOffline }; },
    get localLabel() { return this.local.up ? this.local.model : 'не загружена'; },
    get localCtxLabel() { return `ctx ${this.local.ctx || '—'} · ${this.local.status || '—'}`; },
    get localDetail() { return this.local.detail || '—'; },
    get localPill() { return this.local.up ? `${shortModel(this.local.model)} · ctx ${this.local.ctx}` : 'локальная модель offline'; },
    get cloudPill() { return this.cloud.configured ? `cloud: ${this.cloud.model} · proxy` : 'cloud: ключ не задан'; },
    get progressPill() {
      if (this.run.status === 'idle') return this.viewReport ? 'отчёт' : 'готов';
      return `${this.progressPct}%`;
    },
    get progressPct() { return this.run.total ? Math.min(100, Math.round(100 * this.run.progress / this.run.total)) : 0; },
    get elapsedLabel() {
      if (!this.run.started) return '';
      const start = new Date(this.run.started).getTime();
      if (isNaN(start)) return '';
      const end = this.run.finished ? new Date(this.run.finished).getTime() : this.tick;
      const s = Math.max(0, Math.round((end - start) / 1000));
      return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
    },
    get stageLine() { return this.run.stageLabel || this.run.phase || '—'; },
    get runHint() {
      if (this.net.forcedOffline || !this.net.online) return 'офлайн: все 20 запросов останутся на устройстве';
      return '20 запросов: локально → проверка → облако только при провале';
    },

    // ── current run ─────────────────────────────────────────
    get currentTask() { return this.tasks.find(t => Number(t.id) === Number(this.run.taskId)) || null; },
    get currentPrompt() { return this.currentTask ? this.currentTask.prompt : ''; },
    get stageBadge() { return `этап: ${this.run.stageLabel || this.run.stage || '—'}`; },
    get routeBadge() {
      const r = this.lastResult;
      return r ? `маршрут: ${r.decision.label}` : 'маршрут: —';
    },
    get taskLatencyLabel() {
      const r = this.lastResult;
      return r ? `время: ${Math.round(r.totalMs)} мс` : 'время —';
    },
    get cloudBlocked() { return this.net.forcedOffline || !this.net.online || !this.net.keyConfigured || !this.net.cloudOk; },
    get gateText() { return this.cloudBlocked ? 'облако заблокировано' : 'облако разрешено'; },
    get rows() {
      const rep = this.run.report;
      if (rep && rep.tasks && this.run.total && this.run.total < this.tasks.length) {
        return rep.tasks;
      }
      const done = new Map(((rep && rep.tasks) || []).map(r => [Number(r.taskId), r]));
      return this.tasks.map(t => done.get(Number(t.id)) || fakeResult(t));
    },
    get lastResult() {
      const rep = this.run.report;
      if (!rep || !rep.tasks || !rep.tasks.length) return null;
      return rep.tasks[rep.tasks.length - 1];
    },
    get lastResultProvider() {
      const r = this.lastResult;
      return r ? (r.finalProvider === 'cloud' ? 'облако' : r.finalProvider === 'local' ? 'локально' : 'ошибка') : '—';
    },
    get lastResultOutcome() { return this.lastResult ? this.lastResult.outcomeLabel : 'ещё нет прогона'; },
    get lastResultChecks() {
      const r = this.lastResult;
      if (!r) return 'проверки —';
      const a = r.finalProvider === 'cloud' ? r.cloud : r.local;
      if (!a) return 'проверки —';
      return `проверки ${a.checks.filter(c => c.ok).length}/${a.checks.length}`;
    },
    get lastResultCost() { return this.lastResult ? `стоимость ${this.money(this.lastResult.costUsd)}` : 'стоимость —'; },
    get lastResultBytes() {
      const r = this.lastResult;
      if (!r) return 'данные —';
      return r.leftBytes > 0 ? `в облако ${this.bytes(r.leftBytes)}` : 'на устройстве';
    },
    get lastResultNote() { return this.lastResult ? this.lastResult.note : ''; },
    get resultTone() {
      const r = this.lastResult;
      if (!r) return '';
      return r.finalPassed ? 'tone-good' : 'tone-bad';
    },

    // ── summary ─────────────────────────────────────────────
    get summary() {
      return (this.run.report && this.run.report.summary) || zeroSummary();
    },
    get summaryLocal() { return `${this.summary.local} / ${this.summary.total}`; },
    get summaryLocalSub() { return `${this.pct(this.summary.localShare)} · ${this.summary.localPassed} прошли проверку`; },
    get summaryCloud() { return `${this.summary.cloud}`; },
    get summaryCloudSub() { return `${this.summary.cloudPassed} облачных ok · ${this.summary.escalated} эскалаций`; },
    get summaryPrivate() { return `${this.summary.private}`; },
    get summaryPrivateSub() { return `${this.bytes(this.summary.privateBytes)} · 0 B в облако`; },
    get summaryData() { return this.bytes(this.summary.onDeviceBytes); },
    get summaryDataSub() { return `${this.pct(this.summary.onDeviceShare)} от ${this.bytes(this.summary.totalBytes)}`; },
    get summaryCost() { return this.money(this.summary.cloudCostUsd); },
    get summaryCostSub() { return `${this.summary.cloudPromptTokens} + ${this.summary.cloudCompletionTokens} tok`; },
    get summaryAllCost() { return this.money(this.summary.allCloudCostUsd); },
    get summaryAllCostSub() { return `если все ${this.summary.total} в облако`; },
    get summarySaved() { return this.money(this.summary.savingsUsd); },
    get summarySavedSub() { return `${this.pct(this.summary.savingsShare)} экономии`; },
    get summaryTokens() { return `${this.summary.cloudPromptTokens + this.summary.cloudCompletionTokens}`; },
    get summaryTokensSub() { return `вход ${this.summary.cloudPromptTokens} / выход ${this.summary.cloudCompletionTokens}`; },
    get conclusions() { return (this.run.report && this.run.report.conclusions) || []; },
    get miniTotal() { return this.summary.total || (this.viewReport && this.viewReport.summary && this.viewReport.summary.total) || this.tasks.length || 20; },
    get miniPrivate() {
      if (this.summary.total) return this.summary.private;
      const rs = this.viewReport && this.viewReport.summary;
      if (rs && rs.total) return rs.private;
      return this.tasks.filter(t => t.private || (t.sensitive && t.sensitive.length)).length;
    },
    get miniLocalShare() {
      if (this.summary.total) return this.pct(this.summary.localShare);
      const rs = this.viewReport && this.viewReport.summary;
      return rs && rs.total ? this.pct(rs.localShare) : '—';
    },

    // ── report view ─────────────────────────────────────────
    get viewReport() {
      if (this.reportView === 'online') return this.lastOnline;
      if (this.reportView === 'offline') return this.lastOffline;
      return this.run.report || this.lastOnline || this.lastOffline;
    },
    get reportSummary() {
      return (this.viewReport && this.viewReport.summary) || zeroSummary();
    },
    get reportSummaryLocal() { return `${this.reportSummary.local} / ${this.reportSummary.total}`; },
    get reportSummaryLocalSub() { return `${this.pct(this.reportSummary.localShare)} · ${this.reportSummary.localPassed} прошли`; },
    get reportSummaryCloud() { return `${this.reportSummary.cloud}`; },
    get reportSummaryCloudSub() { return `${this.reportSummary.cloudPassed} ok · ${this.reportSummary.escalated} эскалаций`; },
    get reportSummaryPrivate() { return `${this.reportSummary.private}`; },
    get reportSummaryPrivateSub() { return `${this.bytes(this.reportSummary.privateBytes)} · 0 B в облако`; },
    get reportSummaryData() { return this.bytes(this.reportSummary.onDeviceBytes); },
    get reportSummaryDataSub() { return `${this.pct(this.reportSummary.onDeviceShare)} от ${this.bytes(this.reportSummary.totalBytes)}`; },
    get reportSummaryCost() { return this.money(this.reportSummary.cloudCostUsd); },
    get reportSummaryCostSub() { return `${this.reportSummary.cloudPromptTokens} + ${this.reportSummary.cloudCompletionTokens} tok`; },
    get reportSummaryAllCost() { return this.money(this.reportSummary.allCloudCostUsd); },
    get reportSummaryAllCostSub() { return `если все ${this.reportSummary.total} в облако`; },
    get reportSummarySaved() { return this.money(this.reportSummary.savingsUsd); },
    get reportSummarySavedSub() { return `${this.pct(this.reportSummary.savingsShare)} экономии`; },
    get reportSummaryTokens() { return `${this.reportSummary.cloudPromptTokens + this.reportSummary.cloudCompletionTokens}`; },
    get reportSummaryTokensSub() { return `вход ${this.reportSummary.cloudPromptTokens} / выход ${this.reportSummary.cloudCompletionTokens}`; },
    compareLine(mode) {
      const rep = mode === 'online' ? this.lastOnline : this.lastOffline;
      if (!rep || !rep.summary) return 'прогона пока нет';
      const s = rep.summary;
      return `локально ${s.local}/${s.total} (${this.pct(s.localShare)}) · облако ${s.cloud} · данные ${this.bytes(s.onDeviceBytes)} (${this.pct(s.onDeviceShare)}) · факт ${this.money(s.cloudCostUsd)} · экономия ${this.money(s.savingsUsd)}`;
    },

    // ── API journal ─────────────────────────────────────────
    get filteredLogs() {
      let xs = this.logs;
      if (this.logFilter === 'local') xs = xs.filter(e => e.provider === 'local');
      else if (this.logFilter === 'cloud') xs = xs.filter(e => e.provider === 'cloud');
      else if (this.logFilter === 'errors') xs = xs.filter(e => !(e.validation && e.validation.passed) || e.status >= 300 || e.status === 0);
      const q = this.logSearch.trim().toLowerCase();
      if (q) xs = xs.filter(e => `${e.taskTitle || ''} ${e.taskId || ''} ${e.model || ''}`.toLowerCase().includes(q));
      return xs;
    },

    // ── formatting ──────────────────────────────────────────
    taskById(id) { return this.tasks.find(t => Number(t.id) === Number(id)) || { prompt: '—', title: '—' }; },
    categoryLabel(c) { return c || '—'; },
    categoryBadge(c) {
      if (c === 'приватное') return 'badge-error';
      if (c === 'длинный контекст') return 'badge-warn';
      if (c === 'сложное') return 'badge-cloud';
      if (c === 'высокая точность') return 'badge-warn';
      return 'badge-local';
    },
    attemptClass(a) {
      if (!a) return 'status-idle';
      if (!a.ok) return 'status-error';
      return a.passed ? 'status-done' : 'status-run';
    },
    attemptLabel(a) {
      if (!a) return '—';
      if (!a.ok) return 'HTTP error';
      return a.passed ? 'ok' : 'проверка fail';
    },
    attemptDetail(a) {
      if (!a) return '—';
      return `HTTP ${a.status} · ${a.latencyMs} мс · ${a.promptTokens}/${a.completionTokens} tok`;
    },
    cloudCellClass(r) {
      if (r.cloud) return r.cloud.passed ? 'status-done' : 'status-error';
      if (r.decision && r.decision.cloudAllowed === false) return 'status-error';
      return 'status-idle';
    },
    cloudCellLabel(r) {
      if (r.cloud) return 'облако';
      if (r.decision && r.decision.cloudAllowed === false) return 'запрещено';
      if (r.decision && r.decision.cloudAllowed === true) return 'не вызывалось';
      return '—';
    },
    cloudDetail(r) {
      if (r.cloud) return `HTTP ${r.cloud.status} · ${r.cloud.latencyMs} мс`;
      if (r.decision && r.decision.cloudAllowed === false) return 'правило запретило';
      return '—';
    },
    outcomeClass(r) {
      if (!r.finalProvider) return 'status-idle';
      return r.finalPassed ? 'status-done' : 'status-error';
    },
    checksLabel(r) {
      const a = r.finalProvider === 'cloud' ? r.cloud : r.local;
      if (!a) return '—';
      return `${a.checks.filter(c => c.ok).length}/${a.checks.length}`;
    },
    rowClass(r) {
      if (this.run.running && Number(r.taskId) === Number(this.run.taskId)) return 'row-current';
      if (r.finalProvider && !r.finalPassed) return 'row-bad';
      if (r.finalPassed) return 'row-ok';
      return '';
    },
    pipeClass(node) {
      const stage = this.run.stage || '';
      const last = this.lastResult;
      const localDone = ['local-done', 'validate-local', 'cloud-request', 'cloud-done', 'done'].includes(stage);
      const validateDone = ['cloud-request', 'cloud-done', 'done'].includes(stage)
        || (stage === 'done' && last && last.finalProvider === 'local');
      const cloudDone = stage === 'done' && last && last.finalProvider === 'cloud';
      if (node === 'local') return { 'pipe-active': stage === 'route' || stage === 'local-request', 'pipe-done': localDone };
      if (node === 'validate') return { 'pipe-active': stage === 'local-done' || stage === 'validate-local', 'pipe-done': validateDone };
      if (node === 'cloud') return { 'pipe-active': stage === 'cloud-request' || stage === 'cloud-done', 'pipe-done': cloudDone, 'pipe-off': this.cloudBlocked };
      return {};
    },
    money(usd) {
      const n = Number(usd || 0);
      if (n <= 0) return '$0';
      if (n < 0.0001) return `$${n.toFixed(8)}`;
      if (n < 0.01) return `$${n.toFixed(6)}`;
      if (n < 1) return `$${n.toFixed(4)}`;
      return `$${n.toFixed(2)}`;
    },
    bytes(n) {
      n = Number(n || 0);
      if (n < 1024) return `${n} B`;
      if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
      return `${(n / (1024 * 1024)).toFixed(1)} MB`;
    },
    pct(n) { return `${Number(n || 0).toFixed(1)}%`; },
    timeLabel(iso) {
      if (!iso) return '—';
      const d = new Date(iso);
      return isNaN(d.getTime()) ? '—' : d.toLocaleTimeString('ru-RU', { hour12: false });
    },
    pretty(v) {
      if (v == null) return '';
      if (typeof v === 'string') return v;
      try { return JSON.stringify(v, null, 2); } catch (e) { return String(v); }
    },

    // ── charts ──────────────────────────────────────────────
    redrawCharts() {
      if (!window.Chart) return;
      if (this.tab !== 'run') return;
      const rep = this.run.report || this.viewReport;
      if (!rep || !rep.summary) return;
      this.drawRouteChart(rep.summary);
      this.drawBytesChart(rep.summary);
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
    drawRouteChart(s) {
      const el = document.getElementById('chart-route');
      if (!el || !el.isConnected) return;
      if (this.charts.route) { try { this.charts.route.destroy(); } catch (e) {} this.charts.route = null; }
      const rest = Math.max(0, Number(s.total || 0) - Number(s.local || 0) - Number(s.cloud || 0));
      try {
        this.charts.route = new Chart(el, {
          type: 'doughnut',
          data: {
            labels: ['локально', 'облако', 'не обработано'],
            datasets: [{
              data: [Number(s.local || 0), Number(s.cloud || 0), rest],
              backgroundColor: ['rgba(99,230,190,0.75)', 'rgba(167,139,250,0.78)', 'rgba(148,163,184,0.18)'],
              borderColor: ['#63e6be', '#a78bfa', 'rgba(148,163,184,0.3)'],
              borderWidth: 1,
            }],
          },
          options: {
            ...this.chartOptions(),
            cutout: '62%',
            scales: {},
            plugins: {
              ...this.chartOptions().plugins,
              legend: { position: 'bottom', labels: { color: '#a9b6cc', boxWidth: 10, font: { size: 11 } } },
            },
          },
        });
      } catch (e) { console.warn('route chart', e); }
    },
    drawBytesChart(s) {
      const el = document.getElementById('chart-bytes');
      if (!el || !el.isConnected) return;
      if (this.charts.bytes) { try { this.charts.bytes.destroy(); } catch (e) {} this.charts.bytes = null; }
      const onDevice = Number(s.onDeviceBytes || 0) / 1024;
      const cloud = Number(s.cloudBytes || 0) / 1024;
      try {
        this.charts.bytes = new Chart(el, {
          type: 'bar',
          data: {
            labels: ['осталось на устройстве', 'ушло в облако'],
            datasets: [{
              label: 'KB',
              data: [Number(onDevice.toFixed(1)), Number(cloud.toFixed(1))],
              backgroundColor: ['rgba(99,230,190,0.55)', 'rgba(251,113,133,0.55)'],
              borderColor: ['#63e6be', '#fb7185'],
              borderWidth: 1,
              borderRadius: 6,
            }],
          },
          options: {
            ...this.chartOptions(),
            plugins: { ...this.chartOptions().plugins, legend: { display: false } },
            scales: {
              ...this.chartOptions().scales,
              y: { ...this.chartOptions().scales.y, title: { display: true, text: 'KB', color: '#6f7f99' } },
            },
          },
        });
      } catch (e) { console.warn('bytes chart', e); }
    },
  };
}

// ── helpers ─────────────────────────────────────────────────

function defaultRun() {
  return {
    status: 'idle', phase: 'idle', progress: 0, total: 20, message: 'готов к запуску',
    mode: 'unknown', modeLabel: 'режим не определён',
    taskId: 0, taskTitle: '', taskDecision: null,
    stage: 'idle', stageLabel: '', liveProvider: '', liveAnswer: '',
    liveChecks: [], livePassed: null, report: null, error: null,
    started: null, finished: null, running: false,
  };
}

function normalizeRun(r) {
  if (!r) return defaultRun();
  return {
    ...defaultRun(),
    ...r,
    running: r.status === 'running',
    report: r.report || null,
    liveChecks: r.liveChecks || [],
    progress: Number(r.progress || 0),
    total: Number(r.total || 20),
    taskId: Number(r.taskId || 0),
  };
}

function defaultNet() {
  return {
    online: false, cloudOk: false, forcedOffline: false, keyConfigured: false,
    detail: 'сеть ещё не проверена', latencyMs: 0, checkedAt: null,
  };
}

function defaultLocal() {
  return {
    up: false, model: 'Qwen3 1.7B · Q6_K', identifier: 'day30-local',
    ctx: 4096, ctxMax: 32768, status: 'not-loaded', detail: 'LM Studio ещё не проверен',
  };
}

function defaultCloud() {
  return { configured: false, model: 'deepseek-flash', base: 'https://api.deepseek.com', proxy: 'server', keyInBrowser: false };
}

function zeroSummary() {
  return {
    total: 0, local: 0, cloud: 0, localShare: 0, localPassed: 0, localFailed: 0,
    cloudPassed: 0, cloudFailed: 0, private: 0, privateLocal: 0, privateFailed: 0,
    escalated: 0, escalationBlocked: 0, cloudBytes: 0, onDeviceBytes: 0,
    totalBytes: 0, onDeviceShare: 0, privateBytes: 0, cloudCostUsd: 0,
    allCloudCostUsd: 0, savingsUsd: 0, savingsShare: 0, cloudPromptTokens: 0,
    cloudCompletionTokens: 0, localPromptTokens: 0, localCompletionTokens: 0,
    avgLocalMs: 0, avgCloudMs: 0, cloudErrors: 0,
  };
}

function fakeResult(task) {
  return {
    taskId: task.id,
    title: task.title,
    category: task.category,
    private: task.private,
    sensitive: task.sensitive || [],
    decision: { label: 'ожидает', rule: '', reason: '', cloudAllowed: null, expectEscalation: false },
    local: null,
    cloud: null,
    finalProvider: '',
    finalAnswer: '',
    finalPassed: false,
    outcome: 'pending',
    outcomeLabel: 'ожидает',
    cloudBlocked: false,
    costUsd: 0,
    leftBytes: 0,
    totalMs: 0,
    note: '',
  };
}

function shortModel(key) {
  return String(key || '')
    .replace(/^qwen\//, '')
    .replace(/^lmstudio-community\//, '')
    .replace(/@/g, ' @');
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
