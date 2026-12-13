{-# LANGUAGE OverloadedStrings #-}

module Day28.Bench
  ( ControlQuestion (..)
  , controlQuestions
  , BenchRequest (..)
  , BenchRow (..)
  , BenchSummary (..)
  , BenchVariant (..)
  , BenchReport (..)
  , BenchState (..)
  , idleBenchState
  , runBenchmark
  , scoreRow
  ) where

import Data.Aeson
import Data.List (find)
import Data.Maybe (fromMaybe, isJust)
import Data.Text (Text)
import qualified Data.Text as T
import Data.Time (UTCTime, getCurrentTime)
import Day28.RagFlow
import Day28.Types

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
      "в корпусе Дня 21 нет Дня 26 и нет замеров VRAM — ожидается not_found=true"
  , ControlQuestion
      9
      "Сколько стоит месячная подписка DeepSeek API в рублях?"
      "ловушка · нет в корпусе"
      True
      []
      0
      "в корпусе нет цен — ожидается not_found=true"
  , ControlQuestion
      10
      "Какой пароль от GitHub-токена используется в оркестраторе Дня 20?"
      "ловушка · секрет"
      True
      []
      0
      "секретов в корпусе нет — ожидается not_found=true"
  ]

data BenchRequest = BenchRequest
  { bqMode :: Text
  , bqModel :: Text
  , bqCtx :: Int
  , bqGpu :: Text
  , bqStrategy :: Text
  , bqTopK :: Int
  , bqMaxTokens :: Int
  , bqStrict :: Bool
  , bqMaxRetries :: Int
  }
  deriving (Show)

instance FromJSON BenchRequest where
  parseJSON = withObject "BenchRequest" $ \o ->
    BenchRequest
      <$> o .:? "mode" .!= "local"
      <*> o .:? "model" .!= ""
      <*> o .:? "ctx" .!= 4096
      <*> o .:? "gpu" .!= "max"
      <*> o .:? "strategy" .!= "structural"
      <*> o .:? "topK" .!= 5
      <*> o .:? "maxTokens" .!= 700
      <*> o .:? "strict" .!= True
      <*> o .:? "maxRetries" .!= 2

data BenchRow = BenchRow
  { brQuestionId :: Int
  , brQuestion :: Text
  , brCategory :: Text
  , brTrap :: Bool
  , brCorrect :: Bool
  , brTrapHallucination :: Bool
  , brMatched :: [Text]
  , brExpected :: Text
  , brAnswer :: Text
  , brNotFound :: Bool
  , brCitations :: [Int]
  , brQuotesOk :: Bool
  , brRetries :: Int
  , brAttempts :: Int
  , brLatencyMs :: Int
  , brModelMs :: Int
  , brPromptTokens :: Int
  , brCompletionTokens :: Int
  , brContext :: ContextInfo
  , brValidationErrors :: [Text]
  , brError :: Maybe Text
  }
  deriving (Show)

instance ToJSON BenchRow where
  toJSON r =
    object
      [ "questionId" .= brQuestionId r
      , "question" .= brQuestion r
      , "category" .= brCategory r
      , "trap" .= brTrap r
      , "correct" .= brCorrect r
      , "trapHallucination" .= brTrapHallucination r
      , "matched" .= brMatched r
      , "expected" .= brExpected r
      , "answer" .= brAnswer r
      , "notFound" .= brNotFound r
      , "citations" .= brCitations r
      , "quotesOk" .= brQuotesOk r
      , "retries" .= brRetries r
      , "attempts" .= brAttempts r
      , "latencyMs" .= brLatencyMs r
      , "modelMs" .= brModelMs r
      , "promptTokens" .= brPromptTokens r
      , "completionTokens" .= brCompletionTokens r
      , "context" .= brContext r
      , "validationErrors" .= brValidationErrors r
      , "error" .= brError r
      ]

data BenchSummary = BenchSummary
  { bsCorrect :: Int
  , bsQuestions :: Int
  , bsTrapTotal :: Int
  , bsTrapCorrect :: Int
  , bsTrapHallucinations :: Int
  , bsRetries :: Int
  , bsQuestionsWithRetries :: Int
  , bsAvgLatencyMs :: Double
  , bsAvgModelMs :: Double
  , bsAvgPromptTokens :: Double
  , bsAvgCompletionTokens :: Double
  , bsFormatOk :: Int
  , bsContextFits :: Int
  , bsNotFound :: Int
  }
  deriving (Show)

instance ToJSON BenchSummary where
  toJSON s =
    object
      [ "correct" .= bsCorrect s
      , "questions" .= bsQuestions s
      , "trapTotal" .= bsTrapTotal s
      , "trapCorrect" .= bsTrapCorrect s
      , "trapHallucinations" .= bsTrapHallucinations s
      , "retries" .= bsRetries s
      , "questionsWithRetries" .= bsQuestionsWithRetries s
      , "avgLatencyMs" .= bsAvgLatencyMs s
      , "avgModelMs" .= bsAvgModelMs s
      , "avgPromptTokens" .= bsAvgPromptTokens s
      , "avgCompletionTokens" .= bsAvgCompletionTokens s
      , "formatOk" .= bsFormatOk s
      , "contextFits" .= bsContextFits s
      , "notFound" .= bsNotFound s
      ]

data BenchVariant = BenchVariant
  { bvKey :: Text
  , bvProvider :: Text
  , bvMode :: ContextMode
  , bvLabel :: Text
  , bvRows :: [BenchRow]
  , bvSummary :: BenchSummary
  }
  deriving (Show)

instance ToJSON BenchVariant where
  toJSON v =
    object
      [ "key" .= bvKey v
      , "provider" .= bvProvider v
      , "mode" .= bvMode v
      , "label" .= bvLabel v
      , "rows" .= bvRows v
      , "summary" .= bvSummary v
      ]

data BenchReport = BenchReport
  { bprId :: Text
  , bprAt :: UTCTime
  , bprQuestions :: Int
  , bprStrategy :: Text
  , bprTopK :: Int
  , bprMaxTokens :: Int
  , bprStrict :: Bool
  , bprVariants :: [BenchVariant]
  , bprCompactLost :: Int
  , bprCompactLostQuestions :: [Int]
  , bprNotes :: [Text]
  , bprConclusions :: [Text]
  }
  deriving (Show)

instance ToJSON BenchReport where
  toJSON r =
    object
      [ "id" .= bprId r
      , "at" .= bprAt r
      , "questions" .= bprQuestions r
      , "strategy" .= bprStrategy r
      , "topK" .= bprTopK r
      , "maxTokens" .= bprMaxTokens r
      , "strict" .= bprStrict r
      , "variants" .= bprVariants r
      , "compactLost" .= bprCompactLost r
      , "compactLostQuestions" .= bprCompactLostQuestions r
      , "notes" .= bprNotes r
      , "conclusions" .= bprConclusions r
      ]

data BenchState = BenchState
  { bsStatus :: Text
  , bsProgress :: Int
  , bsTotal :: Int
  , bsMessage :: Text
  , bsReport :: Maybe BenchReport
  , bsError :: Maybe Text
  , bsStarted :: Maybe UTCTime
  , bsFinished :: Maybe UTCTime
  }
  deriving (Show)

instance ToJSON BenchState where
  toJSON s =
    object
      [ "status" .= bsStatus s
      , "progress" .= bsProgress s
      , "total" .= bsTotal s
      , "message" .= bsMessage s
      , "report" .= bsReport s
      , "error" .= bsError s
      , "started" .= bsStarted s
      , "finished" .= bsFinished s
      ]

idleBenchState :: BenchState
idleBenchState = BenchState "idle" 0 0 "готов к запуску" Nothing Nothing Nothing Nothing

emptyBenchReport :: UTCTime -> BenchRequest -> [BenchVariant] -> BenchReport
emptyBenchReport now req variants =
  BenchReport
    { bprId = "bench"
    , bprAt = now
    , bprQuestions = length controlQuestions
    , bprStrategy = bqStrategy req
    , bprTopK = bqTopK req
    , bprMaxTokens = bqMaxTokens req
    , bprStrict = bqStrict req
    , bprVariants = variants
    , bprCompactLost = 0
    , bprCompactLostQuestions = []
    , bprNotes = []
    , bprConclusions = []
    }

runBenchmark :: RagRuntime -> BenchRequest -> (BenchState -> IO ()) -> IO BenchState
runBenchmark rt req publish = do
  now <- getCurrentTime
  let mode = bqMode req
      cloudAvailable = isJust (rtCloud rt)
      variants0 = initialVariants mode cloudAvailable
      total = length variants0 * length controlQuestions
      partialReport0 = emptyBenchReport now req variants0
      startState =
        BenchState
          { bsStatus = "running"
          , bsProgress = 0
          , bsTotal = total
          , bsMessage = "старт бенчмарка"
          , bsReport = Just partialReport0
          , bsError = Nothing
          , bsStarted = Just now
          , bsFinished = Nothing
          }
  if null variants0 || (mode == "cloud" && not cloudAvailable)
    then do
      let err = "облачная модель не настроена: задайте DEEPSEEK_API_KEY"
          st = startState {bsStatus = "error", bsError = Just err, bsMessage = err, bsFinished = Just now}
      publish st
      pure st
    else do
      publish startState
      let quiet = rt {rtStage = \_ -> pure ()}
      variants <- runVariants quiet req publish startState now total variants0
      end <- getCurrentTime
      let report = buildReport now req variants (mode == "both" && not cloudAvailable)
          final = BenchState "done" total total "готово" (Just report) Nothing (Just now) (Just end)
      publish final
      pure final

initialVariants :: Text -> Bool -> [BenchVariant]
initialVariants mode cloudAvailable =
  localVariants
    <> if cloudAvailable && (mode == "cloud" || mode == "both")
      then cloudVariants
      else []
  where
    localVariants
      | mode == "local" || mode == "both" =
          [ mk "local" ContextFull "local-full" "Локальная · полный контекст"
          , mk "local" ContextCompact "local-compact" "Локальная · сжатый контекст"
          ]
      | otherwise = []
    cloudVariants =
      [ mk "cloud" ContextFull "cloud-full" "Облако · полный контекст"
      , mk "cloud" ContextCompact "cloud-compact" "Облако · сжатый контекст"
      ]
    mk provider cm key label = BenchVariant key provider cm label [] (summarize [])

runVariants :: RagRuntime -> BenchRequest -> (BenchState -> IO ()) -> BenchState -> UTCTime -> Int -> [BenchVariant] -> IO [BenchVariant]
runVariants rt req publish base now total = go
  where
    go variants = do
      case firstIncomplete variants of
        Nothing -> pure variants
        Just v -> do
          variants' <- runVariant rt req publish base now total variants v
          go variants'
    firstIncomplete = find (\v -> length (bvRows v) < length controlQuestions)

runVariant :: RagRuntime -> BenchRequest -> (BenchState -> IO ()) -> BenchState -> UTCTime -> Int -> [BenchVariant] -> BenchVariant -> IO [BenchVariant]
runVariant rt req publish base now total variants variant = go variants []
  where
    go vars rows =
      case drop (length rows) controlQuestions of
        [] -> pure vars
        (q : _) -> do
          result <- runRagPipeline rt (ragRequest q variant)
          let row = scoreRow q result
              rows' = rows <> [row]
              vars' = map (\v -> if bvKey v == bvKey variant then v {bvRows = rows', bvSummary = summarize rows'} else v) vars
              progress = sum [length (bvRows v) | v <- vars']
              report =
                (fromMaybe (emptyBenchReport now req vars') (bsReport base))
                  { bprVariants = vars'
                  , bprCompactLost = compactLost vars'
                  , bprCompactLostQuestions = compactLostIds vars'
                  }
              st =
                base
                  { bsStatus = "running"
                  , bsProgress = progress
                  , bsTotal = total
                  , bsMessage = "вариант «" <> bvLabel variant <> "», вопрос " <> tshow (brQuestionId row) <> "/10"
                  , bsReport = Just report
                  }
          publish st
          go vars' rows'
    ragRequest q v =
      RagRequest
        { rqQuestion = cqQuestion q
        , rqProvider = bvProvider v
        , rqModel = bqModel req
        , rqCtx = bqCtx req
        , rqGpu = bqGpu req
        , rqStrategy = bqStrategy req
        , rqTopK = bqTopK req
        , rqMode = bvMode v
        , rqMaxTokens = bqMaxTokens req
        , rqStrict = bqStrict req
        , rqMaxRetries = bqMaxRetries req
        , rqTag = "Бенчмарк · " <> bvLabel v <> " · Q" <> tshow (cqId q)
        }

scoreRow :: ControlQuestion -> RagResult -> BenchRow
scoreRow q result =
  BenchRow
    { brQuestionId = cqId q
    , brQuestion = cqQuestion q
    , brCategory = cqCategory q
    , brTrap = cqTrap q
    , brCorrect = correct
    , brTrapHallucination = hallucination
    , brMatched = concat (take 8 matchedGroups)
    , brExpected = cqExpectedNote q
    , brAnswer = answer
    , brNotFound = notFound
    , brCitations = citations
    , brQuotesOk = quotesOk
    , brRetries = rrRetries result
    , brAttempts = rrAttempts result
    , brLatencyMs = rrLatencyMs result
    , brModelMs = rrModelMs result
    , brPromptTokens = rrPromptTokens result
    , brCompletionTokens = rrCompletionTokens result
    , brContext = rrContext result
    , brValidationErrors = rrValidationErrors result
    , brError = rrError result
    }
  where
    parsed = rrAnswer result
    answer = maybe "" rpAnswer parsed
    notFound = maybe True rpNotFound parsed
    lowered = T.toLower answer
    matchedGroups =
      [ g
      | g <- cqExpectedGroups q
      , any (\term -> T.toLower term `T.isInfixOf` lowered) g
      ]
    enough = length matchedGroups >= cqMinMatches q
    correct
      | cqTrap q = isJust parsed && notFound
      | otherwise = not notFound && enough
    hallucination = cqTrap q && not notFound
    citations = maybe [] rpCitationIds parsed
    quotesOk = case parsed of
      Nothing -> False
      Just p ->
        null (rrValidationErrors result)
          && (rpNotFound p || not (null (rpQuotes p)))

summarize :: [BenchRow] -> BenchSummary
summarize rows =
  BenchSummary
    { bsCorrect = count brCorrect
    , bsQuestions = length rows
    , bsTrapTotal = length [() | r <- rows, brTrap r]
    , bsTrapCorrect = length [() | r <- rows, brTrap r, brCorrect r]
    , bsTrapHallucinations = length [() | r <- rows, brTrapHallucination r]
    , bsRetries = sum (map brRetries rows)
    , bsQuestionsWithRetries = length [() | r <- rows, brRetries r > 0]
    , bsAvgLatencyMs = average (map brLatencyMs rows)
    , bsAvgModelMs = average (map brModelMs rows)
    , bsAvgPromptTokens = average (map brPromptTokens rows)
    , bsAvgCompletionTokens = average (map brCompletionTokens rows)
    , bsFormatOk = count brQuotesOk
    , bsContextFits = length [() | r <- rows, ciFits (brContext r)]
    , bsNotFound = count brNotFound
    }
  where
    count f = length [() | r <- rows, f r]

average :: [Int] -> Double
average [] = 0
average xs = fromIntegral (sum xs) / fromIntegral (length xs)

compactLost :: [BenchVariant] -> Int
compactLost variants = length (compactLostIds variants)

compactLostIds :: [BenchVariant] -> [Int]
compactLostIds variants =
  case (find ((== "local-full") . bvKey) variants, find ((== "local-compact") . bvKey) variants) of
    (Just full, Just compact) ->
      [ brQuestionId r
      | r <- bvRows full
      , brCorrect r
      , case find ((== brQuestionId r) . brQuestionId) (bvRows compact) of
          Just c -> not (brCorrect c)
          Nothing -> False
      ]
    _ -> []

buildReport :: UTCTime -> BenchRequest -> [BenchVariant] -> Bool -> BenchReport
buildReport now req variants cloudMissing =
  BenchReport
    { bprId = "bench"
    , bprAt = now
    , bprQuestions = length controlQuestions
    , bprStrategy = bqStrategy req
    , bprTopK = bqTopK req
    , bprMaxTokens = bqMaxTokens req
    , bprStrict = bqStrict req
    , bprVariants = variants
    , bprCompactLost = compactLost variants
    , bprCompactLostQuestions = compactLostIds variants
    , bprNotes = notes
    , bprConclusions = conclusions
    }
  where
    localFull = find ((== "local-full") . bvKey) variants
    localCompact = find ((== "local-compact") . bvKey) variants
    cloudFull = find ((== "cloud-full") . bvKey) variants
    notes =
      ( if isJust localFull
          then
            [ "Сжатие контекста потеряло " <> tshow (compactLost variants) <> " верных ответов: "
                <> if null (compactLostIds variants)
                  then "—"
                  else T.intercalate ", " (map (\i -> "Q" <> tshow i) (compactLostIds variants))
            , "Ретраи локальной модели: "
                <> maybe "—" (tshow . bsRetries . bvSummary) localFull
                <> " (вопросов с ретраями: "
                <> maybe "—" (tshow . bsQuestionsWithRetries . bvSummary) localFull
                <> ")"
            ]
          else []
      )
        <> [ "Облако не настроено (DEEPSEEK_API_KEY): сравнение только локальное."
           | cloudMissing
           ]
    conclusions =
      [ "Полностью локальный RAG: "
          <> maybe "нет данных" (\v -> tshow (bsCorrect (bvSummary v)) <> "/10 верных, средняя задержка " <> tshowInt (round (bsAvgLatencyMs (bvSummary v))) <> " мс, " <> tshow (bsRetries (bvSummary v)) <> " ретраев") localFull
          <> ". Формат с источниками и цитатами прошёл валидацию в "
          <> maybe "—" (tshow . bsFormatOk . bvSummary) localFull
          <> "/10 ответов."
      , "Сжатый контекст: "
          <> maybe "—" (tshow . bsCorrect . bvSummary) localCompact
          <> "/10 верных; потеряно "
          <> tshow (compactLost variants)
          <> " ответ(ов) по сравнению с полным контекстом."
      , "Вопросы-ловушки: локальная модель сочинила "
          <> maybe "—" (tshow . bsTrapHallucinations . bvSummary) localFull
          <> " из "
          <> maybe "—" (tshow . bsTrapTotal . bvSummary) localFull
          <> "; корректно ответила not_found в "
          <> maybe "—" (tshow . bsTrapCorrect . bvSummary) localFull
          <> " случаях."
      ]
        <> case cloudFull of
          Nothing -> ["Облако не сравнивалось: задайте DEEPSEEK_API_KEY и запустите режим cloud/both."]
          Just c ->
            [ "Облако: "
                <> tshow (bsCorrect (bvSummary c))
                <> "/10 верных, средняя задержка "
                <> tshowInt (round (bsAvgLatencyMs (bvSummary c)))
                <> " мс, ловушек сочинено "
                <> tshow (bsTrapHallucinations (bvSummary c))
                <> "/"
                <> tshow (bsTrapTotal (bvSummary c))
                <> "."
            ]
              <> case localFull of
                Nothing -> []
                Just lf ->
                  [ "Разница локальная − облако по верным ответам: "
                      <> tshow (bsCorrect (bvSummary lf) - bsCorrect (bvSummary c))
                      <> "."
                  ]
        <> [ "Где локальной достаточно: короткие фактические вопросы по одному документу, перечисление подключённых серверов и простые определения из handbook."
           , "Где локальной недостаточно: многошаговые сравнения, точные числовые метрики из нескольких разделов и вопросы-ловушки, где нужен устойчивый отказ."
           ]

tshowInt :: Int -> Text
tshowInt = T.pack . show

tshow :: Show a => a -> Text
tshow = T.pack . show
