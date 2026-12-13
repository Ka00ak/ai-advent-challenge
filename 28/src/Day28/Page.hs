{-# LANGUAGE OverloadedStrings #-}

module Day28.Page (chatPage) where

import Control.Monad (when)
import Data.List (find)
import Data.Text (Text)
import qualified Data.Text as T
import Day28.Bench (ControlQuestion (..), controlQuestions)
import Day28.Lms (PsEntry (..))
import Day28.Types
import Lucid
import Lucid.Base (makeAttribute)
import Text.Printf (printf)

attr :: Text -> Text -> Attribute
attr = makeAttribute

xData :: Text -> Attribute
xData = attr "x-data"

xShow :: Text -> Attribute
xShow = attr "x-show"

xText :: Text -> Attribute
xText = attr "x-text"

xModel :: Text -> Attribute
xModel = attr "x-model"

xModelNumber :: Text -> Attribute
xModelNumber = attr "x-model.number"

atClick :: Text -> Attribute
atClick = attr "@click"

keyEnter :: Text -> Attribute
keyEnter = attr "@keydown.enter.exact.prevent"

f1 :: Double -> Text
f1 = T.pack . printf "%.1f"

sizeLabel :: Integer -> Text
sizeLabel n = T.pack (printf "%.1f" (fromIntegral n / (1024 * 1024 * 1024 :: Double))) <> " GiB"

ctxLabel :: Int -> Text
ctxLabel n
  | n >= 1024 = T.pack (show (n `div` 1024)) <> "k"
  | otherwise = T.pack (show n)

vramText :: Hardware -> Text
vramText hw =
  "VRAM "
    <> f1 (fromIntegral (hwVramUsedMb hw) / 1024)
    <> " / "
    <> f1 (fromIntegral (hwVramTotalMb hw) / 1024)
    <> " GiB"

ramText :: Hardware -> Text
ramText hw =
  "RAM "
    <> f1 (fromIntegral (hwRamUsedMb hw) / 1024)
    <> " / "
    <> f1 (fromIntegral (hwRamTotalMb hw) / 1024)
    <> " GiB"

defaultModelKey :: [ModelInfo] -> Maybe Text
defaultModelKey ms =
  case find (\m -> "1.7b" `T.isInfixOf` T.toLower (mKey m)) ms of
    Just m -> Just (mKey m)
    Nothing -> case ms of
      (m : _) -> Just (mKey m)
      [] -> Nothing

loadedLabel :: [ModelInfo] -> [PsEntry] -> Text
loadedLabel ms ps =
  case ps of
    [] -> "не загружена"
    (p : _) ->
      case find ((== peModelKey p) . mKey) ms of
        Just m -> mDisplay m
        Nothing -> peModelKey p

loadedCtx :: [PsEntry] -> Text
loadedCtx ps =
  case ps of
    [] -> "—"
    (p : _) ->
      peIdentifier p
        <> " · ctx "
        <> ctxLabel (peContext p)
        <> " · "
        <> peStatus p

chatPage :: [ModelInfo] -> Hardware -> Bool -> [PsEntry] -> IndexSummary -> Bool -> Text -> Text -> Html ()
chatPage models hw up loadedPs idx cloudOn cloudModel cloudBase =
  html_ [lang_ "ru"] $ do
    head_ $ do
      meta_ [charset_ "utf-8"]
      meta_ [name_ "viewport", content_ "width=device-width, initial-scale=1"]
      title_ "Day 28 · Fully local RAG"
      link_ [rel_ "stylesheet", href_ "/styles.css"]
      script_ [src_ "/app.js", defer_ ""] ("" :: Text)
      script_ [src_ "/vendor/alpine.min.js", defer_ ""] ("" :: Text)
    body_
      [ xData "ui()"
      , attr "data-cloud" (if cloudOn then "1" else "0")
      , attr "data-cloud-model" cloudModel
      , attr "data-cloud-base" cloudBase
      ] $ do
        div_ [class_ "ambient ambient-a"] ""
        div_ [class_ "ambient ambient-b"] ""
        div_ [class_ "app"] $ do
          sidebar models hw up loadedPs idx cloudOn cloudModel
          main_ [class_ "main"] $ do
            header_ [class_ "main-top"] $ do
              div_ [class_ "chat-title"] $ do
                h1_ "Local RAG · День 28"
                p_ [class_ "muted"] "индекс Дня 21 · retrieval локально · генерация в LM Studio · строгая схема + ретраи"
              div_ [class_ "top-pills"] $ do
                span_
                  [ class_ "pill"
                  , attr ":class" "{'pill-off': !wsOk}"
                  ]
                  $ span_ [xText "connLabel"] "подключение…"
                span_
                  [ class_ "pill"
                  , attr ":class" "{'pill-off': !lmUp}"
                  ]
                  $ span_ [xText "lmLabel"] (if up then "LM Studio online" else "LM Studio offline")
                span_ [class_ "pill"] $ span_ [xText "modelPill"] "модель не загружена"
                span_ [class_ "pill"] $ span_ [xText "cloudPill"] (if cloudOn then "cloud ready" else "cloud off")
                span_ [class_ "pill"] $ span_ [xText "logPill"] "API: 0"
            div_ [class_ "banner banner-error", xShow "errorMsg"] $ do
              span_ [xText "errorMsg"] ""
              button_ [class_ "banner-close", atClick "hideError()"] "×"
            nav_ [class_ "tabs"] $ do
              tabButton "rag" "RAG-чат"
              tabButton "api" "API-журнал"
              tabButton "bench" "Бенчмарк"
              tabButton "index" "Индекс"
            div_ [class_ "main-body"] $ do
              ragTab
              apiTab
              benchTab
              indexTab idx

tabButton :: Text -> Text -> Html ()
tabButton key label =
  button_
    [ class_ "tab"
    , attr ":class" ("{'tab-active': tab==='" <> key <> "'}")
    , atClick ("tab='" <> key <> "'")
    ]
    $ do
      span_ [] (toHtml label)
      when (key == "api") $
        span_ [class_ "tab-badge", xText "logs.length"] "0"

ragTab :: Html ()
ragTab =
  section_ [class_ "tab-panel", xShow "tab==='rag'", attr "x-cloak" ""] $ do
    div_ [class_ "rag-composer panel-card"] $ do
      div_ [class_ "rag-composer-head"] $ do
        h2_ "Вопрос к индексу"
        div_ [class_ "rag-settings-pills"] $ do
          span_ [class_ "badge", xText "strategy"] "structural"
          span_ [class_ "badge", xText "'top-k '+topK"] "top-k 5"
          span_ [class_ "badge", xText "mode==='compact' ? 'сжатый контекст' : 'полный контекст'"] "full"
          span_ [class_ "badge", xText "provider==='cloud' ? 'облако' : 'локально'"] "local"
          span_ [class_ "badge", xText "strict ? 'строгая схема' : 'без схемы'"] "strict"
      textarea_
        [ id_ "question"
        , class_ "composer-input"
        , rows_ "3"
        , placeholder_ "Например: как маршрутизируются инструменты с одинаковыми именами из разных MCP-серверов?"
        , xModel "question"
        , keyEnter "ask()"
        ]
        ""
      div_ [class_ "composer-bar"] $ do
        span_ [class_ "hint"] "Enter — спросить · Shift+Enter — перенос строки"
        button_ [class_ "button ghost small", atClick "example()"] "Пример"
        button_ [class_ "button ghost small", atClick "clearResults()"] "Очистить ответы"
        button_
          [ class_ "button primary"
          , atClick "ask()"
          , attr ":disabled" "busy || !wsOk || (provider==='local' && !lmUp)"
          ]
          "Спросить"
        button_ [class_ "button danger", xShow "busy", atClick "cancelJob()"] "Стоп"
    div_ [class_ "stage-banner", xShow "busy"] $ do
      span_ [class_ "spinner"] ""
      div_ $ do
        div_ [class_ "stage-title", xText "stageMessage"] "выполняю…"
        div_ [class_ "stage-detail", xText "stageDetail"] ""
    div_ [class_ "empty-state", xShow "results.length===0 && !busy"] $ do
      h2_ "Полностью локальный RAG"
      p_ [class_ "muted"] "Индекс из Дня 21 загружается с диска, поиск идёт hashed TF-IDF, ответ генерирует локальная модель через LM Studio. Каждый HTTP-запрос к модели виден во вкладке API-журнал."
      div_ [class_ "suggestions"] $ do
        sugg "Как в Дне 18 устроены таймеры фоновых задач?"
        sugg "Как маршрутизируются инструменты с одинаковыми именами?"
        sugg "Что происходит, если ветка GitHub недоступна?"
    div_ [class_ "rag-results"] $ do
      template_ [attr "x-for" "r in results", attr ":key" "r.id"] $ do
        article_ [class_ "rag-card panel-card"] $ do
          div_ [class_ "rag-card-head"] $ do
            div_ [class_ "rag-q", xText "r.question"] ""
            div_ [class_ "rag-tags"] $ do
              span_ [class_ "badge", attr ":class" "r.provider==='cloud' ? 'badge-cloud' : 'badge-local'", xText "r.provider==='cloud' ? 'облако' : 'локально'"] ""
              span_ [class_ "badge", xText "r.mode==='compact' ? 'сжатый' : 'полный'"] ""
              span_ [class_ "badge", xText "r.strategy"] ""
              span_ [class_ "badge", xText "r.model"] ""
              span_ [class_ "badge", xText "r.latencyMs + ' мс'"] ""
              span_ [class_ "badge", xText "r.promptTokens + '→' + r.completionTokens + ' ток'"] ""
              span_ [class_ "badge", xText "timeLabel(r.at)"] ""
              span_ [class_ "badge", xShow "r.retries>0", xText "'ретраев ' + r.retries"] ""
              span_ [class_ "badge badge-warn", xShow "r.answer && r.answer.not_found"] "not_found"
              span_ [class_ "badge badge-error", xShow "!r.answer"] "нет ответа"
          div_ [class_ "rag-answer", xText "r.answer ? r.answer.answer : (r.error || 'нет ответа')"] ""
          div_ [class_ "rag-citations", xShow "r.answer && r.answer.citation_ids && r.answer.citation_ids.length"] $ do
            template_ [attr "x-for" "cid in (r.answer ? r.answer.citation_ids : [])", attr ":key" "cid"] $ do
              span_ [class_ "cite", xText "'[' + cid + ']'"] ""
          details_ [class_ "rag-block", xShow "r.answer && r.answer.quotes && r.answer.quotes.length"] $ do
            summary_ "Цитаты из источников"
            template_ [attr "x-for" "(q, qi) in (r.answer ? r.answer.quotes : [])", attr ":key" "qi"] $ do
              div_ [class_ "quote"] $ do
                span_ [class_ "cite", xText "'[' + q.source_id + ']'"] ""
                span_ [xText "q.quote"] ""
          details_ [class_ "rag-block", open_ "open"] $ do
            summary_ [xText "'Найденные источники (' + r.hits.length + ')'"] ""
            template_ [attr "x-for" "h in r.hits", attr ":key" "h.rank"] $ do
              div_ [class_ "hit"] $ do
                div_ [class_ "hit-head"] $ do
                  span_ [class_ "hit-rank", xText "'[' + h.rank + ']'"] ""
                  span_ [class_ "hit-score", xText "h.score.toFixed(3)"] ""
                  span_ [class_ "hit-title", xText "h.chunk.title"] ""
                  span_ [class_ "hit-source", xText "h.chunk.source"] ""
                div_ [class_ "hit-meta", xText "h.chunk.section + ' · ' + h.chunk.kind + ' · ' + h.chunk.chars + ' симв.'"] ""
                div_ [class_ "hit-terms", xShow "h.matched_terms.length", xText "'совпало: ' + h.matched_terms.join(', ')"] ""
                pre_ [class_ "hit-text", xText "h.chunk.text"] ""
          details_ [class_ "rag-block"] $ do
            summary_ "Контекст, валидация и полный JSON"
            div_ [class_ "kv", xText "contextLine(r)"] ""
            pre_ [class_ "json", attr "x-html" "highlight(r)"] ""
          div_ [class_ "rag-card-foot"] $ do
            span_ [class_ "muted tiny", xText "r.error ? r.error : (r.validationErrors && r.validationErrors.length ? r.validationErrors.join(' · ') : 'схема пройдена')"] ""

apiTab :: Html ()
apiTab =
  section_ [class_ "tab-panel", xShow "tab==='api'", attr "x-cloak" ""] $ do
    div_ [class_ "toolbar panel-card"] $ do
      div_ $ do
        h2_ "API-журнал"
        p_ [class_ "muted tiny"] "Каждый реальный HTTP-запрос к модели: системный промпт, сообщения, источники, сырой ответ, usage, задержка и результат валидации. Нажмите на строку, чтобы раскрыть JSON."
      div_ [class_ "toolbar-actions"] $ do
        select_ [xModel "logFilter", class_ "input input-mini"] $ do
          option_ [value_ "all"] "все"
          option_ [value_ "local"] "локальные"
          option_ [value_ "cloud"] "облако"
          option_ [value_ "invalid"] "с ошибкой схемы"
          option_ [value_ "retry"] "с ретраем"
        a_ [href_ "/api/log/export", class_ "button ghost small"] "Экспорт JSON"
        button_ [class_ "button ghost small", atClick "clearLogs()"] "Очистить"
    div_ [class_ "log-list"] $ do
      template_ [attr "x-for" "e in filteredLogs", attr ":key" "e.id"] $ do
        div_ [class_ "log-item"] $ do
          button_ [class_ "log-head", atClick "toggleLog(e.id)"] $ do
            span_ [class_ "log-seq", xText "'#' + e.id"] ""
            span_ [class_ "badge", attr ":class" "e.provider==='cloud' ? 'badge-cloud' : 'badge-local'", xText "e.provider"] ""
            span_ [class_ "log-tag", xText "e.tag"] ""
            span_ [class_ "log-model", xText "e.model"] ""
            span_ [class_ "log-num", xText "(e.tokens ? e.tokens.prompt : 0) + '→' + (e.tokens ? e.tokens.completion : 0)"] ""
            span_ [class_ "log-num", xText "e.latencyMs + ' мс'"] ""
            span_ [class_ "status", attr ":class" "e.validation && e.validation.ok ? 'status-done' : 'status-error'", xText "e.validation && e.validation.ok ? 'schema ok' : 'invalid'"] ""
            span_ [class_ "log-time", xText "timeLabel(e.at)" ] ""
            span_ [class_ "log-chevron", xText "openLogs[e.id] ? '▾' : '▸'"] ""
          div_ [class_ "log-body", xShow "openLogs[e.id]"] $ do
            div_ [class_ "log-facts"] $ do
              span_ [xText "'endpoint: ' + e.endpoint"] ""
              span_ [xText "'attempt ' + e.attempt + '/' + e.maxAttempts"] ""
              span_ [xText "'model: ' + e.model"] ""
              span_ [xText "'latency: ' + e.latencyMs + ' мс'"] ""
              span_ [xText "'context: ' + contextLine(e.context)"] ""
            div_ [class_ "log-grid"] $ do
              div_ [class_ "log-col"] $ do
                h4_ "request · system prompt + messages"
                pre_ [class_ "json", attr "x-html" "highlight(e.request)"] ""
              div_ [class_ "log-col"] $ do
                h4_ "response · raw JSON + usage"
                pre_ [class_ "json", attr "x-html" "highlight(e.response)"] ""
            div_ [class_ "log-col"] $ do
              h4_ "validation"
              pre_ [class_ "json", attr "x-html" "highlight(e.validation)"] ""
            div_ [class_ "rag-card-foot"] $ do
              span_ [class_ "muted tiny", xText "e.note"] ""

benchTab :: Html ()
benchTab =
  section_ [class_ "tab-panel", xShow "tab==='bench'", attr "x-cloak" ""] $ do
    div_ [class_ "toolbar panel-card"] $ do
      div_ $ do
        h2_ "10 контрольных вопросов"
        p_ [class_ "muted tiny"] "Локальная модель прогоняется в двух режимах контекста: полный и сжатый. Разница показывает, сколько верных ответов теряется из-за урезания контекста. При наличии ключа можно сравнить с облаком."
      div_ [class_ "toolbar-actions"] $ do
        button_ [class_ "button primary small", attr ":disabled" "bench.running || !wsOk || !lmUp", atClick "runBench('local')"] "10 локально"
        button_ [class_ "button small", attr ":disabled" "bench.running || !wsOk || !cloudConfigured", atClick "runBench('cloud')"] "10 облаком"
        button_ [class_ "button small", attr ":disabled" "bench.running || !wsOk || !cloudConfigured || !lmUp", atClick "runBench('both')"] "Сравнить"
        button_ [class_ "button danger small", xShow "bench.running", atClick "cancelJob()"] "Стоп"
    div_ [class_ "bench-progress panel-card", xShow "bench.status==='running' || bench.status==='done'"] $ do
      div_ [class_ "progress-head"] $ do
        span_ [xText "bench.message"] "—"
        span_ [xText "bench.progress + '/' + bench.total"] "0/0"
      div_ [class_ "progress-track"] $ do
        div_ [class_ "progress-bar", attr ":style" "'width:' + (bench.total ? Math.round(100*bench.progress/bench.total) : 0) + '%'"] ""
    div_ [class_ "banner banner-error", xShow "bench.error"] $ do
      span_ [xText "bench.error"] ""
    div_ [class_ "bench-report", xShow "bench.report"] $ do
      div_ [class_ "panel-card"] $ do
        h2_ "Сводка"
        table_ [class_ "table"] $ do
          thead_ $ tr_ $ do
            th_ "вариант"
            th_ "верных"
            th_ "ловушки"
            th_ "сочинено"
            th_ "ретраи"
            th_ "ср. задержка"
            th_ "prompt tok"
            th_ "формат"
            th_ "контекст"
          tbody_ $ do
            template_ [attr "x-for" "v in (bench.report ? bench.report.variants : [])", attr ":key" "v.key"] $ do
              tr_ $ do
                td_ [xText "v.label"] ""
                td_ [class_ "num", xText "v.summary.correct + '/' + v.summary.questions"] ""
                td_ [class_ "num", xText "v.summary.trapCorrect + '/' + v.summary.trapTotal"] ""
                td_ [class_ "num", xText "v.summary.trapHallucinations"] ""
                td_ [class_ "num", xText "v.summary.retries"] ""
                td_ [class_ "num", xText "Math.round(v.summary.avgLatencyMs) + ' мс'"] ""
                td_ [class_ "num", xText "Math.round(v.summary.avgPromptTokens)"] ""
                td_ [class_ "num", xText "v.summary.formatOk + '/' + v.summary.questions"] ""
                td_ [class_ "num", xText "v.summary.contextFits + '/' + v.summary.questions"] ""
      div_ [class_ "panel-card", xShow "bench.report && bench.report.notes.length"] $ do
        h2_ "Замечания"
        ul_ [class_ "notes"] $ do
          template_ [attr "x-for" "n in (bench.report ? bench.report.notes : [])", attr ":key" "n"] $ do
            li_ [xText "n"] ""
      div_ [class_ "panel-card", xShow "bench.report && bench.report.conclusions.length"] $ do
        h2_ "Вывод"
        ul_ [class_ "notes conclusions"] $ do
          template_ [attr "x-for" "c in (bench.report ? bench.report.conclusions : [])", attr ":key" "c"] $ do
            li_ [xText "c"] ""
      template_ [attr "x-for" "v in (bench.report ? bench.report.variants : [])", attr ":key" "v.key"] $ do
        details_ [class_ "bench-variant panel-card"] $ do
          summary_ $ do
            span_ [xText "v.label"] ""
            span_ [class_ "badge", xText "v.summary.correct + '/' + v.summary.questions"] ""
          table_ [class_ "table table-detail"] $ do
            thead_ $ tr_ $ do
              th_ "#"
              th_ "вопрос"
              th_ "итог"
              th_ "ловушка"
              th_ "ретраи"
              th_ "ответ"
            tbody_ $ do
              template_ [attr "x-for" "row in v.rows", attr ":key" "row.questionId"] $ do
                tr_ [attr ":class" "row.correct ? 'row-ok' : 'row-bad'"] $ do
                  td_ [class_ "num", xText "row.questionId"] ""
                  td_ [xText "row.question"] ""
                  td_ $ span_ [class_ "status", attr ":class" "row.correct ? 'status-done' : 'status-error'", xText "row.correct ? 'верно' : 'неверно'"] ""
                  td_ [class_ "num", xText "row.trap ? 'да' : '—'"] ""
                  td_ [class_ "num", xText "row.retries"] ""
                  td_ $ details_ [] $ do
                    summary_ [xText "row.answer ? row.answer.slice(0, 100) + '…' : (row.error || '—')"] ""
                    pre_ [class_ "json", attr "x-html" "highlight(row)"] ""
    details_ [class_ "panel-card", xShow "!bench.report"] $ do
      summary_ "Контрольные вопросы и критерии"
      ol_ [class_ "questions"] $ mapM_ renderQuestion controlQuestions

renderQuestion :: ControlQuestion -> Html ()
renderQuestion q =
  li_ $ do
    div_ [class_ "q-line"] $ do
      span_ [class_ "badge"] (toHtml ("Q" <> T.pack (show (cqId q))))
      span_ [] (toHtml (cqQuestion q))
      when (cqTrap q) $ span_ [class_ "badge badge-warn"] "ловушка"
    div_ [class_ "muted tiny"] (toHtml (cqCategory q <> " · " <> cqExpectedNote q))

indexTab :: IndexSummary -> Html ()
indexTab idx =
  section_ [class_ "tab-panel", xShow "tab==='index'", attr "x-cloak" ""] $ do
    div_ [class_ "panel-card"] $ do
      h2_ "Индекс Дня 21"
      indexSummaryView idx
    div_ [class_ "panel-card"] $ do
      h2_ "Локальный поиск без модели"
      p_ [class_ "muted tiny"] "Этот блок доказывает, что retrieval выполняется локально: вопрос кодируется тем же hashed TF-IDF, чанки ранжируются по косинусной близости. Модель здесь не вызывается."
      div_ [class_ "search-row"] $ do
        input_
          [ class_ "input"
          , placeholder_ "Поисковый запрос по индексу…"
          , xModel "searchQuery"
          , keyEnter "searchIndex()"
          ]
        button_ [class_ "button primary small", atClick "searchIndex()"] "Искать"
      div_ [class_ "muted tiny", xText "searchInfo"] ""
      div_ [class_ "search-results"] $ do
        template_ [attr "x-for" "h in searchResults", attr ":key" "h.rank"] $ do
          div_ [class_ "hit"] $ do
            div_ [class_ "hit-head"] $ do
              span_ [class_ "hit-rank", xText "'[' + h.rank + ']'"] ""
              span_ [class_ "hit-score", xText "h.score.toFixed(3)"] ""
              span_ [class_ "hit-title", xText "h.chunk.title"] ""
              span_ [class_ "hit-source", xText "h.chunk.source"] ""
            div_ [class_ "hit-meta", xText "h.chunk.section + ' · ' + h.chunk.kind + ' · ' + h.chunk.chars + ' симв.'"] ""
            div_ [class_ "hit-terms", xShow "h.matched_terms.length", xText "'совпало: ' + h.matched_terms.join(', ')"] ""
            pre_ [class_ "hit-text", xText "h.chunk.text"] ""
    div_ [class_ "panel-card"] $ do
      h2_ "Бюджет контекста"
      p_ [class_ "muted tiny"] "Оценка токенов: символы / 3. Бюджет = ctx − max_tokens − 700 запас. Именно он ограничивает число чанков и включает сжатие."
      div_ [class_ "kv", xText "budgetLine()"] ""

indexSummaryView :: IndexSummary -> Html ()
indexSummaryView idx = do
  case isError idx of
    Just err -> div_ [class_ "banner banner-error"] (toHtml ("Ошибка индекса: " <> err))
    Nothing -> pure ()
  div_ [class_ "kv"] $ do
    span_ [] (toHtml ("путь: " <> T.pack (isPath idx)))
    span_ [] (toHtml ("загрузка: " <> T.pack (show (isLoadMs idx)) <> " мс"))
    span_ [] (toHtml ("embedding: " <> isEmbeddingModel idx))
    span_ [] (toHtml ("корпус: " <> T.pack (show (isCorpusDocuments idx)) <> " док. · " <> T.pack (show (isCorpusChars idx)) <> " симв."))
    span_ [] (toHtml ("собран: " <> isGeneratedAt idx))
  table_ [class_ "table"] $ do
    thead_ $ tr_ $ do
      th_ "стратегия"
      th_ "чанков"
      th_ "ср. симв."
      th_ "токенов"
      th_ "разрывы предл."
      th_ "разрывы функц."
      th_ "таблиц"
      th_ "списков"
      th_ "код"
      th_ "oversize"
    tbody_ $ mapM_ row (isStrategies idx)
  where
    row :: StrategySummary -> Html ()
    row s =
      tr_ $ do
        td_ (toHtml (ssLabel s))
        td_ [class_ "num"] (toHtml (T.pack (show (ssChunks s))))
        td_ [class_ "num"] (toHtml (T.pack (show (round (ssAvgChars s) :: Int))))
        td_ [class_ "num"] (toHtml (T.pack (show (ssTotalTokens s))))
        td_ [class_ "num"] (toHtml (T.pack (show (ssSentenceSplits s))))
        td_ [class_ "num"] (toHtml (T.pack (show (ssFunctionSplits s))))
        td_ [class_ "num"] (toHtml (T.pack (show (ssTableSplits s))))
        td_ [class_ "num"] (toHtml (T.pack (show (ssListSplits s))))
        td_ [class_ "num"] (toHtml (T.pack (show (ssCodeChunks s))))
        td_ [class_ "num"] (toHtml (T.pack (show (ssOversize s))))

sidebar :: [ModelInfo] -> Hardware -> Bool -> [PsEntry] -> IndexSummary -> Bool -> Text -> Html ()
sidebar models hw _up loadedPs idx cloudOn cloudModel =
  aside_ [class_ "sidebar"] $ do
    div_ [class_ "brand"] $ do
      span_ [class_ "brand-mark"] "28"
      span_ [class_ "brand-text"] $ do
        strong_ $ "Local" >> br_ [] >> "RAG"
        small_ "AI Advent · Day 28"
    div_ [class_ "panel"] $ do
      h2_ "Модель"
      div_ [class_ "form-col"] $ do
        label_ [class_ "field"] $ do
          span_ "model"
          select_ [id_ "model-select", xModel "model", class_ "input"] (mapM_ (modelOption (defaultModelKey models)) models)
        div_ [class_ "form-row"] $ do
          label_ [class_ "field"] $ do
            span_ "ctx"
            select_ [xModelNumber "ctx", class_ "input"] (mapM_ ctxOption [2048, 4096, 8192, 16384])
          label_ [class_ "field"] $ do
            span_ "gpu"
            select_ [xModel "gpu", class_ "input"] (mapM_ gpuOption [("max", "max"), ("0.5", "50%"), ("off", "off")])
      div_ [class_ "row-actions"] $ do
        button_ [class_ "button small", atClick "loadModel()"] "Загрузить"
        button_ [class_ "button ghost small", atClick "unloadModel()"] "Выгрузить"
      div_ [class_ "model-state"] $ do
        div_ [class_ "state-main", xText "loadedLabel"] (toHtml (loadedLabel models loadedPs))
        div_ [class_ "state-sub", xText "loadedCtxLabel"] (toHtml (loadedCtx loadedPs))
      div_ [class_ "load-box", xShow "loadVisible"] $ do
        div_ [class_ "load-phase"] $ do
          span_ [class_ "spinner small"] ""
          span_ [xText "loadPhaseLabel"] "загрузка…"
        div_ [class_ "load-line", xText "loadLine"] ""
      div_ [class_ "hw-line"] $ do
        span_ [xText "vramLabel"] (toHtml (vramText hw))
        span_ [xText "ramLabel"] (toHtml (ramText hw))
    div_ [class_ "panel"] $ do
      h2_ "RAG"
      div_ [class_ "form-col"] $ do
        div_ [class_ "form-row"] $ do
          label_ [class_ "field"] $ do
            span_ "strategy"
            select_ [xModel "strategy", class_ "input"] $ do
              option_ [value_ "structural"] "structural"
              option_ [value_ "fixed"] "fixed"
          label_ [class_ "field"] $ do
            span_ "top-k"
            select_ [xModelNumber "topK", class_ "input"] (mapM_ tokOption [3, 4, 5, 6, 8])
        div_ [class_ "form-row"] $ do
          label_ [class_ "field"] $ do
            span_ "context"
            select_ [xModel "mode", class_ "input"] $ do
              option_ [value_ "full"] "полный"
              option_ [value_ "compact"] "сжатый"
          label_ [class_ "field"] $ do
            span_ "max tokens"
            select_ [xModelNumber "maxTokens", class_ "input"] (mapM_ tokOption [256, 512, 700, 1024])
        div_ [class_ "form-row"] $ do
          label_ [class_ "field"] $ do
            span_ "provider"
            select_ [xModel "provider", class_ "input"] $ do
              option_ [value_ "local"] "локально"
              option_ ([value_ "cloud"] <> [disabled_ "disabled" | not cloudOn]) "облако"
          label_ [class_ "field"] $ do
            span_ "retries"
            select_ [xModelNumber "maxRetries", class_ "input"] (mapM_ tokOption [0, 1, 2, 3])
      label_ [class_ "check"] $ do
        input_ [type_ "checkbox", xModel "strict"]
        span_ "строгая JSON-схема + валидация"
      p_ [class_ "muted tiny"] $ toHtml (if cloudOn then "Облако: " <> cloudModel else "Облако не настроено: добавьте DEEPSEEK_API_KEY")
      div_ [class_ "row-actions"] $ do
        button_ [class_ "button small", atClick "loadModel()"] "Прогреть модель"
        button_ [class_ "button ghost small", atClick "showApi()"] "API-журнал"
    div_ [class_ "panel"] $ do
      h2_ "Индекс"
      div_ [class_ "mini-index"] $ do
        span_ [xText "indexLine"] (toHtml (indexLineText idx))
        span_ [class_ "muted tiny", xText "budgetLine()"] ""
      case isError idx of
        Just err -> div_ [class_ "msg-error"] (toHtml err)
        Nothing -> pure ()
    div_ [class_ "panel"] $ do
      h2_ "Быстрые действия"
      div_ [class_ "test-list"] $ do
        button_ [class_ "button ghost small", atClick "example()"] "Пример вопроса"
        button_ [class_ "button ghost small", atClick "runBench('local')"] "10 контрольных"
        button_ [class_ "button ghost small", atClick "clearResults()"] "Очистить RAG-ответы"
        button_ [class_ "button ghost small", atClick "clearLogs()"] "Очистить API-журнал"
    div_ [class_ "panel lifecycle-panel"] $ do
      h2_ "Журнал событий"
      pre_ [id_ "lifecycle", class_ "lifecycle-log"] ""
    div_ [class_ "sidebar-foot"] $ do
      div_ [class_ "mini-status"] $ do
        span_ [class_ "dot", attr ":class" "{'dot-ok': wsOk}"] ""
        span_ [xText "connLabel"] "подключение…"
      div_ [class_ "sidebar-meta"] $ do
        span_ "Haskell · local RAG"
        span_ "v1.0"

indexLineText :: IndexSummary -> Text
indexLineText idx =
  case isStrategies idx of
    [] -> if isError idx == Nothing then "нет данных" else "индекс не загружен"
    ss ->
      T.intercalate " · " [ssName s <> " " <> T.pack (show (ssChunks s)) | s <- ss]
        <> " · " <> T.pack (show (isLoadMs idx)) <> " мс"

modelOption :: Maybe Text -> ModelInfo -> Html ()
modelOption def m =
  option_
    ( [value_ (mKey m)]
        <> [selected_ "selected" | Just (mKey m) == def]
    )
    $ toHtml
      ( mDisplay m
          <> " · "
          <> mQuant m
          <> " · "
          <> sizeLabel (mSizeBytes m)
      )

ctxOption :: Int -> Html ()
ctxOption n = option_ ([value_ (T.pack (show n))] <> [selected_ "selected" | n == 4096]) (toHtml (ctxLabel n))

gpuOption :: (Text, Text) -> Html ()
gpuOption (v, label) = option_ ([value_ v] <> [selected_ "selected" | v == "max"]) (toHtml label)

tokOption :: Int -> Html ()
tokOption n = option_ ([value_ (T.pack (show n))] <> [selected_ "selected" | n == 5 || n == 700]) (toHtml (T.pack (show n)))

sugg :: Text -> Html ()
sugg t =
  button_
    [ class_ "suggestion"
    , atClick ("useSuggestion(" <> jsString t <> ")")
    ]
    (toHtml t)

jsString :: Text -> Text
jsString t = "'" <> T.replace "'" "\\'" (T.replace "\\" "\\\\" t) <> "'"
