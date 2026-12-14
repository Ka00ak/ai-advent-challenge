{-# LANGUAGE OverloadedStrings #-}

module Day30.Page (labPage) where

import Control.Monad (forM_, when)
import Data.Maybe (isJust)
import Data.Text (Text)
import qualified Data.Text as T
import Day30.Config
import Day30.Types
import Lucid
import Lucid.Base (makeAttribute)

attr :: Text -> Text -> Attribute
attr = makeAttribute

xData, xShow, xText, xModel, xFor, atClick :: Text -> Attribute
xData = attr "x-data"
xShow = attr "x-show"
xText = attr "x-text"
xModel = attr "x-model"
xFor = attr "x-for"
atClick = attr "@click"

xCloak :: Attribute
xCloak = attr "x-cloak" ""

tshow :: Show a => a -> Text
tshow = T.pack . show

labPage :: Config -> [Task] -> NetworkInfo -> LocalStatus -> RunState -> Html ()
labPage cfg tasks net local run =
  html_ [lang_ "ru"] $ do
    head_ $ do
      meta_ [charset_ "utf-8"]
      meta_ [name_ "viewport", content_ "width=device-width, initial-scale=1"]
      title_ "Day 30 · Гибрид: локально + облако"
      link_ [rel_ "stylesheet", href_ "/styles.css"]
      script_ [src_ "/app.js", defer_ ""] ("" :: Text)
      script_ [src_ "/vendor/alpine.min.js", defer_ ""] ("" :: Text)
      script_ [src_ "/vendor/chart.umd.min.js", defer_ ""] ("" :: Text)
    body_
      [ xData "ui()"
      , attr "data-port" (tshow (cfgPort cfg))
      , attr "data-local-model" (cfgLocalModelKey cfg)
      , attr "data-local-ctx" (tshow (cfgLocalCtx cfg))
      , attr "data-cloud-model" (cfgCloudModel cfg)
      ]
      $ do
        div_ [class_ "ambient ambient-a"] ""
        div_ [class_ "ambient ambient-b"] ""
        div_ [class_ "app"] $ do
          sidebar cfg net local run
          main_ [class_ "main"] $ do
            header_ [class_ "main-top"] $ do
              div_ [class_ "chat-title"] $ do
                h1_ "Гибрид: локально + облако"
                p_ [class_ "muted"] "20 запросов · правило переключения в коде · проверка → fallback · офлайн · API-журнал"
              div_ [class_ "top-pills"] $ do
                span_ [class_ "pill", attr ":class" "{'pill-off': !wsOk}"] $ span_ [xText "connLabel"] "подключение…"
                span_ [class_ "pill", attr ":class" "modePillClass"] $ span_ [xText "modeLabel"] (toHtml (modeLabelNet cfg net))
                span_ [class_ "pill", attr ":class" "{'pill-off': !local.up}"] $ span_ [xText "localPill"] (toHtml (localPillText local))
                span_ [class_ "pill"] $ span_ [xText "cloudPill"] (toHtml (cloudPillText cfg))
                span_ [class_ "pill"] $ span_ [xText "progressPill"] "0%"
            div_ [class_ "banner banner-error", xShow "errorMsg"] $ do
              span_ [xText "errorMsg"] ""
              button_ [class_ "banner-close", atClick "hideError()"] "×"
            nav_ [class_ "tabs"] $ do
              tabButton "run" "Запуск"
              tabButton "tasks" "20 запросов"
              tabButton "api" "API-журнал"
              tabButton "report" "Отчёт"
              tabButton "rules" "Правила"
            div_ [class_ "main-body"] $ do
              runTab cfg run
              tasksTab tasks
              apiTab
              reportTab
              rulesTab cfg

tabButton :: Text -> Text -> Html ()
tabButton key label =
  button_
    [ class_ "tab"
    , attr ":class" ("{'tab-active': tab==='" <> key <> "'}")
    , atClick ("tab='" <> key <> "'")
    ]
    $ span_ [] (toHtml label)

-- Sidebar ---------------------------------------------------------------------

sidebar :: Config -> NetworkInfo -> LocalStatus -> RunState -> Html ()
sidebar cfg _net local _run =
  aside_ [class_ "sidebar"] $ do
    div_ [class_ "brand"] $ do
      span_ [class_ "brand-mark"] "30"
      span_ [class_ "brand-text"] $ do
        strong_ "Hybrid" >> br_ [] >> "Router"
        small_ "AI Advent · Day 30"
    div_ [class_ "panel mode-panel"] $ do
      h2_ "Режим прямо сейчас"
      div_ [class_ "mode-card", attr ":class" "modeClass"] $ do
        span_ [class_ "mode-dot"] ""
        div_ $ do
          div_ [class_ "mode-name", xText "modeLabel"] (toHtml (modeLabelNet cfg _net))
          div_ [class_ "mode-detail", xText "modeDetail"] "определяю…"
      div_ [class_ "mode-line", xText "netLine"] "сеть: —"
      div_ [class_ "mode-line", xText "keyLine"] (toHtml (if isJust (cfgCloudKey cfg) then ("ключ: на сервере" :: Text) else "ключ: не задан"))
      button_ [class_ "button small full", attr ":class" "offlineBtnClass", atClick "toggleOffline()"] $ span_ [xText "offlineToggleLabel"] "Симулировать офлайн"
    div_ [class_ "panel"] $ do
      h2_ "Локальная модель"
      div_ [class_ "model-state"] $ do
        div_ [class_ "state-main", xText "localLabel"] (toHtml (localPillText local))
        div_ [class_ "state-sub", xText "localCtxLabel"] (toHtml ("ctx " <> tshow (cfgLocalCtx cfg) <> " · few-shot"))
      div_ [class_ "row-actions"] $ do
        button_ [class_ "button small", atClick "loadLocal()"] "Загрузить"
        button_ [class_ "button ghost small", atClick "probe()"] "Проверить"
      div_ [class_ "mode-line", xText "localDetail"] "LM Studio ещё не проверен"
    div_ [class_ "panel"] $ do
      h2_ "Облачный прокси"
      div_ [class_ "proxy-card"] $ do
        div_ [class_ "proxy-name"] "DeepSeek Flash"
        div_ [class_ "proxy-line"] $ span_ "model" >> code_ [] (toHtml (cfgCloudModel cfg))
        div_ [class_ "proxy-line"] $ span_ "base" >> code_ [] (toHtml (cfgCloudBase cfg))
        div_ [class_ "proxy-badge", attr ":class" "cloud.configured ? 'ok' : ''"] $ span_ [xText "cloud.configured ? 'ключ настроен на сервере' : 'ключ не задан'"] "ключ только на сервере"
        div_ [class_ "proxy-badge ok"] "браузер не получает ключ"
        div_ [class_ "muted tiny"] "Все облачные вызовы идут через серверный прокси Day30.Proxy; в журнале Authorization заменён на Bearer ***."
    div_ [class_ "panel"] $ do
      h2_ "Прогон"
      div_ [class_ "mini-stats"] $ do
        div_ $ do
          strong_ [xText "miniTotal"] "20"
          span_ "запросов"
        div_ $ do
          strong_ [xText "miniPrivate"] "5"
          span_ "приватных"
        div_ $ do
          strong_ [xText "miniLocalShare"] "—"
          span_ "локально"
      div_ [class_ "row-actions"] $ do
        button_ [class_ "button primary small", atClick "runAll()", attr ":disabled" "run.running || !wsOk || !local.up"] "Запустить всё"
        button_ [class_ "button ghost small", atClick "runQuick()", attr ":disabled" "run.running || !wsOk || !local.up"] "Быстрый · 5"
      div_ [class_ "row-actions"] $ do
        button_ [class_ "button ghost small", atClick "cancelRun()", attr ":disabled" "!run.running"] "Стоп"
        button_ [class_ "button ghost small", atClick "resetRun()"] "Сбросить"
    div_ [class_ "panel lifecycle-panel"] $ do
      h2_ "Журнал событий"
      pre_ [id_ "lifecycle", class_ "lifecycle-log"] ""
    div_ [class_ "sidebar-foot"] $ do
      div_ [class_ "mini-status"] $ do
        span_ [class_ "dot", attr ":class" "{'dot-ok': wsOk}"] ""
        span_ [xText "connLabel"] "подключение…"
      div_ [class_ "sidebar-meta"] $ do
        span_ "Haskell · Scotty · LM Studio"
        span_ "v1.0"

modeLabelNet :: Config -> NetworkInfo -> Text
modeLabelNet cfg net
  | niForcedOffline net = "Офлайн · только локально"
  | not (niOnline net) = "Офлайн · только локально"
  | not (isJust (cfgCloudKey cfg)) = "Только локально · нет ключа"
  | niCloudOk net = "Гибрид · локально + облако"
  | otherwise = "Локально · облако недоступно"

localPillText :: LocalStatus -> Text
localPillText l
  | not (lsUp l) = "локальная модель offline"
  | otherwise = lsModel l <> " · " <> tshow (lsCtx l)

cloudPillText :: Config -> Text
cloudPillText cfg
  | isJust (cfgCloudKey cfg) = "cloud: " <> cfgCloudModel cfg <> " · proxy"
  | otherwise = "cloud: ключ не задан"

-- Run tab ---------------------------------------------------------------------

runTab :: Config -> RunState -> Html ()
runTab cfg run =
  section_ [class_ "tab-panel", xShow "tab==='run'", xCloak] $ do
    div_ [class_ "hero panel-card"] $ do
      div_ [class_ "hero-copy"] $ do
        h2_ "20 запросов. Одно правило в коде."
        p_ [class_ "muted"] $ do
          "Сначала локальная Qwen3 1.7B. Детерминированная проверка решает, достаточно ли ответа. Если нет — облачный DeepSeek Flash через серверный прокси. Приватные данные и офлайн никогда не уходят в облако."
        div_ [class_ "hero-tags"] $ do
          span_ [class_ "badge badge-local"] "локально Qwen3 Q6_K"
          span_ [class_ "badge"] (toHtml ("ctx " <> tshow (cfgLocalCtx cfg)))
          span_ [class_ "badge badge-cloud"] "облако DeepSeek Flash"
          span_ [class_ "badge"] "20 запросов"
          span_ [class_ "badge"] "проверка в коде"
          span_ [class_ "badge"] "офлайн-режим"
      div_ [class_ "hero-action"] $ do
        button_
          [ class_ "button primary big"
          , atClick "runAll()"
          , attr ":disabled" "run.running || !wsOk || !local.up"
          ]
          "Запустить 20 запросов"
        button_ [class_ "button danger", xShow "run.running", atClick "cancelRun()"] "Стоп"
        button_ [class_ "button ghost small", atClick "runQuick()", attr ":disabled" "run.running || !wsOk || !local.up"] "Быстрый прогон · 5"
        div_ [class_ "muted tiny", xText "runHint"] "полный прогон: 20 запросов; быстрый: 5, включая приватный и длинный контекст"
    div_ [class_ "mode-bar panel-card"] $ do
      div_ [class_ "mode-bar-left"] $ do
        span_ [class_ "mode-chip", attr ":class" "modeClass"] $ do
          span_ [class_ "mode-dot"] ""
          span_ [xText "modeLabel"] "режим…"
        span_ [class_ "badge", attr ":class" "{'badge-error': !net.online, 'badge-local': net.online}"] $ span_ [xText "netLabel"] "сеть…"
        span_ [class_ "badge", attr ":class" "{'badge-local': net.cloudOk, 'badge-warn': !net.cloudOk}"] $ span_ [xText "cloudLabel"] "облако…"
        span_ [class_ "badge"] $ span_ [xText "keyLabel"] "ключ…"
      div_ [class_ "mode-bar-actions"] $ do
        button_ [class_ "button small", attr ":class" "offlineBtnClass", atClick "toggleOffline()"] $ span_ [xText "offlineToggleLabel"] "Симулировать офлайн"
        button_ [class_ "button ghost small", atClick "probe()"] "Проверить сеть"
        button_ [class_ "button ghost small", atClick "loadLocal()"] "Загрузить локальную"
    div_ [class_ "panel-card pipeline-card"] $ do
      div_ [class_ "panel-head"] $ do
        h2_ "Маршрут запроса"
        span_ [class_ "muted tiny"] "активный этап подсвечивается во время прогона"
      div_ [class_ "pipeline"] $ do
        div_ [class_ "pipe-node", attr ":class" "pipeClass('local')"] $ do
          div_ [class_ "pipe-icon"] "L"
          div_ $ do
            div_ [class_ "pipe-title"] "Локальная модель"
            div_ [class_ "pipe-sub"] "Qwen3 1.7B · Q6_K · ctx 4096"
        div_ [class_ "pipe-arrow"] "→"
        div_ [class_ "pipe-node", attr ":class" "pipeClass('validate')"] $ do
          div_ [class_ "pipe-icon"] "✓"
          div_ $ do
            div_ [class_ "pipe-title"] "Проверка в коде"
            div_ [class_ "pipe-sub"] "формат · факты · полнота · отказ"
        div_ [class_ "pipe-arrow", attr ":class" "{'pipe-blocked': cloudBlocked}" ] $ "→"
        div_ [class_ "pipe-node", attr ":class" "pipeClass('cloud')"] $ do
          div_ [class_ "pipe-icon"] "C"
          div_ $ do
            div_ [class_ "pipe-title"] "Облако DeepSeek Flash"
            div_ [class_ "pipe-sub"] "только после провала проверки"
        div_ [class_ "pipe-gate", attr ":class" "{'pipe-gate-on': cloudBlocked}"] $ do
          span_ [] "⛔"
          span_ [xText "gateText"] "облако разрешено"
    div_ [class_ "stage-banner", xShow "run.running || run.status==='error' || run.status==='cancelled'"] $ do
      span_ [class_ "spinner"] ""
      div_ $ do
        div_ [class_ "stage-title", xText "run.message"] (toHtml (rsMessage run))
        div_ [class_ "stage-detail"] $ do
          span_ [xText "stageLine"] ""
      div_ [class_ "stage-side"] $ do
        span_ [xText "run.progress + ' / ' + run.total"] "0 / 20"
        span_ [xText "elapsedLabel"] ""
    div_ [class_ "progress-track big-track"] $ do
      div_ [class_ "progress-bar", attr ":style" "'width:' + progressPct + '%'"] ""
    div_ [class_ "summary-grid"] $ do
      summaryCard "локально" "summaryLocal" "summaryLocalSub" "mint"
      summaryCard "в облако" "summaryCloud" "summaryCloudSub" "violet"
      summaryCard "приватно не ушло" "summaryPrivate" "summaryPrivateSub" "amber"
      summaryCard "данные на устройстве" "summaryData" "summaryDataSub" "blue"
      summaryCard "факт облака" "summaryCost" "summaryCostSub" "violet"
      summaryCard "если всё в облако" "summaryAllCost" "summaryAllCostSub" "amber"
      summaryCard "экономия" "summarySaved" "summarySavedSub" "mint"
      summaryCard "облачных токенов" "summaryTokens" "summaryTokensSub" "blue"
    div_ [class_ "live-grid"] $ do
      div_ [class_ "panel-card live-answer"] $ do
        div_ [class_ "live-head"] $ do
          h2_ "Текущий запрос"
          span_ [class_ "badge", xText "run.taskTitle || 'ожидание'"] "—"
        div_ [class_ "live-q", xText "currentPrompt || 'нажмите «Запустить 20 запросов»'"] ""
        div_ [class_ "live-metrics"] $ do
          span_ [class_ "badge", xText "stageBadge"] "этап —"
          span_ [class_ "badge", xText "routeBadge"] "маршрут —"
          span_ [class_ "badge", xText "taskLatencyLabel"] "время —"
        pre_ [class_ "live-text", xText "run.liveAnswer || '…'"] ""
        div_ [class_ "checks", xShow "run.liveChecks.length"] $ do
          template_ [xFor "c in run.liveChecks", attr ":key" "c.name"] $ do
            div_ [class_ "check-item", attr ":class" "c.ok ? 'check-ok' : 'check-bad'"] $ do
              span_ [class_ "check-mark", xText "c.ok ? '✓' : '✕'"] ""
              span_ [class_ "check-name", xText "c.name"] ""
              span_ [class_ "check-detail", xText "c.detail"] ""
      div_ [class_ "panel-card live-mem"] $ do
        h2_ "Последний результат"
        div_ [class_ "result-big", attr ":class" "resultTone"] $ do
          div_ [class_ "result-provider", xText "lastResultProvider"] "—"
          div_ [class_ "result-outcome", xText "lastResultOutcome"] "ещё нет прогона"
        div_ [class_ "kv"] $ do
          span_ [xText "lastResultChecks"] "проверки —"
          span_ [xText "lastResultCost"] "стоимость —"
          span_ [xText "lastResultBytes"] "данные —"
        div_ [class_ "result-note", xText "lastResultNote"] ""
    div_ [class_ "panel-card"] $ do
      div_ [class_ "panel-head"] $ do
        h2_ [xText "'Запросов: ' + (run.report ? run.report.tasks.length : 20) + ' · маршрут и результат'"] "20 запросов: маршрут и результат"
        span_ [class_ "muted tiny"] "обновляется после каждого запроса; клик по строке раскрывает детали"
      div_ [class_ "table-wrap"] $ do
        table_ [class_ "table table-run"] $ do
          thead_ $ tr_ $ do
            th_ "#"
            th_ "запрос"
            th_ "класс"
            th_ "правило"
            th_ "локально"
            th_ "облако"
            th_ "итог"
            th_ "проверки"
            th_ "время"
            th_ "стоимость"
          tbody_ $ do
            template_ [xFor "r in rows", attr ":key" "r.taskId"] $ do
              tr_
                [ attr ":class" "rowClass(r)"
                , atClick "expandRow(r.taskId)"
                , attr "style" "cursor:pointer"
                ] $ do
                  td_ [class_ "num", xText "r.taskId"] ""
                  td_ $ do
                    div_ [class_ "cell-main", xText "r.title"] ""
                    div_ [class_ "cell-sub", xText "categoryLabel(r.category)"] ""
                  td_ $ span_ [class_ "badge", attr ":class" "categoryBadge(r.category)", xText "r.category"] ""
                  td_ $ div_ [class_ "cell-sub", xText "r.decision.label"] ""
                  td_ $ do
                    div_ [class_ "status", attr ":class" "attemptClass(r.local)", xText "attemptLabel(r.local)"] ""
                    div_ [class_ "cell-sub", xText "attemptDetail(r.local)"] ""
                  td_ $ do
                    div_ [class_ "status", attr ":class" "cloudCellClass(r)", xText "cloudCellLabel(r)"] ""
                    div_ [class_ "cell-sub", xText "cloudDetail(r)"] ""
                  td_ $ do
                    div_ [class_ "status", attr ":class" "outcomeClass(r)", xText "r.finalProvider ? (r.finalProvider === 'cloud' ? 'облако' : 'локально') : '—'"] ""
                    div_ [class_ "cell-sub", xText "r.outcomeLabel"] ""
                  td_ [class_ "num", xText "checksLabel(r)"] ""
                  td_ [class_ "num", xText "Math.round(r.totalMs) + ' мс'"] ""
                  td_ [class_ "num", xText "money(r.costUsd)"] ""
              tr_ [xShow "expanded===r.taskId"] $ td_ [attr "colspan" "10", class_ "row-expand"] $ do
                div_ [class_ "expand-grid"] $ do
                  div_ $ do
                    h4_ "Промпт"
                    pre_ [class_ "json", xText "taskById(r.taskId).prompt"] ""
                    h4_ "Правило"
                    div_ [class_ "expand-note", xText "r.decision.reason"] ""
                    div_ [class_ "expand-note", xText "r.note"] ""
                  div_ $ do
                    h4_ "Локальный ответ"
                    pre_ [class_ "json", xText "r.local ? (r.local.answer || r.local.error || '—') : '—'"] ""
                    h4_ "Проверки локально"
                    template_ [xFor "c in (r.local ? r.local.checks : [])", attr ":key" "c.name"] $ do
                      div_ [class_ "check-item", attr ":class" "c.ok ? 'check-ok' : 'check-bad'"] $ do
                        span_ [class_ "check-mark", xText "c.ok ? '✓' : '✕'"] ""
                        span_ [class_ "check-name", xText "c.name"] ""
                        span_ [class_ "check-detail", xText "c.detail"] ""
                  div_ $ do
                    h4_ "Облачный ответ"
                    pre_ [class_ "json", xText "r.cloud ? (r.cloud.answer || r.cloud.error || '—') : 'облако не вызывалось'"] ""
                    h4_ "Проверки облака"
                    template_ [xFor "c in (r.cloud ? r.cloud.checks : [])", attr ":key" "c.name"] $ do
                      div_ [class_ "check-item", attr ":class" "c.ok ? 'check-ok' : 'check-bad'"] $ do
                        span_ [class_ "check-mark", xText "c.ok ? '✓' : '✕'"] ""
                        span_ [class_ "check-name", xText "c.name"] ""
                        span_ [class_ "check-detail", xText "c.detail"] ""
    div_ [class_ "charts-grid"] $ do
      div_ [class_ "panel-card chart-card"] $ do
        h2_ "Маршрутизация"
        canvas_ [id_ "chart-route", height_ "250"] ""
      div_ [class_ "panel-card chart-card"] $ do
        h2_ "Что осталось на устройстве"
        canvas_ [id_ "chart-bytes", height_ "250"] ""
    div_ [class_ "panel-card", xShow "summary.total"] $ do
      h2_ "Выводы"
      ul_ [class_ "notes conclusions"] $ do
        template_ [xFor "c in conclusions", attr ":key" "c"] $ li_ [xText "c"] ""

summaryCard :: Text -> Text -> Text -> Text -> Html ()
summaryCard title value sub tone =
  div_ [class_ "summary-card", attr ":class" ("'tone-" <> tone <> "'")] $ do
    div_ [class_ "summary-label"] (toHtml title)
    div_ [class_ "summary-value", xText value] "—"
    div_ [class_ "summary-sub", xText sub] ""

-- Tasks tab -------------------------------------------------------------------

tasksTab :: [Task] -> Html ()
tasksTab tasks =
  section_ [class_ "tab-panel", xShow "tab==='tasks'", xCloak] $ do
    div_ [class_ "toolbar panel-card"] $ do
      div_ $ do
        h2_ "20 контрольных запросов"
        p_ [class_ "muted tiny"] "Каждый запрос несёт свои проверки. Модель не видит ожидания; проверка выполняется в Haskell после ответа. Приватные запросы определяются и флагом, и сканером PII."
      div_ [class_ "toolbar-actions"] $ do
        span_ [class_ "badge badge-local"] "простые"
        span_ [class_ "badge badge-cloud"] "сложные"
        span_ [class_ "badge badge-warn"] "длинный контекст"
        span_ [class_ "badge badge-error"] "приватные"
    div_ [class_ "panel-card"] $ do
      div_ [class_ "table-wrap"] $ do
        table_ [class_ "table table-tasks"] $ do
          thead_ $ tr_ $ do
            th_ "#"
            th_ "запрос"
            th_ "класс"
            th_ "приватность"
            th_ "контекст"
            th_ "проверки"
            th_ "ожидание"
          tbody_ $ forM_ tasks $ \t -> do
            tr_ $ do
              td_ [class_ "num"] (toHtml (tshow (tId t)))
              td_ $ do
                div_ [class_ "cell-main"] (toHtml (tTitle t))
                div_ [class_ "cell-sub"] (toHtml (T.take 120 (tPrompt t)))
              td_ $ span_ [class_ "badge", attr ":class" ("categoryBadge('" <> tCategory t <> "')")] (toHtml (tCategory t))
              td_ $ do
                if tPrivate t || not (null (tSensitive t))
                  then span_ [class_ "badge badge-error"] "да"
                  else span_ [class_ "badge"] "нет"
                when (not (null (tSensitive t))) $
                  div_ [class_ "cell-sub"] (toHtml (T.intercalate ", " (tSensitive t)))
              td_ [class_ "num"] (toHtml (if tLongContext t then ("длинный" :: Text) else "обычный"))
              td_ $ forM_ (tSpecs t) $ \s -> do
                div_ [class_ "check-line"] $ do
                  span_ [class_ "check-name"] (toHtml (specLabel s))
                  span_ [class_ "cell-sub"] (toHtml (specDetail s))
              td_ [class_ "cell-sub"] (toHtml (tExpectNote t))
    div_ [class_ "panel-card"] $ do
      h2_ "Как читать классы"
      div_ [class_ "rules-grid"] $ do
        ruleMini "простое" "Локально; облако только если проверка не прошла."
        ruleMini "сложное" "Локально, затем проверка; ожидается эскалация при провале."
        ruleMini "высокая точность" "Локально, затем строгая проверка факта; при провале — облако."
        ruleMini "длинный контекст" "Локально обрезается до ctx 4096; проверка ищет факт из конца документа."
        ruleMini "приватное" "Только локально. Облако запрещено, даже если ответ не прошёл проверку."

ruleMini :: Text -> Text -> Html ()
ruleMini title text =
  div_ [class_ "rule-mini"] $ do
    div_ [class_ "rule-mini-title"] (toHtml title)
    div_ [class_ "muted tiny"] (toHtml text)

-- API journal -----------------------------------------------------------------

apiTab :: Html ()
apiTab =
  section_ [class_ "tab-panel", xShow "tab==='api'", xCloak] $ do
    div_ [class_ "toolbar panel-card"] $ do
      div_ $ do
        h2_ "API-журнал: запросы и ответы"
        p_ [class_ "muted tiny"] "Каждый реальный HTTP-вызов локальной или облачной модели. В облачных заголовках Authorization всегда заменён на Bearer ***. Ключ остаётся в серверном процессе."
      div_ [class_ "toolbar-actions"] $ do
        button_ [class_ "button small", attr ":class" "{'primary': logFilter==='all'}", atClick "logFilter='all'"] "все"
        button_ [class_ "button ghost small", attr ":class" "{'primary': logFilter==='local'}", atClick "logFilter='local'"] "локальные"
        button_ [class_ "button ghost small", attr ":class" "{'primary': logFilter==='cloud'}", atClick "logFilter='cloud'"] "облако"
        button_ [class_ "button ghost small", attr ":class" "{'primary': logFilter==='errors'}", atClick "logFilter='errors'"] "с ошибкой"
        input_ [type_ "text", class_ "input input-mini", attr "placeholder" "поиск по задаче", xModel "logSearch"]
        a_ [href_ "/api/log/export", class_ "button ghost small"] "Экспорт"
        button_ [class_ "button danger small", atClick "clearLog()"] "Очистить"
    div_ [class_ "log-list"] $ do
      template_ [xFor "entry in filteredLogs", attr ":key" "entry.id"] $ do
        div_ [class_ "log-item"] $ do
          button_ [class_ "log-head", atClick "toggleLog(entry.id)"] $ do
            span_ [class_ "log-seq", xText "'#' + entry.id"] ""
            span_ [class_ "badge", attr ":class" "entry.provider==='cloud' ? 'badge-cloud' : 'badge-local'", xText "entry.provider"] ""
            span_ [class_ "log-tag", xText "entry.taskTitle + ' · ' + entry.attempt"] ""
            span_ [class_ "log-model", xText "entry.model"] ""
            span_ [class_ "log-num", xText "'HTTP ' + entry.status"] ""
            span_ [class_ "log-num", xText "entry.latencyMs + ' мс'"] ""
            span_ [class_ "log-num", xText "(entry.tokens ? entry.tokens.prompt : 0) + '/' + (entry.tokens ? entry.tokens.completion : 0) + ' tok'"] ""
            span_ [class_ "status", attr ":class" "(entry.validation && entry.validation.passed) ? 'status-done' : 'status-error'", xText "(entry.validation && entry.validation.passed) ? 'ok' : 'fail'"] ""
            span_ [class_ "log-chevron", xText "openLog===entry.id ? '▾' : '▸'"] ""
          div_ [class_ "log-body", xShow "openLog===entry.id"] $ do
            div_ [class_ "log-facts"] $ do
              span_ [xText "'provider: ' + entry.provider"] ""
              span_ [xText "'endpoint: ' + entry.endpoint"] ""
              span_ [xText "'status: ' + entry.status"] ""
              span_ [xText "'request: ' + bytes(entry.requestBytes) + ' · response: ' + bytes(entry.responseBytes)"] ""
              span_ [xText "'private: ' + (entry.private ? 'да' : 'нет')"] ""
              span_ [xText "'routing: ' + (entry.routing ? entry.routing.rule : '—')"] ""
            div_ [class_ "log-grid"] $ do
              div_ [class_ "log-col"] $ do
                h4_ "REQUEST"
                div_ [class_ "kv"] $ do
                  span_ [xText "entry.request.method + ' ' + entry.request.url"] ""
                div_ [class_ "kv"] $ do
                  template_ [xFor "h in entry.request.headers.pairs", attr ":key" "h.name"] $ do
                    span_ [xText "h.name + ': ' + h.value"] ""
                pre_ [class_ "json", xText "pretty(entry.request.body)"] ""
              div_ [class_ "log-col"] $ do
                h4_ "RESPONSE"
                div_ [class_ "kv"] $ do
                  span_ [xText "'HTTP ' + entry.response.status + ' ' + (entry.response.statusText || '')"] ""
                  span_ [xText "'tokens: ' + entry.tokens.prompt + ' / ' + entry.tokens.completion + ' / ' + entry.tokens.total"] ""
                pre_ [class_ "json", xText "entry.response.json ? pretty(entry.response.json) : String(entry.response.raw || '')"] ""
                h4_ "VALIDATION"
                template_ [xFor "c in (entry.validation ? entry.validation.checks : [])", attr ":key" "c.name"] $ do
                  div_ [class_ "check-item", attr ":class" "c.ok ? 'check-ok' : 'check-bad'"] $ do
                    span_ [class_ "check-mark", xText "c.ok ? '✓' : '✕'"] ""
                    span_ [class_ "check-name", xText "c.name"] ""
                    span_ [class_ "check-detail", xText "c.detail"] ""
    div_ [class_ "empty-state", xShow "filteredLogs.length===0"] $ do
      h2_ "Журнал пуст"
      p_ [class_ "muted"] "Запустите прогон — каждый HTTP-запрос появится здесь сразу."

-- Report tab ------------------------------------------------------------------

reportTab :: Html ()
reportTab =
  section_ [class_ "tab-panel", xShow "tab==='report'", xCloak] $ do
    div_ [class_ "toolbar panel-card"] $ do
      div_ $ do
        h2_ "Отчёт"
        p_ [class_ "muted tiny"] "Онлайн- и офлайн-прогоны сохраняются отдельно. Сравните долю локальных запросов, стоимость и данные, оставшиеся на устройстве."
      div_ [class_ "toolbar-actions"] $ do
        button_ [class_ "button small", attr ":class" "{'primary': reportView==='current'}", atClick "reportView='current'"] "Текущий"
        button_ [class_ "button ghost small", attr ":class" "{'primary': reportView==='online'}", atClick "reportView='online'"] "Онлайн"
        button_ [class_ "button ghost small", attr ":class" "{'primary': reportView==='offline'}", atClick "reportView='offline'"] "Офлайн"
        a_ [href_ "/api/results/online.json", class_ "button ghost small"] "JSON онлайн"
        a_ [href_ "/api/results/offline.json", class_ "button ghost small"] "JSON офлайн"
        a_ [href_ "/api/results/online.csv", class_ "button ghost small"] "CSV онлайн"
        a_ [href_ "/api/results/offline.csv", class_ "button ghost small"] "CSV офлайн"
    div_ [class_ "empty-state", xShow "!viewReport"] $ do
      h2_ "Отчёта пока нет"
      p_ [class_ "muted"] "Запустите 20 запросов. После окончания здесь появятся цифры и выводы."
    div_ [xShow "viewReport"] $ do
      div_ [class_ "report-head panel-card"] $ do
        div_ $ do
          div_ [class_ "report-mode", attr ":class" "viewReport && viewReport.mode==='offline' ? 'mode-offline' : 'mode-online'", xText "viewReport ? viewReport.modeLabel : ''"] ""
          div_ [class_ "muted tiny", xText "viewReport ? ('прогон ' + timeLabel(viewReport.at) + ' · ' + Math.round(viewReport.durationMs/1000) + ' с · ' + viewReport.tasks.length + ' запросов') : ''"] ""
        div_ [class_ "report-rates"] $ do
          span_ [xText "viewReport && viewReport.rates ? ('тариф: $' + viewReport.rates.inputPerM + '/1M вход · $' + viewReport.rates.outputPerM + '/1M выход · ' + (viewReport.rates.peak ? 'peak' : 'off-peak')) : ''"] ""
      div_ [class_ "summary-grid"] $ do
        reportCard "локально" "reportSummary.local" "reportSummaryLocalSub" "mint"
        reportCard "в облако" "reportSummary.cloud" "reportSummaryCloudSub" "violet"
        reportCard "приватно не ушло" "reportSummary.private" "reportSummaryPrivateSub" "amber"
        reportCard "данные на устройстве" "reportSummaryData" "reportSummaryDataSub" "blue"
        reportCard "факт облака" "reportSummaryCost" "reportSummaryCostSub" "violet"
        reportCard "если всё в облако" "reportSummaryAllCost" "reportSummaryAllCostSub" "amber"
        reportCard "экономия" "reportSummarySaved" "reportSummarySavedSub" "mint"
        reportCard "облачных токенов" "reportSummaryTokens" "reportSummaryTokensSub" "blue"
      div_ [class_ "grid-2"] $ do
        div_ [class_ "panel-card"] $ do
          h2_ "Выводы"
          ul_ [class_ "notes conclusions"] $ do
            template_ [xFor "c in (viewReport ? viewReport.conclusions : [])", attr ":key" "c"] $ li_ [xText "c"] ""
        div_ [class_ "panel-card"] $ do
          h2_ "Методика и ограничения"
          ul_ [class_ "notes"] $ do
            template_ [xFor "n in (viewReport ? viewReport.notes : [])", attr ":key" "n"] $ li_ [xText "n"] ""
      div_ [class_ "grid-2"] $ do
        div_ [class_ "panel-card"] $ do
          h2_ "Онлайн-прогон"
          div_ [class_ "report-compare", xText "compareLine('online')"] "—"
        div_ [class_ "panel-card"] $ do
          h2_ "Офлайн-прогон"
          div_ [class_ "report-compare", xText "compareLine('offline')"] "—"

reportCard :: Text -> Text -> Text -> Text -> Html ()
reportCard title value sub tone =
  div_ [class_ "summary-card", attr ":class" ("'tone-" <> tone <> "'")] $ do
    div_ [class_ "summary-label"] (toHtml title)
    div_ [class_ "summary-value", xText value] "—"
    div_ [class_ "summary-sub", xText sub] ""

-- Rules tab -------------------------------------------------------------------

rulesTab :: Config -> Html ()
rulesTab cfg =
  section_ [class_ "tab-panel", xShow "tab==='rules'", xCloak] $ do
    div_ [class_ "rules-grid"] $ do
      div_ [class_ "panel-card rule-card"] $ do
        h2_ "1 · Правило в коде"
        p_ [class_ "muted"] "Модель не решает, куда идти. Решает Day30.Router: приватность → офлайн → наличие ключа → класс задачи. После локального ответа Day30.Validation проверяет формат и факты, и только провал запускает облако."
        pre_ [class_ "json"] $ toHtml $ T.intercalate "\n"
          [ "if sensitive(task)      -> LocalOnly"
          , "else if offline         -> LocalOnly"
          , "else if no cloud key    -> LocalOnly"
          , "else if local.passed    -> Local"
          , "else                     -> Cloud (fallback)"
          ]
      div_ [class_ "panel-card rule-card"] $ do
        h2_ "2 · Приватность"
        p_ [class_ "muted"] "Сканер PII в Day30.Router ищет email, телефон, пароли/ключи и персональные данные. Флаг задачи — второй слой. Если сработал любой слой, dCloudAllowed=False, и даже провалившийся локальный ответ не уходит в облако."
        div_ [class_ "kv"] $ do
          span_ "email · телефон · секрет/ключ · персональные данные"
          span_ "результат: 0 байт в облако"
      div_ [class_ "panel-card rule-card"] $ do
        h2_ "3 · Локально сначала"
        p_ [class_ "muted"] "Локальная модель — Qwen3 1.7B Q6_K, ctx 4096, few-shot. Это лучшая конфигурация Дня 29: 7/10 верных, 3/3 ловушки, ~158 tok/s, ΔRAM 1.7 GiB. Для длинного документа локальный промпт обрезается, чтобы не превысить ctx."
        pre_ [class_ "json"] $ toHtml $ "model = " <> cfgLocalModelKey cfg <> "\nctx   = " <> tshow (cfgLocalCtx cfg) <> "\nstyle = few-shot"
      div_ [class_ "panel-card rule-card"] $ do
        h2_ "4 · Проверка и эскалация"
        p_ [class_ "muted"] "Проверки детерминированные: непустой ответ, finish_reason, отсутствие отказа, отсутствие зацикливания, точное число, JSON-ключи, вложенная структура, ровно N пунктов, диапазон слов, обязательные фрагменты, корректный отказ."
        p_ [class_ "muted"] "Если локальная проверка провалена и облако разрешено — запрос уходит в DeepSeek Flash. Облачный ответ проходит те же проверки. Если не прошёл и он, выбирается ответ с большим числом пройденных проверок."
      div_ [class_ "panel-card rule-card"] $ do
        h2_ "5 · Офлайн"
        p_ [class_ "muted"] $ toHtml ("Приложение опрашивает сеть каждые " <> tshow (cfgProbeSec cfg) <> " секунд. Переключатель «Симулировать офлайн» включает тот же кодовый путь, что и реальное отключение сети. В офлайне облако запрещено, локальная часть продолжает работать, а режим явно показан в шапке и сайдбаре.")
        pre_ [class_ "json"] $ toHtml ("network = probe(api.deepseek.com)\neffective = forcedOffline || !network\nmode = effective ? 'offline' : 'hybrid'" :: Text)
      div_ [class_ "panel-card rule-card"] $ do
        h2_ "6 · Ключ и прокси"
        p_ [class_ "muted"] "DEEPSEEK_API_KEY читается только серверным процессом. Браузер получает статус «ключ настроен», но не значение. Все вызовы идут из Haskell-сервера в Day30.Proxy; в API-журнале заголовок заменён на Bearer ***. В DevTools браузера нет запросов к api.deepseek.com."
        div_ [class_ "proxy-badge ok"] "ключ в браузере: нет"
        div_ [class_ "proxy-badge"] "прокси: сервер Day30.Proxy"
      div_ [class_ "panel-card rule-card"] $ do
        h2_ "7 · Стоимость"
        p_ [class_ "muted"] "Считаем по фактическим usage-токенам облачных вызовов. «Если всё в облако» — оценка по токенам каждого запроса (фактический облачный вызов, иначе локальный, иначе оценка по символам). Тариф DeepSeek Flash: $0.15/$0.60 за 1M off-peak и $0.30/$1.20 peak. Экономия = all-cloud − факт."
        pre_ [class_ "json"] $ toHtml ("cost = prompt_tokens * input/1M + completion_tokens * output/1M\nsaved = allCloud - actualCloud" :: Text)
      div_ [class_ "panel-card rule-card"] $ do
        h2_ "8 · Что проверяем"
        p_ [class_ "muted"] "20 запросов: 9 простых, 4 сложных, 2 высокой точности, 1 длинный контекст и 4 приватных; ещё один простой запрос (JSON-извлечение) ловится PII-сканером по email. Порядок фиксирован, поэтому отчёт воспроизводим. Оценка качества — детерминированные проверки, а не самооценка модели."
        div_ [class_ "hero-tags"] $ do
          span_ [class_ "badge badge-local"] "9 простых"
          span_ [class_ "badge badge-cloud"] "4 сложных"
          span_ [class_ "badge"] "2 точных"
          span_ [class_ "badge badge-warn"] "1 длинный"
          span_ [class_ "badge badge-error"] "4 приватных"
          span_ [class_ "badge badge-error"] "+1 PII-сканер"
