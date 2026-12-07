/* Day 22 — RAG vs no-RAG dashboard. Vanilla JS, no build step. */
(() => {
  "use strict";

  const $ = (selector, root = document) => root.querySelector(selector);
  const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));
  const nf = new Intl.NumberFormat("ru-RU");
  const nf1 = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 1 });
  const CIRCUMFERENCE = 2 * Math.PI * 50;

  const AGENT_EXAMPLES = [
    "Какие инструменты предоставляет MCP-сервер results?",
    "Как называется второй одинаковый инструмент fixture_echo?",
    "Какой размер окна и перекрытия у фиксированной нарезки?",
    "Где сохраняются результаты планировщика?",
  ];

  const state = {
    view: "overview",
    status: null,
    corpus: null,
    questions: [],
    benchmark: { strategy: "structural", top_k: 5, data: null, loading: false },
    agent: { mode: "rag", data: null, loading: false },
    tests: null,
    testsLoading: false,
    busy: false,
  };

  const VIEW_TITLES = {
    overview: "Обзор",
    questions: "10 вопросов",
    benchmark: "Сравнение",
    agent: "RAG-агент",
    tests: "Проверки",
  };

  const esc = (value) =>
    String(value ?? "").replace(/[&<>"']/g, (ch) => ({
      "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
    }[ch]));

  const fmt = (value) => nf.format(Number(value) || 0);
  const fmt1 = (value) => nf1.format(Number(value) || 0);
  const pct = (value, total) =>
    total ? `${((Number(value) || 0) / total * 100).toFixed(0)}%` : "—";
  const truncate = (value, limit = 360) => {
    const text = String(value ?? "");
    return text.length > limit ? `${text.slice(0, limit)}…` : text;
  };
  const debounce = (fn, wait = 250) => {
    let timer = null;
    return (...args) => {
      clearTimeout(timer);
      timer = setTimeout(() => fn(...args), wait);
    };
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
  function hideBusy() {
    $("#busy-overlay").hidden = true;
  }

  async function refreshAll() {
    const [status, corpus, questions] = await Promise.all([
      api("/api/status"),
      api("/api/corpus"),
      api("/api/questions"),
    ]);
    state.status = status;
    state.corpus = corpus;
    state.questions = questions.questions || [];
    renderTop();
    renderOverview();
    renderQuestions();
    renderBenchmarkShell();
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
    if (next === "benchmark") loadBenchmark(false);
    if (next === "tests" && !state.tests && !state.testsLoading) loadTests();
    window.scrollTo({ top: 0, behavior: "smooth" });
  }

  function renderTop() {
    const status = state.status;
    if (!status) return;
    const corpus = status.corpus;
    const docs = $("#top-docs");
    if (docs) docs.innerHTML = `<span class="pill-dot"></span><span>${fmt(corpus.documents)} документов</span>`;
    const pages = $("#top-pages");
    if (pages) pages.textContent = `${fmt1(corpus.pages)} страниц`;
    const deepseek = $("#top-deepseek");
    if (deepseek) {
      const ok = status.deepseek?.configured;
      deepseek.className = `pill pill-deepseek ${ok ? "ok" : ""}`;
      deepseek.innerHTML = `<span class="dot"></span><span>${ok ? "DeepSeek online" : "DeepSeek без ключа"}</span>`;
    }
    const side = $("#sidebar-status");
    if (side) {
      side.className = "mini-status ok";
      side.innerHTML = `<span class="dot"></span><span>индекс готов · 2 версии</span>`;
    }
    const version = $("#sidebar-version");
    if (version) version.textContent = `v${status.version}`;
    const footer = $("#footer-index");
    if (footer) footer.textContent = status.index_dir;
    const heroStatus = $("#hero-build-status");
    if (heroStatus) {
      heroStatus.className = "status-chip ok";
      heroStatus.textContent = status.restored ? "загружен с диска" : "собран сейчас";
    }
  }

  function benchFor(strategy) {
    return state.status?.benchmarks?.[strategy] || { available: false };
  }

  function summaryFor(strategy) {
    return benchFor(strategy).summary || null;
  }

  function renderOverview() {
    const status = state.status;
    if (!status) return;
    const structural = summaryFor("structural");
    const fixed = summaryFor("fixed");
    const best = structural?.questions ? structural : fixed;
    const total = best?.questions || 10;
    setRing($("#ring-rag"), best ? best.rag_correct / total : 0);
    setRing($("#ring-no-rag"), best ? best.no_rag_correct / total : 0);
    $("#ring-rag .ring-label strong").textContent = best ? best.rag_correct : "—";
    $("#ring-no-rag .ring-label strong").textContent = best ? best.no_rag_correct : "—";

    $("#hero-panel-grid").innerHTML = [
      ["fixed", `${fmt(status.chunks.fixed)} чанков`],
      ["structural", `${fmt(status.chunks.structural)} чанков`],
      ["top-k", String(status.top_k)],
      ["вопросов", String(status.questions)],
    ].map(([label, value]) => `<div class="hero-stat"><span>${esc(label)}</span><strong>${esc(value)}</strong></div>`).join("");

    $("#overview-metrics").innerHTML = [
      {
        cls: "",
        label: "Корпус",
        value: `${fmt(status.corpus.documents)} <small>документов</small>`,
        note: `${fmt1(status.corpus.pages)} страниц · ${fmt(status.corpus.chars)} символов`,
      },
      {
        cls: "purple",
        label: "Индекс",
        value: `${fmt(status.chunks.structural)} <small>structural</small>`,
        note: `fixed: ${fmt(status.chunks.fixed)} чанков · ${status.embedding.model}`,
      },
      {
        cls: "blue",
        label: "RAG верных",
        value: best ? `${best.rag_correct}<small>/${total}</small>` : "—",
        note: best ? `поиск нашёл: ${best.retrieval_hits}/${total} · промахи генерации: ${best.generation_misses}` : "запустите бенчмарк",
      },
      {
        cls: "amber",
        label: "no-RAG верных",
        value: best ? `${best.no_rag_correct}<small>/${total}</small>` : "—",
        note: best ? `разница: ${best.rag_correct - best.no_rag_correct} ответов в пользу RAG` : "ответы по памяти модели",
      },
    ].map((item) => `
      <article class="metric-card ${item.cls}">
        <div class="metric-label">${esc(item.label)}</div>
        <div class="metric-value">${item.value}</div>
        <div class="metric-note">${esc(item.note)}</div>
      </article>`).join("");

    const stages = [
      ["Вопрос", "пользовательский запрос"],
      ["Эмбеддинг", "hashed TF-IDF · 384d"],
      ["Поиск", `top-${status.top_k} по косинусу`],
      ["Контекст", "чанки + вопрос"],
      ["DeepSeek", "ответ по источникам"],
    ];
    $("#pipeline-strip").innerHTML = stages.map(([name, detail], index) => `
      <div class="stage">
        <div class="stage-index">${String(index + 1).padStart(2, "0")}</div>
        <div class="stage-name">${esc(name)}</div>
        <div class="stage-detail">${esc(detail)}</div>
        <div class="stage-ms">${index === 2 ? "локально" : index === 4 ? "API" : "—"}</div>
      </div>`).join("");

    $("#corpus-format-line").textContent = Object.entries(status.corpus.formats || {})
      .map(([key, value]) => `${key}: ${value}`).join(" · ") || "—";
    $("#corpus-table tbody").innerHTML = (state.corpus?.documents || []).map((doc) => `
      <tr>
        <td><span class="doc-title" title="${esc(doc.title)}">${esc(doc.title)}</span><span class="doc-source">${esc(doc.source)}</span></td>
        <td><span class="format-tag ${esc(doc.format)}">${esc(doc.format)}</span></td>
        <td class="num">${fmt1(doc.pages)}</td>
        <td class="num">${fmt(doc.chars)}</td>
      </tr>`).join("");

    const findings = [];
    if (best) {
      findings.push(`RAG ответил верно на ${best.rag_correct} из ${best.questions} вопросов, no-RAG — на ${best.no_rag_correct}.`);
      findings.push(`Поиск нашёл нужный документ в ${best.retrieval_hits} случаях; промахов поиска — ${best.retrieval_misses}.`);
      findings.push(`Из найденных контекстов модель ошиблась ${best.generation_misses} раз — это уже промах генерации, а не поиска.`);
      findings.push(`Средняя задержка: RAG ${Math.round(best.avg_rag_latency_ms)} мс, no-RAG ${Math.round(best.avg_no_rag_latency_ms)} мс.`);
    } else {
      findings.push("Сохранённого прогона пока нет. Откройте «Сравнение» и нажмите «Прогнать заново».");
      findings.push("Контрольный набор и индекс готовы: каждая проверка воспроизводима.");
    }
    $("#findings-list").innerHTML = findings.map((text) => `<li>${esc(text)}</li>`).join("");
  }

  function renderQuestions() {
    $("#questions-count").textContent = `${state.questions.length} вопросов`;
    $("#questions-table tbody").innerHTML = state.questions.map((question, index) => `
      <tr>
        <td class="mono">${String(index + 1).padStart(2, "0")}</td>
        <td><strong>${esc(question.question)}</strong><span class="doc-source">${esc(question.id)}</span></td>
        <td>${esc(question.expected)}</td>
        <td><span class="format-tag markdown">${esc(question.expected_source.replace("documents/", ""))}</span></td>
        <td><div class="matched">${question.gold_terms.map((term) => `<span>${esc(term)}</span>`).join("")}</div></td>
        <td><button class="tiny-button" data-ask-question="${index}">Спросить →</button></td>
      </tr>`).join("");
    $$("[data-ask-question]").forEach((button) => {
      button.addEventListener("click", () => {
        const question = state.questions[Number(button.dataset.askQuestion)];
        if (!question) return;
        $("#agent-question").value = question.question;
        setAgentMode("rag");
        setView("agent");
      });
    });
  }

  function renderBenchmarkShell() {
    for (const strategy of ["fixed", "structural"]) {
      const info = benchFor(strategy);
      const button = $(`#bench-strategy button[data-strategy="${strategy}"]`);
      if (button) button.textContent = info.available ? `${strategy} ✓` : strategy;
    }
  }

  async function loadBenchmark(force) {
    const strategy = state.benchmark.strategy;
    if (!force && state.benchmark.data && state.benchmark.data.strategy === strategy) {
      renderBenchmark();
      return;
    }
    state.benchmark.loading = true;
    try {
      const data = await api(`/api/benchmark?strategy=${encodeURIComponent(strategy)}`);
      state.benchmark.data = data.benchmark || null;
    } catch (error) {
      state.benchmark.data = null;
    } finally {
      state.benchmark.loading = false;
      renderBenchmark();
    }
  }

  function renderBenchmark() {
    const result = state.benchmark.data;
    const strategy = state.benchmark.strategy;
    const summary = result?.summary || null;
    $("#bench-saved-at").textContent = result
      ? `прогон: ${new Date(result.created_at).toLocaleString("ru-RU")}`
      : "прогона нет";

    $("#bench-metrics").innerHTML = [
      {
        cls: "", label: "RAG верных",
        value: summary ? `${summary.rag_correct}<small>/${summary.questions}</small>` : "—",
        note: summary ? `${pct(summary.rag_correct, summary.questions)} точность` : "нет данных",
      },
      {
        cls: "amber", label: "no-RAG верных",
        value: summary ? `${summary.no_rag_correct}<small>/${summary.questions}</small>` : "—",
        note: summary ? `RAG +${summary.rag_correct - summary.no_rag_correct}` : "нет данных",
      },
      {
        cls: "blue", label: "Поиск нашёл",
        value: summary ? `${summary.retrieval_hits}<small>/${summary.questions}</small>` : "—",
        note: summary ? `промахов: ${summary.retrieval_misses} · avg rank ${summary.avg_retrieval_rank}` : "нет данных",
      },
      {
        cls: "purple", label: "Промахи генерации",
        value: summary ? `${summary.generation_misses}` : "—",
        note: summary ? "контекст был, ответ неверный" : "нет данных",
      },
    ].map((item) => `
      <article class="metric-card ${item.cls}">
        <div class="metric-label">${esc(item.label)}</div>
        <div class="metric-value">${item.value}</div>
        <div class="metric-note">${esc(item.note)}</div>
      </article>`).join("");

    const fixed = summaryFor("fixed");
    const structural = summaryFor("structural");
    const row = (label, key, suffix = "") => {
      const f = fixed ? fixed[key] : null;
      const s = structural ? structural[key] : null;
      return `<div class="api-row"><span>${esc(label)}</span><b>${f ?? "—"} / ${s ?? "—"}${suffix}</b></div>`;
    };
    $("#bench-strategy-summary").innerHTML = `
      <div class="api-card" style="min-width:0">
        <div class="api-row"><span>колонка</span><b>fixed / structural</b></div>
        ${row("RAG верных", "rag_correct")}
        ${row("no-RAG верных", "no_rag_correct")}
        ${row("поиск нашёл", "retrieval_hits")}
        ${row("промахи генерации", "generation_misses")}
        ${row("avg rank", "avg_retrieval_rank")}
      </div>
      <p class="form-note">${structural && fixed
        ? `Победитель по ответам: ${(structural.rag_correct >= fixed.rag_correct) ? "structural" : "fixed"}. Поиск: ${(structural.retrieval_hits >= fixed.retrieval_hits) ? "structural" : "fixed"}.`
        : "Нужны прогоны обеих стратегий."}</p>`;

    const misses = result?.rows?.filter((item) => item.error_kind !== "ok") || [];
    $("#bench-errors").innerHTML = result
      ? `<div class="api-card" style="min-width:0">
          <div class="api-row"><span>поиск не нашёл</span><b>${summary.retrieval_misses}</b></div>
          <div class="api-row"><span>нашёл, но ответ неверный</span><b>${summary.generation_misses}</b></div>
          <div class="api-row"><span>ошибки API</span><b>${summary.rag_errors}</b></div>
        </div>
        ${misses.length ? `<div class="matched" style="margin-top:10px">${misses.map((item) => `<span>${esc(item.id)} · ${esc(item.error_kind)}</span>`).join("")}</div>` : `<p class="form-note">Ошибок нет: все вопросы закрыты.</p>`}`
      : `<p class="form-note">После прогона здесь появится разбор: промах поиска или промах генерации.</p>`;

    if (!result) {
      $("#bench-table tbody").innerHTML = `<tr><td colspan="6"><div class="empty-state"><div class="empty-icon">⇄</div><p>Для стратегии ${esc(strategy)} прогона нет. Нажмите «Прогнать заново».</p></div></td></tr>`;
      $("#bench-detail").innerHTML = "";
      return;
    }

    $("#bench-table tbody").innerHTML = result.rows.map((row, index) => {
      const ok = (value) => value ? `<span class="flag good">верно</span>` : `<span class="flag bad">нет</span>`;
      return `<tr data-row="${index}" style="cursor:pointer">
        <td class="mono">${esc(row.id)}</td>
        <td>${esc(row.question)}<span class="doc-source">${esc(row.expected_source.replace("documents/", ""))}</span></td>
        <td>${row.retrieval_hit ? `<span class="flag good">rank ${row.retrieval_rank}</span>` : `<span class="flag bad">не найден</span>`}</td>
        <td>${ok(row.rag_correct)}</td>
        <td>${ok(row.no_rag_correct)}</td>
        <td><span class="format-tag ${row.error_kind === "ok" ? "text" : "pdf"}">${esc(row.error_kind)}</span></td>
      </tr>`;
    }).join("");

    $$("[data-row]").forEach((tr) => {
      tr.addEventListener("click", () => {
        const row = result.rows[Number(tr.dataset.row)];
        renderBenchDetail(row);
      });
    });
    if (result.rows[0]) renderBenchDetail(result.rows[0]);
  }

  function renderBenchDetail(row) {
    const answerBlock = (title, record, correct) => {
      if (record.error) {
        return `<div class="rag-error"><strong>${esc(title)}:</strong> ${esc(record.error)}</div>`;
      }
      return `<div class="example-card" style="margin-top:8px">
        <div class="example-head">
          <div><div class="example-title">${esc(title)}</div><div class="example-section">${correct ? "содержит обязательные факты" : "не содержит обязательные факты"} · ${Math.round(record.latency_ms)} мс</div></div>
          <span class="flag ${correct ? "good" : "bad"}">${correct ? "верно" : "неверно"}</span>
        </div>
        <div class="example-body"><div class="answer-content">${formatAnswer(record.answer)}</div></div>
      </div>`;
    };
    const sources = row.retrieved.map((hit) => `
      <div class="source-card">
        <div class="source-num">${hit.rank}</div>
        <div style="min-width:0">
          <div class="source-title">${esc(hit.title)}</div>
          <div class="source-sub mono">${esc(hit.chunk_id)} · ${esc(hit.source)} · ${esc(hit.section || "—")}</div>
          <div class="result-text">${esc(truncate(hit.preview, 300))}</div>
        </div>
        <div class="score-box"><div class="score-value">${hit.score.toFixed(3)}</div><span class="flag ${hit.matches_gold ? "good" : ""}">${hit.matches_gold ? "gold" : "контекст"}</span></div>
      </div>`).join("");
    $("#bench-detail").innerHTML = `
      <article class="panel">
        <div class="panel-head">
          <div><span class="kicker">${esc(row.id)} · ${esc(row.expected_source)}</span><h3>${esc(row.question)}</h3></div>
          <span class="format-tag ${row.error_kind === "ok" ? "text" : "pdf"}">${esc(row.error_kind)}</span>
        </div>
        <div style="padding:0 18px 14px">
          <p class="section-sub"><b>Ожидание:</b> ${esc(row.expected)}</p>
          <p class="section-sub"><b>Обязательные термины:</b> ${row.expected_terms.map((term) => `<span class="cite">${esc(term)}</span>`).join(" ")}
            ${row.missing_terms?.length ? `<span class="flag bad">не найдено: ${esc(row.missing_terms.join(", "))}</span>` : ""}</p>
        </div>
        <div class="two-col" style="padding:0 18px 18px; margin-top:0">
          <div>${answerBlock("Ответ с RAG", row.rag, row.rag_correct)}</div>
          <div>${answerBlock("Ответ без RAG", row.no_rag, row.no_rag_correct)}</div>
        </div>
        <div class="sources"><h4>Найденные источники · top-${row.retrieved.length}</h4>${sources || `<p class="form-note">Ничего не найдено.</p>`}</div>
      </article>`;
  }

  function formatAnswer(text) {
    return esc(text).replace(/\[(\d+)\]/g, '<span class="cite">[$1]</span>');
  }

  function renderAgentResult() {
    const panel = $("#agent-result");
    const data = state.agent.data;
    if (!data) {
      panel.innerHTML = `<div class="empty-state"><div class="empty-icon">✦</div><p>Задайте вопрос. В режиме RAG здесь появятся ответ и найденные источники.</p></div>`;
      return;
    }
    if (data.error) {
      panel.innerHTML = `<div class="panel-head"><div><span class="kicker">Ошибка</span><h3>${esc(data.mode === "no_rag" ? "Без RAG" : "RAG")}</h3></div></div><div class="rag-answer"><div class="rag-error">${esc(data.error)}${data.hint ? `<br><small>${esc(data.hint)}</small>` : ""}</div></div>`;
      return;
    }
    const sources = (data.sources || []).map((hit) => `
      <div class="source-card">
        <div class="source-num">${hit.rank}</div>
        <div style="min-width:0">
          <div class="source-title">${esc(hit.chunk.title)}</div>
          <div class="source-sub mono">${esc(hit.chunk.chunk_id)} · ${esc(hit.chunk.source)} · ${esc(hit.chunk.section || "—")}</div>
        </div>
        <div class="source-score">${hit.score.toFixed(3)}</div>
      </div>`).join("");
    panel.innerHTML = `
      <div class="panel-head">
        <div><span class="kicker">${data.mode === "rag" ? "С RAG" : "Без RAG"} · ${esc(data.strategy)}</span><h3>${esc(truncate(data.question, 120))}</h3></div>
        <span class="status-chip ok">${esc(data.model || "model")}</span>
      </div>
      <div class="rag-answer">
        <div class="answer-content">${formatAnswer(data.answer)}</div>
        <div class="answer-meta">
          <span>retrieval <b>${data.retrieval_ms} ms</b></span>
          <span>LLM <b>${data.latency_ms} ms</b></span>
          <span>контекст <b>${data.context_chunks}</b></span>
          ${data.usage?.total_tokens ? `<span>tokens <b>${data.usage.total_tokens}</b></span>` : ""}
        </div>
      </div>
      <div class="sources"><h4>Источники · ${(data.sources || []).length}</h4>${sources || `<p class="form-note">В режиме без RAG поиск не выполняется.</p>`}</div>`;
  }

  function setAgentMode(mode) {
    state.agent.mode = mode;
    $$("#agent-mode button").forEach((button) => button.classList.toggle("active", button.dataset.mode === mode));
  }

  function updateExamples() {
    $("#agent-examples").innerHTML = AGENT_EXAMPLES.map((example) => `<button type="button" class="chip">${esc(example)}</button>`).join("");
    $$("#agent-examples .chip").forEach((button) => {
      button.addEventListener("click", () => {
        $("#agent-question").value = button.textContent;
      });
    });
  }

  async function askAgent(event) {
    event.preventDefault();
    if (state.agent.loading) return;
    const question = $("#agent-question").value.trim();
    if (!question) {
      toast("Введите вопрос", "err");
      return;
    }
    state.agent.loading = true;
    $("#agent-submit").disabled = true;
    $("#agent-submit").textContent = "Думаю…";
    try {
      const data = await api("/api/ask", {
        method: "POST",
        body: {
          mode: state.agent.mode,
          strategy: $("#agent-strategy").value,
          top_k: Number($("#agent-topk").value),
          query: question,
        },
      });
      state.agent.data = data;
      renderAgentResult();
    } catch (error) {
      state.agent.data = { ...(error.data || {}), error: error.message, mode: state.agent.mode };
      renderAgentResult();
      toast(error.message, "err");
    } finally {
      state.agent.loading = false;
      $("#agent-submit").disabled = false;
      $("#agent-submit").textContent = "Спросить →";
    }
  }

  async function runBenchmark() {
    if (state.benchmark.loading) return;
    const strategy = state.benchmark.strategy;
    const topK = Number($("#bench-topk").value);
    state.benchmark.loading = true;
    $("#bench-run").disabled = true;
    showBusy("Идёт RAG-бенчмарк", `10 вопросов × 2 режима (${strategy}, top-${topK})`);
    try {
      const data = await api("/api/benchmark", {
        method: "POST",
        body: { strategy, top_k: topK },
      });
      state.benchmark.data = data.benchmark;
      state.status = data.status;
      renderTop();
      renderOverview();
      renderBenchmarkShell();
      renderBenchmark();
      toast("Прогон завершён", "ok", `RAG ${data.benchmark.summary.rag_correct}/${data.benchmark.summary.questions} · ${Math.round(data.elapsed_ms / 1000)} с`);
    } catch (error) {
      toast(error.message, "err", "Проверьте DEEPSEEK_API_KEY и лимиты API");
    } finally {
      state.benchmark.loading = false;
      $("#bench-run").disabled = false;
      hideBusy();
    }
  }

  async function loadTests() {
    if (state.testsLoading) return;
    state.testsLoading = true;
    renderTests(true);
    try {
      const data = await api("/api/tests");
      state.tests = data.checks;
    } catch (error) {
      state.tests = null;
      toast(error.message, "err");
    } finally {
      state.testsLoading = false;
      renderTests(false);
    }
  }

  function renderTests(loading) {
    const container = $("#tests-content");
    if (loading) {
      container.innerHTML = `<div class="empty-state"><div class="pulse-dot" style="margin:0 auto 10px"></div><p>Выполняю проверки…</p></div>`;
      return;
    }
    const run = state.tests;
    if (!run) {
      container.innerHTML = `<div class="empty-state"><div class="empty-icon">✓</div><p>Нажмите «Прогнать проверки».</p></div>`;
      return;
    }
    const fraction = run.total ? run.passed / run.total : 0;
    container.innerHTML = `
      <div class="test-summary">
        <div class="test-ring">
          <div class="ring" id="tests-ring">
            <svg viewBox="0 0 120 120"><circle class="ring-bg" cx="60" cy="60" r="50"></circle><circle class="ring-fg" cx="60" cy="60" r="50"></circle></svg>
            <div class="ring-label"><strong>${run.passed}/${run.total}</strong><span>passed</span></div>
          </div>
        </div>
        <div>
          <div class="test-counters">
            <div class="test-counter pass"><span>passed</span><strong>${run.passed}</strong></div>
            <div class="test-counter fail"><span>failed</span><strong>${run.failed}</strong></div>
            <div class="test-counter warn"><span>warn</span><strong>${run.warned}</strong></div>
          </div>
          <p class="form-note">${esc(new Date(run.ran_at).toLocaleString("ru-RU"))} · ${run.duration_ms} мс</p>
        </div>
      </div>
      <div class="check-list">${run.results.map((item) => `
        <div class="check-row ${item.status}">
          <div class="check-icon">${item.status === "pass" ? "✓" : item.status === "warn" ? "!" : "✕"}</div>
          <div><div class="check-title">${esc(item.title)}</div><div class="check-detail">${esc(item.detail)}</div></div>
          <div class="check-ms">${item.ms} ms</div>
        </div>`).join("")}</div>`;
    setRing($("#tests-ring"), fraction);
    if (run.failed === 0) toast("Все проверки пройдены", "ok", `${run.passed} passed · ${run.warned} warn`);
    else toast("Есть проваленные проверки", "err", `${run.failed} failed`);
  }

  async function reindex() {
    if (state.busy) return;
    state.busy = true;
    showBusy("Пересобираю индекс", "документы → чанки → эмбеддинги");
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
      $("#llm-log-list").innerHTML = `<div class="empty-state"><div class="empty-icon">API</div><p>Журнал пуст. Задайте вопрос на вкладке «RAG-агент» или нажмите «Прогнать заново».</p></div>`;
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
    $$("[data-nav]").forEach((item) => {
      item.addEventListener("click", (event) => {
        event.preventDefault();
        setView(item.dataset.nav);
      });
    });
    $("#reindex-top").addEventListener("click", reindex);
    $("#llm-log-open").addEventListener("click", openLlmLog);
    $("#llm-log-close").addEventListener("click", () => { $("#llm-log-modal").hidden = true; });
    $("#llm-log-modal").addEventListener("click", (event) => {
      if (event.target === $("#llm-log-modal")) $("#llm-log-modal").hidden = true;
    });
    document.addEventListener("keydown", (event) => {
      if (event.key === "Escape") $("#llm-log-modal").hidden = true;
    });

    $$("#bench-strategy button").forEach((button) => {
      button.addEventListener("click", () => {
        state.benchmark.strategy = button.dataset.strategy;
        $$("#bench-strategy button").forEach((item) => item.classList.toggle("active", item === button));
        state.benchmark.data = null;
        loadBenchmark(false);
      });
    });
    $("#bench-run").addEventListener("click", runBenchmark);

    $$("#agent-mode button").forEach((button) => {
      button.addEventListener("click", () => setAgentMode(button.dataset.mode));
    });
    $("#agent-form").addEventListener("submit", askAgent);

    $("#tests-run").addEventListener("click", loadTests);

    const hash = location.hash.replace("#", "");
    if (VIEW_TITLES[hash]) setView(hash, { silentHash: true });
  }

  async function init() {
    bind();
    if (location.hash !== "" && !VIEW_TITLES[location.hash.replace("#", "")]) {
      history.replaceState(null, "", "");
    } else if (location.hash) {
      const name = location.hash.replace("#", "");
      setView(name, { silentHash: true });
    }
    try {
      await refreshAll();
      await loadBenchmark(false);
    } catch (error) {
      showGlobalError(`Не удалось загрузить состояние: ${error.message}`);
      const side = $("#sidebar-status");
      if (side) {
        side.className = "mini-status warn";
        side.innerHTML = `<span class="dot"></span><span>нет связи с сервером</span>`;
      }
    }
  }

  document.addEventListener("DOMContentLoaded", init);
})();
