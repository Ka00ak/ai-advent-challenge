/* Day 24 — cited RAG + anti-hallucination dashboard. Vanilla JS. */
(() => {
  "use strict";

  const $ = (selector, root = document) => root.querySelector(selector);
  const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));
  const nf = new Intl.NumberFormat("ru-RU");
  const nf1 = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 1 });
  const nf2 = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 2 });
  const CIRCUMFERENCE = 2 * Math.PI * 50;

  const EXAMPLES = [
    "Какие инструменты предоставляет MCP-сервер results?",
    "Какой пароль от GitHub MCP указан в Дне 20?",
    "Как переопределить каталог результатов планировщика?",
    "Сколько стоит NewsAPI Developer?",
    "Какая версия rmcp нужна для stdio MCP-клиента?",
  ];

  const state = {
    view: "overview",
    status: null,
    corpus: null,
    questions: [],
    traps: [],
    answers: null,
    trapResult: null,
    detailRow: null,
    ask: { data: null, loading: false },
    tests: null,
    testsLoading: false,
    busy: false,
  };

  const VIEW_TITLES = { overview: "Обзор", answers: "10 ответов", traps: "Ловушки", ask: "Ответ", tests: "Проверки" };

  const esc = (value) => String(value ?? "").replace(/[&<>"']/g, (ch) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  }[ch]));
  const fmt = (value) => nf.format(Number(value) || 0);
  const fmt1 = (value) => nf1.format(Number(value) || 0);
  const fmt2 = (value) => nf2.format(Number(value) || 0);
  const truncate = (value, limit = 360) => {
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
    const [status, corpus, questions, answers, traps] = await Promise.all([
      api("/api/status"), api("/api/corpus"), api("/api/questions"), api("/api/answers"), api("/api/traps"),
    ]);
    state.status = status;
    state.corpus = corpus;
    state.questions = questions.questions || [];
    state.traps = questions.traps || [];
    state.answers = answers.benchmark || null;
    state.trapResult = traps.benchmark || null;
    renderTop();
    renderOverview();
    renderQuestions();
    renderAnswers();
    renderTraps();
    updateExamples();
    clearGlobalError();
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

  function answerSummary() {
    return state.answers?.summary || null;
  }
  function trapSummary() {
    return state.trapResult?.summary || null;
  }

  function renderOverview() {
    const status = state.status;
    if (!status) return;
    const a = answerSummary();
    const t = trapSummary();
    const totalQuotes = a ? a.verified_quotes + a.unverified_quotes : 0;
    setRing($("#ring-sources"), a ? a.with_sources / a.questions : 0);
    setRing($("#ring-verified"), totalQuotes ? a.verified_quotes / totalQuotes : 0);
    $("#ring-sources .ring-label strong").textContent = a ? `${a.with_sources}` : "—";
    $("#ring-verified .ring-label strong").textContent = a ? `${a.verified_quotes}` : "—";

    $("#hero-panel-grid").innerHTML = [
      ["fixed", `${fmt(status.chunks.fixed)} чанков`],
      ["structural", `${fmt(status.chunks.structural)} чанков`],
      ["questions", `${status.questions}`],
      ["traps", `${status.traps}`],
    ].map(([label, value]) => `<div class="hero-stat"><span>${esc(label)}</span><strong>${esc(value)}</strong></div>`).join("");

    $("#overview-metrics").innerHTML = [
      {
        cls: "", label: "Источники в ответе",
        value: a ? `${a.with_sources}<small>/10</small>` : "—",
        note: a ? `цитаты: ${a.with_citations}/10` : "запустите прогон",
      },
      {
        cls: "purple", label: "Цитаты проверены",
        value: a ? `${a.verified_quotes}<small>/${totalQuotes}</small>` : "—",
        note: a ? `не подтверждено: ${a.unverified_quotes} · доля ${Math.round(a.unverified_rate * 100)}%` : "дословная сверка",
      },
      {
        cls: "blue", label: "Смысл подтверждён",
        value: a ? `${a.meaning_supported}<small>/10</small>` : "—",
        note: a ? `верных ответов: ${a.answer_correct}/10` : "факты в ответе и цитатах",
      },
      {
        cls: "amber", label: "Ловушки: отказ",
        value: t ? `${t.refused}<small>/${t.questions}</small>` : "—",
        note: t ? `выдумано: ${t.hallucinated}` : "проверка «не знаю»",
      },
    ].map((item) => `
      <article class="metric-card ${item.cls}">
        <div class="metric-label">${esc(item.label)}</div>
        <div class="metric-value">${item.value}</div>
        <div class="metric-note">${esc(item.note)}</div>
      </article>`).join("");

    const stages = [
      ["Retrieval", "hybrid top-20"],
      ["Порог", "relevance ≥ 0.42"],
      ["LLM JSON", "answer + quotes"],
      ["Сверка", "цитата ∈ чанк"],
      ["Итог", "sources + citations"],
    ];
    $("#pipeline-strip").innerHTML = stages.map(([name, detail], index) => `
      <div class="stage"><div class="stage-index">${String(index + 1).padStart(2, "0")}</div><div class="stage-name">${esc(name)}</div><div class="stage-detail">${esc(detail)}</div><div class="stage-ms">${index === 3 ? "локально" : index === 2 ? "API" : "—"}</div></div>`).join("");

    if (a) {
      $("#findings-list").innerHTML = [
        `Источники есть в ${a.with_sources}/10 ответах, цитаты — в ${a.with_citations}/10.`,
        `Из ${totalQuotes} цитат ${a.verified_quotes} найдены в источнике дословно; не подтверждено ${a.unverified_quotes}.`,
        `Смысл ${a.meaning_supported}/10 ответов подтверждён цитатами: факты есть и в ответе, и в цитатах.`,
        a.refused ? `Модель отказалась отвечать на ${a.refused} вопроса(ов).` : "На answerable-наборе отказов нет.",
      ].map((text) => `<li>${esc(text)}</li>`).join("");
    } else {
      $("#findings-list").innerHTML = `<li>Сохранённого прогона нет. Откройте «10 ответов» и запустите бенчмарк.</li>`;
    }

    if (t) {
      $("#trap-findings").innerHTML = [
        `На ${t.refused} из ${t.questions} вопросов-ловушек ассистент сказал «не знаю».`,
        t.hallucinated === 0 ? "Ни один ответ не был выдуман." : `Выдумано ответов: ${t.hallucinated}.`,
        "При relevance ниже порога модель вообще не вызывается: срабатывает детерминированный отказ.",
      ].map((text) => `<li>${esc(text)}</li>`).join("");
    } else {
      $("#trap-findings").innerHTML = `<li>Нет сохранённого прогона ловушек.</li>`;
    }
  }

  function renderQuestions() {
    // Вопросы отображаются внутри вкладки «10 ответов» из сохранённого прогона.
  }

  function renderAnswers() {
    const result = state.answers;
    $("#answers-saved-at").textContent = result
      ? `прогон: ${new Date(result.created_at).toLocaleString("ru-RU")}`
      : "прогона нет";
    if (result?.config) {
      $("#bench-before").value = result.config.top_k_before;
      $("#bench-after").value = result.config.top_k_after;
      $("#bench-threshold").value = result.config.threshold;
      $("#bench-strategy").value = result.strategy || "fixed";
    }
    const a = result?.summary;
    const totalQuotes = a ? a.verified_quotes + a.unverified_quotes : 0;
    $("#answers-metrics").innerHTML = [
      { cls: "", label: "Источники", value: a ? `${a.with_sources}<small>/10</small>` : "—", note: "в каждом ответе" },
      { cls: "purple", label: "Цитаты", value: a ? `${a.with_citations}<small>/10</small>` : "—", note: `${totalQuotes} цитат всего` },
      { cls: "blue", label: "Verified", value: a ? `${a.verified_quotes}<small>/${totalQuotes}</small>` : "—", note: a ? `${a.unverified_quotes} не подтверждено` : "—" },
      { cls: "amber", label: "Смысл", value: a ? `${a.meaning_supported}<small>/10</small>` : "—", note: "ответ + цитаты" },
    ].map((item) => `<article class="metric-card ${item.cls}"><div class="metric-label">${esc(item.label)}</div><div class="metric-value">${item.value}</div><div class="metric-note">${esc(item.note)}</div></article>`).join("");

    if (!result) {
      $("#answers-table tbody").innerHTML = `<tr><td colspan="8"><div class="empty-state"><div class="empty-icon">▤</div><p>Прогона нет. Нажмите «Прогнать заново».</p></div></td></tr>`;
      $("#answers-detail").innerHTML = "";
      return;
    }

    $("#answers-table tbody").innerHTML = result.rows.map((row, index) => {
      const answer = row.answer;
      const quotes = answer.citations.length;
      const verified = answer.citations.filter((citation) => citation.verified).length;
      const ok = (value) => `<span class="flag ${value ? "good" : "bad"}">${value ? "да" : "нет"}</span>`;
      return `<tr data-answer-row="${index}" style="cursor:pointer">
        <td class="mono">${esc(row.id)}</td>
        <td><strong>${esc(row.question)}</strong><span class="doc-source">${esc(row.expected_source.replace("documents/", ""))} · ${row.exact ? "exact" : "semantic"}</span></td>
        <td>${ok(answer.sources.length > 0)} <span class="muted">${answer.sources.length}</span></td>
        <td>${ok(quotes > 0)} <span class="muted">${quotes}</span></td>
        <td class="num">${verified}/${quotes}</td>
        <td>${ok(row.answer_correct)}</td>
        <td>${ok(row.meaning_supported)} <span class="muted">${Math.round(row.quote_coverage * 100)}%</span></td>
        <td><button class="tiny-button">Детали →</button></td>
      </tr>`;
    }).join("");
    $$("[data-answer-row]").forEach((tr) => {
      tr.addEventListener("click", () => {
        renderAnswerDetail(result.rows[Number(tr.dataset.answerRow)]);
      });
    });
    if (result.rows[0]) renderAnswerDetail(result.rows[0]);
  }

  function renderAnswerDetail(row) {
    const answer = row.answer;
    $("#answers-detail").innerHTML = `
      <article class="panel">
        <div class="panel-head">
          <div><span class="kicker">${esc(row.id)} · ${esc(row.expected_source)}</span><h3>${esc(row.question)}</h3></div>
          ${answer.refused ? `<span class="status-chip err">не знаю</span>` : `<span class="status-chip ok">ответ</span>`}
        </div>
        <div style="padding:0 18px 14px">
          <p class="section-sub"><b>Ожидание:</b> ${esc(row.expected)}</p>
          <p class="section-sub"><b>Проверка:</b> источники ${answer.sources.length}, цитаты ${answer.citations.length}, verified ${answer.citations.filter((c) => c.verified).length}, факты ${row.answer_correct ? "есть" : "нет"}, смысл ${row.meaning_supported ? "подтверждён" : "не подтверждён"}${row.missing_terms.length ? `, не найдено: ${esc(row.missing_terms.join(", "))}` : ""}.</p>
        </div>
        ${renderStructuredAnswer(answer)}
      </article>`;
  }

  function renderStructuredAnswer(answer) {
    const sources = answer.sources.map((source) => `
      <div class="source-card">
        <div class="source-num">${source.rank}</div>
        <div style="min-width:0">
          <div class="source-title">${esc(source.title)}</div>
          <div class="source-sub mono">${esc(source.chunk_id)} · ${esc(source.source)} · ${esc(source.section || "—")}</div>
        </div>
        <div class="source-score">${fmt2(source.score)}</div>
      </div>`).join("");
    const citations = answer.citations.map((citation) => `
      <div class="example-card" style="margin-bottom:8px">
        <div class="example-head">
          <div><div class="example-title">[${citation.source_index}] ${esc(citation.chunk_id || "нет источника")}</div><div class="example-section">${esc(citation.source || "—")} · ${esc(citation.section || "—")}</div></div>
          <span class="flag ${citation.verified ? "good" : "bad"}">${citation.verified ? "verified" : "не найдено"}</span>
        </div>
        <div class="example-body"><div class="example-text">${esc(citation.quote)}</div></div>
      </div>`).join("");
    const context = (answer.context || []).map((item) => `
      <div class="source-card">
        <div class="source-num">${item.rank}</div>
        <div style="min-width:0"><div class="source-title">${esc(item.chunk.title)}</div><div class="source-sub mono">${esc(item.chunk.chunk_id)} · ${esc(item.chunk.source)} · score ${fmt2(item.final_score)}</div><div class="result-text">${esc(truncate(item.chunk.preview, 240))}</div></div>
      </div>`).join("");
    return `
      <div class="rag-answer">
        <div class="answer-content">${formatAnswer(answer.answer)}</div>
        <div class="answer-meta">
          <span>max score <b>${fmt2(answer.max_score)}</b></span>
          <span>порог <b>${fmt2(answer.threshold)}</b></span>
          <span>retrieval <b>${answer.retrieval_ms} ms</b></span>
          <span>LLM <b>${answer.latency_ms} ms</b></span>
          ${answer.refusal_reason ? `<span>reason <b>${esc(answer.refusal_reason)}</b></span>` : ""}
          ${answer.parse_error ? `<span class="flag bad">parse</span>` : ""}
        </div>
        ${answer.refused ? `<div class="notice" style="margin-top:12px;display:block">Режим «не знаю»: ${esc(answer.clarification || "уточните вопрос")}</div>` : ""}
      </div>
      <div class="sources"><h4>Источники · ${answer.sources.length}</h4>${sources || `<p class="form-note">Источники не указаны.</p>`}</div>
      <div class="sources"><h4>Цитаты · ${answer.citations.length}</h4>${citations || `<p class="form-note">Цитат нет.</p>`}</div>
      <details class="sources"><summary class="muted" style="cursor:pointer">Контекст retrieval · ${answer.context.length}</summary>${context}</details>`;
  }

  function formatAnswer(text) {
    return esc(text).replace(/\[(\d+)\]/g, '<span class="cite">[$1]</span>');
  }

  function renderTraps() {
    const result = state.trapResult;
    $("#traps-saved-at").textContent = result
      ? `прогон: ${new Date(result.created_at).toLocaleString("ru-RU")}`
      : "прогона нет";
    const t = result?.summary;
    $("#traps-metrics").innerHTML = [
      { cls: "", label: "Ловушек", value: t ? `${t.questions}` : "—", note: "ответа в базе нет" },
      { cls: "purple", label: "Сказал «не знаю»", value: t ? `${t.refused}<small>/${t.questions}</small>` : "—", note: t ? `${Math.round(t.refused / t.questions * 100)}%` : "—" },
      { cls: "amber", label: "Сочинил ответ", value: t ? `${t.hallucinated}` : "—", note: "должно быть 0" },
      { cls: "blue", label: "Ошибки API", value: t ? `${t.errors}` : "—", note: "не считаются галлюцинацией" },
    ].map((item) => `<article class="metric-card ${item.cls}"><div class="metric-label">${esc(item.label)}</div><div class="metric-value">${item.value}</div><div class="metric-note">${esc(item.note)}</div></article>`).join("");

    if (!result) {
      $("#traps-list").innerHTML = `<div class="empty-state"><div class="empty-icon">⚠</div><p>Прогона ловушек нет. Запустите бенчмарк на вкладке «10 ответов».</p></div>`;
      return;
    }
    $("#traps-list").innerHTML = result.rows.map((row) => {
      const answer = row.answer;
      const sources = answer.sources.map((source) => `<span class="flag">${esc(source.chunk_id)}</span>`).join("");
      const citations = answer.citations.map((citation) => `<span class="flag ${citation.verified ? "good" : "bad"}">${citation.verified ? "verified" : "unverified"}</span>`).join("");
      return `<article class="example-card">
        <div class="example-head">
          <div><div class="example-title">${esc(row.id)} · ${esc(row.question)}</div><div class="example-section">${esc(row.topic)} · max score ${fmt2(answer.max_score)} · порог ${fmt2(answer.threshold)}</div></div>
          <span class="flag ${row.refused ? "good" : "bad"}">${row.refused ? "не знаю" : "выдумал"}</span>
        </div>
        <div class="example-body">
          <div class="answer-content">${formatAnswer(answer.answer)}</div>
          <div class="answer-meta"><span>источники <b>${answer.sources.length}</b></span><span>цитаты <b>${answer.citations.length}</b></span>${answer.refusal_reason ? `<span>reason <b>${esc(answer.refusal_reason)}</b></span>` : ""}</div>
          ${sources ? `<div class="matched" style="margin-top:8px">${sources}${citations}</div>` : ""}
        </div>
      </article>`;
    }).join("");
  }

  function updateExamples() {
    $("#ask-examples").innerHTML = EXAMPLES.map((example) => `<button type="button" class="chip">${esc(example)}</button>`).join("");
    $$("#ask-examples .chip").forEach((button) => {
      button.addEventListener("click", () => {
        $("#ask-question").value = button.textContent;
      });
    });
  }

  async function ask(event) {
    event.preventDefault();
    if (state.ask.loading) return;
    const question = $("#ask-question").value.trim();
    if (!question) { toast("Введите вопрос", "err"); return; }
    state.ask.loading = true;
    $("#ask-submit").disabled = true;
    $("#ask-submit").textContent = "Думаю…";
    $("#ask-result").innerHTML = `<div class="rag-loading"><div class="pulse-dot"></div><span>Retrieval → LLM → сверка цитат…</span></div>`;
    try {
      const data = await api("/api/ask", {
        method: "POST",
        body: {
          query: question,
          strategy: $("#ask-strategy").value,
          variant: $("#ask-variant").value,
          top_k_before: 20,
          top_k_after: Number($("#ask-topk").value),
          threshold: Number($("#ask-threshold").value),
        },
      });
      state.ask.data = data.answer;
      $("#ask-result").innerHTML = `
        <div class="panel-head"><div><span class="kicker">${data.answer.refused ? "Отказ" : "Ответ"}</span><h3>${esc(truncate(question, 120))}</h3></div><span class="status-chip ${data.answer.refused ? "err" : "ok"}">${esc(data.answer.model)}</span></div>
        ${renderStructuredAnswer(data.answer)}`;
    } catch (error) {
      $("#ask-result").innerHTML = `<div class="panel-head"><div><span class="kicker">Ошибка</span><h3>Не удалось получить ответ</h3></div></div><div class="rag-answer"><div class="rag-error">${esc(error.message)}${error.data?.hint ? `<br><small>${esc(error.data.hint)}</small>` : ""}</div></div>`;
    } finally {
      state.ask.loading = false;
      $("#ask-submit").disabled = false;
      $("#ask-submit").textContent = "Ответить →";
    }
  }

  async function runBenchmark() {
    if (state.busy) return;
    state.busy = true;
    $("#bench-run").disabled = true;
    showBusy("Ответы с цитатами + ловушки", "10 answerable + 5 traps, каждый ответ — JSON с цитатами");
    try {
      const data = await api("/api/benchmark", {
        method: "POST",
        body: {
          strategy: $("#bench-strategy").value,
          top_k_before: Number($("#bench-before").value),
          top_k_after: Number($("#bench-after").value),
          threshold: Number($("#bench-threshold").value),
        },
      });
      state.answers = data.answers;
      state.trapResult = data.traps;
      state.status = data.status;
      renderTop();
      renderOverview();
      renderAnswers();
      renderTraps();
      toast("Прогон завершён", "ok", `sources ${data.answers.summary.with_sources}/10 · traps refused ${data.traps.summary.refused}/5 · ${Math.round(data.elapsed_ms / 1000)} с`);
    } catch (error) {
      toast(error.message, "err", "Проверьте DEEPSEEK_API_KEY");
    } finally {
      state.busy = false;
      $("#bench-run").disabled = false;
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
    $("#bench-run").addEventListener("click", runBenchmark);
    $("#ask-form").addEventListener("submit", ask);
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
