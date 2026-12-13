{-# LANGUAGE OverloadedStrings #-}

module Day28.RagFlow
  ( RagRuntime (..)
  , runRagPipeline
  , newRagId
  ) where

import Control.Concurrent.STM (TVar, atomically, readTVar, readTVarIO, writeTVar)
import Data.Aeson
import Data.Aeson.Types (Pair)
import Data.List (find)
import Data.Text (Text)
import qualified Data.Text as T
import Data.Time (UTCTime, getCurrentTime)
import Day28.ApiLog
import Day28.OpenAI
import Day28.Rag
import Day28.Schema
import Day28.Types
import Data.Word (Word64)
import GHC.Clock (getMonotonicTimeNSec)
import Network.HTTP.Client (Manager)

data RagRuntime = RagRuntime
  { rtManager :: Manager
  , rtLocalEndpoint :: Text
  , rtIndex :: RagIndex
  , rtLog :: ApiLog
  , rtStage :: Value -> IO ()
  , rtLogPublish :: Value -> IO ()
  , rtModels :: TVar [ModelInfo]
  , rtEnsureLoaded :: Text -> Int -> Text -> IO (Either Text (Text, Int))
  , rtCloud :: Maybe ChatTarget
  , rtCounter :: TVar Int
  }

newRagId :: TVar Int -> IO Text
newRagId counter = do
  n <- atomically $ do
    c <- readTVar counter
    writeTVar counter (c + 1)
    pure c
  pure ("r" <> T.pack (show n))

runRagPipeline :: RagRuntime -> RagRequest -> IO RagResult
runRagPipeline rt req = do
  start <- getCurrentTime
  tStart <- getMonotonicTimeNSec
  rid <- newRagId (rtCounter rt)
  let question = T.strip (rqQuestion req)
      provider = if rqProvider req == "cloud" then "cloud" else "local"
      strategy = rqStrategy req
      ctx0 = if provider == "cloud" then max 8192 (rqCtx req) else max 1024 (rqCtx req)
      maxTokens = max 64 (min 4096 (rqMaxTokens req))
      maxRetries = max 0 (min 5 (rqMaxRetries req))
      totalAttempts = 1 + maxRetries
      strict = rqStrict req
  publishStage rt rid "start" ("RAG: " <> T.take 120 question) Null
  if T.null question
    then do
      tEnd <- getMonotonicTimeNSec
      pure (emptyResult rid start question provider "" strategy (rqMode req) (rqTopK req) maxTokens strict 0 [] (emptyContext ctx0 maxTokens) Nothing 0 0 0 0 (Just "пустой вопрос") ["пустой вопрос"] tStart tEnd)
    else do
      models <- readTVarIO (rtModels rt)
      let modelKey0 =
            if T.null (rqModel req)
              then maybe "" mKey (defaultModel models)
              else rqModel req
          modelKey =
            if provider == "cloud"
              then maybe modelKey0 ctModel (rtCloud rt)
              else modelKey0
      if provider == "local" && T.null modelKey
        then do
          tEnd <- getMonotonicTimeNSec
          pure (emptyResult rid start question provider "" strategy (rqMode req) (rqTopK req) maxTokens strict 0 [] (emptyContext ctx0 maxTokens) Nothing 0 0 0 0 Nothing ["модель не выбрана"] tStart tEnd)
        else do
          -- Retrieval is fully local and independent of the model.
          tR0 <- getMonotonicTimeNSec
          let hitsE = searchIndex (rtIndex rt) strategy question (rqTopK req)
          tR1 <- getMonotonicTimeNSec
          let retrievalMs = fromIntegral ((tR1 - tR0) `div` 1000000)
          case hitsE of
            Left err -> do
              tEnd <- getMonotonicTimeNSec
              publishStage rt rid "error" ("retrieval: " <> err) Null
              pure (emptyResult rid start question provider modelKey strategy (rqMode req) (rqTopK req) maxTokens strict retrievalMs [] (emptyContext ctx0 maxTokens) Nothing 0 0 0 0 Nothing [err] tStart tEnd)
            Right hits0 -> do
              let (sources, cinfo) = planContext (rqMode req) ctx0 maxTokens (rqTopK req) question hits0
              publishStage
                rt
                rid
                "retrieval"
                ( "найдено "
                    <> tshow (length hits0)
                    <> " чанков · в контекст "
                    <> tshow (ciUsedChunks cinfo)
                    <> " · ≈"
                    <> tshow (ciTokensEst cinfo)
                    <> " токенов"
                )
                (toJSON cinfo)
              if null hits0
                then do
                  let parsed = RagParsed "В найденных источниках нет ответа." [] [] "low" True
                  tEnd <- getMonotonicTimeNSec
                  publishStage rt rid "done" "ответ: в индексе нет источников (not_found)" Null
                  pure (emptyResult rid start question provider modelKey strategy (rqMode req) (rqTopK req) maxTokens strict retrievalMs hits0 cinfo (Just parsed) 0 0 0 0 Nothing [] tStart tEnd)
                else do
                  loaded <- case provider of
                    "local" -> rtEnsureLoaded rt modelKey ctx0 (rqGpu req)
                    _ -> pure (Right ("", 0))
                  case loaded of
                    Left err -> do
                      tEnd <- getMonotonicTimeNSec
                      publishStage rt rid "error" ("модель не загружена: " <> err) Null
                      pure (emptyResult rid start question provider modelKey strategy (rqMode req) (rqTopK req) maxTokens strict retrievalMs hits0 cinfo Nothing 0 0 0 0 (Just err) [err] tStart tEnd)
                    Right (loadedIdent, _loadMs) -> do
                      let payloadModel = if provider == "local" then loadedIdent else maybe modelKey ctModel (rtCloud rt)
                          target = case provider of
                            "cloud" -> case rtCloud rt of
                              Nothing -> Nothing
                              Just t -> Just t {ctModel = payloadModel}
                            _ -> Just (ChatTarget "local" (rtLocalEndpoint rt) Nothing payloadModel)
                      case target of
                        Nothing -> do
                          tEnd <- getMonotonicTimeNSec
                          let err = "облачная модель не настроена (DEEPSEEK_API_KEY)"
                          publishStage rt rid "error" err Null
                          pure (emptyResult rid start question provider modelKey strategy (rqMode req) (rqTopK req) maxTokens strict retrievalMs hits0 cinfo Nothing 0 0 0 0 (Just err) [err] tStart tEnd)
                        Just chatTarget ->
                          attemptLoop
                            rt
                            rid
                            start
                            tStart
                            question
                            provider
                            modelKey
                            strategy
                            req
                            ctx0
                            maxTokens
                            strict
                            totalAttempts
                            retrievalMs
                            hits0
                            sources
                            cinfo
                            chatTarget
                            1
                            Nothing
                            []
                            []
                            0
                            0
                            0
                            ""

attemptLoop ::
  RagRuntime ->
  Text ->
  UTCTime ->
  Word64 ->
  Text ->
  Text ->
  Text ->
  Text ->
  RagRequest ->
  Int ->
  Int ->
  Bool ->
  Int ->
  Int ->
  [Hit] ->
  [PromptSource] ->
  ContextInfo ->
  ChatTarget ->
  Int ->
  Maybe Text ->
  [Text] ->
  [Int] ->
  Int ->
  Int ->
  Int ->
  Text ->
  IO RagResult
attemptLoop rt rid start tStart question provider modelKey strategy req ctx maxTokens strict totalAttempts retrievalMs hits sources cinfo target attempt previous allErrors apiLogIds promptAcc completionAcc modelMs lastFinish = do
  let messages = buildMessages question sources previous allErrors
      basePayload =
        [ "model" .= ctModel target
        , "messages" .= messages
        , "temperature" .= (0.2 :: Double)
        , "max_tokens" .= maxTokens
        , "stream" .= False
        ]
      fmt = case responseFormat provider strict of
        Nothing -> []
        Just v -> ["response_format" .= v]
      payload = object (basePayload <> fmt)
  publishStage
    rt
    rid
    "generating"
    ("запрос к " <> ctProvider target <> " · " <> ctModel target <> " · попытка " <> tshow attempt <> "/" <> tshow totalAttempts)
    (object ["attempt" .= attempt, "maxAttempts" .= totalAttempts])
  tCall0 <- getMonotonicTimeNSec
  callE <- postChat (rtManager rt) target payload
  tCall1 <- getMonotonicTimeNSec
  let callMs = fromIntegral ((tCall1 - tCall0) `div` 1000000)
  case callE of
    Left err -> do
      let errs = ["HTTP-соединение: " <> err]
      logId <-
        addApiLog (rtLog rt) (rtLogPublish rt) $
          apiFields rid req provider (ctModel target) (ctEndpoint target) attempt totalAttempts payload (Left err) errs cinfo (callMs :: Int)
      publishStage rt rid "retry" ("ошибка соединения: " <> T.take 200 err) Null
      if attempt < totalAttempts
        then attemptLoop rt rid start tStart question provider modelKey strategy req ctx maxTokens strict totalAttempts retrievalMs hits sources cinfo target (attempt + 1) previous (allErrors <> errs) (logId : apiLogIds) promptAcc completionAcc (modelMs + callMs) lastFinish
        else finishFailure rt rid start tStart question provider modelKey strategy req retrievalMs hits cinfo totalAttempts (allErrors <> errs) (logId : apiLogIds) promptAcc completionAcc (modelMs + callMs) lastFinish
    Right call -> do
      let content = ccContent call
          (mparsed, verrs0) =
            case validateAnswer (length sources) sources content of
              Left es -> (Nothing, es)
              Right p -> (Just p, [])
          httpErrs =
            [ "HTTP " <> tshow (ccStatus call) <> ": " <> T.take 300 (ccRaw call)
            | ccStatus call >= 300
            ]
          verrs = httpErrs <> verrs0
          ok = null verrs && maybe False (const True) mparsed
          promptTotal = promptAcc + ccPromptTokens call
          completionTotal = completionAcc + ccCompletionTokens call
          modelTotal = modelMs + callMs
      logId <-
        addApiLog (rtLog rt) (rtLogPublish rt) $
          apiFields rid req provider (ctModel target) (ctEndpoint target) attempt totalAttempts payload (Right call) verrs cinfo (callMs :: Int)
      if ok
        then do
          tEnd <- getMonotonicTimeNSec
          let result =
                RagResult
                  { rrId = rid
                  , rrAt = start
                  , rrQuestion = question
                  , rrProvider = provider
                  , rrModel = modelKey
                  , rrStrategy = strategy
                  , rrMode = rqMode req
                  , rrTopK = rqTopK req
                  , rrMaxTokens = maxTokens
                  , rrStrict = strict
                  , rrRetrievalMs = retrievalMs
                  , rrHits = hits
                  , rrContext = cinfo
                  , rrAnswer = mparsed
                  , rrAttempts = attempt
                  , rrRetries = max 0 (attempt - 1)
                  , rrValidationErrors = []
                  , rrLatencyMs = elapsedMs tStart tEnd
                  , rrModelMs = modelTotal
                  , rrPromptTokens = promptTotal
                  , rrCompletionTokens = completionTotal
                  , rrFinishReason = ccFinishReason call
                  , rrError = Nothing
                  , rrApiLogIds = reverse (logId : apiLogIds)
                  }
          publishStage rt rid "done" ("ответ получен · попыток " <> tshow attempt) Null
          pure result
        else do
          publishStage
            rt
            rid
            "retry"
            ("валидация не прошла: " <> T.intercalate "; " (take 3 verrs))
            (object ["attempt" .= attempt, "errors" .= verrs])
          let needsMoreRoom =
                ccFinishReason call == "length"
                  || any ("JSON не разобран" `T.isPrefixOf`) verrs
              nextMax = nextAttemptTokens ctx maxTokens (ccPromptTokens call) needsMoreRoom
          if attempt < totalAttempts
            then attemptLoop rt rid start tStart question provider modelKey strategy req ctx nextMax strict totalAttempts retrievalMs hits sources cinfo target (attempt + 1) (Just content) (allErrors <> verrs) (logId : apiLogIds) promptTotal completionTotal modelTotal (ccFinishReason call)
            else finishFailure rt rid start tStart question provider modelKey strategy req retrievalMs hits cinfo totalAttempts (allErrors <> verrs) (logId : apiLogIds) promptTotal completionTotal modelTotal (ccFinishReason call)

-- | If the model ran out of completion tokens or produced broken JSON, give
-- the next attempt more room (bounded by the actual prompt size).
nextAttemptTokens :: Int -> Int -> Int -> Bool -> Int
nextAttemptTokens ctx current promptTokens needsMore
  | not needsMore = current
  | room <= current = current
  | otherwise = min (current + 400) room
  where
    room = max 256 (ctx - max 0 promptTokens - 100)

finishFailure ::
  RagRuntime ->
  Text ->
  UTCTime ->
  Word64 ->
  Text ->
  Text ->
  Text ->
  Text ->
  RagRequest ->
  Int ->
  [Hit] ->
  ContextInfo ->
  Int ->
  [Text] ->
  [Int] ->
  Int ->
  Int ->
  Int ->
  Text ->
  IO RagResult
finishFailure _rt rid start tStart question provider modelKey strategy req retrievalMs hits cinfo totalAttempts errors apiLogIds promptTokens completionTokens modelMs finishReason = do
  tEnd <- getMonotonicTimeNSec
  pure
    RagResult
      { rrId = rid
      , rrAt = start
      , rrQuestion = question
      , rrProvider = provider
      , rrModel = modelKey
      , rrStrategy = strategy
      , rrMode = rqMode req
      , rrTopK = rqTopK req
      , rrMaxTokens = rqMaxTokens req
      , rrStrict = rqStrict req
      , rrRetrievalMs = retrievalMs
      , rrHits = hits
      , rrContext = cinfo
      , rrAnswer = Nothing
      , rrAttempts = totalAttempts
      , rrRetries = max 0 (totalAttempts - 1)
      , rrValidationErrors = errors
      , rrLatencyMs = elapsedMs tStart tEnd
      , rrModelMs = modelMs
      , rrPromptTokens = promptTokens
      , rrCompletionTokens = completionTokens
      , rrFinishReason = finishReason
      , rrError = Just ("не удалось получить ответ по схеме после " <> tshow totalAttempts <> " попыток: " <> T.intercalate "; " (take 5 errors))
      , rrApiLogIds = reverse apiLogIds
      }

apiFields ::
  Text ->
  RagRequest ->
  Text ->
  Text ->
  Text ->
  Int ->
  Int ->
  Value ->
  Either Text ChatCall ->
  [Text] ->
  ContextInfo ->
  Int ->
  [Pair]
apiFields rid req provider model endpoint attempt maxAttempts payload response errors cinfo latencyMs =
  [ "resultId" .= rid
  , "tag" .= tagText
  , "provider" .= provider
  , "model" .= model
  , "endpoint" .= endpoint
  , "attempt" .= attempt
  , "maxAttempts" .= maxAttempts
  , "request"
      .= object
        [ "method" .= ("POST" :: Text)
        , "url" .= endpoint
        , "headers" .= requestHeaders response
        , "body" .= payload
        ]
  , "response" .= responseValue response
  , "tokens" .= tokensValue response
  , "validation" .= object ["ok" .= null errors, "errors" .= errors]
  , "latencyMs" .= latencyMs
  , "context" .= toJSON cinfo
  , "note" .= noteText
  ]
  where
    tagText :: Text
    tagText =
      if T.null (rqTag req)
        then "RAG · " <> T.take 90 (rqQuestion req)
        else rqTag req
    noteText :: Text
    noteText =
      if null errors
        then "ответ прошёл схему"
        else "ошибка формата или соединения — см. validation.errors"

requestHeaders :: Either Text ChatCall -> Value
requestHeaders response = case response of
  Left _ -> toJSON ([] :: [Text])
  Right call -> toJSON (ccRequestHeaders call)

responseValue :: Either Text ChatCall -> Value
responseValue response = case response of
  Left err -> object ["status" .= (0 :: Int), "error" .= err]
  Right call ->
    object
      [ "status" .= ccStatus call
      , "latencyMs" .= ccLatencyMs call
      , "body" .= maybe (String (T.take 30000 (ccRaw call))) id (ccJson call)
      , "rawLength" .= T.length (ccRaw call)
      ]

tokensValue :: Either Text ChatCall -> Value
tokensValue response = case response of
  Left _ -> object ["prompt" .= (0 :: Int), "completion" .= (0 :: Int), "total" .= (0 :: Int)]
  Right call ->
    object
      [ "prompt" .= ccPromptTokens call
      , "completion" .= ccCompletionTokens call
      , "total" .= ccTotalTokens call
      ]

publishStage :: RagRuntime -> Text -> Text -> Text -> Value -> IO ()
publishStage rt rid stage message detail =
  rtStage rt $
    object
      [ "type" .= ("rag_stage" :: Text)
      , "id" .= rid
      , "stage" .= stage
      , "message" .= message
      , "detail" .= detail
      ]

emptyContext :: Int -> Int -> ContextInfo
emptyContext ctx maxTokens =
  ContextInfo
    { ciRequestedChunks = 0
    , ciUsedChunks = 0
    , ciDroppedChunks = 0
    , ciRawChars = 0
    , ciChars = 0
    , ciTokensEst = 0
    , ciBudgetChars = max 0 (ctx - maxTokens - 700) * 3
    , ciBudgetTokens = max 0 (ctx - maxTokens - 700)
    , ciContextLimit = ctx
    , ciFits = True
    , ciCompressed = False
    , ciNote = ""
    }

emptyResult ::
  Text ->
  UTCTime ->
  Text ->
  Text ->
  Text ->
  Text ->
  ContextMode ->
  Int ->
  Int ->
  Bool ->
  Int ->
  [Hit] ->
  ContextInfo ->
  Maybe RagParsed ->
  Int ->
  Int ->
  Int ->
  Int ->
  Maybe Text ->
  [Text] ->
  Word64 ->
  Word64 ->
  RagResult
emptyResult rid at question provider model strategy mode topK maxTokens strict retrievalMs hits cinfo parsed attempts retries promptTokens completionTokens errMsg errors tStart tEnd =
  RagResult
    { rrId = rid
    , rrAt = at
    , rrQuestion = question
    , rrProvider = provider
    , rrModel = model
    , rrStrategy = strategy
    , rrMode = mode
    , rrTopK = topK
    , rrMaxTokens = maxTokens
    , rrStrict = strict
    , rrRetrievalMs = retrievalMs
    , rrHits = hits
    , rrContext = cinfo
    , rrAnswer = parsed
    , rrAttempts = attempts
    , rrRetries = retries
    , rrValidationErrors = errors
    , rrLatencyMs = elapsedMs tStart tEnd
    , rrModelMs = 0
    , rrPromptTokens = promptTokens
    , rrCompletionTokens = completionTokens
    , rrFinishReason = ""
    , rrError = errMsg
    , rrApiLogIds = []
    }

elapsedMs :: Word64 -> Word64 -> Int
elapsedMs a b = fromIntegral ((b - a) `div` 1000000)

defaultModel :: [ModelInfo] -> Maybe ModelInfo
defaultModel ms =
  case find (\m -> "1.7b" `T.isInfixOf` T.toLower (mKey m)) ms of
    Just m -> Just m
    Nothing -> case ms of
      (m : _) -> Just m
      [] -> Nothing

tshow :: Show a => a -> Text
tshow = T.pack . show
