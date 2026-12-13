{-# LANGUAGE OverloadedStrings #-}

module Day29.Page (labPage) where

import Control.Monad (forM_, when)
import Data.List (find)
import Data.Text (Text)
import qualified Data.Text as T
import Day29.Lms (PsEntry (..))
import Day29.Prompts
import Day29.Types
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

xFor :: Text -> Attribute
xFor = attr "x-for"

atClick :: Text -> Attribute
atClick = attr "@click"

f1 :: Double -> Text
f1 = T.pack . printf "%.1f"

sizeLabel :: Integer -> Text
sizeLabel n = f1 (fromIntegral n / (1024 * 1024 * 1024 :: Double)) <> " GiB"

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

labPage ::
  [ModelInfo] ->
  [VariantPlan] ->
  Hardware ->
  Bool ->
  [PsEntry] ->
  IndexSummary ->
  BenchState ->
  Int ->
  Int ->
  Int ->
  Int ->
  Html ()
labPage models plan hw up loadedPs idx bench maxTok topK ramBudget questions =
  html_ [lang_ "ru"] $ do
    head_ $ do
      meta_ [charset_ "utf-8"]
      meta_ [name_ "viewport", content_ "width=device-width, initial-scale=1"]
      title_ "Day 29 · Оптимизация локальной LLM"
      link_ [rel_ "stylesheet", href_ "/styles.css"]
      script_ [src_ "/app.js", defer_ ""] ("" :: Text)
      script_ [src_ "/vendor/alpine.min.js", defer_ ""] ("" :: Text)
      script_ [src_ "/vendor/chart.umd.min.js", defer_ ""] ("" :: Text)
    body_
      [ xData "ui()"
      , attr "data-max-tokens" (T.pack (show maxTok))
      , attr "data-top-k" (T.pack (show topK))
      , attr "data-ram-budget" (T.pack (show ramBudget))
      , attr "data-questions" (T.pack (show questions))
      ] $ do
        div_ [class_ "ambient ambient-a"] ""
        div_ [class_ "ambient ambient-b"] ""
        div_ [class_ "app"] $ do
          sidebar models hw up loadedPs idx plan ramBudget
          main_ [class_ "main"] $ do
            header_ [class_ "main-top"] $ do
              div_ [class_ "chat-title"] $ do
                h1_ "Оптимизация локальной LLM"
                p_ [class_ "muted"] "9 вариантов × 10 вопросов · качество · RAM · tok/s · TTFT · один клик"
              div_ [class_ "top-pills"] $ do
                span_ [class_ "pill", attr ":class" "{'pill-off': !wsOk}"] $ span_ [xText "connLabel"] "подключение…"
                span_ [class_ "pill", attr ":class" "{'pill-off': !lmUp}"] $ span_ [xText "lmLabel"] (if up then "LM Studio online" else "LM Studio offline")
                span_ [class_ "pill"] $ span_ [xText "modelPill"] "модель не загружена"
                span_ [class_ "pill"] $ span_ [xText "progressPill"] "0%"
                span_ [class_ "pill"] $ span_ [xText "ramPill"] "RAM —"
            div_ [class_ "banner banner-error", xShow "errorMsg"] $ do
              span_ [xText "errorMsg"] ""
              button_ [class_ "banner-close", atClick "hideError()"] "×"
            nav_ [class_ "tabs"] $ do
              tabButton "run" "Запуск"
              tabButton "plan" "Варианты"
              tabButton "answers" "Ответы"
              tabButton "method" "Методика"
            div_ [class_ "main-body"] $ do
              runTab bench
              planTab plan idx hw models ramBudget
              answersTab
              methodTab

tabButton :: Text -> Text -> Html ()
tabButton key label =
  button_
    [ class_ "tab"
    , attr ":class" ("{'tab-active': tab==='" <> key <> "'}")
    , atClick ("tab='" <> key <> "'")
    ]
    $ span_ [] (toHtml label)

runTab :: BenchState -> Html ()
runTab bench =
  section_ [class_ "tab-panel", xShow "tab==='run'", attr "x-cloak" ""] $ do
    div_ [class_ "hero panel-card"] $ do
      div_ [class_ "hero-copy"] $ do
        h2_ "Один прогон — вся матрица сравнений"
        p_ [class_ "muted"] "Кнопка ниже последовательно выгружает и загружает каждый вариант, прогоняет 10 контрольных вопросов и обновляет таблицу, память и графики прямо во время работы."
        div_ [class_ "hero-tags"] $ do
          span_ [class_ "badge"] "квантование Q4 / Q6 / Q8"
          span_ [class_ "badge"] "размер 1.7B / 35B"
          span_ [class_ "badge"] "ctx 2k / 4k / 8k"
          span_ [class_ "badge"] "4 prompt-шаблона"
      div_ [class_ "hero-action"] $ do
        button_
          [ class_ "button primary big"
          , atClick "runAll()"
          , attr ":disabled" "bench.running || !wsOk || !lmUp"
          ]
          "Запустить все варианты"
        button_ [class_ "button danger", xShow "bench.running", atClick "cancelJob()"] "Стоп"
        div_ [class_ "muted tiny", xText "runHint"] "10 вопросов на вариант; быстрый режим — 3 вопроса"
    div_ [class_ "toolbar panel-card"] $ do
      label_ [class_ "field field-inline"] $ do
        span_ "профиль"
        select_ [xModel "profile", class_ "input input-mini"] $ do
          option_ [value_ "full"] "полный · 10 вопросов"
          option_ [value_ "quick"] "быстрый · 3 вопроса"
      label_ [class_ "field field-inline"] $ do
        span_ "бюджет RAM"
        div_ [class_ "inline-pair"] $ do
          input_ [type_ "number", min_ "0", max_ "64", step_ "0.5", xModelNumber "ramBudgetGb", class_ "input input-mini"]
          span_ [class_ "muted tiny"] "GiB"
      label_ [class_ "field field-inline"] $ do
        span_ "max tokens"
        input_ [type_ "number", min_ "32", max_ "1024", step_ "16", xModelNumber "maxTokens", class_ "input input-mini"]
      label_ [class_ "field field-inline"] $ do
        span_ "top-k"
        input_ [type_ "number", min_ "1", max_ "10", step_ "1", xModelNumber "topK", class_ "input input-mini"]
      div_ [class_ "toolbar-actions"] $ do
        button_ [class_ "button ghost small", atClick "refresh()"] "Обновить модели"
        button_ [class_ "button ghost small", atClick "downloadMissing()"] "Скачать недостающие"
        button_ [class_ "button ghost small", atClick "resetBench()"] "Сбросить"
    div_ [class_ "stage-banner", xShow "bench.running || bench.status==='error' || bench.status==='cancelled'"] $ do
      span_ [class_ "spinner"] ""
      div_ $ do
        div_ [class_ "stage-title", xText "bench.message"] (toHtml (bsMessage bench))
        div_ [class_ "stage-detail"] $ do
          span_ [xText "stageLine"] ""
      div_ [class_ "stage-side"] $ do
        span_ [xText "bench.progress + ' / ' + bench.total"] "0 / 0"
        span_ [xText "elapsedLabel"] ""
    div_ [class_ "progress-track big-track"] $ do
      div_ [class_ "progress-bar", attr ":style" "'width:' + (bench.total ? Math.min(100, Math.round(100*bench.progress/bench.total)) : 0) + '%'"] ""
    div_ [class_ "live-grid"] $ do
      div_ [class_ "panel-card live-answer"] $ do
        div_ [class_ "live-head"] $ do
          h2_ "Живой ответ"
          span_ [class_ "badge", xText "bench.variantLabel || 'ожидание'"] "—"
        div_ [class_ "live-q", xText "bench.question || 'нажмите «Запустить все варианты»'"] ""
        pre_ [class_ "live-text", xText "liveAnswer || '…'"] ""
        div_ [class_ "live-metrics"] $ do
          span_ [class_ "badge", xText "liveTtftLabel"] "TTFT —"
          span_ [class_ "badge", xText "liveTpsLabel"] "tok/s —"
          span_ [class_ "badge", xText "liveTokLabel"] "токены —"
      div_ [class_ "panel-card live-mem"] $ do
        h2_ "Память прямо сейчас"
        div_ [class_ "meter"] $ do
          div_ [class_ "meter-head"] $ do
            span_ "RAM"
            span_ [xText "ramNowLabel"] "—"
          div_ [class_ "meter-track"] $ div_ [class_ "meter-fill ram", attr ":style" "'width:' + ramPct + '%'"] ""
        div_ [class_ "meter"] $ do
          div_ [class_ "meter-head"] $ do
            span_ "VRAM"
            span_ [xText "vramNowLabel"] "—"
          div_ [class_ "meter-track"] $ div_ [class_ "meter-fill vram", attr ":style" "'width:' + vramPct + '%'"] ""
        div_ [class_ "live-mem-extra"] $ do
          span_ [xText "liveMemExtra"] "ΔRAM —"
          span_ [xText "loadedPill"] "модель не загружена"
    div_ [class_ "panel-card"] $ do
      div_ [class_ "panel-head"] $ do
        h2_ "Таблица «вариант → верных / RAM / скорость»"
        span_ [class_ "muted tiny"] "обновляется после каждого вопроса"
      div_ [class_ "table-wrap"] $ do
        table_ [class_ "table"] $ do
          thead_ $ tr_ $ do
            th_ "вариант"
            th_ "группа"
            th_ "статус"
            th_ "верных"
            th_ "ловушки"
            th_ "RAM пик"
            th_ "ΔRAM"
            th_ "VRAM пик"
            th_ "tok/s"
            th_ "TTFT"
            th_ "prompt"
          tbody_ $ do
            template_ [xFor "v in variants", attr ":key" "v.key"] $ do
              tr_
                [ attr ":class" "{'row-current': v.key===bench.variantKey, 'row-ok': v.status==='done' && v.summary.correct>=7, 'row-bad': v.status==='error'}"
                ] $ do
                  td_ $ do
                    div_ [class_ "cell-main", xText "v.plan.label"] ""
                    div_ [class_ "cell-sub", xText "v.plan.modelKey"] ""
                  td_ [class_ "num", xText "groupLabel(v.plan.group)"] ""
                  td_ $ span_ [class_ "status", attr ":class" "statusClass(v.status)", xText "statusLabel(v.status)"] ""
                  td_ [class_ "num", xText "v.summary.correct + '/' + v.summary.questions"] ""
                  td_ [class_ "num", xText "v.summary.trapsCorrect + '/' + v.summary.traps"] ""
                  td_ [class_ "num", xText "gib(v.ramPeakMb)"] ""
                  td_ [class_ "num", xText "gib(v.ramDeltaMb)"] ""
                  td_ [class_ "num", xText "gib(v.vramPeakMb)"] ""
                  td_ [class_ "num", xText "Math.round(v.summary.avgTokPerSec)"] ""
                  td_ [class_ "num", xText "Math.round(v.summary.avgTtftMs) + ' мс'"] ""
                  td_ [class_ "num", xText "Math.round(v.summary.avgPromptTokens)"] ""
    div_ [class_ "recommend-card", xShow "bench.report && bench.report.recommendation"] $ do
      div_ [class_ "reco-mark"] "★"
      div_ [class_ "reco-body"] $ do
        h2_ "Выбранная конфигурация"
        div_ [class_ "reco-label", xText "bench.report && bench.report.recommendation ? bench.report.recommendation.label : ''"] ""
        div_ [class_ "reco-metrics"] $ do
          span_ [class_ "badge good", xText "recoCorrect"] ""
          span_ [class_ "badge", xText "recoRam"] ""
          span_ [class_ "badge", xText "recoTps"] ""
          span_ [class_ "badge", xText "recoTtft"] ""
        p_ [class_ "reco-why", xText "bench.report && bench.report.recommendation ? bench.report.recommendation.why : ''"] ""
        p_ [class_ "muted tiny", xText "bench.report && bench.report.recommendation ? bench.report.recommendation.rule : ''"] ""
      div_ [class_ "reco-actions"] $ do
        button_ [class_ "button primary small", atClick "loadRecommended()"] "Загрузить выбранную"
    div_ [class_ "panel-card", xShow "bench.report && bench.report.comparisons.length"] $ do
      div_ [class_ "panel-head"] $ do
        h2_ "Сравнение"
        span_ [class_ "muted tiny"] "цифры из этого прогона"
      div_ [class_ "comparison-grid"] $ do
        template_ [xFor "c in (bench.report ? bench.report.comparisons : [])", attr ":key" "c.title"] $ do
          div_ [class_ "comparison", attr ":class" "'tone-'+c.tone"] $ do
            div_ [class_ "comparison-title", xText "c.title"] ""
            div_ [class_ "comparison-detail", xText "c.detail"] ""
    div_ [class_ "charts-grid", xShow "bench.report && bench.report.variants.length"] $ do
      div_ [class_ "panel-card chart-card"] $ do
        h2_ "Качество vs ΔRAM"
        canvas_ [id_ "chart-quality", height_ "260"] ""
      div_ [class_ "panel-card chart-card"] $ do
        h2_ "Скорость и TTFT"
        canvas_ [id_ "chart-speed", height_ "260"] ""
    div_ [class_ "panel-card", xShow "bench.report && bench.report.notes.length"] $ do
      h2_ "Методика и замечания"
      ul_ [class_ "notes"] $ do
        template_ [xFor "n in (bench.report ? bench.report.notes : [])", attr ":key" "n"] $ li_ [xText "n"] ""

planTab :: [VariantPlan] -> IndexSummary -> Hardware -> [ModelInfo] -> Int -> Html ()
planTab plan idx hw models ramBudget =
  section_ [class_ "tab-panel", xShow "tab==='plan'", attr "x-cloak" ""] $ do
    div_ [class_ "toolbar panel-card"] $ do
      div_ $ do
        h2_ "Матрица вариантов"
        p_ [class_ "muted tiny"] "План строится из установленных в LM Studio квантований. Недостающие строки видны, но пропускаются; кнопка «Скачать недостающие» вызывает lms get."
      div_ [class_ "toolbar-actions"] $ do
        button_ [class_ "button ghost small", atClick "refresh()"] "Обновить"
        button_ [class_ "button primary small", atClick "downloadMissing()"] "Скачать недостающие"
    div_ [class_ "panel-card"] $ do
      div_ [class_ "table-wrap"] $ do
        table_ [class_ "table table-plan"] $ do
          thead_ $ tr_ $ do
            th_ "вариант"
            th_ "группа"
            th_ "модель"
            th_ "квант"
            th_ "ctx"
            th_ "шаблон"
            th_ "размер"
            th_ "на диске"
          tbody_ $ mapM_ planRow plan
    div_ [class_ "grid-2"] $ do
      div_ [class_ "panel-card"] $ do
        h2_ "Железо"
        div_ [class_ "kv"] $ do
          span_ (toHtml ("GPU: " <> hwGpuName hw))
          span_ (toHtml ("CPU: " <> hwCpuName hw <> " · " <> T.pack (show (hwThreads hw)) <> " потоков"))
          span_ (toHtml (vramText hw))
          span_ (toHtml (ramText hw))
          span_ (toHtml ("бюджет ΔRAM: " <> f1 (fromIntegral ramBudget / 1024) <> " GiB"))
      div_ [class_ "panel-card"] $ do
        h2_ "Индекс Дня 21"
        indexSummaryView idx
    div_ [class_ "panel-card"] $ do
      h2_ "Установленные варианты LM Studio"
      div_ [class_ "models-grid"] $ forM_ models modelCard

planRow :: VariantPlan -> Html ()
planRow p =
  tr_ [class_ (if vpAvailable p then "" else "row-missing")] $ do
    td_ $ do
      div_ [class_ "cell-main"] (toHtml (vpLabel p))
      div_ [class_ "cell-sub"] (toHtml (vpKey p))
    td_ (toHtml (groupLabel (vpGroup p)))
    td_ $ do
      div_ (toHtml (vpModelKey p))
      div_ [class_ "cell-sub"] (toHtml (vpModelDisplay p))
    td_ (toHtml (vpQuant p))
    td_ [class_ "num"] (toHtml (ctxLabel (vpCtx p)))
    td_ (toHtml (vpTemplateLabel p))
    td_ [class_ "num"] (toHtml (if vpSizeBytes p > 0 then sizeLabel (vpSizeBytes p) else "—"))
    td_ $ do
      span_
        [ class_ (if vpAvailable p then "status status-done" else "status status-error")
        ]
        (toHtml (if vpAvailable p then ("да" :: Text) else "нет"))
      when (not (T.null (vpNote p))) $ div_ [class_ "cell-sub"] (toHtml (vpNote p))

modelCard :: ModelInfo -> Html ()
modelCard m =
  div_ [class_ "model-card"] $ do
    div_ [class_ "model-name"] (toHtml (mDisplay m))
    div_ [class_ "muted tiny"] (toHtml (mKey m))
    div_ [class_ "model-meta"] $ do
      span_ [class_ "badge"] (toHtml (mQuant m))
      span_ [class_ "badge"] (toHtml (mParams m))
      span_ [class_ "badge"] (toHtml (sizeLabel (mSizeBytes m)))
      span_ [class_ "badge"] (toHtml ("ctx max " <> T.pack (show (mMaxCtx m))))

answersTab :: Html ()
answersTab =
  section_ [class_ "tab-panel", xShow "tab==='answers'", attr "x-cloak" ""] $ do
    div_ [class_ "toolbar panel-card"] $ do
      div_ $ do
        h2_ "Ответы по вопросам"
        p_ [class_ "muted tiny"] "Для каждого варианта видно, какие ответы засчитаны, где модель отказалась и где сочинила факт."
      div_ [class_ "toolbar-actions"] $ do
        a_ [href_ "/api/results/summary.csv", class_ "button ghost small"] "CSV сводка"
        a_ [href_ "/api/results/questions.csv", class_ "button ghost small"] "CSV ответы"
        a_ [href_ "/api/results.json", class_ "button ghost small"] "JSON"
    template_ [xFor "v in variants", attr ":key" "v.key"] $ do
      details_ [class_ "bench-variant panel-card", attr ":open" "v.status==='done' ? true : null"] $ do
        summary_ $ do
          span_ [xText "v.plan.label"] ""
          span_ [class_ "badge", xText "v.summary.correct + '/' + v.summary.questions"] ""
          span_ [class_ "badge", xText "'RAM ' + gib(v.ramPeakMb) + ' (Δ' + gib(v.ramDeltaMb) + ')'"] ""
          span_ [class_ "badge", xText "Math.round(v.summary.avgTokPerSec) + ' tok/s'"] ""
        div_ [class_ "table-wrap"] $ do
          table_ [class_ "table table-detail"] $ do
            thead_ $ tr_ $ do
              th_ "#"
              th_ "вопрос"
              th_ "итог"
              th_ "ловушка"
              th_ "TTFT"
              th_ "tok/s"
              th_ "prompt"
              th_ "ответ"
            tbody_ $ do
              template_ [xFor "row in v.rows", attr ":key" "row.id"] $ do
                tr_ [attr ":class" "row.correct ? 'row-ok' : 'row-bad'"] $ do
                  td_ [class_ "num", xText "row.id"] ""
                  td_ [xText "row.question"] ""
                  td_ $ span_ [class_ "status", attr ":class" "row.correct ? 'status-done' : 'status-error'", xText "row.correct ? 'верно' : 'неверно'"] ""
                  td_ [class_ "num", xText "row.trap ? 'да' : '—'"] ""
                  td_ [class_ "num", xText "row.ttftMs + ' мс'"] ""
                  td_ [class_ "num", xText "Math.round(row.tokPerSec)"] ""
                  td_ [class_ "num", xText "row.promptTokens"] ""
                  td_ $ details_ [] $ do
                    summary_ [xText "row.answer ? row.answer.slice(0, 120) + '…' : (row.error || '—')"] ""
                    div_ [class_ "kv"] $ do
                      span_ [xText "'matched: ' + (row.matched.length ? row.matched.join(', ') : '—')"] ""
                      span_ [xText "'expected: ' + row.expected"] ""
                      span_ [xText "'refusal: ' + (row.refusal ? 'да' : 'нет') + ' · hallucination: ' + (row.hallucination ? 'да' : 'нет')"] ""
                      span_ [xText "'context: ' + row.contextChunks + ' чанков · ≈' + row.contextTokens + ' ток.'"] ""
                    pre_ [class_ "json", xText "row.answer"] ""
    div_ [class_ "empty-state", xShow "variants.length===0"] $ do
      h2_ "Пока нет прогона"
      p_ [class_ "muted"] "Запустите все варианты на вкладке «Запуск»."

methodTab :: Html ()
methodTab =
  section_ [class_ "tab-panel", xShow "tab==='method'", attr "x-cloak" ""] $ do
    div_ [class_ "panel-card"] $ do
      h2_ "10 контрольных вопросов"
      p_ [class_ "muted tiny"] "Вопросы и критерии взяты из Дня 28, чтобы результат был сопоставим. Верность эвристическая: ≥2 группы ключевых слов для факта, явный отказ для ловушки."
      ol_ [class_ "questions"] $ mapM_ renderQuestion controlQuestions
    div_ [class_ "panel-card"] $ do
      h2_ "Prompt-шаблоны"
      div_ [class_ "template-grid"] $ forM_ templates templateCard
    div_ [class_ "panel-card"] $ do
      h2_ "Что и как измеряется"
      ul_ [class_ "notes"] $ do
        li_ "Верных — сумма correct по 10 вопросам; ловушки считаются отдельно."
        li_ "RAM — MemTotal − MemAvailable из /proc/meminfo; пик снимается каждые 350 мс, ΔRAM — над состоянием после unload всех моделей."
        li_ "VRAM — mem_info_vram_used из sysfs; пик по тем же сэмплам."
        li_ "tok/s — completion_tokens / (total − TTFT), чистая скорость декодирования без префилла."
        li_ "TTFT — время до первого непустого delta content/reasoning в SSE-стриме."
        li_ "Qwen3 запускается с /no_think, чтобы reasoning-токены не искажали сравнение prompt-шаблонов."
        li_ "Между вариантами все модели выгружаются, затем загружается ровно один вариант с нужным ctx и GPU offload=max."

renderQuestion :: ControlQuestion -> Html ()
renderQuestion q =
  li_ $ do
    div_ [class_ "q-line"] $ do
      span_ [class_ "badge"] (toHtml ("Q" <> T.pack (show (cqId q))))
      span_ [] (toHtml (cqQuestion q))
      when (cqTrap q) $ span_ [class_ "badge badge-warn"] "ловушка"
    div_ [class_ "muted tiny"] (toHtml (cqCategory q <> " · " <> cqExpectedNote q))

templateCard :: Template -> Html ()
templateCard t =
  div_ [class_ "template-card"] $ do
    div_ [class_ "template-name"] (toHtml (tLabel t))
    div_ [class_ "badge"] (toHtml (tKey t))
    p_ [class_ "muted tiny"] (toHtml (tDescription t))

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
    span_ [] (toHtml ("чанки: " <> T.intercalate ", " [ssName s <> " " <> T.pack (show (ssChunks s)) | s <- isStrategies idx]))

sidebar :: [ModelInfo] -> Hardware -> Bool -> [PsEntry] -> IndexSummary -> [VariantPlan] -> Int -> Html ()
sidebar models hw _up loadedPs idx plan ramBudget =
  aside_ [class_ "sidebar"] $ do
    div_ [class_ "brand"] $ do
      span_ [class_ "brand-mark"] "29"
      span_ [class_ "brand-text"] $ do
        strong_ $ "Local" >> br_ [] >> "LLM"
        small_ "AI Advent · Day 29"
    div_ [class_ "panel"] $ do
      h2_ "Текущая модель"
      div_ [class_ "model-state"] $ do
        div_ [class_ "state-main", xText "loadedLabel"] (toHtml (loadedLabel models loadedPs))
        div_ [class_ "state-sub", xText "loadedCtxLabel"] (toHtml (loadedCtx loadedPs))
      div_ [class_ "row-actions"] $ do
        button_ [class_ "button small", atClick "loadSelected()"] "Загрузить"
        button_ [class_ "button ghost small", atClick "unloadModel()"] "Выгрузить"
      div_ [class_ "hw-line"] $ do
        span_ [xText "vramLabel"] (toHtml (vramText hw))
        span_ [xText "ramLabel"] (toHtml (ramText hw))
    div_ [class_ "panel"] $ do
      h2_ "Матрица"
      div_ [class_ "mini-stats"] $ do
        div_ $ do
          strong_ (toHtml (T.pack (show (length [p | p <- plan, vpAvailable p]))))
          span_ " доступно"
        div_ $ do
          strong_ (toHtml (T.pack (show (length plan))))
          span_ " всего"
        div_ $ do
          strong_ (toHtml (f1 (fromIntegral ramBudget / 1024) <> " GiB"))
          span_ " бюджет"
      div_ [class_ "row-actions"] $ do
        button_ [class_ "button primary small", atClick "runAll()"] "Запустить всё"
        button_ [class_ "button ghost small", atClick "showPlan()"] "Все варианты"
    div_ [class_ "panel"] $ do
      h2_ "Быстрые действия"
      div_ [class_ "test-list"] $ do
        button_ [class_ "button ghost small", atClick "runQuick()"] "Быстрый прогон (3 вопроса)"
        button_ [class_ "button ghost small", atClick "downloadMissing()"] "Скачать недостающие"
        button_ [class_ "button ghost small", atClick "resetBench()"] "Сбросить результаты"
    div_ [class_ "panel"] $ do
      h2_ "Индекс"
      div_ [class_ "mini-index"] $ do
        span_ [xText "indexLine"] (toHtml (indexLineText idx))
    div_ [class_ "panel lifecycle-panel"] $ do
      h2_ "Журнал событий"
      pre_ [id_ "lifecycle", class_ "lifecycle-log"] ""
    div_ [class_ "sidebar-foot"] $ do
      div_ [class_ "mini-status"] $ do
        span_ [class_ "dot", attr ":class" "{'dot-ok': wsOk}"] ""
        span_ [xText "connLabel"] "подключение…"
      div_ [class_ "sidebar-meta"] $ do
        span_ "Haskell · LM Studio"
        span_ "v1.0"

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

indexLineText :: IndexSummary -> Text
indexLineText idx =
  case isStrategies idx of
    [] -> if isError idx == Nothing then "нет данных" else "индекс не загружен"
    ss ->
      T.intercalate " · " [ssName s <> " " <> T.pack (show (ssChunks s)) | s <- ss]
        <> " · " <> T.pack (show (isLoadMs idx)) <> " мс"
