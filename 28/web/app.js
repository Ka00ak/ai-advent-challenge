/* Day 27 · local chat — lifecycle, queue, cancellation, failures */

function ui() {
  return {
    // form / model
    model: '',
    ctx: 4096,
    gpu: 'max',
    input: '',
    maxTokens: 512,
    think: false,

    // status
    wsOk: false,
    lmUp: false,
    models: [],
    loaded: [],
    hardware: {},
    loadVisible: false,
    loadPhaseLabel: '',
    loadLine: '',
    hasActive: false,
    queueBusy: false,
    liveTps: '—',

    // internals
    ws: null,
    reconnectTimer: null,
    leaving: false,
    queue: { active: null, pending: [] },
    activeAssistantId: null,
    liveStart: 0,
    liveChars: 0,
    sent: {},
    errorTimer: null,

    init() {
      window.app = this;
      const sel = document.getElementById('model-select');
      if (sel && sel.value) this.model = sel.value;
      this.connect();
      window.addEventListener('beforeunload', () => {
        if (this.ws) this.ws.close();
      });
      const input = document.getElementById('input');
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
        this.hasActive = false;
        this.log('ws', 'WebSocket закрыт');
        if (this.leaving) {
          this.leaving = false;
          setTimeout(() => this.showError('Соединение закрыто — сервер остановил генерацию'), 400);
        }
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
          this.lmUp = !!ev.lmUp;
          this.models = ev.models || [];
          this.loaded = ev.loaded || [];
          this.hardware = ev.hardware || {};
          this.renderHistory(ev.history || []);
          this.queue = ev.queue || { active: null, pending: [] };
          this.hasActive = !!this.queue.active;
          this.queueBusy = this.hasActive || this.queue.pending.length > 0;
          this.renderQueue();
          this.applyQueueStatuses();
          this.updateOffline();
          this.log('ws', 'подключено к серверу');
          break;

        case 'state':
          if (this.lmUp !== !!ev.lmUp) {
            this.log('state', ev.lmUp ? 'LM Studio online' : 'LM Studio offline');
          }
          this.lmUp = !!ev.lmUp;
          this.loaded = ev.loaded || [];
          this.hardware = ev.hardware || {};
          this.updateOffline();
          break;

        case 'models':
          this.models = ev.models || [];
          break;

        case 'queue':
          this.queue = ev.queue || { active: null, pending: [] };
          this.hasActive = !!this.queue.active;
          this.queueBusy = this.hasActive || this.queue.pending.length > 0;
          this.renderQueue();
          this.applyQueueStatuses();
          break;

        case 'message_queued':
          if (ev.clientId) delete this.sent[ev.clientId];
          this.appendMessage(ev.user);
          this.appendMessage(ev.assistant);
          this.toggleWelcome();
          this.log('queue', `запрос в очереди #${ev.position}${ev.truncated ? ' · история обрезана' : ''}`);
          this.scrollToBottom();
          break;

        case 'message_status':
          this.setStatus(ev.assistantId, ev.status);
          if (ev.status === 'generating') {
            this.liveStart = Date.now();
            this.liveChars = 0;
            this.liveTps = '…';
          }
          break;

        case 'load_start':
          this.loadVisible = true;
          this.loadPhaseLabel = `Загрузка ${ev.display || ev.model || 'модели'}…`;
          this.loadLine = '';
          document.getElementById('load-banner').hidden = false;
          document.getElementById('load-banner-text').textContent = this.loadPhaseLabel;
          document.getElementById('load-banner-line').textContent = '';
          if (ev.assistantId) this.setStatus(ev.assistantId, 'loading');
          this.log('load', `загрузка ${ev.display || ev.model} · ctx ${ev.ctx}`);
          break;

        case 'load_progress':
          this.loadLine = ev.line || '';
          document.getElementById('load-banner-line').textContent = this.loadLine;
          if (ev.elapsedMs != null) {
            this.loadPhaseLabel = `Загрузка модели… ${(ev.elapsedMs / 1000).toFixed(1)} с`;
            document.getElementById('load-banner-text').textContent = this.loadPhaseLabel;
          }
          break;

        case 'load_done':
          this.loadVisible = false;
          document.getElementById('load-banner').hidden = true;
          this.log('load', `модель загружена за ${ev.loadMs} мс`);
          break;

        case 'load_error':
          this.loadVisible = false;
          document.getElementById('load-banner').hidden = true;
          this.showError('Не удалось загрузить модель: ' + (ev.error || 'неизвестная ошибка'));
          this.log('error', 'load_error: ' + (ev.error || ''));
          break;

        case 'unloaded':
          this.log('unload', ev.message || 'модели выгружены');
          break;

        case 'token':
          this.onToken(ev);
          break;

        case 'message_done':
          this.updateDone(ev.message, false);
          if (ev.message && ev.message.meta) {
            this.liveTps = Number(ev.message.meta.tokPerSec).toFixed(1) + ' tok/s';
          }
          this.log('done', `ответ готов${ev.message && ev.message.meta ? ' · ' + Number(ev.message.meta.tokPerSec).toFixed(1) + ' tok/s' : ''}`);
          break;

        case 'message_error':
          this.updateDone(ev.message, true);
          this.showError(ev.message && ev.message.error ? ev.message.error : 'ошибка генерации');
          this.log('error', (ev.message && ev.message.error) || 'ошибка генерации');
          this.liveTps = '—';
          break;

        case 'message_cancelled':
          this.updateDone(ev.message, false);
          this.log('cancel', (ev.message && ev.message.error) || 'генерация остановлена');
          this.liveTps = '—';
          break;

        case 'history':
          this.renderHistory(ev.messages || []);
          this.log('history', 'история обновлена');
          break;

        case 'send_error':
          this.showError(ev.message || 'не удалось отправить запрос');
          if (ev.clientId && this.sent[ev.clientId]) {
            if (!this.input) this.input = this.sent[ev.clientId].text;
            delete this.sent[ev.clientId];
          }
          break;

        case 'protocol_error':
          this.showError(ev.message || 'ошибка протокола');
          break;

        case 'event':
          if (ev.kind && ev.text) this.log(ev.kind, ev.text);
          break;

        default:
          break;
      }
    },

    updateOffline() {
      const el = document.getElementById('offline-banner');
      if (el) el.hidden = this.lmUp;
    },

    // ── chat rendering ──────────────────────────────────────

    renderHistory(messages) {
      const list = document.getElementById('message-list');
      if (!list) return;
      list.replaceChildren();
      messages.forEach((m) => this.appendMessage(m, true));
      this.toggleWelcome();
      this.scrollToBottom();
    },

    appendMessage(msg) {
      if (!msg || !msg.id) return;
      if (document.getElementById('msg-' + msg.id)) return;
      const list = document.getElementById('message-list');
      if (!list) return;
      const role = msg.role || 'assistant';
      const status = msg.status || 'done';
      const wrap = document.createElement('div');
      wrap.id = 'msg-' + msg.id;
      wrap.dataset.mid = msg.id;
      wrap.className = `msg msg-${role} msg-status-${status}`;
      if (status === 'generating') wrap.classList.add('msg-generating');

      const head = document.createElement('div');
      head.className = 'msg-head';
      const roleEl = document.createElement('span');
      roleEl.className = 'msg-role';
      roleEl.textContent = role === 'user' ? 'Вы' : 'Ассистент';
      head.appendChild(roleEl);
      if (role === 'assistant') {
        const badge = document.createElement('span');
        badge.className = statusClass(status);
        badge.textContent = statusLabel(status);
        head.appendChild(badge);
      }
      const timeEl = document.createElement('span');
      timeEl.className = 'msg-time';
      timeEl.textContent = formatIso(msg.at);
      head.appendChild(timeEl);
      wrap.appendChild(head);

      const content = document.createElement('div');
      content.className = 'msg-content';
      content.textContent = msg.content || '';
      wrap.appendChild(content);

      const details = document.createElement('details');
      details.className = 'reasoning';
      details.hidden = !msg.reasoning;
      const summary = document.createElement('summary');
      summary.textContent = 'размышления модели';
      details.appendChild(summary);
      const pre = document.createElement('pre');
      pre.className = 'reasoning-text';
      pre.textContent = msg.reasoning || '';
      details.appendChild(pre);
      wrap.appendChild(details);

      const err = document.createElement('div');
      err.className = 'msg-error';
      err.hidden = !msg.error;
      err.textContent = msg.error || '';
      wrap.appendChild(err);

      const meta = document.createElement('div');
      meta.className = 'msg-meta';
      meta.textContent = msg.meta ? metaLine(msg.meta) : '';
      wrap.appendChild(meta);

      list.appendChild(wrap);
      this.toggleWelcome();
    },

    setStatus(id, status, label) {
      const el = document.getElementById('msg-' + id);
      if (!el) return;
      ['queued', 'loading', 'generating', 'cancelled', 'error', 'done'].forEach((s) => {
        el.classList.remove('msg-status-' + s);
      });
      el.classList.add('msg-status-' + status);
      el.classList.toggle('msg-generating', status === 'generating');
      const badge = el.querySelector('.msg-head .status');
      if (badge) {
        badge.className = statusClass(status);
        badge.textContent = label || statusLabel(status);
      }
    },

    updateDone(msg, isError) {
      if (!msg || !msg.id) return;
      if (!document.getElementById('msg-' + msg.id)) this.appendMessage(msg);
      const el = document.getElementById('msg-' + msg.id);
      if (!el) return;
      this.setStatus(msg.id, msg.status || (isError ? 'error' : 'done'));
      el.classList.remove('msg-generating');
      const content = el.querySelector('.msg-content');
      if (content) content.textContent = msg.content || '';
      const details = el.querySelector('.reasoning');
      const pre = el.querySelector('.reasoning-text');
      if (details && pre) {
        pre.textContent = msg.reasoning || '';
        details.hidden = !msg.reasoning;
      }
      const err = el.querySelector('.msg-error');
      if (err) {
        err.hidden = !msg.error;
        err.textContent = msg.error || '';
      }
      const meta = el.querySelector('.msg-meta');
      if (meta) meta.textContent = msg.meta ? metaLine(msg.meta) : '';
      this.toggleWelcome();
      this.scrollIfNear();
    },

    onToken(ev) {
      if (!ev.assistantId) return;
      if (!document.getElementById('msg-' + ev.assistantId)) {
        this.appendMessage({
          id: ev.assistantId,
          role: 'assistant',
          content: '',
          reasoning: '',
          at: new Date().toISOString(),
          status: 'generating',
        });
      }
      const el = document.getElementById('msg-' + ev.assistantId);
      if (!el) return;
      this.setStatus(ev.assistantId, 'generating');
      if (!this.liveStart) this.liveStart = Date.now();
      let target;
      if (ev.channel === 'reasoning') {
        const details = el.querySelector('.reasoning');
        const pre = el.querySelector('.reasoning-text');
        if (details && pre) {
          details.hidden = false;
          pre.textContent += ev.text;
        }
      } else {
        target = el.querySelector('.msg-content');
        if (target) target.textContent += ev.text;
        this.liveChars += (ev.text || '').length;
        const sec = (Date.now() - this.liveStart) / 1000;
        if (sec > 0.6) this.liveTps = '~' + (this.liveChars / 4 / sec).toFixed(1) + ' tok/s';
      }
      this.scrollIfNear();
    },

    toggleWelcome() {
      const list = document.getElementById('message-list');
      const w = document.getElementById('welcome');
      if (w && list) w.hidden = list.children.length > 0;
    },

    scrollIfNear(force) {
      const box = document.getElementById('messages');
      if (!box) return;
      const near = box.scrollHeight - box.scrollTop - box.clientHeight < 180;
      if (force || near) box.scrollTop = box.scrollHeight;
    },

    scrollToBottom() {
      const box = document.getElementById('messages');
      if (box) box.scrollTop = box.scrollHeight;
    },

    // ── queue rendering ─────────────────────────────────────

    renderQueue() {
      const act = document.getElementById('queue-active');
      const list = document.getElementById('queue-list');
      if (!act || !list) return;
      const a = this.queue.active;
      act.replaceChildren();
      if (!a) {
        act.textContent = 'нет активной задачи';
      } else {
        const title = document.createElement('div');
        title.className = 'q-title';
        title.textContent = `${phaseText(a.phase)}${a.model ? ' · ' + a.model : ''}`;
        act.appendChild(title);
        const spinner = document.createElement('span');
        spinner.className = 'spinner small';
        act.appendChild(spinner);
      }
      list.replaceChildren();
      (this.queue.pending || []).forEach((p) => {
        const row = document.createElement('div');
        row.className = 'queue-item';
        const pos = document.createElement('span');
        pos.className = 'q-pos';
        pos.textContent = '#' + p.position;
        const title = document.createElement('span');
        title.className = 'q-title';
        title.textContent =
          p.kind === 'load'
            ? 'загрузка ' + p.model
            : p.kind === 'unload'
              ? 'выгрузка моделей'
              : (p.user && p.user.content ? p.user.content : 'запрос');
        const rm = document.createElement('button');
        rm.className = 'q-remove';
        rm.title = 'убрать из очереди';
        rm.textContent = '×';
        rm.addEventListener('click', () => this.cancelById(p.assistantId || p.id));
        row.appendChild(pos);
        row.appendChild(title);
        row.appendChild(rm);
        list.appendChild(row);
      });
    },

    applyQueueStatuses() {
      const a = this.queue.active;
      if (a) {
        this.hasActive = true;
        this.activeAssistantId = a.assistantId || null;
        if (a.assistantId) {
          const status = a.phase === 'generating' ? 'generating' : a.phase === 'queued' ? 'queued' : 'loading';
          this.setStatus(a.assistantId, status);
        }
      } else {
        this.hasActive = false;
        this.activeAssistantId = null;
        this.liveStart = 0;
      }
      (this.queue.pending || []).forEach((p) => {
        if (p.assistantId) this.setStatus(p.assistantId, 'queued', 'в очереди #' + p.position);
      });
    },

    // ── actions ─────────────────────────────────────────────

    send() {
      const text = (this.input || '').trim();
      if (!text) return;
      if (this.sendText(text)) this.input = '';
    },

    sendText(text, opts = {}) {
      if (!this.wsOk) { this.showError('Нет соединения с сервером'); return false; }
      if (!this.lmUp) { this.showError('LM Studio не запущен'); return false; }
      const clientId = 'u' + Date.now().toString(36) + Math.random().toString(36).slice(2, 6);
      this.sent[clientId] = { text };
      const ok = this.sendWs({
        action: 'send',
        clientId,
        message: text,
        model: this.model,
        ctx: Number(this.ctx),
        gpu: this.gpu,
        maxTokens: Number(this.maxTokens),
        think: !!this.think,
        simulate: !!opts.simulate,
      });
      if (ok) this.log('send', text.slice(0, 80));
      return ok;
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

    cancelActive() {
      const a = this.queue.active;
      if (!a) return;
      this.cancelById(a.assistantId || a.id);
    },

    cancelById(id) {
      if (!id) return;
      this.sendWs({ action: 'cancel', assistantId: id });
      this.log('cancel', 'запрошена остановка');
    },

    clearChat() {
      if (!confirm('Очистить историю и остановить текущую генерацию?')) return;
      this.sendWs({ action: 'clear' });
      this.log('clear', 'история очищается');
    },

    useSuggestion(text) {
      this.input = text;
      const input = document.getElementById('input');
      if (input) input.focus();
    },

    testMissing() {
      this.sendWs({ action: 'load', model: 'no/such-model', ctx: 4096, gpu: 'max' });
      this.log('test', 'проверка: модель не найдена');
    },

    testCrash() {
      this.sendText(
        'Напиши подробный рассказ на 400 слов о том, как локальная LLM работает без интернета.',
        { simulate: true }
      );
      this.log('test', 'проверка: сбой генерации через ~1 с');
    },

    simulateLeave() {
      if (this.queue.active) {
        this.leaving = true;
        this.log('leave', 'закрываю WebSocket — сервер должен остановить генерацию');
        if (this.ws) this.ws.close();
        return;
      }
      const ok = this.sendText(
        'Напиши подробный рассказ на 500 слов о локальных LLM и их преимуществах.'
      );
      if (ok) {
        this.log('leave', 'запускаю длинный ответ и закрою соединение через 0.9 с');
        setTimeout(() => {
          if (this.ws) {
            this.leaving = true;
            this.ws.close();
          }
        }, 900);
      }
    },

    checkHealth() {
      fetch('/api/health')
        .then((r) => r.json())
        .then(() => this.log('health', this.lmUp ? 'LM Studio доступен' : 'LM Studio недоступен'))
        .catch(() => this.log('health', 'сервер приложения недоступен'));
    },

    showError(msg) {
      const banner = document.getElementById('error-banner');
      const text = document.getElementById('error-text');
      if (!banner || !text) return;
      text.textContent = msg;
      banner.hidden = false;
      clearTimeout(this.errorTimer);
      this.errorTimer = setTimeout(() => { banner.hidden = true; }, 12000);
    },

    hideError() {
      const banner = document.getElementById('error-banner');
      if (banner) banner.hidden = true;
    },

    log(kind, text) {
      const el = document.getElementById('lifecycle');
      if (!el) return;
      const time = new Date().toLocaleTimeString('ru-RU', { hour12: false });
      el.textContent += `[${time}] ${kind}: ${text}\n`;
      const lines = el.textContent.split('\n');
      if (lines.length > 220) el.textContent = lines.slice(-220).join('\n');
      el.scrollTop = el.scrollHeight;
    },

    // ── computed ────────────────────────────────────────────

    get lmLabel() {
      return this.lmUp ? 'LM Studio online' : 'LM Studio offline';
    },

    get modelPill() {
      const l = this.loaded[0];
      if (!l) return 'модель не загружена';
      return `${shortModel(l.modelKey)} · ${ctxLabel(l.contextLength)}`;
    },

    get queuePill() {
      if (this.queue.active) return this.queue.active.assistantId ? 'генерирует' : 'загрузка';
      const n = (this.queue.pending || []).length;
      return n ? `очередь: ${n}` : 'очередь пуста';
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
      const short = id.length > 26 ? id.slice(0, 26) + '…' : id;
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

    get connLabel() {
      return this.wsOk ? 'live' : 'переподключение…';
    },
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

const STATUS_LABEL = {
  done: 'готово',
  queued: 'в очереди',
  loading: 'загружаю модель',
  generating: 'генерирует',
  cancelling: 'останавливаю',
  cancelled: 'остановлено',
  error: 'ошибка',
};

function statusLabel(s) {
  return STATUS_LABEL[s] || s;
}

function statusClass(s) {
  return 'status status-' + s;
}

function phaseText(p) {
  switch (p) {
    case 'unload': return 'выгружаю предыдущую модель';
    case 'load': return 'загружаю модель';
    case 'generating': return 'генерирую';
    case 'cancelling': return 'останавливаю';
    case 'queued': return 'ожидает';
    default: return p || 'ожидает';
  }
}

function formatIso(iso) {
  const d = new Date(iso);
  if (isNaN(d.getTime())) return '';
  return d.toLocaleTimeString('ru-RU', { hour12: false });
}

function metaLine(m) {
  const parts = [];
  if (m.ttftMs) parts.push(`TTFT ${m.ttftMs} мс`);
  if (m.tokPerSec) parts.push(Number(m.tokPerSec).toFixed(1) + ' tok/s');
  if (m.promptTokens || m.completionTokens) parts.push(`${m.promptTokens}+${m.completionTokens} токенов`);
  if (m.loadMs) parts.push(`загрузка ${m.loadMs} мс`);
  if (m.note) parts.push(m.note);
  return parts.join(' · ');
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
