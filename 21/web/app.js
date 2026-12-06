/* Day 21 — document indexing dashboard. Vanilla JS, no build step. */
(() => {
  "use strict";

  const $ = (selector, root = document) => root.querySelector(selector);
  const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));
  const nf = new Intl.NumberFormat("ru-RU");
  const nf1 = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 1 });
  const CIRCUMFERENCE = 2 * Math.PI * 50;

  const SEARCH_EXAMPLES = [
    "как маршрутизируются одинаковые имена инструментов MCP",
    "параллельные ветки пайплайна и сохранение отчёта",
    "интервал планировщика и фоновые задачи",
    "как считаются эмбеддинги и косинусная близость",
    "что происходит при отказе MCP-сервера",
    "как устроена нарезка документов на чанки",
  ];

  const RAG_EXAMPLES = [
    "Как устроен планировщик фоновых задач и где сохраняются результаты?",
    "Как маршрутизируются одинаковые имена инструментов на разных MCP-серверах?",
    "Опиши пайплайн из двух параллельных веток и шаг сохранения отчёта.",
    "Почему структурная нарезка сохраняет контекст лучше фиксированной?",
  ];

  const state = {
    view: "overview",
    status: null,
    report: null,
    corpus: null,
    chunk: {
      strategy: "structural",
      q: "",
      kind: "",
      problems: false,
      offset: 0,
      limit: 15,
      data: null,
      loading: false,
      reqId: 0,
    },
    search: {
      strategy: "structural",
      query: "",
      topk: 5,
      data: null,
      loading: false,
      reqId: 0,
    },
    rag: {
      strategy: "structural",
      topk: 5,
      data: null,
      error: null,
      loading: false,
    },
    tests: null,
    testsLoading: false,
    busy: false,
  };

  const VIEW_TITLES = {
    overview: "Обзор",
    indexing: "Индексация",
    chunks: "Чанки",
    search: "Поиск",
    rag: "RAG",
    tests: "Проверки",
  };

  // ── utils ──────────────────────────────────────────────────────────────
  const esc = (value) =>
    String(value ?? "").replace(/[&<>"']/g, (ch) => ({
      "&": "&amp;",
      "<": "&lt;",
      ">": "&gt;",
      '"': "&quot;",
      "'": "&#39;",
    }[ch]));

  const fmt = (value) => nf.format(Number(value) || 0);
  const fmt1 = (value) => nf1.format(Number(value) || 0);
  const fmtBytes = (value) => {
    const bytes = Number(value) || 0;
    if (bytes >= 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(2)} МБ`;
    if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} КБ`;
    return `${bytes} Б`;
  };
  const pct = (value, total) =>
    total ? `${((Number(value) || 0) / total * 100).toFixed(1)}%` : "—";
  const truncate = (value, limit = 420) => {
    const text = String(value ?? "");
    return text.length > limit ? `${text.slice(0, limit)}…` : text;
  };
  const debounce = (fn, wait = 280) => {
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
    setTimeout(() => node.remove(), 4600);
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

  function strategy(name) {
    return (state.report?.strategies || []).find((item) => item.strategy === name) || null;
  }

  // ── top-level data refresh ─────────────────────────────────────────────
  async function refreshAll() {
    const [status, reportData, corpusData] = await Promise.all([
      api("/api/status"),
      api("/api/report"),
      api("/api/corpus"),
    ]);
    state.status = status;
    state.report = reportData.report;
    state.corpus = corpusData;
    renderTop();
    renderOverview();
    renderIndexing();
    renderRagApiCard();
    updateChunkKindOptions();
    updateSearchExampleChips();
    updateRagExampleChips();
    clearGlobalError();
  }

  // ── navigation ─────────────────────────────────────────────────────────
  function setView(name, options = {}) {
    const next = VIEW_TITLES[name] ? name : "overview";
    state.view = next;
    $$(".view").forEach((view) => view.classList.toggle("active", view.id === `view-${next}`));
    $$(".nav-item").forEach((item) => item.classList.toggle("active", item.dataset.nav === next));
    const crumb = $("#crumb-current");
    if (crumb) crumb.textContent = VIEW_TITLES[next];
    if (!options.silentHash) {
      history.replaceState(null, "", `#${next}`);
    }
    if (next === "chunks" && !state.chunk.data && !state.chunk.loading) loadChunks();
    if (next === "tests" && !state.tests && !state.testsLoading) loadTests();
    if (next === "search") renderSearch();
    if (next === "rag") renderRag();
    if (next === "indexing") renderIndexing();
    if (next === "overview") renderOverview();
    window.scrollTo({ top: 0, behavior: "smooth" });
  }

  // ── render: top / sidebar ──────────────────────────────────────────────
  function renderTop() {
    const status = state.status;
    const report = state.report;
    if (!status || !report) return;
    const corpus = status.corpus;
    const docs = $("#top-docs");
    if (docs) {
      docs.innerHTML = `<span class="pill-dot"></span><span>${fmt(corpus.documents)} документов</span>`;
    }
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

  // ── render: overview ───────────────────────────────────────────────────
  function renderOverview() {
    const report = state.report;
    if (!report) return;
    const fixed = strategy("fixed");
    const structural = strategy("structural");
    if (!fixed || !structural) return;
    const summary = report.summary;
    const corpus = report.corpus;
    const totalChunks = fixed.stats.chunk_count + structural.stats.chunk_count;
    const contextless = fixed.stats.contextless + structural.stats.contextless;
    const totalContext = totalChunks - contextless;

    const metricHost = $("#overview-metrics");
    if (metricHost) {
      const reduction = fixed.stats.contextless > 0
        ? ((fixed.stats.contextless - structural.stats.contextless) / fixed.stats.contextless * 100)
        : 0;
      metricHost.innerHTML = `
        <article class="metric-card">
          <div class="metric-label">Корпус</div>
          <div class="metric-value">${fmt(corpus.documents)} <small>док.</small></div>
          <div class="metric-note">${fmt1(corpus.pages)} страниц · ${Object.keys(corpus.formats).length} формата</div>
        </article>
        <article class="metric-card purple">
          <div class="metric-label">Fixed chunks</div>
          <div class="metric-value">${fmt(fixed.stats.chunk_count)}</div>
          <div class="metric-note">avg ${fmt1(fixed.stats.avg_chars)} симв. · ${fmt(fixed.stats.sentence_splits)} разрывов предложений</div>
        </article>
        <article class="metric-card blue">
          <div class="metric-label">Structural chunks</div>
          <div class="metric-value">${fmt(structural.stats.chunk_count)}</div>
          <div class="metric-note">avg ${fmt1(structural.stats.avg_chars)} симв. · ${fmt(structural.stats.with_heading_context)} с контекстом</div>
        </article>
        <article class="metric-card amber">
          <div class="metric-label">Без контекста</div>
          <div class="metric-value">${fmt(fixed.stats.contextless)} <small>→</small> ${fmt(structural.stats.contextless)}</div>
          <div class="metric-note"><span class="good">−${Math.max(0, reduction).toFixed(0)}%</span> после структурной нарезки</div>
        </article>`;
    }

    const panelGrid = $("#hero-panel-grid");
    if (panelGrid) {
      panelGrid.innerHTML = `
        <div class="hero-stat"><span>Эмбеддинг</span><strong>${report.embedding.dimension}d · ${esc(report.embedding.model)}</strong></div>
        <div class="hero-stat"><span>Победитель</span><strong>${esc(summary.winner_label)}</strong></div>
        <div class="hero-stat"><span>Сборка</span><strong>${fmt(state.status?.build_ms || 0)} мс</strong></div>
        <div class="hero-stat"><span>Индекс</span><strong>${fmtBytes((fixed.index_bytes || 0) + (structural.index_bytes || 0))}</strong></div>`;
    }

    const ringChunks = $("#ring-chunks");
    if (ringChunks) {
      setRing(ringChunks, Math.min(1, totalChunks / 400));
      $(".ring-label strong", ringChunks).textContent = fmt(totalChunks);
      $(".ring-label span", ringChunks).textContent = "чанков";
    }
    const ringContext = $("#ring-context");
    if (ringContext) {
      const fraction = totalChunks ? totalContext / totalChunks : 0;
      setRing(ringContext, fraction);
      $(".ring-label strong", ringContext).textContent = `${Math.round(fraction * 100)}%`;
      $(".ring-label span", ringContext).textContent = "с контекстом";
    }

    const pipelineTotal = $("#pipeline-total");
    if (pipelineTotal) pipelineTotal.textContent = `${fmt(state.status?.build_ms || 0)} мс на весь пайплайн`;
    const pipeline = $("#pipeline-strip");
    if (pipeline) {
      pipeline.innerHTML = report.pipeline.map((stage, index) => `
        <div class="stage" title="${esc(stage.detail)}">
          <div class="stage-index">0${index + 1}</div>
          <div class="stage-name">${esc(stage.name.replace(/^\d+\.\s*/, ""))}</div>
          <div class="stage-detail">${esc(stage.detail)}</div>
          <div class="stage-ms">${stage.ms > 0 ? `${fmt(stage.ms)} ms` : "—"}</div>
        </div>`).join("");
    }

    renderCorpusTable(corpus);
    renderFindings(summary.findings);
    renderStrategyCards("#strategy-cards");
  }

  function renderCorpusTable(corpus) {
    const tbody = $("#corpus-table tbody");
    if (!tbody) return;
    const documents = state.corpus?.documents || corpus.per_document || [];
    tbody.innerHTML = documents.map((doc) => `
      <tr>
        <td>
          <span class="doc-title" title="${esc(doc.title)}">${esc(doc.title)}</span>
          <span class="doc-source">${esc(doc.source)}</span>
        </td>
        <td><span class="format-tag ${esc(doc.format)}">${esc(doc.format_label || doc.format)}</span></td>
        <td class="num">${fmt1(doc.pages)}</td>
        <td class="num">${fmt(doc.chars)}</td>
      </tr>`).join("");
    const formatLine = $("#corpus-format-line");
    if (formatLine) {
      formatLine.textContent = Object.entries(corpus.formats || {})
        .map(([name, count]) => `${name} ${count}`)
        .join(" · ");
    }
  }

  function renderFindings(findings = []) {
    const host = $("#findings-list");
    if (!host) return;
    host.innerHTML = findings.map((finding) => `<li>${esc(finding)}</li>`).join("");
  }

  function renderStrategyCards(selector) {
    const host = $(selector);
    if (!host || !state.report) return;
    host.innerHTML = (state.report.strategies || []).map((item) => strategyCard(item)).join("");
  }

  function strategyCard(item) {
    const structural = item.strategy === "structural";
    const stats = item.stats;
    const maxBucket = Math.max(...(stats.size_buckets || []).map((bucket) => bucket.count), 1);
    const bars = (stats.size_buckets || []).map((bucket) => `
      <div class="bar-row">
        <span>${esc(bucket.label)}</span>
        <span class="bar-track"><i class="bar-fill" style="width:${Math.round(bucket.count / maxBucket * 100)}%"></i></span>
        <strong>${fmt(bucket.count)}</strong>
      </div>`).join("");
    return `
      <article class="strategy-card ${structural ? "structural" : "fixed"}">
        <div class="strategy-card-top">
          <div>
            <span class="kicker">${structural ? "Структура" : "Baseline"}</span>
            <h3>${esc(item.label)}</h3>
          </div>
          <span class="strategy-tag">${structural ? "enhanced" : "fixed"}</span>
        </div>
        <p class="description">${esc(item.description)}</p>
        <div class="strategy-stats">
          <div class="strategy-stat"><span>чанков</span><strong>${fmt(stats.chunk_count)}</strong></div>
          <div class="strategy-stat"><span>avg</span><strong>${fmt1(stats.avg_chars)}</strong></div>
          <div class="strategy-stat"><span>max</span><strong>${fmt(stats.max_chars)}</strong></div>
          <div class="strategy-stat"><span>без контекста</span><strong>${fmt(stats.contextless)}</strong></div>
        </div>
        <div class="strategy-bars">${bars}</div>
        <div class="strategy-foot">
          <span class="mono">${esc(item.index_file.split("/").pop())} · ${fmtBytes(item.index_bytes)}</span>
          <button class="link-button" data-goto-strategy="${item.strategy}">${fmt(stats.chunk_count)} чанков →</button>
        </div>
      </article>`;
  }

  // ── render: indexing ──────────────────────────────────────────────────
  function renderIndexing() {
    if (!state.report) return;
    renderStrategyCards("#strategy-cards-detail");
    renderIndexFiles();
    renderComparison();
    renderExamples();
  }

  function renderIndexFiles() {
    const host = $("#index-files");
    if (!host || !state.report) return;
    const files = state.report.files || [];
    const totalBytes = files.reduce((sum, file) => sum + (file.bytes || 0), 0);
    const maxBytes = Math.max(...files.map((file) => file.bytes || 0), 1);
    host.innerHTML = files.map((file) => `
      <div class="file-card" title="${esc(file.path)}">
        <div class="file-card-top">
          <span class="file-name">${esc(file.name)}</span>
          <span class="badge ${file.strategy === "structural" ? "badge-mint" : ""}">${esc(file.strategy)}</span>
        </div>
        <div class="file-meta"><span>${fmt(file.chunks)} чанков</span><span>${fmtBytes(file.bytes)}</span></div>
        <div class="file-bar"><i style="width:${Math.round((file.bytes || 0) / maxBytes * 100)}%"></i></div>
      </div>`).join("") + `
      <div class="file-card">
        <div class="file-card-top">
          <span class="file-name">manifest.json</span>
          <span class="badge">meta</span>
        </div>
        <div class="file-meta"><span>${fmt(state.status?.chunks?.total || 0)} чанков</span><span>${fmtBytes(totalBytes)} total</span></div>
        <div class="file-bar"><i style="width:100%"></i></div>
      </div>`;
  }

  function formatMetric(value, unit) {
    if (unit === "байт") return fmtBytes(value);
    const number = Number(value) || 0;
    const formatted = Number.isInteger(number) ? fmt(number) : fmt1(number);
    return unit ? `${formatted} ${unit}` : formatted;
  }

  function renderComparison() {
    const tbody = $("#compare-body");
    if (!tbody || !state.report) return;
    tbody.innerHTML = state.report.comparison.map((row) => {
      const max = Math.max(Math.abs(row.fixed), Math.abs(row.structural), 1);
      const diff = (row.structural || 0) - (row.fixed || 0);
      const diffPct = row.fixed ? (diff / row.fixed) * 100 : (row.structural ? 100 : 0);
      const width = Math.min(100, Math.abs(diffPct));
      const fixedBest = row.better === "fixed";
      const structuralBest = row.better === "structural";
      const better = row.better === "none"
        ? `<span class="winner-badge none">—</span>`
        : `<span class="winner-badge ${row.better}">${row.better}</span>`;
      return `
        <tr title="${esc(row.note)}">
          <td>
            <span class="metric-name">${esc(row.label)}</span>
            <span class="metric-hint">${esc(row.note)}</span>
          </td>
          <td class="num ${fixedBest ? "best-cell fixed" : ""}"><span class="val-fixed">${formatMetric(row.fixed, row.unit)}</span></td>
          <td class="num ${structuralBest ? "best-cell" : ""}"><span class="val-structural">${formatMetric(row.structural, row.unit)}</span></td>
          <td>
            <div class="delta" title="Δ ${diffPct.toFixed(1)}%">
              <div class="delta-track"><i class="delta-fill" style="width:${width}%"></i></div>
              <span>${diffPct > 0 ? "+" : ""}${diffPct.toFixed(1)}%</span>
            </div>
          </td>
          <td>${better}</td>
        </tr>`;
    }).join("");
  }

  function renderExamples() {
    if (!state.report) return;
    const examples = state.report.examples;
    const fixedHost = $("#fixed-examples");
    const structuralHost = $("#structural-examples");
    if (fixedHost) {
      fixedHost.innerHTML = examples.fixed_problems.length
        ? examples.fixed_problems.map((example) => exampleCard(example, "fixed")).join("")
        : `<div class="empty-state"><p>Проблемных чанков не найдено.</p></div>`;
    }
    if (structuralHost) {
      const good = examples.structural_good.map((example) => exampleCard(example, "structural")).join("");
      const problems = examples.structural_problems.length
        ? `<div class="mini-head" style="margin-top:12px"><span class="dot dot-red"></span><h3>Остаточные разрывы</h3></div>` +
          examples.structural_problems.map((example) => exampleCard(example, "structural")).join("")
        : "";
      structuralHost.innerHTML = good + problems;
    }
  }

  function exampleCard(example, strategyName) {
    const flags = (example.flags || []).map((flag) => {
      const bad = /разрыв|без контекста|сверх лимита|мелкий/.test(flag);
      const good = /контекст сохранён|сигнатура/.test(flag);
      return `<span class="flag ${bad ? "bad" : good ? "good" : ""}">${esc(flag)}</span>`;
    }).join("");
    return `
      <article class="example-card">
        <div class="example-head">
          <div>
            <div class="example-title">${esc(example.title)}</div>
            <div class="example-section">${esc(example.section)} · ${fmt(example.chars)} симв.</div>
          </div>
          <button class="tiny-button" data-open-chunk="${esc(strategyName)}|${esc(example.chunk_id)}">открыть</button>
        </div>
        <div class="example-body">
          ${example.context_prefix ? `<div class="example-context">${esc(example.context_prefix)}</div>` : ""}
          <pre class="example-text">${esc(example.text)}</pre>
          <div class="flag-row">${flags}</div>
        </div>
      </article>`;
  }

  // ── render: chunks ────────────────────────────────────────────────────
  async function loadChunks() {
    if (!state.report) return;
    const requestId = ++state.chunk.reqId;
    state.chunk.loading = true;
    renderChunkList();
    const params = new URLSearchParams({
      strategy: state.chunk.strategy,
      offset: String(state.chunk.offset),
      limit: String(state.chunk.limit),
    });
    if (state.chunk.q) params.set("q", state.chunk.q);
    if (state.chunk.kind) params.set("kind", state.chunk.kind);
    if (state.chunk.problems) params.set("problems", "1");
    try {
      const data = await api(`/api/chunks?${params.toString()}`);
      if (requestId !== state.chunk.reqId) return;
      state.chunk.data = data;
      state.chunk.loading = false;
      updateChunkKindOptions();
      renderChunkList();
    } catch (error) {
      if (requestId !== state.chunk.reqId) return;
      state.chunk.loading = false;
      state.chunk.data = null;
      renderChunkList(error.message);
    }
  }

  function renderChunkStats() {
    const host = $("#chunk-stats");
    if (!host) return;
    const data = state.chunk.data;
    const stats = data?.stats || strategy(state.chunk.strategy)?.stats;
    if (!stats) {
      host.innerHTML = "";
      return;
    }
    host.innerHTML = `
      <span class="badge badge-mint">${fmt(stats.chunk_count)} чанков</span>
      <span class="badge">avg ${fmt1(stats.avg_chars)} симв.</span>
      <span class="badge">${fmt(stats.contextless)} без контекста</span>
      <span class="badge">${fmt(stats.chunks_breaking_anything)} с разрывами</span>`;
  }

  function updateChunkKindOptions() {
    const select = $("#chunk-kind");
    if (!select) return;
    const stats = state.chunk.data?.stats || strategy(state.chunk.strategy)?.stats;
    const kinds = stats?.kinds || {};
    const current = select.value;
    select.innerHTML = `<option value="">все типы</option>` + Object.entries(kinds)
      .map(([kind, count]) => `<option value="${esc(kind)}">${esc(kind)} · ${fmt(count)}</option>`)
      .join("");
    if (current && Object.prototype.hasOwnProperty.call(kinds, current)) select.value = current;
  }

  function renderChunkList(errorMessage = "") {
    renderChunkStats();
    const host = $("#chunk-list");
    const pagination = $("#chunk-pagination");
    if (!host) return;
    if (errorMessage) {
      host.innerHTML = `<div class="empty-state"><p>Ошибка: ${esc(errorMessage)}</p></div>`;
      if (pagination) pagination.hidden = true;
      return;
    }
    if (state.chunk.loading) {
      host.innerHTML = `<div class="empty-state"><div class="spinner" style="margin:0 auto 10px"></div><p>Загружаем чанки…</p></div>`;
      if (pagination) pagination.hidden = true;
      return;
    }
    const data = state.chunk.data;
    if (!data) {
      host.innerHTML = `<div class="empty-state"><p>Откройте вкладку «Чанки», чтобы загрузить индекс.</p></div>`;
      if (pagination) pagination.hidden = true;
      return;
    }
    if (!data.items.length) {
      host.innerHTML = `<div class="empty-state"><div class="empty-icon">▤</div><p>По фильтру ничего не найдено. Сбросьте запрос или отключите «только проблемные».</p></div>`;
      if (pagination) pagination.hidden = true;
      return;
    }
    host.innerHTML = data.items.map(chunkCard).join("");
    if (pagination) {
      pagination.hidden = false;
      const page = Math.floor(data.offset / data.limit) + 1;
      const pages = Math.max(1, Math.ceil(data.total / data.limit));
      $("#chunk-page-info").textContent = `стр. ${page} из ${pages} · ${fmt(data.total)} найдено`;
      $("#chunk-prev").disabled = data.offset <= 0;
      $("#chunk-next").disabled = data.offset + data.limit >= data.total;
    }
  }

  function chunkCard(item) {
    const negative = (item.flags || []).some((flag) => /разрыв|без контекста|сверх лимита|мелкий/.test(flag)) || item.is_contextless;
    const flags = (item.flags || []).length
      ? item.flags.map((flag) => {
        const bad = /разрыв|без контекста|сверх лимита|мелкий/.test(flag);
        const good = /контекст|сигнатура|без разрывов/.test(flag);
        return `<span class="flag ${bad ? "bad" : good ? "good" : ""}">${esc(flag)}</span>`;
      }).join("")
      : `<span class="flag good">без разрывов</span>`;
    const bars = (item.embedding_preview || []).map((value) => {
      const height = Math.max(2, Math.min(14, 2 + Math.abs(value) * 11));
      return `<i class="${value < 0 ? "neg" : ""}" style="height:${height}px"></i>`;
    }).join("");
    return `
      <article class="chunk-card ${negative ? "problem" : ""}" id="chunk-${esc(item.chunk_id)}">
        <div class="chunk-head">
          <div>
            <div class="chunk-id">${esc(item.chunk_id)}</div>
            <div class="chunk-title">${esc(item.title)}</div>
            <div class="chunk-sub">${esc(item.section)} · ${esc(item.source)}</div>
          </div>
          <div class="chunk-head-right">
            <span class="kind-badge ${esc(item.kind)}">${esc(item.kind)}</span>
            <span class="badge">${fmt(item.chars)} симв.</span>
          </div>
        </div>
        <div class="chunk-flags">${flags}</div>
        ${item.context_prefix ? `<div class="chunk-context">${esc(item.context_prefix)}</div>` : ""}
        <pre class="chunk-text" data-chunk-text>${esc(item.text)}</pre>
        <div class="chunk-foot">
          <div class="chunk-meta">
            <span><b>${fmt(item.estimated_tokens)}</b> tok</span>
            <span><b>${fmt(item.start)}–${fmt(item.end)}</b> bytes</span>
            <span>L2 <b>${fmt1(item.embedding_norm)}</b></span>
            <span class="embedding-mini" title="Превью эмбеддинга, 28 из 384 измерений">${bars}</span>
          </div>
          <div class="chunk-actions">
            <button class="tiny-button" data-expand-text>показать</button>
            <button class="tiny-button" data-copy-text="${esc(item.chunk_id)}">копировать</button>
          </div>
        </div>
      </article>`;
  }

  // ── render: search ────────────────────────────────────────────────────
  function updateSearchExampleChips() {
    const host = $("#search-examples");
    if (!host) return;
    host.innerHTML = SEARCH_EXAMPLES.map((example) =>
      `<button class="chip" type="button" data-search-example="${esc(example)}">${esc(example)}</button>`
    ).join("");
  }

  function renderSearch() {
    updateSearchStrategyUi();
    const meta = $("#search-meta");
    const results = $("#search-results");
    if (!results) return;
    if (state.search.loading) {
      if (meta) meta.textContent = "Ищем по индексу…";
      results.innerHTML = `<div class="empty-state"><div class="spinner" style="margin:0 auto 10px"></div><p>Считаем косинусную близость…</p></div>`;
      return;
    }
    if (!state.search.data) {
      if (meta) meta.textContent = "";
      results.innerHTML = `<div class="empty-state"><div class="empty-icon">⌕</div><p>Введите запрос или выберите пример. Поиск работает без DeepSeek API.</p></div>`;
      return;
    }
    const data = state.search.data;
    if (meta) {
      meta.innerHTML = `${fmt(data.results.length)} результатов · ${fmt(data.latency_ms)} мс · <span class="mono">${esc(data.strategy)}</span> · top-${fmt(data.top_k)}`;
    }
    if (!data.results.length) {
      results.innerHTML = `<div class="empty-state"><div class="empty-icon">⌕</div><p>Ничего не найдено. Попробуйте другой запрос.</p></div>`;
      return;
    }
    results.innerHTML = data.results.map((result) => searchResultCard(result, data.strategy)).join("");
  }

  function searchResultCard(result, strategyName) {
    const chunk = result.chunk;
    const score = Math.max(0, Math.min(1, result.score || 0));
    const matched = (result.matched_terms || []).map((term) => `<span>${esc(term)}</span>`).join("");
    return `
      <article class="result-card">
        <div class="result-rank">#${result.rank}</div>
        <div>
          <div class="result-head">
            <div>
              <div class="result-title">${esc(chunk.title)}</div>
              <div class="result-sub">${esc(chunk.chunk_id)} · ${esc(chunk.section)} · ${esc(chunk.source)}</div>
            </div>
            <div class="score-box">
              <div class="score-value">${Number(result.score).toFixed(3)}</div>
              <div class="score-bar"><i style="width:${Math.round(score * 100)}%"></i></div>
            </div>
          </div>
          ${chunk.context_prefix ? `<div class="chunk-context" style="margin:9px 0 0">${esc(chunk.context_prefix)}</div>` : ""}
          <div class="result-text">${esc(truncate(chunk.text, 520))}</div>
          <div class="result-foot">
            <div class="matched">${matched || `<span>совпадение по вектору</span>`}</div>
            <div class="chunk-actions">
              <span class="badge">${esc(chunk.kind)} · ${fmt(chunk.chars)} симв.</span>
              <button class="tiny-button" data-open-chunk="${esc(strategyName)}|${esc(chunk.chunk_id)}">открыть чанк</button>
            </div>
          </div>
        </div>
      </article>`;
  }

  async function runSearch() {
    const input = $("#search-query");
    const query = (input?.value || "").trim();
    if (!query) {
      toast("Введите поисковый запрос", "err");
      input?.focus();
      return;
    }
    state.search.query = query;
    state.search.loading = true;
    renderSearch();
    const requestId = ++state.search.reqId;
    try {
      const data = await api("/api/search", {
        method: "POST",
        body: { strategy: state.search.strategy, query, top_k: state.search.topk },
      });
      if (requestId !== state.search.reqId) return;
      state.search.loading = false;
      state.search.data = data;
      renderSearch();
    } catch (error) {
      if (requestId !== state.search.reqId) return;
      state.search.loading = false;
      state.search.data = null;
      renderSearch();
      showGlobalError(`Поиск: ${error.message}`);
    }
  }

  function updateSearchStrategyUi() {
    $$("#search-strategy button").forEach((button) =>
      button.classList.toggle("active", button.dataset.strategy === state.search.strategy));
  }

  // ── render: RAG ───────────────────────────────────────────────────────
  function updateRagExampleChips() {
    const host = $("#rag-examples");
    if (!host) return;
    host.innerHTML = RAG_EXAMPLES.map((example) =>
      `<button class="chip" type="button" data-rag-example="${esc(example)}">${esc(truncate(example, 60))}</button>`
    ).join("");
  }

  function renderRagApiCard() {
    const host = $("#api-card");
    if (!host || !state.status) return;
    const deepseek = state.status.deepseek || {};
    host.innerHTML = `
      <div class="api-row"><span>Статус</span><b>${deepseek.configured ? "ключ найден" : "ключ не задан"}</b></div>
      <div class="api-row"><span>Модель</span><b class="mono">${esc(deepseek.model || "—")}</b></div>
      <div class="api-row"><span>Endpoint</span><b class="mono">${esc((deepseek.base_url || "").replace(/^https?:\/\//, ""))}</b></div>`;
  }

  function renderRag() {
    updateRagStrategyUi();
    renderRagApiCard();
    const answer = $("#rag-answer");
    const sources = $("#rag-sources");
    const chip = $("#rag-status-chip");
    if (!answer) return;
    if (state.rag.loading) {
      if (chip) { chip.className = "status-chip"; chip.textContent = "запрос…"; }
      answer.innerHTML = `<div class="rag-loading"><span class="pulse-dot"></span><span>Поиск по индексу → сборка контекста → DeepSeek…</span></div>`;
      if (sources) sources.innerHTML = "";
      return;
    }
    if (state.rag.error) {
      const error = state.rag.error;
      if (chip) { chip.className = "status-chip err"; chip.textContent = error.status === 503 ? "нет ключа" : "ошибка"; }
      answer.innerHTML = `
        <div class="rag-error">
          <strong>${esc(error.message)}</strong>
          ${error.data?.hint ? `<div style="margin-top:7px">${esc(error.data.hint)}</div>` : ""}
          ${error.status === 503 ? `<code>export DEEPSEEK_API_KEY=...</code>` : ""}
        </div>`;
      renderRagSources(sources, error.data?.sources || []);
      return;
    }
    if (!state.rag.data) {
      if (chip) { chip.className = "status-chip"; chip.textContent = "ожидание"; }
      answer.innerHTML = `<div class="empty-state"><div class="empty-icon">✦</div><p>Задайте вопрос. Ответ появится вместе со списком источников и оценками сходства.</p></div>`;
      if (sources) sources.innerHTML = "";
      return;
    }
    const data = state.rag.data;
    if (chip) { chip.className = "status-chip ok"; chip.textContent = "DeepSeek ответил"; }
    let html = esc(data.answer)
      .replace(/\*\*(.+?)\*\*/g, "<strong>$1</strong>")
      .replace(/\[(\d+)\]/g, `<span class="cite">[$1]</span>`)
      .replace(/^\- /gm, "• ");
    answer.innerHTML = `<div class="answer-content">${html}</div>
      <div class="answer-meta">
        <span>retrieval <b>${fmt(data.retrieval_ms)} ms</b></span>
        <span>LLM <b>${fmt(data.latency_ms)} ms</b></span>
        <span>model <b>${esc(data.model)}</b></span>
        <span>context <b>${fmt(data.context_chunks)}</b></span>
        ${data.usage?.total_tokens ? `<span>tokens <b>${fmt(data.usage.total_tokens)}</b></span>` : ""}
      </div>`;
    renderRagSources(sources, data.sources || []);
  }

  function renderRagSources(host, sources) {
    if (!host) return;
    if (!sources.length) {
      host.innerHTML = "";
      return;
    }
    host.innerHTML = `<div class="sources"><h4>Источники</h4>${sources.map((source) => {
      const chunk = source.chunk;
      return `
        <div class="source-card">
          <span class="source-num">${source.rank}</span>
          <div>
            <div class="source-title">${esc(chunk.title)}</div>
            <div class="source-sub">${esc(chunk.section)} · ${esc(chunk.source)} · ${esc(chunk.chunk_id)}</div>
          </div>
          <div class="source-score">${Number(source.score).toFixed(3)}</div>
          <button class="tiny-button" data-open-chunk="${esc(chunk.strategy)}|${esc(chunk.chunk_id)}">открыть</button>
        </div>`;
    }).join("")}</div>`;
  }

  async function runAsk() {
    const input = $("#rag-query");
    const query = (input?.value || "").trim();
    if (!query) {
      toast("Напишите вопрос для RAG", "err");
      input?.focus();
      return;
    }
    state.rag.loading = true;
    state.rag.error = null;
    state.rag.data = null;
    renderRag();
    const submit = $("#rag-submit");
    if (submit) submit.disabled = true;
    try {
      const data = await api("/api/ask", {
        method: "POST",
        body: { strategy: state.rag.strategy, query, top_k: state.rag.topk },
      });
      state.rag.data = data;
      state.rag.loading = false;
      renderRag();
      toast("RAG-ответ получен", "ok", `${fmt(data.latency_ms)} ms · ${data.context_chunks} источников`);
    } catch (error) {
      state.rag.loading = false;
      state.rag.error = error;
      renderRag();
      if (error.status !== 503) toast("RAG-запрос не удался", "err", error.message);
    } finally {
      if (submit) submit.disabled = false;
    }
  }

  function updateRagStrategyUi() {
    $$("#rag-strategy button").forEach((button) =>
      button.classList.toggle("active", button.dataset.strategy === state.rag.strategy));
  }

  // ── render: tests ─────────────────────────────────────────────────────
  async function loadTests() {
    state.testsLoading = true;
    renderTests();
    try {
      const data = await api("/api/tests");
      state.tests = data.checks;
      state.testsLoading = false;
      renderTests();
    } catch (error) {
      state.testsLoading = false;
      state.tests = null;
      renderTests();
      showGlobalError(`Проверки: ${error.message}`);
    }
  }

  function renderTests() {
    const summary = $("#test-summary");
    const list = $("#check-list");
    if (!summary || !list) return;
    if (state.testsLoading) {
      summary.innerHTML = `<div class="empty-state" style="grid-column:1/-1"><div class="spinner" style="margin:0 auto 10px"></div><p>Выполняем проверки индекса…</p></div>`;
      list.innerHTML = "";
      return;
    }
    const run = state.tests;
    if (!run) {
      summary.innerHTML = `<div class="empty-state" style="grid-column:1/-1"><p>Нажмите «Прогнать проверки», чтобы выполнить их прямо в браузере.</p></div>`;
      list.innerHTML = "";
      return;
    }
    const fraction = run.total ? run.passed / run.total : 0;
    summary.innerHTML = `
      <div class="test-ring">
        <div class="ring">
          <svg viewBox="0 0 120 120"><circle class="ring-bg" cx="60" cy="60" r="50"></circle><circle class="ring-fg" cx="60" cy="60" r="50"></circle></svg>
          <div class="ring-label"><strong>${Math.round(fraction * 100)}%</strong><span>passed</span></div>
        </div>
        <div>
          <div class="kicker">${run.failed === 0 ? "Всё зелёное" : "Есть замечания"}</div>
          <h3 style="margin:4px 0 0">${run.passed} из ${run.total} проверок</h3>
          <div class="muted" style="margin-top:3px">${fmt(run.duration_ms)} ms · ${esc(new Date(run.ran_at).toLocaleTimeString("ru-RU"))}</div>
        </div>
      </div>
      <div class="test-counters">
        <div class="test-counter pass"><span>passed</span><strong>${run.passed}</strong></div>
        <div class="test-counter fail"><span>failed</span><strong>${run.failed}</strong></div>
        <div class="test-counter warn"><span>warn</span><strong>${run.warned}</strong></div>
      </div>`;
    setRing($(".ring", summary), fraction);
    list.innerHTML = run.results.map((result) => {
      const icon = result.status === "pass" ? "✓" : result.status === "warn" ? "!" : "✕";
      return `
        <div class="check-row ${result.status}">
          <div class="check-icon">${icon}</div>
          <div>
            <div class="check-title">${esc(result.title)}</div>
            <div class="check-detail">${esc(result.detail)}</div>
          </div>
          <div class="check-ms">${result.ms > 0 ? `${fmt(result.ms)} ms` : "—"}</div>
        </div>`;
    }).join("");
  }

  // ── reindex ───────────────────────────────────────────────────────────
  async function reindex() {
    if (state.busy) return;
    state.busy = true;
    const buttons = ["#reindex-top", "#reindex-main"].map((selector) => $(selector)).filter(Boolean);
    buttons.forEach((button) => { button.disabled = true; });
    const steps = [
      ["Загрузка корпуса", "Markdown, Rust, TXT, PDF → plain text"],
      ["Fixed chunking", "окна по 1200 символов с перекрытием"],
      ["Эмбеддинги fixed", "hashed TF-IDF · 384 измерения"],
      ["Structural chunking", "заголовки, разделы, top-level функции"],
      ["Эмбеддинги structural", "контекстный префикс входит в вектор"],
      ["Сохранение индексов", "index/fixed.json + index/structural.json"],
    ];
    let step = 0;
    showBusy(steps[0][0], steps[0][1]);
    const timer = setInterval(() => {
      step = Math.min(step + 1, steps.length - 1);
      $("#busy-title").textContent = steps[step][0];
      $("#busy-detail").textContent = steps[step][1];
    }, 260);
    try {
      const data = await api("/api/reindex", { method: "POST", body: {} });
      clearInterval(timer);
      state.status = data.status;
      state.report = data.report;
      state.chunk.data = null;
      state.chunk.offset = 0;
      state.search.data = null;
      state.rag.data = null;
      state.rag.error = null;
      state.tests = null;
      hideBusy();
      state.busy = false;
      buttons.forEach((button) => { button.disabled = false; });
      renderTop();
      renderOverview();
      renderIndexing();
      renderRagApiCard();
      updateChunkKindOptions();
      renderChunkList();
      renderSearch();
      renderTests();
      if (state.view === "chunks") loadChunks();
      if (state.view === "tests") loadTests();
      toast("Индекс пересобран", "ok", `${fmt(data.elapsed_ms)} ms · fixed ${fmt(data.report.strategies[0].stats.chunk_count)} + structural ${fmt(data.report.strategies[1].stats.chunk_count)}`);
    } catch (error) {
      clearInterval(timer);
      hideBusy();
      state.busy = false;
      buttons.forEach((button) => { button.disabled = false; });
      toast("Не удалось пересобрать индекс", "err", error.message);
      showGlobalError(`Пересборка: ${error.message}`);
    }
  }

  // ── chunk helpers ─────────────────────────────────────────────────────
  function jumpToChunk(strategyName, chunkId) {
    state.chunk.strategy = strategyName === "fixed" ? "fixed" : "structural";
    state.chunk.q = chunkId;
    state.chunk.kind = "";
    state.chunk.problems = false;
    state.chunk.offset = 0;
    state.chunk.data = null;
    const query = $("#chunk-q");
    if (query) query.value = chunkId;
    const kind = $("#chunk-kind");
    if (kind) kind.value = "";
    const problems = $("#chunk-problems");
    if (problems) problems.checked = false;
    updateChunkStrategyUi();
    setView("chunks");
    loadChunks();
  }

  function updateChunkStrategyUi() {
    $$("#chunk-strategy button").forEach((button) =>
      button.classList.toggle("active", button.dataset.strategy === state.chunk.strategy));
  }

  async function copyText(text) {
    try {
      await navigator.clipboard.writeText(text);
      toast("Скопировано в буфер", "ok");
    } catch {
      toast("Браузер не разрешил копирование", "err");
    }
  }

  // ── events ────────────────────────────────────────────────────────────
  function bind() {
    document.addEventListener("click", (event) => {
      const nav = event.target.closest("[data-nav]");
      if (nav) {
        event.preventDefault();
        setView(nav.dataset.nav);
        return;
      }
      const goto = event.target.closest("[data-goto-strategy]");
      if (goto) {
        state.chunk.strategy = goto.dataset.gotoStrategy === "fixed" ? "fixed" : "structural";
        state.chunk.offset = 0;
        state.chunk.data = null;
        updateChunkStrategyUi();
        setView("chunks");
        return;
      }
      const open = event.target.closest("[data-open-chunk]");
      if (open) {
        const [strategyName, chunkId] = open.dataset.openChunk.split("|");
        jumpToChunk(strategyName, chunkId);
        return;
      }
      const searchExample = event.target.closest("[data-search-example]");
      if (searchExample) {
        $("#search-query").value = searchExample.dataset.searchExample;
        state.search.query = searchExample.dataset.searchExample;
        runSearch();
        return;
      }
      const ragExample = event.target.closest("[data-rag-example]");
      if (ragExample) {
        $("#rag-query").value = ragExample.dataset.ragExample;
        runAsk();
        return;
      }
      const expand = event.target.closest("[data-expand-text]");
      if (expand) {
        const card = expand.closest(".chunk-card");
        const text = $("[data-chunk-text]", card);
        if (text) {
          text.classList.toggle("expanded");
          expand.textContent = text.classList.contains("expanded") ? "свернуть" : "показать";
        }
        return;
      }
      const copy = event.target.closest("[data-copy-text]");
      if (copy) {
        const card = copy.closest(".chunk-card");
        const text = $("[data-chunk-text]", card);
        if (text) copyText(text.textContent);
        return;
      }
    });

    $$("#chunk-strategy button").forEach((button) => button.addEventListener("click", () => {
      state.chunk.strategy = button.dataset.strategy;
      state.chunk.offset = 0;
      state.chunk.data = null;
      updateChunkStrategyUi();
      loadChunks();
    }));
    $("#chunk-q")?.addEventListener("input", debounce((event) => {
      state.chunk.q = event.target.value.trim();
      state.chunk.offset = 0;
      loadChunks();
    }, 320));
    $("#chunk-kind")?.addEventListener("change", (event) => {
      state.chunk.kind = event.target.value;
      state.chunk.offset = 0;
      loadChunks();
    });
    $("#chunk-problems")?.addEventListener("change", (event) => {
      state.chunk.problems = event.target.checked;
      state.chunk.offset = 0;
      loadChunks();
    });
    $("#chunk-apply")?.addEventListener("click", () => loadChunks());
    $("#chunk-prev")?.addEventListener("click", () => {
      state.chunk.offset = Math.max(0, state.chunk.offset - state.chunk.limit);
      loadChunks();
    });
    $("#chunk-next")?.addEventListener("click", () => {
      state.chunk.offset += state.chunk.limit;
      loadChunks();
    });

    $("#search-form")?.addEventListener("submit", (event) => {
      event.preventDefault();
      runSearch();
    });
    $$("#search-strategy button").forEach((button) => button.addEventListener("click", () => {
      state.search.strategy = button.dataset.strategy;
      updateSearchStrategyUi();
      if (state.search.query) runSearch();
    }));
    $("#search-topk")?.addEventListener("change", (event) => {
      state.search.topk = Number(event.target.value) || 5;
      if (state.search.query) runSearch();
    });

    $("#rag-form")?.addEventListener("submit", (event) => {
      event.preventDefault();
      runAsk();
    });
    $$("#rag-strategy button").forEach((button) => button.addEventListener("click", () => {
      state.rag.strategy = button.dataset.strategy;
      updateRagStrategyUi();
    }));
    $("#rag-topk")?.addEventListener("change", (event) => {
      state.rag.topk = Number(event.target.value) || 5;
    });

    $("#reindex-top")?.addEventListener("click", reindex);
    $("#reindex-main")?.addEventListener("click", reindex);
    $("#tests-run")?.addEventListener("click", loadTests);

    window.addEventListener("hashchange", () => {
      const name = location.hash.replace("#", "");
      if (VIEW_TITLES[name] && name !== state.view) setView(name, { silentHash: true });
    });
  }

  async function init() {
    bind();
    try {
      await refreshAll();
    } catch (error) {
      showGlobalError(`Не удалось загрузить индекс: ${error.message}. Проверьте, что сервер запущен.`);
      return;
    }
    const initial = location.hash.replace("#", "");
    setView(VIEW_TITLES[initial] ? initial : "overview", { silentHash: Boolean(VIEW_TITLES[initial]) });
  }

  init();
})();
