/* Day 25 — chat with RAG, restored questions and task memory. Vanilla JS. */
(() => {
  "use strict";

  const $ = (selector, root = document) => root.querySelector(selector);
  const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));
  const nf = new Intl.NumberFormat("ru-RU");
  const nf1 = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 1 });
  const nf2 = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 2 });
  const CIRCUMFERENCE = 2 * Math.PI * 50;
  const SESSION_KEY = "lab25-session-id";

  const CHAT_EXAMPLES = [
    "Расскажи, как в проекте устроен планировщик фоновых задач.",
    "А как часто он это делает?",
    "А куда это всё складывается?",
    "А какой сервер за это отвечает?",
    "А если его не будет?",
  ];

  const state = {
    view: "overview",
    status: null,
    corpus: null,
    scenarioInfo: [],
    scenario: null,
    session: null,
    pending: null,
    chatLoading: false,
    tests: null,
    testsLoading: false,
    busy: false,
  };

  const VIEW_TITLES = { overview: "Обзор", chat: "Чат", scenarios: "Сценарии", tests: "Проверки" };

  const esc = (value) => String(value ?? "").replace(/[&<>"']/g, (ch) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  }[ch]));
  const fmt = (value) => nf.format(Number(value) || 0);
  const fmt1 = (value) => nf1.format(Number(value) || 0);
  const fmt2 = (value) => nf2.format(Number(value) || 0);
  const truncate = (value, limit = 420) => {
    const text = String(value ?? "");
    return text.length > limit ? `${text.slice(0, limit)}…` : text;
  };
  const setRing = (element, fraction) => {
    if (!element) return;
    const circle = $(".ring-fg", element);
    if (!circle) return;
    const value = Math.max(0, Math.min(1, Number(fraction) || 0));
    circle.style.strokeDasharray = String(CIRCUMFERENCE);
    circle.style.strokeDashoffset = String(CIRCUMFERENCE * (1 - value));
  };

  async function api(path, options = {}) {
    const headers = { Accept: "application/json", ...(options.headers || {}) };
    const config = { ...options, headers };
    if (options.body && typeof options.body !== "string") {
      config.body = JSON.stringify(options.body);
      headers["Content-Type"] = "application/json";
    } else if (options.body) {
      headers["Content-Type"] = "application/json";
    }
    const response = await fetch(path, config);
    const data = await response.json().catch(() => ({}));
    if (!response.ok) {
      const error = new Error(data.error || `HTTP ${response.status}`);
      error.status = response.status;
      error.data = data;
      throw error;
    }
    return data;
  }

  function toast(message, type = "ok", sub = "") {
    const stack = $("#toast-stack");
    if (!stack) return;
    const node = document.createElement("div");
    node.className = `toast ${type}`;
    node.innerHTML = `<div>${esc(message)}</div>${sub ? `<small>${esc(sub)}</small>` : ""}`;
    stack.appendChild(node);
    setTimeout(() => node.remove(), 4800);
  }
  function showGlobalError(message) {
    const node = $("#global-error");
    if (!node) return;
    node.hidden = false;
    node.textContent = message;
  }
  function clearGlobalError() {
    const node = $("#global-error");
    if (node) node.hidden = true;
  }
  function showBusy(title, detail) {
    $("#busy-title").textContent = title;
    $("#busy-detail").textContent = detail;
    $("#busy-overlay").hidden = false;
  }
  function hideBusy() { $("#busy-overlay").hidden = true; }

  async function refreshAll() {
    const [status, corpus, questions, scenario] = await Promise.all([
      api("/api/status"), api("/api/corpus"), api("/api/questions"), api("/api/scenarios"),
    ]);
    state.status = status;
    state.corpus = corpus;
    state.scenarioInfo = questions.scenarios || [];
    state.scenario = scenario.benchmark || null;
    if (state.scenario?.config) {
      $("#scenario-topk").value = state.scenario.config.top_k_after;
      $("#scenario-threshold").value = state.scenario.config.threshold;
      $("#scenario-strategy").value = state.scenario.strategy || "fixed";
      $("#chat-topk").value = state.scenario.config.top_k_after;
      $("#chat-threshold").value = state.scenario.config.threshold;
      $("#chat-strategy").value = state.scenario.strategy || "fixed";
    }
    await loadSavedSession();
    renderTop();
    renderOverview();
    renderScenarios();
    renderMemory();
    renderChat();
    updateExamples();
    clearGlobalError();
  }

  async function loadSavedSession() {
    const id = localStorage.getItem(SESSION_KEY);
    if (!id) return;
    try {
      const data = await api(`/api/session?id=${encodeURIComponent(id)}`);
      if (data.session) state.session = data.session;
      else localStorage.removeItem(SESSION_KEY);
    } catch {
      localStorage.removeItem(SESSION_KEY);
    }
  }

  function setView(name, options = {}) {
    const next = VIEW_TITLES[name] ? name : "overview";
    state.view = next;
    $$(".view").forEach((view) => view.classList.toggle("active", view.id === `view-${next}`));
    $$(".nav-item").forEach((item) => item.classList.toggle("active", item.dataset.nav === next));
    const crumb = $("#crumb-current");
    if (crumb) crumb.textContent = VIEW_TITLES[next];
    if (!options.silentHash) history.replaceState(null, "", `#${next}`);
    if (next === "tests" && !state.tests && !state.testsLoading) loadTests();
    if (next === "chat") setTimeout(() => $("#chat-question")?.focus(), 50);
    window.scrollTo({ top: 0, behavior: "smooth" });
  }

  function renderTop() {
    const status = state.status;
    if (!status) return;
    $("#top-docs").innerHTML = `<span class="pill-dot"></span><span>${fmt(status.corpus.documents)} документов</span>`;
    $("#top-pages").textContent = `${fmt1(status.corpus.pages)} страниц`;
    const deepseek = $("#top-deepseek");
    const ok = status.deepseek?.configured;
    deepseek.className = `pill pill-deepseek ${ok ? "ok" : ""}`;
    deepseek.innerHTML = `<span class="dot"></span><span>${ok ? "DeepSeek online" : "DeepSeek без ключа"}</span>`;
    const side = $("#sidebar-status");
    side.className = "mini-status ok";
    side.innerHTML = `<span class="dot"></span><span>индекс готов · 2 версии</span>`;
    $("#sidebar-version").textContent = `v${status.version}`;
    $("#footer-index").textContent = status.index_dir;
    const heroStatus = $("#hero-build-status");
    heroStatus.className = "status-chip ok";
    heroStatus.textContent = status.restored ? "индекс с диска" : "индекс собран";
  }

  function renderOverview() {
    const status = state.status;
    if (!status) return;
    const summary = state.scenario?.summary || null;
    const incomplete = summary?.incomplete || 10;
    setRing($("#ring-original"), summary ? summary.original_hits / incomplete : 0);
    setRing($("#ring-restored"), summary ? summary.restored_hits / incomplete : 0);
    $("#ring-original .ring-label strong").textContent = summary ? `${summary.original_hits}` : "—";
    $("#ring-restored .ring-label strong").textContent = summary ? `${summary.restored_hits}` : "—";

    $("#hero-panel-grid").innerHTML = [
      ["fixed", `${fmt(status.chunks.fixed)} чанков`],
      ["structural", `${fmt(status.chunks.structural)} чанков`],
      ["messages", `${summary?.messages ?? "—"}`],
      ["sessions", `${status.sessions}`],
    ].map(([label, value]) => `<div class="hero-stat"><span>${esc(label)}</span><strong>${esc(value)}</strong></div>`).join("");

    $("#overview-metrics").innerHTML = [
      {
        cls: "", label: "Исходная фраза",
        value: summary ? `${summary.original_hits}<small>/${incomplete}</small>` : "—",
        note: "нужный чанк в top-k без восстановления",
      },
      {
        cls: "purple", label: "После восстановления",
        value: summary ? `${summary.restored_hits}<small>/${incomplete}</small>` : "—",
        note: summary ? `прирост +${summary.restored_hits - summary.original_hits}` : "полный вопрос из истории",
      },
      {
        cls: "blue", label: "Источники",
        value: summary ? `${summary.source_turns}<small>/${summary.messages}</small>` : "—",
        note: "ответов с источниками",
      },
      {
        cls: "amber", label: "Цель диалога",
        value: summary ? `${summary.goals_preserved}<small>/2</small>` : "—",
        note: "сохранена к концу сценария",
      },
    ].map((item) => `<article class="metric-card ${item.cls}"><div class="metric-label">${esc(item.label)}</div><div class="metric-value">${item.value}</div><div class="metric-note">${esc(item.note)}</div></article>`).join("");

    const stages = [
      ["История", "последние реплики"],
      ["Восстановление", "LLM: полный вопрос"],
      ["Retrieval", "hybrid top-k"],
      ["Ответ", "RAG + citations"],
      ["Память", "goal/constraints"],
    ];
    $("#pipeline-strip").innerHTML = stages.map(([name, detail], index) => `
      <div class="stage"><div class="stage-index">${String(index + 1).padStart(2, "0")}</div><div class="stage-name">${esc(name)}</div><div class="stage-detail">${esc(detail)}</div><div class="stage-ms">${index === 1 || index === 3 ? "API" : index === 2 ? "локально" : "—"}</div></div>`).join("");

    if (summary) {
      $("#findings-list").innerHTML = [
        `Исходная неполная фраза находила нужный чанк в ${summary.original_hits}/${incomplete} случаях.`,
        `После восстановления вопроса — в ${summary.restored_hits}/${incomplete}; прирост ${summary.restored_hits - summary.original_hits}.`,
        `Источники есть в ${summary.source_turns}/${summary.messages} ответах; отказов «не знаю» — ${summary.refusals}.`,
        `Цель сохранена в ${summary.goals_preserved}/2 сценариях.`,
      ].map((text) => `<li>${esc(text)}</li>`).join("");
    } else {
      $("#findings-list").innerHTML = `<li>Сохранённых сценариев нет. Откройте «Сценарии» и запустите прогон.</li>`;
    }
  }

  function renderMemory() {
    const memory = state.session?.memory;
    const panel = $("#memory-panel");
    if (!memory || (!memory.goal && !memory.constraints?.length && !memory.clarified?.length && !memory.entities?.length)) {
      panel.innerHTML = `<p class="memory-empty">Пока пусто. Задайте первый вопрос — цель появится здесь.</p>`;
      return;
    }
    const list = (values) => values?.length ? `<ul>${values.map((value) => `<li>${esc(value)}</li>`).join("")}</ul>` : `<p>—</p>`;
    panel.innerHTML = `
      <div class="memory-item"><span>Цель</span><p>${esc(memory.goal || "—")}</p></div>
      <div class="memory-item"><span>Ограничения</span>${list(memory.constraints)}</div>
      <div class="memory-item"><span>Уточнено</span>${list(memory.clarified)}</div>
      <div class="memory-item"><span>Сущности</span>${list(memory.entities)}</div>`;
  }

  function renderChat() {
    const container = $("#chat-messages");
    const session = state.session;
    const messages = session?.messages || [];
    $("#chat-session-badge").textContent = session
      ? `сессия ${session.session_id} · ${messages.filter((message) => message.role === "assistant").length} ответов`
      : "новая сессия";
    if (!messages.length && !state.pending) {
      container.innerHTML = `<div class="empty-state"><div class="empty-icon">✦</div><p>Начните диалог. История и память появятся здесь.</p></div>`;
      renderMemory();
      return;
    }
    const html = messages.map((message) => renderMessage(message)).join("");
    const pending = state.pending
      ? `<div class="msg user pending"><div class="msg-role"><b>Вы</b><span>отправлено</span></div><div class="msg-text">${esc(state.pending.text)}</div></div>
         <div class="msg assistant pending"><div class="msg-role"><b>Ассистент</b><span>думает…</span></div><div class="msg-text"><span class="pulse-dot" style="display:inline-block;margin-right:7px"></span>Восстанавливаю вопрос, ищу контекст и проверяю цитаты.</div></div>`
      : "";
    container.innerHTML = html + pending;
    container.scrollTop = container.scrollHeight;
    renderMemory();
  }

  function renderMessage(message) {
    if (message.role === "user") {
      const restored = message.restored_question && normalize(message.restored_question) !== normalize(message.content)
        ? `<details class="msg-details"><summary>поисковый вопрос из истории</summary><div class="example-text">${esc(message.restored_question)}</div></details>`
        : "";
      return `<div class="msg user"><div class="msg-role"><b>Вы</b><span>${esc(timeOf(message.at))}</span></div><div class="msg-text">${esc(message.content)}</div>${restored}</div>`;
    }
    const answer = message.answer;
    if (!answer) {
      return `<div class="msg assistant"><div class="msg-role"><b>Ассистент</b></div><div class="msg-text">${esc(message.content)}</div></div>`;
    }
    const sources = (answer.sources || []).map((source) => `
      <div class="msg-source"><div class="source-num">${source.rank}</div><div><b>${esc(source.title)}</b> · ${esc(source.chunk_id)}<br>${esc(source.source)} · ${esc(source.section || "—")}</div></div>`).join("");
    const citations = (answer.citations || []).map((citation) => `
      <div class="example-card" style="margin-top:6px">
        <div class="example-head"><div><div class="example-title">[${citation.source_index}] ${esc(citation.chunk_id || "—")}</div><div class="example-section">${esc(citation.source || "—")} · ${esc(citation.section || "—")}</div></div><span class="flag ${citation.verified ? "good" : "bad"}">${citation.verified ? "verified" : "unverified"}</span></div>
        <div class="example-body"><div class="example-text">${esc(citation.quote)}</div></div>
      </div>`).join("");
    return `<div class="msg assistant ${answer.refused ? "refused" : ""}">
      <div class="msg-role"><b>Ассистент</b><span>${esc(answer.refused ? "не знаю" : answer.model)} · ${esc(timeOf(message.at))}</span></div>
      <div class="msg-text">${formatAnswer(answer.answer)}</div>
      <div class="msg-meta"><span>max ${fmt2(answer.max_score)} / ${fmt2(answer.threshold)}</span><span>retrieval ${answer.retrieval_ms} ms</span><span>LLM ${answer.latency_ms} ms</span></div>
      <div class="msg-sources"><div class="msg-role" style="margin:0"><b>Источники · ${answer.sources.length}</b><span>${answer.citations.length} цитат</span></div>${sources || `<div class="form-note" style="margin:0">Источники не указаны: ответ отклонён или контекст пуст.</div>`}</div>
      ${citations ? `<details class="msg-details"><summary>цитаты и проверка · ${answer.citations.filter((citation) => citation.verified).length}/${answer.citations.length}</summary>${citations}</details>` : ""}
      ${answer.context?.length ? `<details class="msg-details"><summary>контекст retrieval · ${answer.context.length}</summary>${answer.context.map((item) => `<div class="msg-source"><div class="source-num">${item.rank}</div><div><b>${esc(item.chunk.title)}</b> · ${esc(item.chunk.chunk_id)}<br>${esc(item.chunk.source)} · score ${fmt2(item.final_score)}</div></div>`).join("")}</details>` : ""}
    </div>`;
  }

  function formatAnswer(text) {
    return esc(text).replace(/\[(\d+)\]/g, '<span class="cite">[$1]</span>');
  }
  function timeOf(value) {
    if (!value) return "";
    const date = new Date(value);
    return Number.isNaN(date.getTime()) ? "" : date.toLocaleTimeString("ru-RU", { hour: "2-digit", minute: "2-digit" });
  }
  function normalize(value) {
    return String(value ?? "").toLowerCase().replace(/ё/g, "е").split(/\s+/).filter(Boolean).join(" ");
  }

  async function sendChat(event) {
    event.preventDefault();
    if (state.chatLoading) return;
    const question = $("#chat-question").value.trim();
    if (!question) { toast("Введите сообщение", "err"); return; }
    state.chatLoading = true;
    state.pending = { text: question };
    $("#chat-question").value = "";
    $("#chat-send").disabled = true;
    $("#chat-status").textContent = "восстанавливаю вопрос…";
    renderChat();
    try {
      const data = await api("/api/chat", {
        method: "POST",
        body: {
          session_id: state.session?.session_id || "",
          message: question,
          strategy: $("#chat-strategy").value,
          top_k_before: 20,
          top_k_after: Number($("#chat-topk").value),
          threshold: Number($("#chat-threshold").value),
        },
      });
      state.session = data.session;
      localStorage.setItem(SESSION_KEY, data.session.session_id);
      state.pending = null;
      renderChat();
      const turn = data.turn;
      if (turn.topic_shift) toast("Смена темы", "ok", "Память цели обновлена");
      $("#chat-status").textContent = turn.resolve_error ? "restore fallback" : `готов · ${Math.round(data.elapsed_ms / 1000)} с`;
    } catch (error) {
      state.pending = null;
      renderChat();
      toast(error.message, "err", error.data?.hint || "");
      $("#chat-status").textContent = "ошибка";
    } finally {
      state.chatLoading = false;
      $("#chat-send").disabled = false;
      $("#chat-question").focus();
    }
  }

  function resetChat() {
    if (state.session) {
      api("/api/chat/reset", { method: "POST", body: { session_id: state.session.session_id } }).catch(() => {});
    }
    state.session = null;
    state.pending = null;
    localStorage.removeItem(SESSION_KEY);
    $("#chat-status").textContent = "новая сессия";
    renderChat();
    toast("Новая сессия", "ok");
  }

  function renderScenarios() {
    const result = state.scenario;
    $("#scenario-saved-at").textContent = result
      ? `прогон: ${new Date(result.created_at).toLocaleString("ru-RU")}`
      : "прогона нет";
    const s = result?.summary;
    $("#scenario-metrics").innerHTML = [
      { cls: "", label: "Original hits", value: s ? `${s.original_hits}<small>/${s.incomplete}</small>` : "—", note: "без восстановления" },
      { cls: "purple", label: "Restored hits", value: s ? `${s.restored_hits}<small>/${s.incomplete}</small>` : "—", note: s ? `прирост +${s.restored_hits - s.original_hits}` : "—" },
      { cls: "blue", label: "Источники", value: s ? `${s.source_turns}<small>/${s.messages}</small>` : "—", note: "ответов с источниками" },
      { cls: "amber", label: "Цели", value: s ? `${s.goals_preserved}<small>/2</small>` : "—", note: "не потеряны к концу" },
    ].map((item) => `<article class="metric-card ${item.cls}"><div class="metric-label">${esc(item.label)}</div><div class="metric-value">${item.value}</div><div class="metric-note">${esc(item.note)}</div></article>`).join("");

    if (!result) {
      $("#scenario-list").innerHTML = `<div class="empty-state"><div class="empty-icon">⇄</div><p>Сценарии ещё не прогнаны. Нажмите «Прогнать заново».</p></div>`;
      return;
    }
    $("#scenario-list").innerHTML = result.scenarios.map((run) => {
      const rows = run.turns.map((turn) => {
        const expectation = turn.expectation;
        const orig = turn.original_hit === null ? "—" : turn.original_hit ? `<span class="flag good">hit</span>` : `<span class="flag bad">miss</span>`;
        const restored = turn.restored_hit === null ? "—" : turn.restored_hit ? `<span class="flag good">hit</span>` : `<span class="flag bad">miss</span>`;
        return `<tr>
          <td class="mono">${turn.index}</td>
          <td><div class="orig">${esc(turn.original_question)}</div>${expectation ? `<div class="restored">→ ${esc(turn.restored_question)}</div>` : ""}</td>
          <td>${orig}</td>
          <td>${restored}</td>
          <td class="num">${turn.sources}</td>
          <td>${turn.refused ? `<span class="flag bad">не знаю</span>` : `<span class="flag good">ответ</span>`}</td>
          <td>${esc(truncate(turn.goal, 70))}</td>
        </tr>`;
      }).join("");
      const summary = run.summary;
      return `<article class="scenario-card">
        <div class="scenario-head">
          <div><span class="kicker">${esc(run.id)}</span><h3>${esc(run.title)}</h3><p class="scenario-goal"><b>Финальная цель:</b> ${esc(run.goal_final)}</p></div>
          <span class="flag ${run.goal_preserved ? "good" : "bad"}">${run.goal_preserved ? "цель сохранена" : "цель потеряна"}</span>
        </div>
        <div class="scenario-summary">
          <span class="badge">original ${summary.original_hits}/${summary.incomplete}</span>
          <span class="badge badge-mint">restored ${summary.restored_hits}/${summary.incomplete}</span>
          <span class="badge">sources ${summary.source_turns}/${summary.messages}</span>
          <span class="badge">refusals ${summary.refusals}</span>
        </div>
        <div class="table-wrap" style="max-height:none">
          <table class="scenario-table">
            <thead><tr><th>#</th><th>Реплика → восстановленный вопрос</th><th>original</th><th>restored</th><th class="num">src</th><th>ответ</th><th>цель</th></tr></thead>
            <tbody>${rows}</tbody>
          </table>
        </div>
      </article>`;
    }).join("");
  }

  async function runScenarios() {
    if (state.busy) return;
    state.busy = true;
    $("#scenario-run").disabled = true;
    showBusy("Прогон двух сценариев", "20 сообщений · restore + RAG + память · около минуты");
    try {
      const data = await api("/api/benchmark", {
        method: "POST",
        body: {
          strategy: $("#scenario-strategy").value,
          top_k_before: 20,
          top_k_after: Number($("#scenario-topk").value),
          threshold: Number($("#scenario-threshold").value),
        },
      });
      state.scenario = data.benchmark;
      state.status = data.status;
      renderTop();
      renderOverview();
      renderScenarios();
      const s = data.benchmark.summary;
      toast("Сценарии прогнаны", "ok", `original ${s.original_hits}/10 → restored ${s.restored_hits}/10 · ${Math.round(data.elapsed_ms / 1000)} с`);
    } catch (error) {
      toast(error.message, "err", "Проверьте DEEPSEEK_API_KEY");
    } finally {
      state.busy = false;
      $("#scenario-run").disabled = false;
      hideBusy();
    }
  }

  async function loadTests() {
    if (state.testsLoading) return;
    state.testsLoading = true;
    $("#tests-content").innerHTML = `<div class="empty-state"><div class="pulse-dot" style="margin:0 auto 10px"></div><p>Выполняю проверки…</p></div>`;
    try {
      const data = await api("/api/tests");
      state.tests = data.checks;
    } catch (error) {
      state.tests = null;
      toast(error.message, "err");
    } finally {
      state.testsLoading = false;
      renderTests();
    }
  }

  function renderTests() {
    const run = state.tests;
    if (!run) {
      $("#tests-content").innerHTML = `<div class="empty-state"><div class="empty-icon">✓</div><p>Нажмите «Прогнать проверки».</p></div>`;
      return;
    }
    $("#tests-content").innerHTML = `
      <div class="test-summary">
        <div class="test-ring"><div class="ring" id="tests-ring"><svg viewBox="0 0 120 120"><circle class="ring-bg" cx="60" cy="60" r="50"></circle><circle class="ring-fg" cx="60" cy="60" r="50"></circle></svg><div class="ring-label"><strong>${run.passed}/${run.total}</strong><span>passed</span></div></div></div>
        <div><div class="test-counters"><div class="test-counter pass"><span>passed</span><strong>${run.passed}</strong></div><div class="test-counter fail"><span>failed</span><strong>${run.failed}</strong></div><div class="test-counter warn"><span>warn</span><strong>${run.warned}</strong></div></div><p class="form-note">${esc(new Date(run.ran_at).toLocaleString("ru-RU"))} · ${run.duration_ms} мс</p></div>
      </div>
      <div class="check-list">${run.results.map((item) => `<div class="check-row ${item.status}"><div class="check-icon">${item.status === "pass" ? "✓" : item.status === "warn" ? "!" : "✕"}</div><div><div class="check-title">${esc(item.title)}</div><div class="check-detail">${esc(item.detail)}</div></div><div class="check-ms">${item.ms} ms</div></div>`).join("")}</div>`;
    setRing($("#tests-ring"), run.total ? run.passed / run.total : 0);
    if (run.failed === 0) toast("Все проверки пройдены", "ok", `${run.passed} passed · ${run.warned} warn`);
    else toast("Есть проваленные проверки", "err", `${run.failed} failed`);
  }

  function updateExamples() {
    $("#chat-examples").innerHTML = CHAT_EXAMPLES.map((example) => `<button type="button" class="chip">${esc(example)}</button>`).join("");
    $$("#chat-examples .chip").forEach((button) => {
      button.addEventListener("click", () => {
        $("#chat-question").value = button.textContent;
        $("#chat-question").focus();
      });
    });
  }

  async function reindex() {
    if (state.busy) return;
    state.busy = true;
    showBusy("Пересобираю индекс", "fixed + structural");
    try {
      const data = await api("/api/reindex", { method: "POST" });
      state.status = data.status;
      await refreshAll();
      toast("Индекс пересобран", "ok", `${Math.round(data.elapsed_ms / 1000)} с`);
    } catch (error) {
      toast(error.message, "err");
    } finally {
      state.busy = false;
      hideBusy();
    }
  }


  async function openLlmLog() {
    const modal = $("#llm-log-modal");
    if (!modal) return;
    modal.hidden = false;
    $("#llm-log-list").innerHTML = `<div class="rag-loading"><div class="pulse-dot"></div><span>Читаю журнал…</span></div>`;
    try {
      const data = await api("/api/llm-log");
      renderLlmLog(data.calls || []);
    } catch (error) {
      $("#llm-log-list").innerHTML = `<div class="rag-error">${esc(error.message)}</div>`;
    }
  }

  function renderLlmLog(calls) {
    if (!calls.length) {
      $("#llm-log-list").innerHTML = `<div class="empty-state"><div class="empty-icon">API</div><p>Журнал пуст. Задайте вопрос или запустите бенчмарк.</p></div>`;
      return;
    }
    $("#llm-log-list").innerHTML = calls.map((call) => {
      const request = JSON.stringify(call.request, null, 2);
      const response = call.response ? JSON.stringify(call.response, null, 2) : (call.response_text || call.error || "—");
      return `<article class="llm-call">
        <div class="llm-call-head">
          <div><div class="llm-call-title">#${call.id} · ${esc(call.endpoint)}</div><div class="llm-call-sub">${esc(new Date(call.at).toLocaleString("ru-RU"))} · ${esc(call.model)}</div></div>
          <div class="llm-call-meta"><span class="flag ${call.error ? "bad" : "good"}">${esc(call.status)}</span><span class="flag">${call.latency_ms} ms</span>${call.response?.usage?.total_tokens ? `<span class="flag">${call.response.usage.total_tokens} tokens</span>` : ""}</div>
        </div>
        <div class="llm-pair">
          <div class="llm-pane"><h5>Request body</h5><pre class="llm-json">${esc(request)}</pre></div>
          <div class="llm-pane"><h5>Response body</h5><pre class="llm-json">${esc(response)}</pre></div>
        </div>
      </article>`;
    }).join("");
  }

  function bind() {
    $$("[data-nav]").forEach((item) => item.addEventListener("click", (event) => {
      event.preventDefault();
      setView(item.dataset.nav);
    }));
    $("#reindex-top").addEventListener("click", reindex);
    $("#llm-log-open").addEventListener("click", openLlmLog);
    $("#llm-log-close").addEventListener("click", () => { $("#llm-log-modal").hidden = true; });
    $("#llm-log-modal").addEventListener("click", (event) => {
      if (event.target === $("#llm-log-modal")) $("#llm-log-modal").hidden = true;
    });
    document.addEventListener("keydown", (event) => {
      if (event.key === "Escape") $("#llm-log-modal").hidden = true;
    });
    $("#chat-form").addEventListener("submit", sendChat);
    $("#chat-question").addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !event.shiftKey) {
        event.preventDefault();
        $("#chat-form").requestSubmit();
      }
    });
    $("#chat-new").addEventListener("click", resetChat);
    $("#scenario-run").addEventListener("click", runScenarios);
    $("#tests-run").addEventListener("click", loadTests);
    const hash = location.hash.replace("#", "");
    if (VIEW_TITLES[hash]) setView(hash, { silentHash: true });
  }

  async function init() {
    bind();
    if (location.hash && VIEW_TITLES[location.hash.replace("#", "")]) {
      setView(location.hash.replace("#", ""), { silentHash: true });
    }
    try {
      await refreshAll();
    } catch (error) {
      showGlobalError(`Не удалось загрузить состояние: ${error.message}`);
      const side = $("#sidebar-status");
      side.className = "mini-status warn";
      side.innerHTML = `<span class="dot"></span><span>нет связи с сервером</span>`;
    }
  }

  document.addEventListener("DOMContentLoaded", init);
})();
