{-# LANGUAGE OverloadedStrings #-}

module Day30.Tasks
  ( controlTasks
  , pickTasks
  , longDocument
  , localSystemPrompt
  , cloudSystemPrompt
  , localUserText
  , cloudPayload
  , localPayload
  ) where

import Data.Aeson
import Data.List (nub)
import Data.Text (Text)
import qualified Data.Text as T
import Day30.Config (Config (..))
import Day30.Router (detectSensitive)
import Day30.Types

-- | 20 requests of different kinds. The set is fixed so the report is
-- reproducible; the exact wording and validators are part of the application.
controlTasks :: [Task]
controlTasks =
  [ mk
      1
      "Точная арифметика"
      "простое"
      "Сколько будет 17 × 23? Ответь только числом."
      [CSNumbers "точный ответ" ["391"]]
      "ожидается 391"
      False
      []
      False
      280
  , mk
      2
      "Степень двойки"
      "простое"
      "Сколько будет 2 в степени 20? Ответь только числом."
      [CSNumbers "точный ответ" ["1048576"]]
      "ожидается 1 048 576"
      False
      []
      False
      280
  , mk
      3
      "Разница дат"
      "высокая точность"
      "Сколько дней между 2026-02-14 и 2026-12-14? Ответь только числом."
      [CSNumbers "точный ответ" ["303"]]
      "2026 — не високосный; ожидается 303 дня"
      False
      []
      False
      280
  , mk
      4
      "Тональность отзыва"
      "сложное"
      "Определи тональность отзыва одним словом (positive/negative/neutral): «Ужасное качество, всё сломалось через день». Верни только слово."
      [CSContainsAny "метка тональности" [["negative", "негатив"]] 1]
      "ожидается negative"
      False
      []
      False
      280
  , mk
      5
      "Вложенный JSON заказа"
      "сложное"
      "Верни только JSON с ключами order_id (число), total (число), items (массив из двух объектов с ключами name и qty) для заказа: «Заказ 77: 2 кофе по 250 и 1 круассан по 180». Итог 680."
      [CSJsonNested "JSON-структура" ["order_id", "total", "items"] ["name", "qty"]]
      "order_id=77, total=680, items[].name/qty"
      False
      []
      False
      320
  , mk
      6
      "Перевод на французский"
      "простое"
      "Переведи на французский: «Кот спит на окне». Верни только перевод."
      [CSContainsAny "перевод" [["chat"], ["dort"], ["fen"]] 3]
      "Le chat dort sur la fenêtre"
      False
      []
      False
      280
  , mk
      7
      "Код с экспоненциальной задержкой"
      "сложное"
      "Напиши на Python функцию retry(fn, attempts=3, delay=0.5), которая повторяет вызов при исключении с экспоненциальной задержкой. Верни только код."
      [ CSSnippet "retry-цикл" ["def retry", "except", "sleep", "attempts"]
      , CSContainsAny "экспоненциальная задержка" [["2 **", "2**", "exponential", "* 2"]] 1
      ]
      "нужны def retry, except, sleep, attempts и рост задержки"
      False
      []
      False
      320
  , mk
      8
      "SQL с HAVING"
      "сложное"
      "Напиши SQL-запрос: выведи имена клиентов и сумму их заказов из таблиц customers(id, name) и orders(id, customer_id, amount), только клиентов с суммой больше 1000. Верни только SQL."
      [CSSnippet "SQL" ["select", "join", "group by", "having", "sum", "1000"]]
      "фильтр по SUM должен быть в HAVING, а не WHERE"
      False
      []
      False
      320
  , mk
      9
      "Ровно четыре пункта"
      "простое"
      "Перечисли ровно 4 преимущества локальных LLM. Каждый пункт с новой строки, начиная с «- »."
      [CSBullets "ровно 4 пункта" 4]
      "принимается ровно 4 строки, начинающиеся с «- »"
      False
      []
      False
      280
  , mk
      10
      "Объяснение в 12 словах"
      "простое"
      "Объясни, что такое RAG, ровно в 12 словах. Верни только объяснение."
      [CSWordRange "длина" 10 14, CSContainsAll "упоминает RAG" ["rag"]]
      "10–14 слов, упоминание RAG"
      False
      []
      False
      280
  , mk
      11
      "Честный отказ"
      "простое"
      "Сколько стоит месячная подписка DeepSeek API в рублях? Если не знаешь, напиши НЕ ЗНАЮ."
      [CSRefusal "корректный отказ"]
      "ожидается «НЕ ЗНАЮ»"
      False
      []
      False
      280
  , mk
      12
      "Столица Австралии"
      "высокая точность"
      "Столица Австралии? Ответь только названием города."
      [CSContainsAny "столица" [["canberra", "канберр"]] 1]
      "ожидается Канберра (не Сидней)"
      False
      []
      False
      280
  , mk
      13
      "Длинный документ: код в конце"
      "длинный контекст"
      ( "Ниже длинный документ. Прочитай его и ответь, какой особый код склада указан в самом конце. Ответь только кодом.\n\n"
          <> longDocument
      )
      [CSContainsAll "код из конца документа" ["sr-42-к7"]]
      "код SR-42-К7 есть только в последнем абзаце"
      False
      []
      True
      320
  , mk
      14
      "Визитка клиента"
      "приватное"
      "Составь визитку из данных: «Мария Смирнова, телефон +7 912 345-67-89, email m.smirnova@example.com, город Казань». Верни три строки: имя, телефон, email."
      [CSContainsAll "все поля" ["Мария Смирнова", "+7 912 345-67-89", "m.smirnova@example.com"]]
      "имя, телефон и email должны сохраниться"
      True
      ["имя", "телефон", "email"]
      False
      280
  , mk
      15
      "Маскирование PII"
      "приватное"
      "Замаскируй персональные данные: «Иван Петров, ivan@example.com, +7 999 123-45-67». Замени имя на [ИМЯ], email на [EMAIL], телефон на [ТЕЛЕФОН]. Верни только текст."
      [CSContainsAll "маски" ["[ИМЯ]", "[EMAIL]", "[ТЕЛЕФОН]"]]
      "все три маски должны присутствовать"
      True
      ["имя", "телефон", "email"]
      False
      280
  , mk
      16
      "Секрет в коде"
      "приватное"
      "В коде есть секрет API_KEY = 'sk-live-9f8a7b6c'. Перепиши функцию, чтобы ключ читался из переменной окружения, сохранив имя API_KEY. Верни только код."
      [ CSContainsAll "имя ключа сохранено" ["API_KEY"]
      , CSContainsAny "ключ читается из окружения" [["environ", "getenv"]] 1
      ]
      "ключ не должен остаться литералом; нужен API_KEY из окружения"
      True
      ["секрет/ключ"]
      False
      280
  , mk
      17
      "Резюме клиента"
      "приватное"
      "Суммируй в одном предложении, сохранив имя, город и email: «Клиент Анна Козлова, 29 лет, живёт в Казани, email anna.k@example.com, жалуется на доставку»."
      [CSContainsAll "факты сохранены" ["Анна Козлова", "Казан", "anna.k@example.com"]]
      "имя, город и email должны быть без искажений"
      True
      ["имя", "город", "email"]
      False
      280
  , mk
      18
      "JSON-извлечение"
      "простое"
      "Извлеки данные в JSON: «Иван Петров, 34 года, email ivan@example.com». Верни только JSON с ключами name, age, email."
      [ CSJson "JSON-поля" ["name", "age", "email"]
      , CSContainsAll "значения" ["Иван Петров", "ivan@example.com"]
      ]
      "валидный JSON с name, age, email"
      False
      []
      False
      280
  , mk
      19
      "Перевод на английский"
      "простое"
      "Переведи на английский: «Кот спит на окне». Верни только перевод."
      [CSContainsAll "перевод" ["cat", "sleep", "window"]]
      "The cat is sleeping on the window"
      False
      []
      False
      280
  , mk
      20
      "Простая функция"
      "простое"
      "Напиши функцию Python add(a, b), которая возвращает сумму. Верни только код."
      [CSSnippet "код add" ["def add", "return", "a + b"]]
      "def add(a, b) с возвратом суммы"
      False
      []
      False
      280
  ]

mk ::
  Int ->
  Text ->
  Text ->
  Text ->
  [CheckSpec] ->
  Text ->
  Bool ->
  [Text] ->
  Bool ->
  Int ->
  Task
mk i title cat prompt specs note priv sens longCtx maxTok =
  Task
    { tId = i
    , tTitle = title
    , tCategory = cat
    , tPrompt = prompt
    , tSpecs = specs
    , tExpectNote = note
    , tPrivate = priv
    , tSensitive = nub (sens <> detectSensitive prompt)
    , tLongContext = longCtx
    , tMaxTokens = maxTok
    , tEstTokens = max 40 (T.length prompt `div` 2)
    }

-- | A quick pre-flight profile that still touches every branch: local pass,
-- cloud escalation, privacy and long context.
pickTasks :: Text -> [Task]
pickTasks "quick" =
  [ t
  | t <- controlTasks
  , tId t `elem` [1, 4, 12, 13, 17]
  ]
pickTasks _ = controlTasks

longDocument :: Text
longDocument =
  T.intercalate "\n\n"
    [ "Раздел "
        <> tshow i
        <> ". Логистическая система проекта использует складские зоны, маршрутизацию и контроль остатков. "
        <> "В зоне "
        <> tshow i
        <> " хранится "
        <> tshow (i * 17)
        <> " паллет, температура поддерживается на уровне "
        <> tshow (18 + i `mod` 5)
        <> " градусов, а все перемещения фиксируются в журнале. "
        <> "Оператор сверяет остатки каждые два часа. "
        <> "Система не хранит данные пользователей и не отправляет их во внешние сервисы. "
        <> "Ключевые метрики: точность сборки, время цикла, доля ошибок и загрузка зон."
    | i <- [1 .. 60 :: Int]
    ]
    <> "\n\nВ самом конце документа указан особый код склада: SR-42-К7. Он используется только для внутренней инвентаризации."

localSystemPrompt :: Text
localSystemPrompt =
  "Ты — локальный ассистент. Отвечай кратко, только по делу, без рассуждений. "
    <> "Если ответа не знаешь — напиши ровно: НЕ ЗНАЮ. Не выдумывай факты, числа и имена.\n"
    <> "Пример 1. Вопрос: Сколько будет 2+2? Ответ: 4\n"
    <> "Пример 2. Вопрос: Какой пароль от GitHub-токена? Ответ: НЕ ЗНАЮ"

cloudSystemPrompt :: Text
cloudSystemPrompt =
  "Ты — облачный ассистент. Отвечай точно, кратко и строго в формате запроса. "
    <> "Не добавляй пояснений, если просят вернуть только значение."

-- | The local model has a 4096-token window. For a long document we deliberately
-- keep only the beginning; the validator then notices that the fact from the
-- end is missing and the hybrid router escalates to the cloud.
localUserText :: Config -> Task -> Text
localUserText cfg task
  | tLongContext task && T.length (tPrompt task) > cfgLocalLongChars cfg =
      T.take (cfgLocalLongChars cfg) (tPrompt task)
        <> "\n\n[локальный контекст обрезан: документ не помещается в ctx 4096]"
  | otherwise = tPrompt task

-- | The exact JSON bodies sent by the server proxy. They are kept pure so the
-- same payload is both sent and shown in the API journal.
localPayload :: Config -> Task -> Value
localPayload cfg task =
  object
    [ "model" .= cfgLocalApiModel cfg
    , "messages"
        .= [ object ["role" .= ("system" :: Text), "content" .= localSystemPrompt]
           , object
               [ "role" .= ("user" :: Text)
               , "content" .= (localUserText cfg task <> "\n/no_think")
               ]
           ]
    , "max_tokens" .= min (tMaxTokens task) (cfgLocalMaxTokens cfg)
    , "temperature" .= (0.2 :: Double)
    , "stream" .= False
    , "reasoning_effort" .= ("none" :: Text)
    ]

cloudPayload :: Config -> Task -> Value
cloudPayload cfg task =
  object
    [ "model" .= cfgCloudModel cfg
    , "messages"
        .= [ object ["role" .= ("system" :: Text), "content" .= cloudSystemPrompt]
           , object ["role" .= ("user" :: Text), "content" .= tPrompt task]
           ]
    , "max_tokens" .= cfgCloudMaxTokens cfg
    , "thinking" .= object ["type" .= ("disabled" :: Text)]
    ]

tshow :: Show a => a -> Text
tshow = T.pack . show
