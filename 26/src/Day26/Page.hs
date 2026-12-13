{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}

module Day26.Page
  ( labPage
  , modelsTable
  , resultsTable
  ) where

import Data.List (find)
import Data.Maybe (fromMaybe, isJust, listToMaybe)
import Data.Text (Text)
import qualified Data.Text as T
import Data.Time (defaultTimeLocale, formatTime)
import Day26.Types
import Lucid
import Lucid.Base (makeAttribute)
import Text.Printf (printf)

-- | Monomorphic tag wrappers. Lucid 2.11 overloads tags to accept either an
-- attribute list or children; a bare @div_ $ do ...@ becomes ambiguous, so the
-- content form is pinned to @Html ()@ here.
h1c, divc, strongc, trc, tdc, theadc, tbodyc, headc :: Html () -> Html ()
h1c = h1_
divc = div_
strongc = strong_
trc = tr_
tdc = td_
theadc = thead_
tbodyc = tbody_
headc = head_

brc :: Html ()
brc = br_ []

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

xCloak :: Attribute
xCloak = attr "x-cloak" ""

atClick :: Text -> Attribute
atClick = attr "@click"

hxGet :: Text -> Attribute
hxGet = attr "hx-get"

hxTrigger :: Text -> Attribute
hxTrigger = attr "hx-trigger"

hxSwap :: Text -> Attribute
hxSwap = attr "hx-swap"

f1 :: Double -> Text
f1 = T.pack . printf "%.1f"

msLabel :: Int -> Text
msLabel ms
  | ms >= 1000 = f1 (fromIntegral ms / 1000) <> " с"
  | otherwise = T.pack (show ms) <> " мс"

sizeLabel :: Integer -> Text
sizeLabel n = f1 (fromIntegral n / (1024 * 1024 * 1024 :: Double)) <> " GiB"

gpuShort :: Text -> Text
gpuShort name =
  case T.breakOn "Radeon " name of
    (_, rest)
      | not (T.null rest) -> T.strip (T.takeWhile (\c -> c /= ']' && c /= '/') rest)
    _ -> T.take 30 name

vramText :: Hardware -> Text
vramText hw =
  "VRAM "
    <> f1 (fromIntegral (hwVramUsedMb hw) / 1024)
    <> " / "
    <> f1 (fromIntegral (hwVramTotalMb hw) / 1024)
    <> " GiB"

ramValueText :: Hardware -> Text
ramValueText hw =
  f1 (fromIntegral (hwRamUsedMb hw) / 1024)
    <> " / "
    <> f1 (fromIntegral (hwRamTotalMb hw) / 1024)
    <> " GiB"

ramText :: Hardware -> Text
ramText hw = "RAM " <> ramValueText hw

cpuText :: Hardware -> Text
cpuText hw =
  hwCpuName hw <> " · " <> T.pack (show (hwThreads hw)) <> " потоков"

barPct :: Int -> Int -> Text
barPct used total = T.pack (show (round (pct used total) :: Int)) <> "%"

bestTokText :: [RunResult] -> Text
bestTokText rs =
  case [rrTokPerSec r | r <- rs, rrTokPerSec r > 0, rrCompletionTokens r >= 32] of
    [] -> "—"
    xs -> f1 (maximum xs)

maxCtxText :: [RunResult] -> Text
maxCtxText rs =
  case [rrCtx r | r <- rs, not (isJust (rrError r)), rrCtx r > 0] of
    [] -> "—"
    xs -> ctxLabel (maximum xs)

failuresText :: [RunResult] -> Text
failuresText rs = T.pack (show (length (filter (isJust . rrError) rs)))

boundarySummaryText :: [RunResult] -> Text
boundarySummaryText rs
  | null rs = "Запусти свип контекста и тест большой модели, чтобы увидеть реальную границу."
  | otherwise =
      "Лучший результат "
        <> bestTokText rs
        <> " tok/s, максимум "
        <> maxCtxText rs
        <> " контекста, отказов: "
        <> failuresText rs
        <> "."

ctxLabel :: Int -> Text
ctxLabel n
  | n >= 1024 = T.pack (show (n `div` 1024)) <> "k"
  | otherwise = T.pack (show n)

kindLabel :: Text -> Text
kindLabel k = fromMaybe k $ lookup k table
  where
    table =
      [ ("run", "запрос")
      , ("ctx", "ctx sweep")
      , ("offload", "offload")
      , ("boundary-ctx", "граница ctx")
      , ("boundary-model", "большая модель")
      ]

kindClass :: Text -> Text
kindClass k = case k of
  "run" -> "badge badge-mint"
  "ctx" -> "badge badge-blue"
  "offload" -> "badge badge-purple"
  "boundary-ctx" -> "badge badge-amber"
  "boundary-model" -> "badge badge-red"
  _ -> "badge"

labPage :: [ModelInfo] -> [RunResult] -> Hardware -> Bool -> Text -> Html ()
labPage models results hw lmUp initialJson =
  html_ [lang_ "ru"] $ do
    headc $ do
      meta_ [charset_ "utf-8"]
      meta_ [name_ "viewport", content_ "width=device-width, initial-scale=1"]
      title_ "Day 26 · Локальная LLM и бюджет железа"
      link_ [rel_ "stylesheet", href_ "/styles.css"]
      script_ [src_ "/vendor/htmx.min.js"] ("" :: Text)
      script_ [src_ "/vendor/chart.umd.min.js"] ("" :: Text)
      script_ [] (toHtmlRaw ("window.__INITIAL__ = " <> initialJson <> ";"))
      script_ [src_ "/app.js", defer_ ""] ("" :: Text)
      script_ [src_ "/vendor/alpine.min.js", defer_ ""] ("" :: Text)
    body_ [xData "lab()"] $ do
      div_ [class_ "ambient ambient-a"] ""
      div_ [class_ "ambient ambient-b"] ""
      div_ [class_ "shell"] $ do
        sidebar
        main_ [class_ "main"] $ do
          topbar hw lmUp
          overview models results hw
          modelView models
          chatView results
          sweepsView
          resultsView results

sidebar :: Html ()
sidebar =
  aside_ [class_ "sidebar"] $ do
    a_ [class_ "brand", href_ "#"] $ do
      span_ [class_ "brand-mark"] "26"
      span_ [class_ "brand-text"] $ do
        strongc $ "Local LLM" >> brc >> "Budget Lab"
        small_ "AI Advent · Day 26"
    nav_ [class_ "nav"] $ do
      navBtn "overview" "◈" "Обзор"
      navBtn "model" "▣" "Модель"
      navBtn "chat" "✦" "Запросы"
      navBtn "sweeps" "⌁" "Свипы и границы"
      navBtn "results" "▤" "Результаты"
    div_ [class_ "sidebar-foot"] $ do
      div_ [class_ "mini-status"] $ do
        span_ [class_ "dot", attr ":class" "{'dot-ok': wsOk}"] ""
        span_ [xText "wsLabel"] "подключение…"
      div_ [class_ "sidebar-meta"] $ do
        span_ "Haskell · LM Studio"
        span_ "v0.1"
  where
    navBtn :: Text -> Text -> Text -> Html ()
    navBtn key icon label =
      button_
        [ class_ "nav-item"
        , attr ":class" ("{active: tab==='" <> key <> "'}")
        , atClick ("setTab('" <> key <> "')")
        ]
        $ do
          span_ [class_ "nav-icon"] (toHtml icon)
          span_ (toHtml label)

topbar :: Hardware -> Bool -> Html ()
topbar hw up =
  header_ [class_ "topbar"] $ do
    div_ [class_ "crumbs"] $ do
      span_ [class_ "crumbs-dim"] "AI Advent"
      span_ [class_ "crumbs-sep"] "/"
      span_ "Day 26"
      span_ [class_ "crumbs-sep"] "/"
      strong_ [xText "tabTitle"] "Обзор"
    div_ [class_ "topbar-actions"] $ do
      div_
        [ class_ ("pill" <> if up then "" else " pill-off")
        , attr ":class" "{'pill-off': !lmUp}"
        ]
        $ do
          span_ [class_ "pill-dot"] ""
          span_ [xText "lmLabel"] (if up then "LM Studio online" else "LM Studio offline")
      div_ [class_ "pill"] $ span_ (toHtml (gpuShort (hwGpuName hw)))
      div_ [class_ "pill"] $ span_ [xText "vramLabel"] (toHtml (vramText hw))
      div_ [class_ "pill"] $ span_ [xText "ramLabel"] (toHtml (ramText hw))
      div_ [class_ "pill", attr ":class" "{'pill-busy': running}"] $ do
        span_ [xText "busyLabel"] "idle"

overview :: [ModelInfo] -> [RunResult] -> Hardware -> Html ()
overview models results hw =
  section_ [class_ "view", xShow "tab==='overview'", xCloak] $ do
    div_ [class_ "hero"] $ do
      div_ [class_ "hero-copy"] $ do
        div_ [class_ "eyebrow"] $ do
          span_ [class_ "eyebrow-line"] ""
          "День 26 · запуск локальной LLM и бюджет железа"
        h1c $ do
          "Где заканчивается"
          brc
          span_ [class_ "grad"] "твоё железо"
        p_ [class_ "hero-lead"] $ do
          "LM Studio, локальная модель и HTTP API. Ниже — загрузка в память,"
          " токены в секунду, короткий и длинный промпт, свипы контекста"
          " и границы, за которыми модель уже не работает."
      div_ [class_ "hero-actions"] $ do
        button_ [class_ "button button-primary", atClick "runThree()"] $ do
          "Прогнать 3 запроса " >> span_ "→"
        button_ [class_ "button button-ghost", atClick "setTab('model')"] "Загрузить модель"
        button_ [class_ "button button-ghost", atClick "setTab('results')"] "Таблица замеров"

    div_ [class_ "grid grid-4"] $ do
      div_ [class_ "card stat"] $ do
        div_ [class_ "stat-label"] "GPU · VRAM"
        div_ [class_ "stat-value", xText "hwGpuShort"] (toHtml (gpuShort (hwGpuName hw)))
        div_ [class_ "stat-sub", xText "vramLabel"] (toHtml (vramText hw))
        div_ [class_ "bar"] $ div_ [class_ "bar-fill bar-mint", style_ ("width:" <> barPct (hwVramUsedMb hw) (hwVramTotalMb hw)), attr ":style" "'width:'+vramPct+'%'"] ""
      div_ [class_ "card stat"] $ do
        div_ [class_ "stat-label"] "RAM"
        div_ [class_ "stat-value", xText "ramValue"] (toHtml (ramValueText hw))
        div_ [class_ "stat-sub", xText "ramSub"] (toHtml (cpuText hw))
        div_ [class_ "bar"] $ div_ [class_ "bar-fill bar-blue", style_ ("width:" <> barPct (hwRamUsedMb hw) (hwRamTotalMb hw)), attr ":style" "'width:'+ramPct+'%'"] ""
      div_ [class_ "card stat"] $ do
        div_ [class_ "stat-label"] "Загруженная модель"
        div_ [class_ "stat-value small", xText "loadedModelLabel"] (toHtml (maybe "не загружена" mDisplay (find ((== "loaded") . mState) models)))
        div_ [class_ "stat-sub", xText "loadedCtxLabel"] (toHtml (maybe "—" (\m -> fromMaybe "default" (mIdentifier m) <> " · ctx " <> ctxLabel (fromMaybe 0 (mCtxLoaded m))) (find ((== "loaded") . mState) models)))
      div_ [class_ "card stat"] $ do
        div_ [class_ "stat-label"] "Последний замер"
        div_ [class_ "stat-value", xText "lastTokLabel"] (toHtml (maybe "—" (\r -> f1 (rrTokPerSec r) <> " tok/s") (listToMaybe results)))
        div_ [class_ "stat-sub", xText "lastTtftLabel"] (toHtml (maybe "—" (\r -> "TTFT " <> T.pack (show (rrTtftMs r)) <> " мс · " <> T.pack (show (rrCompletionTokens r)) <> " токенов") (listToMaybe results)))

    div_ [class_ "grid grid-2"] $ do
      div_ [class_ "card"] $ do
        div_ [class_ "card-head"] $ do
          h2_ "Быстрый старт"
          span_ [class_ "muted"] "3 запроса разной сложности"
        p_ [class_ "muted"] $ do
          "Короткий факт, рассуждение с кодом и длинный текст на ~2k токенов."
          " Кнопка ниже прогоняет все три подряд и складывает замеры в таблицу."
        div_ [class_ "preset-list"] $ do
          presetRow "short" "Короткий" "Один факт, минимум токенов"
          presetRow "medium" "Средний" "Объяснение в 5 пунктах"
          presetRow "long" "Длинный" "Пересказ ~2k токенов контекста"
        div_ [class_ "row-actions"] $ do
          button_ [class_ "button button-primary", attr ":disabled" "running", atClick "runThree()"] "Прогнать все 3"
          button_ [class_ "button button-ghost", atClick "setTab('chat')"] "Свой промпт"
      div_ [class_ "card"] $ do
        div_ [class_ "card-head"] $ do
          h2_ "Границы на этом железе"
          span_ [class_ "muted"] "по сохранённым замерам"
        div_ [class_ "boundary-grid"] $ do
          boundaryStat "Макс. контекст" "boundaryCtxLabel" (maxCtxText results)
          boundaryStat "Лучший tok/s" "bestTokLabel" (bestTokText results)
          boundaryStat "Всего замеров" "totalRunsLabel" (T.pack (show (length results)))
          boundaryStat "Отказов" "failuresLabel" (failuresText results)
        p_ [class_ "muted small", xText "boundarySummary"] (toHtml (boundarySummaryText results))
        div_ [class_ "row-actions"] $ do
          button_ [class_ "button button-ghost", atClick "setTab('sweeps')"] "К свипам"
  where
    presetRow :: Text -> Text -> Text -> Html ()
    presetRow key label hint =
      div_ [class_ "preset-row"] $ do
        divc $ do
          strong_ (toHtml label)
          span_ [class_ "muted"] (toHtml hint)
        button_ [class_ "button button-mini", atClick ("runPreset('" <> key <> "')")] "Запустить"
    boundaryStat :: Text -> Text -> Text -> Html ()
    boundaryStat label expr initial =
      div_ [class_ "boundary-stat"] $ do
        span_ [class_ "muted"] (toHtml label)
        strong_ [xText expr] (toHtml initial)

modelView :: [ModelInfo] -> Html ()
modelView models =
  section_ [class_ "view", xShow "tab==='model'", xCloak] $ do
    div_ [class_ "view-head"] $ do
      h1_ "Модель"
      p_ [class_ "muted"] $ do
        "Загрузка через " >> code_ "lms load" >> " с явным контекстом и GPU offload."
        " Время загрузки берётся из вывода CLI, пик памяти — из sysfs."
    div_ [class_ "grid grid-2"] $ do
      div_ [class_ "card"] $ do
        div_ [class_ "card-head"] $ do
          h2_ "Загрузка"
          span_ [class_ "muted"] "lms load --gpu … -c …"
        div_ [class_ "form-grid"] $ do
          field "Модель" $ select_ [id_ "model-select", xModel "model", class_ "input"] (mapM_ modelOption models)
          field "Контекст" $ select_ [id_ "ctx-select", xModel "ctx", class_ "input"] (mapM_ ctxOption [2048, 4096, 8192, 16384, 32768])
          field "GPU offload" $ select_ [id_ "gpu-select", xModel "gpu", class_ "input"] (mapM_ gpuOption [("max", "max"), ("0.75", "75%"), ("0.5", "50%"), ("0.25", "25%"), ("off", "off")])
          field "TTL" $ select_ [id_ "ttl-select", xModel "ttl", class_ "input"] (mapM_ ttlOption [600, 1800, 3600])
        div_ [class_ "row-actions"] $ do
          button_ [class_ "button button-primary", attr ":disabled" "running || busy", atClick "loadModel()"] "Загрузить и замерить"
          button_ [class_ "button button-ghost", attr ":disabled" "running || busy", atClick "unloadAll()"] "Выгрузить всё"
        div_ [class_ "load-result", xShow "loadInfo"] $ do
          div_ [class_ "load-big", xText "loadInfo"] ""
          div_ [class_ "load-log", xText "loadLog"] ""
        p_ [class_ "muted small"] $ do
          "Повторная загрузка той же модели с тем же контекстом переиспользует"
          " уже загруженный инстанс (identifier совпадает) — это и есть «последующие» запуски."
      div_ [class_ "card"] $ do
        div_ [class_ "card-head"] $ do
          h2_ "Модели на диске"
          span_ [class_ "muted"] "lms ls --json"
        div_
          [ id_ "models-panel"
          , hxGet "/partials/models"
          , hxTrigger "load, every 20s"
          , hxSwap "innerHTML"
          ]
          $ modelsTable models

chatView :: [RunResult] -> Html ()
chatView rows =
  section_ [class_ "view", xShow "tab==='chat'", xCloak] $ do
    div_ [class_ "view-head"] $ do
      h1_ "Запросы"
      p_ [class_ "muted"] $ do
        "Стриминг токенов по WebSocket. Qwen3 «думает» — reasoning показан отдельно,"
        " чтобы токены/с и TTFT были сопоставимы."
    div_ [class_ "grid grid-2"] $ do
      div_ [class_ "card"] $ do
        div_ [class_ "card-head"] $ do
          h2_ "Промпт"
          span_ [class_ "muted"] "стриминг + метрики"
        div_ [class_ "chips"] $ do
          chip "short" "Короткий"
          chip "medium" "Средний"
          chip "long" "Длинный"
        textarea_
          [ id_ "prompt"
          , class_ "input textarea"
          , rows_ "6"
          , xModel "prompt"
          , placeholder_ "Спросите локальную модель…"
          ]
          ""
        div_ [class_ "form-row"] $ do
          label_ [class_ "field-inline"] $ do
            span_ "max tokens"
            select_ [xModel "maxTokens", class_ "input input-mini"] (mapM_ maxTokOption [64, 128, 256, 512, 1024])
          label_ [class_ "check"] $ do
            input_ [type_ "checkbox", xModel "think"]
            span_ "thinking"
          button_ [class_ "button button-primary", attr ":disabled" "running", atClick "runManual()"] "Отправить"
        div_ [class_ "notice notice-error", xShow "err", xText "err"] ""
      div_ [class_ "card"] $ do
        div_ [class_ "card-head"] $ do
          h2_ "Ответ"
          span_ [class_ "muted", xText "runLabel"] "—"
        pre_ [id_ "out-content", class_ "output", xText "currentText"] "Здесь появится ответ…"
        details_ [class_ "reasoning", xShow "currentReasoning.length > 0"] $ do
          summary_ "Размышления модели"
          pre_ [class_ "output output-dim", xText "currentReasoning"] ""
        div_ [class_ "metrics"] $ do
          metric "TTFT" "lastRun ? lastRun.ttftMs + ' мс' : '—'"
          metric "tok/s" "lastRun ? lastRun.tokPerSec.toFixed(1) : '—'"
          metric "prompt tok" "lastRun ? lastRun.promptTokens : '—'"
          metric "gen tok" "lastRun ? lastRun.completionTokens : '—'"
          metric "VRAM пик" "lastRun ? lastRun.vramPeakMb + ' МБ' : '—'"
          metric "RAM пик" "lastRun ? lastRun.ramPeakMb + ' МБ' : '—'"
    div_ [class_ "card"] $ do
      div_ [class_ "card-head"] $ do
        h2_ "Последние запросы"
        span_ [class_ "muted"] "results/results.json"
      div_ [id_ "runs-panel", hxGet "/partials/results", hxTrigger "load", hxSwap "innerHTML"] $ resultsTable (take 200 rows)
  where
    chip :: Text -> Text -> Html ()
    chip key label =
      button_ [class_ "chip", atClick ("usePreset('" <> key <> "')")] (toHtml label)
    maxTokOption :: Int -> Html ()
    maxTokOption n = option_ [value_ (T.pack (show n))] (toHtml (T.pack (show n)))

sweepsView :: Html ()
sweepsView =
  section_ [class_ "view", xShow "tab==='sweeps'", xCloak] $ do
    div_ [class_ "view-head"] $ do
      h1_ "Свипы и границы"
      p_ [class_ "muted"] $ do
        "Каждый шаг: выгрузка → загрузка с новым контекстом/offload → запрос."
        " Точки складываются в таблицу и на график."
    div_ [class_ "grid grid-2"] $ do
      div_ [class_ "card"] $ do
        div_ [class_ "card-head"] $ do
          h2_ "Свип контекста"
          span_ [class_ "muted"] "tok/s и память от 2k до 32k"
        div_ [class_ "chips"] $ mapM_ ctxCheck [2048, 4096, 8192, 16384, 32768]
        div_ [class_ "row-actions"] $ do
          button_ [class_ "button button-primary", attr ":disabled" "jobRunning || busy", atClick "sweepContext()"] "Запустить свип"
        div_ [class_ "chart-box"] $ canvas_ [id_ "ctx-chart"] ""
      div_ [class_ "card"] $ do
        div_ [class_ "card-head"] $ do
          h2_ "GPU offload"
          span_ [class_ "muted"] "0 → 100% слоёв на GPU"
        div_ [class_ "chips"] $ mapM_ ratioCheck [(0, "0%"), (0.25, "25%"), (0.5, "50%"), (0.75, "75%"), (1, "100%")]
        div_ [class_ "row-actions"] $ do
          button_ [class_ "button button-primary", attr ":disabled" "jobRunning || busy", atClick "sweepOffload()"] "Запустить свип"
        div_ [class_ "chart-box"] $ canvas_ [id_ "offload-chart"] ""
    div_ [class_ "grid grid-2"] $ do
      div_ [class_ "card"] $ do
        div_ [class_ "card-head"] $ do
          h2_ "Граница контекста"
          span_ [class_ "muted"] "промпт больше окна → отказ"
        p_ [class_ "muted small"] $ do
          "Модель загружается с ctx 4096, затем промпты растут. Ожидаем явный отказ LM Studio (event: error)."
        div_ [class_ "chips"] $ mapM_ sizeCheck [500, 1000, 2000, 3500, 5000]
        div_ [class_ "row-actions"] $ do
          button_ [class_ "button button-primary", attr ":disabled" "jobRunning || busy", atClick "boundaryContext()"] "Проверить границу"
      div_ [class_ "card"] $ do
        div_ [class_ "card-head"] $ do
          h2_ "Большая модель"
          span_ [class_ "muted"] "на сколько хватило памяти"
        p_ [class_ "muted small"] $ do
          "35B MoE весит 20.5 GiB: в 12 ГБ VRAM не влезает, часть слоёв уходит в RAM."
          " Это и есть граница, но MoE остаётся рабочей за счёт 3B активных параметров."
        div_ [class_ "row-actions"] $ do
          button_ [class_ "button button-primary", attr ":disabled" "jobRunning || busy", atClick "boundaryBigModel()"] "Загрузить 35B и замерить"
    div_ [class_ "card"] $ do
      div_ [class_ "card-head"] $ do
        h2_ "Прогресс"
        span_ [class_ "muted", xText "jobStatus"] "нет активной задачи"
      div_ [class_ "progress"] $ div_ [class_ "progress-fill", attr ":style" "'width:'+(job ? job.progress*100 : 0)+'%'"] ""
      pre_ [id_ "job-log", class_ "output output-log", xText "jobLogText"] "лог появится здесь"
  where
    ctxCheck :: Int -> Html ()
    ctxCheck n = label_ [class_ "check"] $ do
      input_ [type_ "checkbox", value_ (T.pack (show n)), xModel "ctxList"]
      span_ (toHtml (ctxLabel n))
    ratioCheck :: (Double, Text) -> Html ()
    ratioCheck (r, label) = label_ [class_ "check"] $ do
      input_ [type_ "checkbox", value_ (T.pack (show r)), xModel "ratioList"]
      span_ (toHtml label)
    sizeCheck :: Int -> Html ()
    sizeCheck n = label_ [class_ "check"] $ do
      input_ [type_ "checkbox", value_ (T.pack (show n)), xModel "sizeList"]
      span_ (toHtml (T.pack (show n)))

resultsView :: [RunResult] -> Html ()
resultsView rows =
  section_ [class_ "view", xShow "tab==='results'", xCloak] $ do
    div_ [class_ "view-head"] $ do
      h1_ "Результаты"
      p_ [class_ "muted"] $ do
        "Все замеры пишутся в " >> code_ "results/results.json" >> " и экспортируются в CSV."
    div_ [class_ "grid grid-4"] $ do
      div_ [class_ "card stat mini"] $ do
        div_ [class_ "stat-label"] "Замеров"
        div_ [class_ "stat-value", xText "totalRunsLabel"] "0"
      div_ [class_ "card stat mini"] $ do
        div_ [class_ "stat-label"] "Лучший tok/s"
        div_ [class_ "stat-value", xText "bestTokLabel"] "—"
      div_ [class_ "card stat mini"] $ do
        div_ [class_ "stat-label"] "Макс. ctx"
        div_ [class_ "stat-value", xText "boundaryCtxLabel"] "—"
      div_ [class_ "card stat mini"] $ do
        div_ [class_ "stat-label"] "Отказов"
        div_ [class_ "stat-value", xText "failuresLabel"] "0"
    div_ [class_ "card"] $ do
      div_ [class_ "card-head"] $ do
        h2_ "Таблица замеров"
        div_ [class_ "row-actions"] $ do
          a_ [class_ "button button-ghost", href_ "/results.csv"] "Скачать CSV"
          button_ [class_ "button button-ghost", atClick "clearResults()"] "Очистить"
      div_
        [ id_ "results-panel"
        , hxGet "/partials/results"
        , hxTrigger "load, every 10s"
        , hxSwap "innerHTML"
        ]
        $ resultsTable (take 300 rows)

modelsTable :: [ModelInfo] -> Html ()
modelsTable ms =
  table_ [class_ "table"] $ do
    theadc $ trc $ mapM_ (th_ . toHtml) (["Модель", "Параметры", "Размер", "Макс. ctx", "Состояние"] :: [Text])
    tbodyc $
      if null ms
        then trc $ td_ [colspan_ "5", class_ "muted"] "Модели не найдены — проверьте LM Studio"
        else mapM_ row ms
  where
    row :: ModelInfo -> Html ()
    row m =
      trc $ do
        tdc $ do
          strong_ (toHtml (mDisplay m))
          div_ [class_ "muted mono small"] (toHtml (mKey m))
        tdc $ do
          span_ (toHtml (mParams m))
          div_ [class_ "muted mono small"] (toHtml (mArch m))
        tdc $ do
          span_ (toHtml (sizeLabel (mSizeBytes m)))
          div_ [class_ "muted small"] (toHtml (mQuant m))
        td_ (toHtml (ctxLabel (mMaxCtx m)))
        tdc $
          if mState m == "loaded"
            then span_ [class_ "badge badge-mint"] $ do
              "loaded"
              case mCtxLoaded m of
                Just c -> span_ [class_ "mono"] (toHtml (" · " <> ctxLabel c))
                Nothing -> ""
            else span_ [class_ "badge"] "not-loaded"

resultsTable :: [RunResult] -> Html ()
resultsTable rows =
  table_ [class_ "table table-dense"] $ do
    theadc $ trc $ mapM_
      (th_ . toHtml)
      ([ "Время"
      , "Тип"
      , "Модель"
      , "ctx / gpu"
      , "prompt"
      , "gen"
      , "TTFT"
      , "tok/s"
      , "VRAM"
      , "RAM"
      , "Загрузка"
      , "Заметка"
      ] :: [Text])
    tbodyc $
      if null rows
        then trc $ td_ [colspan_ "12", class_ "muted"] "Пока пусто — сделайте первый запрос"
        else mapM_ row (take 300 rows)
  where
    row :: RunResult -> Html ()
    row r =
      trc $ do
        td_ [class_ "mono small"] (toHtml (T.pack (formatTime defaultTimeLocale "%d.%m %H:%M:%S" (rrAt r))))
        tdc $ span_ [class_ (kindClass (rrKind r))] (toHtml (kindLabel (rrKind r)))
        tdc $ do
          span_ (toHtml (modelShort (rrModel r)))
          div_ [class_ "muted small"] (toHtml (rrQuant r))
        td_ [class_ "mono small"] (toHtml (ctxLabel (rrCtx r) <> " · " <> rrGpu r))
        td_ [class_ "mono"] (toHtml (T.pack (show (rrPromptTokens r))))
        td_ [class_ "mono"] (toHtml (T.pack (show (rrCompletionTokens r))))
        td_ [class_ "mono"] (toHtml (msLabel (rrTtftMs r)))
        td_ [class_ "mono strong"] (toHtml (f1 (rrTokPerSec r)))
        td_ [class_ "mono small"] (toHtml (T.pack (show (rrVramPeakMb r)) <> " МБ"))
        td_ [class_ "mono small"] (toHtml (T.pack (show (rrRamPeakMb r)) <> " МБ"))
        td_ [class_ "mono small"] (toHtml (if rrLoadMs r > 0 then msLabel (rrLoadMs r) else "—"))
        td_ [class_ "small note-cell"] $ do
          span_ (toHtml (rrNote r))
          case rrError r of
            Just e -> div_ [class_ "error-text mono small"] (toHtml (T.take 160 e))
            Nothing -> ""
    modelShort :: Text -> Text
    modelShort m =
      let x = T.replace "qwen/" "" m
       in T.take 28 x

field :: Text -> Html () -> Html ()
field label content =
  label_ [class_ "field"] $ do
    span_ (toHtml label)
    content

metric :: Text -> Text -> Html ()
metric label expr =
  div_ [class_ "metric"] $ do
    span_ [class_ "metric-label"] (toHtml label)
    strong_ [class_ "metric-value", xText expr] "—"

modelOption :: ModelInfo -> Html ()
modelOption m =
  option_ [value_ (mKey m)]
    $ toHtml
      ( mDisplay m
          <> " · "
          <> mQuant m
          <> " · "
          <> sizeLabel (mSizeBytes m)
      )

ctxOption :: Int -> Html ()
ctxOption n =
  option_
    ([value_ (T.pack (show n))] <> [selected_ "selected" | n == 4096])
    (toHtml (ctxLabel n))

gpuOption :: (Text, Text) -> Html ()
gpuOption (v, label) =
  option_
    ([value_ v] <> [selected_ "selected" | v == "max"])
    (toHtml label)

ttlOption :: Int -> Html ()
ttlOption n =
  option_
    ([value_ (T.pack (show n))] <> [selected_ "selected" | n == 1800])
    (toHtml (T.pack (show (n `div` 60)) <> " мин"))
