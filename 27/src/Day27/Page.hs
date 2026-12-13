{-# LANGUAGE OverloadedStrings #-}

module Day27.Page (chatPage) where

import Control.Monad (unless, when)
import Data.List (find)
import Data.Text (Text)
import qualified Data.Text as T
import Data.Time (UTCTime, defaultTimeLocale, formatTime)
import Day27.Lms (PsEntry (..))
import Day27.Types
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

hiddenAttr :: Attribute
hiddenAttr = attr "hidden" ""

f1 :: Double -> Text
f1 = T.pack . printf "%.1f"

sizeLabel :: Integer -> Text
sizeLabel n = T.pack (printf "%.1f" (fromIntegral n / (1024 * 1024 * 1024 :: Double))) <> " GiB"

ctxLabel :: Int -> Text
ctxLabel n
  | n >= 1024 = T.pack (show (n `div` 1024)) <> "k"
  | otherwise = T.pack (show n)

gpuShort :: Text -> Text
gpuShort name =
  case T.breakOn "Radeon " name of
    (_, rest)
      | not (T.null rest) -> T.strip (T.takeWhile (\c -> c /= ']' && c /= '/') rest)
    _ -> T.take 28 name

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
    Nothing -> mKey <$> listToMaybe ms
  where
    listToMaybe [] = Nothing
    listToMaybe (x : _) = Just x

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

statusLabel :: Text -> Text
statusLabel s = case s of
  "done" -> "готово"
  "queued" -> "в очереди"
  "loading" -> "загружаю модель"
  "generating" -> "генерирует"
  "cancelling" -> "останавливаю"
  "cancelled" -> "остановлено"
  "error" -> "ошибка"
  _ -> s

statusClass :: Text -> Text
statusClass s = case s of
  "done" -> "status status-done"
  "queued" -> "status status-queued"
  "loading" -> "status status-loading"
  "generating" -> "status status-generating"
  "cancelled" -> "status status-cancelled"
  "error" -> "status status-error"
  _ -> "status"

metaLine :: ChatMeta -> Text
metaLine m =
  T.intercalate
    " · "
    ( [ "TTFT " <> T.pack (show (metaTtftMs m)) <> " мс"
      , f1 (metaTokPerSec m) <> " tok/s"
      , T.pack (show (metaPromptTokens m)) <> "+" <> T.pack (show (metaCompletionTokens m)) <> " токенов"
      ]
        <> [ "загрузка " <> T.pack (show (metaLoadMs m)) <> " мс" | metaLoadMs m > 0 ]
        <> [metaNote m | not (T.null (metaNote m))]
    )

chatPage :: [ModelInfo] -> [ChatMessage] -> Hardware -> Bool -> [PsEntry] -> Html ()
chatPage models history hw up loadedPs =
  html_ [lang_ "ru"] $ do
    head_ $ do
      meta_ [charset_ "utf-8"]
      meta_ [name_ "viewport", content_ "width=device-width, initial-scale=1"]
      title_ "Day 27 · Локальный чат"
      link_ [rel_ "stylesheet", href_ "/styles.css"]
      script_ [src_ "/app.js", defer_ ""] ("" :: Text)
      script_ [src_ "/vendor/alpine.min.js", defer_ ""] ("" :: Text)
    body_ [xData "ui()"] $ do
      div_ [class_ "ambient ambient-a"] ""
      div_ [class_ "ambient ambient-b"] ""
      div_ [class_ "app"] $ do
        sidebar models hw up loadedPs
        main_ [class_ "chat-main"] $ do
          header_ [class_ "chat-top"] $ do
            div_ [class_ "chat-title"] $ do
              h1_ "Локальный чат"
              p_ [class_ "muted"] "LM Studio · без облака · стриминг по WebSocket"
            div_ [class_ "top-pills"] $ do
              span_
                [ class_ ("pill" <> if up then "" else " pill-off")
                , attr ":class" "{'pill-off': !lmUp}"
                ]
                $ span_ [xText "lmLabel"] (if up then "LM Studio online" else "LM Studio offline")
              span_ [class_ "pill"] $ span_ [xText "modelPill"] "модель не загружена"
              span_ [class_ "pill"] $ span_ [xText "queuePill"] "очередь пуста"
              span_ [class_ "pill"] $ span_ [xText "liveTps"] "—"
              button_ [class_ "button ghost", atClick "clearChat()"] "Новый чат"

          div_ [id_ "load-banner", class_ "banner banner-load", hiddenAttr] $ do
            span_ [class_ "spinner"] ""
            span_ [id_ "load-banner-text"] "Загружаю модель…"
            span_ [id_ "load-banner-line", class_ "banner-detail"] ""

          div_ [id_ "offline-banner", class_ "banner banner-error", hiddenAttr] $ do
            strong_ "LM Studio offline. "
            span_ "Запустите локальный сервер на порту 1234 — приложение не будет отправлять запросы в облако."

          div_ [id_ "error-banner", class_ "banner banner-error", hiddenAttr] $ do
            span_ [id_ "error-text"] ""
            button_ [class_ "banner-close", atClick "hideError()"] "×"

          div_ [id_ "messages", class_ "messages"] $ do
            welcome (not (null history))
            div_ [id_ "message-list", class_ "message-list"] $ mapM_ renderMessage history

          div_ [class_ "composer"] $ do
            textarea_
              [ id_ "input"
              , class_ "composer-input"
              , rows_ "3"
              , placeholder_ "Сообщение локальной модели…"
              , xModel "input"
              , keyEnter "send()"
              ]
              ""
            div_ [class_ "composer-bar"] $ do
              label_ [class_ "check"] $ do
                input_ [type_ "checkbox", xModel "think"]
                span_ "thinking"
              label_ [class_ "field-inline"] $ do
                span_ "max tokens"
                select_ [xModelNumber "maxTokens", class_ "input input-mini"] $ mapM_ tokOption [256, 512, 1024, 2048]
              span_ [class_ "hint"] "Enter — отправить · Shift+Enter — перенос строки"
              button_ [class_ "button primary", atClick "send()", attr ":disabled" "!wsOk || !lmUp"] "Отправить"
              button_ [class_ "button danger", xShow "hasActive", atClick "cancelActive()"] "Стоп"

sidebar :: [ModelInfo] -> Hardware -> Bool -> [PsEntry] -> Html ()
sidebar models hw up loadedPs =
  aside_ [class_ "sidebar"] $ do
    div_ [class_ "brand"] $ do
      span_ [class_ "brand-mark"] "27"
      span_ [class_ "brand-text"] $ do
        strong_ $ "Local" >> br_ [] >> "Chat"
        small_ "AI Advent · Day 27"

    div_ [class_ "panel"] $ do
      h2_ "Модель"
      div_ [class_ "form-col"] $ do
        label_ [class_ "field"] $ do
          span_ "model"
          select_ [id_ "model-select", xModel "model", class_ "input"] (mapM_ (modelOption (defaultModelKey models)) models)
        div_ [class_ "form-row"] $ do
          label_ [class_ "field"] $ do
            span_ "ctx"
            select_ [xModelNumber "ctx", class_ "input"] (mapM_ ctxOption [2048, 4096, 8192])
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
      h2_ "Очередь"
      div_ [id_ "queue-active", class_ "queue-active"] "нет активной задачи"
      div_ [id_ "queue-list", class_ "queue-list"] ""
      p_ [class_ "muted tiny"] "Второй запрос встаёт в очередь и ждёт завершения текущего. Одна модель — один контекст, без смешивания."

    div_ [class_ "panel"] $ do
      h2_ "Проверка отказов"
      div_ [class_ "test-list"] $ do
        button_ [class_ "button ghost small", atClick "testMissing()"] "Модель не найдена"
        button_ [class_ "button ghost small", atClick "testCrash()"] "Сбой генерации"
        button_ [class_ "button ghost small", atClick "simulateLeave()"] "Имитировать уход"
        button_ [class_ "button ghost small", atClick "checkHealth()"] "Проверить LM Studio"
      p_ [class_ "muted tiny"] $ do
        "«Имитировать уход» закрывает WebSocket — сервер останавливает генерацию и сохраняет частичный ответ."

    div_ [class_ "panel lifecycle-panel"] $ do
      h2_ "Жизненный цикл"
      pre_ [id_ "lifecycle", class_ "lifecycle-log"] ""

    div_ [class_ "sidebar-foot"] $ do
      div_ [class_ "mini-status"] $ do
        span_ [class_ "dot", attr ":class" "{'dot-ok': wsOk}"] ""
        span_ [xText "connLabel"] "подключение…"
      div_ [class_ "sidebar-meta"] $ do
        span_ "Haskell · WebSocket"
        span_ "v0.1"

welcome :: Bool -> Html ()
welcome hidden =
  div_ ([id_ "welcome", class_ "welcome"] <> [hiddenAttr | hidden]) $ do
    h2_ "Локальный ассистент, который переживает загрузку и отказы"
    p_ [class_ "muted"] $ do
      "Модель запускается на этом компьютере через LM Studio. Первый ответ может"
      " подождать загрузки — в сайдбаре видно фазу и лог. Дальше ответ приходит по токенам."
    div_ [class_ "suggestions"] $ do
      sugg "Объясни в 3 пунктах, как работает MoE."
      sugg "Напиши функцию на Haskell для факториала."
      sugg "Придумай 5 идей для видео о локальных LLM."

sugg :: Text -> Html ()
sugg t =
  button_
    [ class_ "suggestion"
    , attr "@click" ("useSuggestion(" <> jsString t <> ")")
    ]
    (toHtml t)

jsString :: Text -> Text
jsString t = "'" <> T.replace "'" "\\'" (T.replace "\\" "\\\\" t) <> "'"

renderMessage :: ChatMessage -> Html ()
renderMessage m =
  div_
    [ class_ ("msg msg-" <> msgRole m <> " msg-status-" <> msgStatus m)
    , id_ ("msg-" <> msgId m)
    , attr "data-mid" (msgId m)
    ]
    $ do
      div_ [class_ "msg-head"] $ do
        span_ [class_ "msg-role"] (toHtml (roleLabel (msgRole m)))
        when (msgRole m == "assistant") $
          span_ [class_ (statusClass (msgStatus m))] (toHtml (statusLabel (msgStatus m)))
        span_ [class_ "msg-time"] (toHtml (T.pack (formatTime defaultTimeLocale "%H:%M:%S" (msgAt m))))
      div_ [class_ "msg-content"] (toHtml (msgContent m))
      unless (T.null (msgReasoning m)) $
        details_ [class_ "reasoning"] $ do
          summary_ "размышления модели"
          pre_ [class_ "reasoning-text"] (toHtml (msgReasoning m))
      case msgError m of
        Just e -> div_ [class_ "msg-error"] (toHtml e)
        Nothing -> pure ()
      case msgMeta m of
        Just meta -> div_ [class_ "msg-meta"] (toHtml (metaLine meta))
        Nothing -> pure ()
  where
    roleLabel r = case r of
      "user" -> "Вы"
      "assistant" -> "Ассистент"
      _ -> r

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
tokOption n = option_ ([value_ (T.pack (show n))] <> [selected_ "selected" | n == 512]) (toHtml (T.pack (show n)))
