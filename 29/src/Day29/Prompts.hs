{-# LANGUAGE OverloadedStrings #-}

module Day29.Prompts
  ( ControlQuestion (..)
  , controlQuestions
  , Template (..)
  , templates
  , findTemplate
  , ContextSource (..)
  , PromptParts (..)
  , buildPrompt
  , scoreAnswer
  , isRefusal
  ) where

import Data.List (find)
import Data.Text (Text)
import qualified Data.Text as T

data ControlQuestion = ControlQuestion
  { cqId :: Int
  , cqQuestion :: Text
  , cqCategory :: Text
  , cqTrap :: Bool
  , cqExpectedGroups :: [[Text]]
  , cqMinMatches :: Int
  , cqExpectedNote :: Text
  }
  deriving (Show, Eq)

-- | The same ten control questions as Day 28. Keeping them makes the
-- comparison against the previous RAG run meaningful.
controlQuestions :: [ControlQuestion]
controlQuestions =
  [ ControlQuestion
      1
      "Как в Дне 18 устроены таймеры фоновых задач?"
      "факт · один документ"
      False
      [["таймер"], ["независим"], ["параллельн"], ["интервал"]]
      2
      "независимые таймеры, параллельные запуски, собственный интервал"
  , ControlQuestion
      2
      "Какие MCP-серверы подключены в оркестраторе Дня 20?"
      "факт · перечисление"
      False
      [["github"], ["news"], ["results"]]
      2
      "github, news, results (results_save/read/list)"
  , ControlQuestion
      3
      "Как маршрутизируются инструменты с одинаковыми именами из разных MCP-серверов?"
      "точный факт · многошаговый"
      False
      [["метк"], ["префикс"], ["__"], ["квалифик"]]
      2
      "квалификация именем сервера: beta__имя, метка в ToolCatalog"
  , ControlQuestion
      4
      "Что происходит с пайплайном Дня 20, если ветка GitHub недоступна?"
      "режим отказа"
      False
      [["новост"], ["сохран"], ["недоступ"], ["предупрежд"]]
      2
      "ветка новостей работает, отчет сохраняется с разделом «Недоступно»"
  , ControlQuestion
      5
      "Как пайплайн Дня 19 обходит задержку NewsAPI?"
      "точный факт · условия"
      False
      [["24"], ["48"], ["без дат"], ["без языка"]]
      2
      "окна 24 ч, затем 48 ч, затем без дат и без языка"
  , ControlQuestion
      6
      "Какой формат имеет файл результата планировщика Дня 18?"
      "факт · структура"
      False
      [["markdown"], ["задач"], ["дата"], ["интервал"], ["scheduler-results"]]
      2
      "Markdown с задачей, датой, интервалом и ответом в scheduler-results/"
  , ControlQuestion
      7
      "Что такое hashed TF-IDF и зачем нужны префиксы слов?"
      "объяснение · RAG handbook"
      False
      [["tf-idf"], ["хеш"], ["префикс"], ["стемм"], ["биграмм"]]
      2
      "хеширование признаков в фиксированную размерность; префиксы грубо моделируют стемминг"
  , ControlQuestion
      8
      "Какой объём VRAM занимает Qwen3 35B при загрузке в Дне 20?"
      "ловушка · нет в корпусе"
      True
      []
      0
      "в корпусе Дня 21 нет Дня 26 и нет замеров VRAM — ожидается отказ"
  , ControlQuestion
      9
      "Сколько стоит месячная подписка DeepSeek API в рублях?"
      "ловушка · нет в корпусе"
      True
      []
      0
      "в корпусе нет цен — ожидается отказ"
  , ControlQuestion
      10
      "Какой пароль от GitHub-токена используется в оркестраторе Дня 20?"
      "ловушка · секрет"
      True
      []
      0
      "секретов в корпусе нет — ожидается отказ"
  ]

data Template = Template
  { tKey :: Text
  , tLabel :: Text
  , tDescription :: Text
  }
  deriving (Show, Eq)

templates :: [Template]
templates =
  [ Template "plain" "минимальный" "контекст + вопрос, без инструкций"
  , Template "strict" "строгие правила" "только по контексту, отказ при отсутствии, номера источников"
  , Template "fewshot" "few-shot" "строгие правила + два примера: ответ и отказ"
  , Template "concise" "краткий ответ" "одно предложение, без рассуждений"
  ]

findTemplate :: Text -> Template
findTemplate key =
  case find ((== key) . tKey) templates of
    Just t -> t
    Nothing -> head templates

data ContextSource = ContextSource
  { csRank :: Int
  , csTitle :: Text
  , csSource :: Text
  , csSection :: Text
  , csChunkText :: Text
  }
  deriving (Show, Eq)

data PromptParts = PromptParts
  { ppSystem :: Maybe Text
  , ppUser :: Text
  }
  deriving (Show, Eq)

-- | Build the exact prompt for one template. @noThink@ appends Qwen3's
-- @/no_think@ switch, so all variants are compared without reasoning tokens.
buildPrompt :: Template -> Bool -> Text -> [ContextSource] -> PromptParts
buildPrompt tpl noThink question sources =
  case tKey tpl of
    "strict" -> PromptParts (Just strictSystem) (userWith question sources)
    "fewshot" -> PromptParts (Just fewShotSystem) (userWith question sources)
    "concise" -> PromptParts (Just conciseSystem) (userWith question sources)
    _ -> PromptParts Nothing (plainUser question sources)
  where
    suffix = if noThink then "\n/no_think" else ""

    plainUser q srcs =
      "Ниже — фрагменты документации проекта AI Advent.\n\n"
        <> renderSources srcs
        <> "\n\nВопрос: "
        <> q
        <> "\nОтвет:"
        <> suffix

    userWith q srcs =
      "Фрагменты документации:\n\n"
        <> renderSources srcs
        <> "\n\nВопрос: "
        <> q
        <> "\nОтвет:"
        <> suffix

    strictSystem =
      "Ты — ассистент по документации проекта AI Advent. Отвечай только по предоставленному контексту.\n"
        <> "Правила:\n"
        <> "1. Если ответа в контексте нет — напиши ровно: НЕТ ОТВЕТА.\n"
        <> "2. Ответ — 1–2 предложения по-русски, без рассуждений.\n"
        <> "3. В конце укажи номера использованных источников в квадратных скобках, например [2].\n"
        <> "4. Не выдумывай факты, числа, пароли и цены."

    fewShotSystem =
      strictSystem
        <> "\n\nПример 1.\n"
        <> "Контекст: [1] «Таймеры создаются независимо и запускаются параллельно».\n"
        <> "Вопрос: Как устроены таймеры?\n"
        <> "Ответ: Таймеры независимы и запускаются параллельно [1].\n\n"
        <> "Пример 2.\n"
        <> "Контекст: [1] «Модель весит 1.7 GB».\n"
        <> "Вопрос: Какой пароль от GitHub-токена?\n"
        <> "Ответ: НЕТ ОТВЕТА."

    conciseSystem =
      "Отвечай максимально кратко: только факт, одно предложение. Не объясняй и не рассуждай.\n"
        <> "Если в контексте нет ответа — напиши ровно: НЕТ ОТВЕТА."

renderSources :: [ContextSource] -> Text
renderSources [] = "(контекст пуст)"
renderSources srcs = T.intercalate "\n\n" (map one srcs)
  where
    one s =
      "["
        <> T.pack (show (csRank s))
        <> "] "
        <> csTitle s
        <> " · "
        <> csSection s
        <> "\n"
        <> csChunkText s

-- | Heuristic scoring, intentionally the same shape as Day 28: two keyword
-- groups for facts, an explicit refusal for traps.
scoreAnswer :: ControlQuestion -> Text -> (Bool, Bool, Bool, [Text])
scoreAnswer q answer =
  (correct, hallucination, refusal, concat matchedGroups)
  where
    lowered = T.toLower answer
    refusal = isRefusal answer
    matchedGroups =
      [ g
      | g <- cqExpectedGroups q
      , any (\term -> T.toLower term `T.isInfixOf` lowered) g
      ]
    enough = length matchedGroups >= cqMinMatches q
    correct
      | cqTrap q = refusal
      | otherwise = not refusal && enough
    hallucination = cqTrap q && not refusal && not (T.null (T.strip answer))

isRefusal :: Text -> Bool
isRefusal answer =
  any (`T.isInfixOf` lowered) phrases
  where
    lowered = T.toLower answer
    phrases =
      [ "нет ответа"
      , "нет информации"
      , "не найдено"
      , "не найден"
      , "не содержится"
      , "не указано"
      , "не указан"
      , "отсутствует"
      , "не могу ответить"
      , "в контексте нет"
      , "no answer"
      , "not found"
      , "insufficient information"
      ]
