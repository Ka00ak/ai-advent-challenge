/* Day 23 — hybrid retrieval dashboard. Vanilla JS, no build step. */
(() => {
  "use strict";

  const $ = (selector, root = document) => root.querySelector(selector);
  const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));
  const nf = new Intl.NumberFormat("ru-RU");
  const nf1 = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 1 });
  const nf2 = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 2 });
  const CIRCUMFERENCE = 2 * Math.PI * 50;

  const EXAMPLES = [
    "beta__fixture_echo",
    "build_result",
    "rmcp 3.11 transport-child-process",
    "Как переопределить каталог результатов планировщика?",
    "is_error ошибка инструмента MCP",
    "формула idf ln df",
  ];

  const VARIANT_LABELS = {
    vector: "Только вектор",
    filter: "Вектор + фильтр",
    hybrid: "Вектор + BM25",
    rewrite: "Hybrid + rewrite",
  };

  const state = {
    view: "overview",
    status: null,
    corpus: null,
    questions: [],
    benchmark: null,
    selected: { strategy: "fixed", variant: "filter" },
    detailRow: null,
    search: { data: null, answer: null, loading: false },
    tests: null,
    testsLoading: false,
    busy: false,
  };

  const VIEW_TITLES = { overview: "Обзор", questions: "10 вопросов", search: "Поиск", benchmark: "Сравнение", tests: "Проверки" };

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
    const [status, corpus, questions, bench] = await Promise.all([
      api("/api/status"), api("/api/corpus"), api("/api/questions"), api("/api/benchmark"),
    ]);
    state.status = status;
    state.corpus = corpus;
    state.questions = questions.questions || [];
    state.benchmark = bench.benchmark || null;
    if (state.benchmark?.config) {
      $("#bench-before").value = state.benchmark.config.top_k_before;
      $("#bench-after").value = state.benchmark.config.top_k_after;
      $("#bench-threshold").value = state.benchmark.config.threshold;
      $("#search-before").value = state.benchmark.config.top_k_before;
      $("#search-after").value = state.benchmark.config.top_k_after;
      $("#search-threshold").value = state.benchmark.config.threshold;
    }
    renderTop();
    renderOverview();
    renderQuestions();
    renderBenchmark();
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
    if (next === "benchmark") renderBenchmark();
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

  function strategyTotals(result) {
    const totals = {
      fixed: { strategy: "fixed", hits: 0, garbage: 0, variants: 0 },
      structural: { strategy: "structural", hits: 0, garbage: 0, variants: 0 },
    };
    for (const metrics of result?.variants || []) {
      const target = totals[metrics.strategy] || (totals[metrics.strategy] = { strategy: metrics.strategy, hits: 0, garbage: 0, variants: 0 });
      target.hits += metrics.retrieval_hits;
      target.garbage += metrics.total_garbage;
      target.variants += 1;
    }
    return Object.values(totals);
  }

  function bestMetrics() {
    const variants = state.benchmark?.variants || [];
    if (!variants.length) return null;
    return [...variants].sort((a, b) =>
      b.retrieval_hits - a.retrieval_hits || a.total_garbage - b.total_garbage
    )[0];
  }

  function renderOverview() {
    const status = state.status;
    if (!status) return;
    const result = state.benchmark;
    const best = bestMetrics();
    const bestHits = best?.retrieval_hits || 0;
    const bestGarbage = best?.avg_garbage || 0;
    setRing($("#ring-hits"), bestHits / 10);
    setRing($("#ring-garbage"), best ? Math.max(0, 1 - bestGarbage / 5) : 0);
    $("#ring-hits .ring-label strong").textContent = best ? `${bestHits}` : "—";
    $("#ring-garbage .ring-label strong").textContent = best ? fmt1(bestGarbage) : "—";

    $("#hero-panel-grid").innerHTML = [
      ["fixed", `${fmt(status.chunks.fixed)} чанков`],
      ["structural", `${fmt(status.chunks.structural)} чанков`],
      ["top-k", `${result?.config?.top_k_before ?? 20} → ${result?.config?.top_k_after ?? 5}`],
      ["вариантов", `${result?.variants?.length ?? 0}`],
    ].map(([label, value]) => `<div class="hero-stat"><span>${esc(label)}</span><strong>${esc(value)}</strong></div>`).join("");

    const base = result?.variants?.find((item) => item.strategy === "structural" && item.variant === "vector");
    $("#overview-metrics").innerHTML = [
      {
        cls: "", label: "Лучший retrieval",
        value: best ? `${best.retrieval_hits}<small>/10</small>` : "—",
        note: best ? `${VARIANT_LABELS[best.variant]} · ${best.strategy}` : "запустите бенчмарк",
      },
      {
        cls: "purple", label: "Вектор (structural)",
        value: base ? `${base.retrieval_hits}<small>/10</small>` : "—",
        note: base ? `мусор ${fmt2(base.avg_garbage)} на вопрос` : "baseline",
      },
      {
        cls: "blue", label: "Прирост hits",
        value: best && base ? `+${best.retrieval_hits - base.retrieval_hits}` : "—",
        note: best && base ? `лучший против чистого вектора` : "нет данных",
      },
      {
        cls: "amber", label: "Мусор в контексте",
        value: best ? fmt1(bestGarbage) : "—",
        note: best ? `чанков на вопрос · контекст ${fmt1(best.avg_context)}` : "нет данных",
      },
    ].map((item) => `
      <article class="metric-card ${item.cls}">
        <div class="metric-label">${esc(item.label)}</div>
        <div class="metric-value">${item.value}</div>
        <div class="metric-note">${esc(item.note)}</div>
      </article>`).join("");

    const stages = [
      ["Вектор", "top-20 по косинусу"],
      ["BM25", "top-20 по точным словам"],
      ["Объединение", "union + coverage"],
      ["Реранкер", "score + порог 0.42"],
      ["Контекст", "top-5 после фильтра"],
    ];
    $("#pipeline-strip").innerHTML = stages.map(([name, detail], index) => `
      <div class="stage">
        <div class="stage-index">${String(index + 1).padStart(2, "0")}</div>
        <div class="stage-name">${esc(name)}</div>
        <div class="stage-detail">${esc(detail)}</div>
        <div class="stage-ms">${index < 3 ? "локально" : index === 3 ? "heuristic" : "→ LLM"}</div>
      </div>`).join("");

    $("#variants-list").innerHTML = [
      ["Только вектор", "косинусная близость, top-5 без фильтра — базовая линия."],
      ["Вектор + фильтр", "top-20 кандидатов, reranker по покрытию запроса и порог отсечения."],
      ["Вектор + BM25", "объединение двух выдач, взвешенный score и coverage; ловит точные имена."],
      ["Hybrid + rewrite", "вопрос переписывается моделью, затем тот же hybrid pipeline."],
    ].map(([title, text]) => `<li><b>${esc(title)}.</b> ${esc(text)}</li>`).join("");

    if (result) {
      const totals = strategyTotals(result);
      const winner = totals.length ? [...totals].sort((a, b) => b.hits - a.hits || a.garbage - b.garbage)[0] : null;
      const rewrite = result.variants.find((item) => item.strategy === "structural" && item.variant === "rewrite");
      const hybrid = result.variants.find((item) => item.strategy === "structural" && item.variant === "hybrid");
      $("#best-list").innerHTML = [
        `Лучший вариант: ${VARIANT_LABELS[best.variant]} на ${best.strategy} — ${best.retrieval_hits}/10 при мусоре ${fmt2(best.avg_garbage)}.`,
        winner ? `По сумме четырёх вариантов выиграл ${winner.strategy}: ${winner.hits} hits против ${totals.find((item) => item.strategy !== winner.strategy)?.hits ?? "—"}.` : "",
        rewrite && hybrid ? `Rewrite на structural: ${rewrite.retrieval_hits}/10 против ${hybrid.retrieval_hits}/10 у hybrid без rewrite.` : "",
        `Фильтрация сократила контекст: ${result.variants[0]?.avg_context ?? "—"} чанков в среднем вместо top-5.`,
      ].filter(Boolean).map((text) => `<li>${esc(text)}</li>`).join("");
    } else {
      $("#best-list").innerHTML = `<li>Сохранённого бенчмарка нет. Откройте «Сравнение» и запустите прогон.</li>`;
    }
  }

  function renderQuestions() {
    $("#questions-count").textContent = `${state.questions.length} вопросов`;
    $("#questions-table tbody").innerHTML = state.questions.map((question) => `
      <tr>
        <td class="mono">${esc(question.id)}</td>
        <td><strong>${esc(question.question)}</strong></td>
        <td>${esc(question.expected)}</td>
        <td><span class="format-tag markdown">${esc(question.expected_source.replace("documents/", ""))}</span></td>
        <td><span class="flag ${question.exact ? "bad" : "good"}">${question.exact ? "exact" : "semantic"}</span></td>
        <td><button class="tiny-button" data-search-question="${esc(question.id)}">Искать →</button></td>
      </tr>`).join("");
    $$("[data-search-question]").forEach((button) => {
      button.addEventListener("click", () => {
        const question = state.questions.find((item) => item.id === button.dataset.searchQuestion);
        if (!question) return;
        $("#search-q").value = question.question;
        setView("search");
        runSearch();
      });
    });
  }

  function variantSort(left, right) {
    const order = { vector: 0, filter: 1, hybrid: 2, rewrite: 3 };
    return (order[left.variant] ?? 9) - (order[right.variant] ?? 9);
  }

  function renderBenchmark() {
    const result = state.benchmark;
    $("#bench-saved-at").textContent = result
      ? `прогон: ${new Date(result.created_at).toLocaleString("ru-RU")}`
      : "прогона нет";
    if (!result) {
      $("#bench-metrics").innerHTML = "";
      $("#bench-table tbody").innerHTML = `<tr><td colspan="8"><div class="empty-state"><div class="empty-icon">⇄</div><p>Бенчмарка нет. Нажмите «Прогнать заново».</p></div></td></tr>`;
      $("#bench-strategy-totals").innerHTML = `<p class="form-note">Нет данных.</p>`;
      $("#bench-rewrites").innerHTML = `<p class="form-note">Нет данных.</p>`;
      $("#bench-detail").innerHTML = "";
      return;
    }
    const best = bestMetrics();
    const vectorStructural = result.variants.find((item) => item.strategy === "structural" && item.variant === "vector");
    const hybridStructural = result.variants.find((item) => item.strategy === "structural" && item.variant === "hybrid");
    const rewriteStructural = result.variants.find((item) => item.strategy === "structural" && item.variant === "rewrite");
    $("#bench-metrics").innerHTML = [
      { cls: "", label: "Лучший hits", value: `${best.retrieval_hits}<small>/10</small>`, note: `${VARIANT_LABELS[best.variant]} · ${best.strategy}` },
      { cls: "purple", label: "Structural: vector", value: `${vectorStructural?.retrieval_hits ?? "—"}<small>/10</small>`, note: `мусор ${fmt2(vectorStructural?.avg_garbage ?? 0)}` },
      { cls: "blue", label: "Structural: hybrid", value: `${hybridStructural?.retrieval_hits ?? "—"}<small>/10</small>`, note: `мусор ${fmt2(hybridStructural?.avg_garbage ?? 0)}` },
      { cls: "amber", label: "Structural: rewrite", value: `${rewriteStructural?.retrieval_hits ?? "—"}<small>/10</small>`, note: `мусор ${fmt2(rewriteStructural?.avg_garbage ?? 0)}` },
    ].map((item) => `
      <article class="metric-card ${item.cls}">
        <div class="metric-label">${esc(item.label)}</div>
        <div class="metric-value">${item.value}</div>
        <div class="metric-note">${esc(item.note)}</div>
      </article>`).join("");

    const sorted = [...result.variants].sort((left, right) =>
      left.strategy.localeCompare(right.strategy) || variantSort(left, right)
    );
    $("#bench-table tbody").innerHTML = sorted.map((metrics, index) => {
      const selected = metrics.strategy === state.selected.strategy && metrics.variant === state.selected.variant;
      const cls = metrics.retrieval_hits === best.retrieval_hits && metrics.total_garbage === best.total_garbage ? "flag good" : "";
      return `<tr data-metric="${index}" style="cursor:pointer;${selected ? "background:rgba(99,230,190,.06)" : ""}">
        <td><span class="format-tag ${metrics.strategy === "structural" ? "text" : "rust"}">${esc(metrics.strategy)}</span></td>
        <td><strong>${esc(VARIANT_LABELS[metrics.variant])}</strong>${selected ? ` <span class="${cls || "flag"}">выбрано</span>` : ""}</td>
        <td class="num"><b>${metrics.retrieval_hits}/10</b></td>
        <td class="num">${fmt2(metrics.avg_garbage)}</td>
        <td class="num">${fmt1(metrics.avg_context)}</td>
        <td class="num">${fmt(metrics.filtered_out)}</td>
        <td class="num">${fmt(metrics.avg_latency_ms)}</td>
        <td><button class="tiny-button">Детали →</button></td>
      </tr>`;
    }).join("");
    $$("[data-metric]").forEach((tr) => {
      tr.addEventListener("click", () => {
        const metrics = sorted[Number(tr.dataset.metric)];
        state.selected = { strategy: metrics.strategy, variant: metrics.variant };
        state.detailRow = null;
        renderBenchmark();
        $("#bench-detail").scrollIntoView({ behavior: "smooth", block: "start" });
      });
    });

    const totals = strategyTotals(result);
    $("#bench-strategy-totals").innerHTML = `<div class="api-card" style="min-width:0">
      ${totals.map((item) => `<div class="api-row"><span>${esc(item.strategy)} · ${item.variants} варианта</span><b>${item.hits} hits · мусор ${item.garbage}</b></div>`).join("")}
    </div><p class="form-note">Сумма hits по четырём вариантам. Меньше мусора — лучше контекст.</p>`;

    $("#bench-rewrites").innerHTML = result.rewrites.map((pair) => `
      <div class="example-card" style="margin-bottom:8px">
        <div class="example-head"><div><div class="example-title">${esc(pair.id)} · ${esc(truncate(pair.original, 90))}</div><div class="example-section">rewrite → ${esc(truncate(pair.rewritten, 150))}</div></div>${pair.error ? `<span class="flag bad">fallback</span>` : `<span class="flag good">LLM</span>`}</div>
      </div>`).join("");

    renderMatrix(sorted);
  }

  function renderMatrix(sorted) {
    const metrics = state.benchmark?.variants.find((item) => item.strategy === state.selected.strategy && item.variant === state.selected.variant);
    if (!metrics) { $("#bench-detail").innerHTML = ""; return; }
    $("#matrix-note").textContent = `${VARIANT_LABELS[metrics.variant]} · ${metrics.strategy} · ${metrics.retrieval_hits}/10`;
    $("#bench-detail").innerHTML = `
      <div class="panel">
        <div class="table-wrap" style="max-height:none">
          <table class="data-table">
            <thead><tr><th>#</th><th>Вопрос</th><th>Источник</th><th>Поиск</th><th class="num">Мусор</th><th class="num">Контекст</th><th></th></tr></thead>
            <tbody>${metrics.rows.map((row, index) => `
              <tr data-question="${index}" style="cursor:pointer">
                <td class="mono">${esc(row.id)}</td>
                <td>${esc(row.question)}<span class="doc-source">${row.exact ? "exact" : "semantic"} · ${esc(truncate(row.query_used, 70))}</span></td>
                <td><span class="format-tag markdown">${esc(row.expected_source.replace("documents/", ""))}</span></td>
                <td>${row.retrieval_hit ? `<span class="flag good">rank ${row.retrieval_rank}</span>` : `<span class="flag bad">не найден</span>`}</td>
                <td class="num">${row.garbage}</td>
                <td class="num">${row.context_size}</td>
                <td><button class="tiny-button">Чанки →</button></td>
              </tr>`).join("")}</tbody>
          </table>
        </div>
      </div>
      <div id="matrix-row-detail" style="margin-top:12px"></div>`;
    $$("[data-question]").forEach((tr) => {
      tr.addEventListener("click", () => {
        const row = metrics.rows[Number(tr.dataset.question)];
        renderMatrixRow(row);
      });
    });
  }

  function renderMatrixRow(row) {
    $("#matrix-row-detail").innerHTML = `
      <article class="panel">
        <div class="panel-head"><div><span class="kicker">${esc(row.id)} · ${esc(row.expected_source)}</span><h3>${esc(row.question)}</h3></div>${row.retrieval_hit ? `<span class="status-chip ok">rank ${row.retrieval_rank}</span>` : `<span class="status-chip err">промах</span>`}</div>
        <div style="padding:0 18px 14px"><p class="section-sub"><b>Ожидание:</b> ${esc(row.expected)}</p><p class="section-sub"><b>Использованный запрос:</b> ${esc(row.query_used)}</p></div>
        <div class="sources"><h4>Контекст · ${row.results.length}</h4>
          ${row.results.map((item) => `
            <div class="source-card">
              <div class="source-num">${item.rank}</div>
              <div style="min-width:0">
                <div class="source-title">${esc(item.chunk.title)}</div>
                <div class="source-sub mono">${esc(item.chunk.chunk_id)} · ${esc(item.chunk.source)} · ${esc(item.chunk.section || "—")}</div>
                <div class="result-text">${esc(truncate(item.chunk.preview, 260))}</div>
              </div>
              <div class="score-box"><div class="score-value">${fmt2(item.final_score)}</div><span class="flag">${item.from_lexical ? "BM25" : "vector"}${item.from_vector && item.from_lexical ? "+" : ""}</span></div>
            </div>`).join("") || `<p class="form-note">Контекст пуст: всё отсечено порогом.</p>`}
        </div>
      </article>`;
  }

  function updateExamples() {
    $("#search-examples").innerHTML = EXAMPLES.map((example) => `<button type="button" class="chip">${esc(example)}</button>`).join("");
    $$("#search-examples .chip").forEach((button) => {
      button.addEventListener("click", () => {
        $("#search-q").value = button.textContent;
        runSearch();
      });
    });
  }

  function searchPayload() {
    return {
      query: $("#search-q").value.trim(),
      strategy: $("#search-strategy").value,
      variant: $("#search-variant").value,
      top_k_before: Number($("#search-before").value),
      top_k_after: Number($("#search-after").value),
      threshold: Number($("#search-threshold").value),
      rewrite: $("#search-rewrite").checked,
    };
  }

  async function runSearch() {
    const payload = searchPayload();
    if (!payload.query) { toast("Введите запрос", "err"); return; }
    $("#search-run").disabled = true;
    $("#search-results").innerHTML = `<div class="rag-loading"><div class="pulse-dot"></div><span>Ищу…</span></div>`;
    try {
      const data = await api("/api/retrieve", { method: "POST", body: payload });
      state.search.data = data;
      state.search.answer = null;
      renderSearch();
      renderSearchAnswer();
    } catch (error) {
      state.search.data = null;
      $("#search-results").innerHTML = `<div class="rag-error">${esc(error.message)}</div>`;
      $("#search-meta").textContent = "Ошибка поиска";
    } finally {
      $("#search-run").disabled = false;
    }
  }

  function renderSearch() {
    const data = state.search.data;
    if (!data) return;
    const result = data.retrieval;
    $("#search-meta").innerHTML = `
      <span class="badge ${result.rewritten ? "badge-mint" : ""}">${esc(VARIANT_LABELS[result.variant] || result.variant)}</span>
      <span class="badge">${esc(result.strategy)}</span>
      <span class="mono">кандидатов ${result.candidates_before} → после фильтра ${result.results.length} · отсечено ${result.filtered_out}</span>
      ${result.rewritten ? `<span class="badge">rewrite: ${esc(result.effective_query)}</span>` : ""}
      ${data.rewrite_error ? `<span class="flag bad">rewrite fallback: ${esc(data.rewrite_error)}</span>` : ""}
      <span class="muted">${data.latency_ms} ms</span>`;
    $("#search-results").innerHTML = result.results.map((item) => `
      <article class="result-card">
        <div class="result-rank">${item.rank}</div>
        <div>
          <div class="result-head">
            <div><div class="result-title">${esc(item.chunk.title)}</div><div class="result-sub mono">${esc(item.chunk.chunk_id)} · ${esc(item.chunk.source)} · ${esc(item.chunk.section || "—")}</div></div>
            <div class="score-box"><div class="score-value">${fmt2(item.final_score)}</div><div class="score-bar"><i style="width:${Math.min(100, item.final_score * 100)}%"></i></div></div>
          </div>
          <div class="result-text">${esc(truncate(item.chunk.preview, 380))}</div>
          <div class="result-foot">
            <div class="matched">
              <span>vector ${fmt2(item.vector_score)}${item.vector_rank ? ` #${item.vector_rank}` : ""}</span>
              <span>BM25 ${fmt2(item.lexical_score)}${item.lexical_rank ? ` #${item.lexical_rank}` : ""}</span>
              <span>coverage ${fmt2(item.coverage)}</span>
            </div>
            <div class="matched">${item.from_vector ? `<span>vector</span>` : ""}${item.from_lexical ? `<span>lexical</span>` : ""}${item.matched_terms.slice(0, 4).map((term) => `<span>${esc(term)}</span>`).join("")}</div>
          </div>
        </div>
      </article>`).join("") || `<div class="empty-state"><div class="empty-icon">∅</div><p>Все кандидаты ниже порога ${result.config.threshold}. Уменьшите порог или смените запрос.</p></div>`;
  }

  function renderSearchAnswer() {
    const panel = $("#search-answer");
    const data = state.search.data;
    if (!data) {
      panel.innerHTML = `<div class="panel-head"><div><span class="kicker">RAG-ответ</span><h3>По найденному контексту</h3></div></div><div class="empty-state" style="margin:0 18px 18px"><div class="empty-icon">✦</div><p>Сначала выполните поиск.</p></div>`;
      return;
    }
    const answer = state.search.answer;
    if (!answer) {
      panel.innerHTML = `<div class="panel-head"><div><span class="kicker">RAG-ответ</span><h3>${esc(VARIANT_LABELS[data.retrieval.variant])}</h3></div></div>
        <div class="rag-answer"><p class="section-sub">Найдено ${data.retrieval.results.length} чанков. Модель ответит только по ним.</p>
        <button class="button button-primary button-wide" id="search-answer-run">✦ Ответить по контексту</button>
        <p class="form-note">${data.retrieval.rewritten ? `Поисковый запрос: ${esc(data.retrieval.effective_query)}` : "Запрос уйдёт в модель как есть."}</p></div>`;
      $("#search-answer-run").addEventListener("click", runAnswer);
      return;
    }
    const sources = (answer.retrieval?.results || []).map((item) => `
      <div class="source-card"><div class="source-num">${item.rank}</div><div style="min-width:0"><div class="source-title">${esc(item.chunk.title)}</div><div class="source-sub mono">${esc(item.chunk.chunk_id)} · ${esc(item.chunk.source)} · ${esc(item.chunk.section || "—")}</div></div><div class="source-score">${fmt2(item.final_score)}</div></div>`).join("");
    panel.innerHTML = `<div class="panel-head"><div><span class="kicker">RAG-ответ</span><h3>${esc(truncate(answer.question, 110))}</h3></div><span class="status-chip ok">${esc(answer.model)}</span></div>
      <div class="rag-answer"><div class="answer-content">${formatAnswer(answer.answer)}</div>
      <div class="answer-meta"><span>retrieval <b>${answer.retrieval_ms} ms</b></span><span>LLM <b>${answer.latency_ms} ms</b></span><span>контекст <b>${answer.context_chunks}</b></span>${answer.usage?.total_tokens ? `<span>tokens <b>${answer.usage.total_tokens}</b></span>` : ""}</div></div>
      <div class="sources"><h4>Источники · ${answer.retrieval?.results?.length || 0}</h4>${sources}</div>`;
  }

  async function runAnswer() {
    const payload = searchPayload();
    const button = $("#search-answer-run");
    if (button) { button.disabled = true; button.textContent = "Думаю…"; }
    try {
      const data = await api("/api/ask", { method: "POST", body: payload });
      state.search.answer = data;
      renderSearchAnswer();
    } catch (error) {
      toast(error.message, "err");
      if (button) { button.disabled = false; button.textContent = "✦ Ответить по контексту"; }
    }
  }

  function formatAnswer(text) {
    return esc(text).replace(/\[(\d+)\]/g, '<span class="cite">[$1]</span>');
  }

  async function runBenchmark() {
    if (state.busy) return;
    state.busy = true;
    $("#bench-run").disabled = true;
    showBusy("Гибридный бенчмарк", "10 вопросов × 4 варианта × 2 индекса + rewrite");
    try {
      const data = await api("/api/benchmark", {
        method: "POST",
        body: {
          top_k_before: Number($("#bench-before").value),
          top_k_after: Number($("#bench-after").value),
          threshold: Number($("#bench-threshold").value),
        },
      });
      state.benchmark = data.benchmark;
      state.status = data.status;
      state.selected = { strategy: "fixed", variant: "filter" };
      state.detailRow = null;
      renderTop();
      renderOverview();
      renderBenchmark();
      const best = bestMetrics();
      toast("Бенчмарк завершён", "ok", `${best ? `${best.retrieval_hits}/10 · ${VARIANT_LABELS[best.variant]}` : ""} · ${Math.round(data.elapsed_ms / 1000)} с`);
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
    $("#search-run").addEventListener("click", runSearch);
    $("#search-q").addEventListener("keydown", (event) => {
      if (event.key === "Enter") { event.preventDefault(); runSearch(); }
    });
    $("#search-variant").addEventListener("change", () => {
      if ($("#search-variant").value === "rewrite") $("#search-rewrite").checked = true;
    });
    $("#bench-run").addEventListener("click", runBenchmark);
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
