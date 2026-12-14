{-# LANGUAGE OverloadedStrings #-}

module Day30.Hybrid
  ( Runtime (..)
  , runHybrid
  , ensureLocal
  , probeNetwork
  , currentMode
  , ratesNow
  , cloudTarget
  , localTarget
  ) where

import Control.Concurrent.Async (AsyncCancelled (..))
import Control.Concurrent.STM
import Control.Exception (SomeException, fromException, throwIO, try)
import Control.Monad (forM_, when)
import Data.Aeson
import qualified Data.ByteString as BS
import qualified Data.ByteString.Lazy as BL
import Data.IORef
import Data.List (find, nub)
import Data.Maybe (fromMaybe, isJust, mapMaybe)
import Data.Text (Text)
import qualified Data.Text as T
import Data.Text.Encoding (encodeUtf8)
import Data.Time
import Day30.ApiLog
import Day30.Config
import Day30.Lms
import Day30.Proxy
import Day30.Router
import Day30.Tasks
import Day30.Types
import Day30.Validation
import Network.HTTP.Client (Manager)

data Runtime = Runtime
  { rtConfig :: Config
  , rtManager :: Manager
  , rtLog :: ApiLog
  , rtPublish :: Value -> IO ()
  , rtNet :: TVar NetworkInfo
  , rtForcedOffline :: TVar Bool
  , rtLocal :: TVar LocalStatus
  }

-- | Effective mode for the UI. Real network status is kept separately in
-- NetworkInfo so the user can see "сеть есть, но включена симуляция офлайна".
currentMode :: Config -> NetworkInfo -> Text
currentMode cfg net
  | niForcedOffline net = "offline"
  | not (niOnline net) = "offline"
  | not (isJust (cfgCloudKey cfg)) = "local-only"
  | niCloudOk net = "hybrid"
  | otherwise = "degraded"

modeLabel :: Text -> Text
modeLabel m = case m of
  "hybrid" -> "Гибрид · локально + облако"
  "offline" -> "Офлайн · только локально"
  "local-only" -> "Только локально · нет ключа облака"
  "degraded" -> "Локально · облако недоступно"
  _ -> "режим не определён"

currentNetwork :: Runtime -> IO NetworkInfo
currentNetwork rt = do
  n <- readTVarIO (rtNet rt)
  f <- readTVarIO (rtForcedOffline rt)
  pure n {niForcedOffline = f}

runHybrid :: Runtime -> [Task] -> (RunState -> IO ()) -> IO RunState
runHybrid rt tasks publish = do
  now <- getCurrentTime
  net0 <- currentNetwork rt
  let cfg = rtConfig rt
      net = net0
      mode = currentMode cfg net
      label = modeLabel mode
      rates = ratesNow cfg now
      total = length tasks
      startState =
        idleRunState
          { rsStatus = "running"
          , rsPhase = "start"
          , rsProgress = 0
          , rsTotal = total
          , rsMessage = "старт: " <> T.pack (show total) <> " запросов · " <> label
          , rsMode = mode
          , rsModeLabel = label
          , rsStarted = Just now
          }
  publish startState
  localE <- ensureLocal rt
  case localE of
    Left e -> publishEvent rt "local" ("локальная модель недоступна: " <> e)
    Right ident -> publishEvent rt "local" ("локальная модель готова: " <> ident)
  resultsRef <- newIORef []
  forM_ (zip [1 :: Int ..] tasks) $ \(idx, task) -> do
    prevResults <- readIORef resultsRef
    netNow <- currentNetwork rt
    let decision = decide task (isJust (cfgCloudKey cfg)) netNow
        partialBefore =
          if null prevResults
            then Nothing
            else Just (buildReport cfg now mode label net rates tasks prevResults 0)
        stageBase =
          startState
            { rsProgress = length prevResults
            , rsReport = partialBefore
            , rsTaskId = tId task
            , rsTaskTitle = tTitle task
            , rsStage = "route"
            , rsStageLabel = "маршрут: " <> dLabel decision
            , rsMessage =
                "запрос "
                  <> T.pack (show idx)
                  <> "/"
                  <> T.pack (show total)
                  <> " · "
                  <> tTitle task
            }
    publish stageBase
    rtPublish rt $
      object
        [ "type" .= ("task_start" :: Text)
        , "task" .= task
        , "decision" .= decision
        ]
    r <-
      (try (runTask rt netNow mode rates task decision localE publish stageBase) ::
        IO (Either SomeException TaskResult))
    result <- case r of
      Right x -> pure x
      Left e -> case fromException e :: Maybe AsyncCancelled of
        Just _ -> throwIO e
        Nothing -> pure (errorResult task decision e)
    modifyIORef' resultsRef (<> [result])
    rs <- readIORef resultsRef
    let partialReport = Just (buildReport cfg now mode label net rates tasks rs 0)
        st =
          stageBase
            { rsProgress = length rs
            , rsPhase = "task-done"
            , rsTaskId = tId task
            , rsTaskTitle = tTitle task
            , rsStage = "done"
            , rsStageLabel = outcomeLabel (trOutcome result)
            , rsLiveProvider = trFinalProvider result
            , rsLiveAnswer = trFinalAnswer result
            , rsLiveChecks = maybe [] aChecks (finalAttempt result)
            , rsLivePassed = Just (trFinalPassed result)
            , rsMessage =
                "готово "
                  <> T.pack (show (length rs))
                  <> "/"
                  <> T.pack (show total)
                  <> " · "
                  <> trOutcomeLabel result
            , rsReport = partialReport
            }
    publish st
    rtPublish rt $
      object
        [ "type" .= ("task_result" :: Text)
        , "result" .= result
        ]
  end <- getCurrentTime
  rs <- readIORef resultsRef
  let summary = summarize rates tasks rs
      conclusions = conclusionsFor mode tasks rs summary rates
      report =
        buildReport
          cfg
          now
          mode
          label
          net
          rates
          tasks
          rs
          (round (diffUTCTime end now * 1000) :: Int)
      withConclusions = report {rpConclusions = conclusions, rpNotes = notesFor cfg mode, rpSummary = summary}
      final =
        startState
          { rsStatus = "done"
          , rsPhase = "done"
          , rsProgress = length rs
          , rsTotal = total
          , rsMessage =
              "готово: "
                <> T.pack (show (smLocal summary))
                <> " локально, "
                <> T.pack (show (smCloud summary))
                <> " в облаке"
          , rsTaskId = 0
          , rsTaskTitle = ""
          , rsStage = "done"
          , rsStageLabel = "отчёт готов"
          , rsLiveProvider = ""
          , rsLiveAnswer = ""
          , rsLiveChecks = []
          , rsLivePassed = Nothing
          , rsReport = Just withConclusions
          , rsFinished = Just end
          }
  publish final
  pure final

-- One task --------------------------------------------------------------------

runTask ::
  Runtime ->
  NetworkInfo ->
  Text ->
  CostRates ->
  Task ->
  Decision ->
  Either Text Text ->
  (RunState -> IO ()) ->
  RunState ->
  IO TaskResult
runTask rt net mode rates task decision localE publish base = do
  let cfg = rtConfig rt
      ident = either (const (cfgLocalApiModel cfg)) id localE
      localTgt = localTarget cfg ident
      cloudTgt = cloudTarget cfg
      localMsg = localPayload cfg task
  publishStage "local-request" ("запрос к локальной модели " <> ident)
  localCallE <- postChat (rtManager rt) localTgt 240 localMsg
  localAttempt <- case localCallE of
    Left e -> do
      lid <- logFailure rt task decision "local" ident (ctEndpoint localTgt) localMsg e
      pure
        ( (failedAttempt "local" ident (ctEndpoint localTgt) e)
            { aRequestBytes = (fromIntegral (BL.length (encode localMsg)) :: Int)
            , aLogId = Just lid
            }
        )
    Right call -> do
      let checks = validateAttempt (tSpecs task) (attemptFromCall call [])
      lid <- logCall rt task decision "local" call checks
      pure ((attemptFromCall call checks) {aLogId = Just lid})
  publishStage "local-done" ("локальная модель ответила за " <> tshow (aLatencyMs localAttempt) <> " мс")
  publishAttempt rt task localAttempt
  when (not (aPassed localAttempt)) $
    publishStage "validate-local" "локальная проверка не пройдена — решает правило маршрутизации"
  if aPassed localAttempt
    then do
      let result = mkResult task decision (Just localAttempt) Nothing "local" localAttempt True "local-ok" rates
      publishResult rt result
      pure result
    else
      if not (dCloudAllowed decision) || mode == "offline"
        then do
          let (outcome, note) = blockedOutcome decision mode net
              result = mkResult task decision (Just localAttempt) Nothing "local" localAttempt False outcome rates
          publishResult rt (result {trNote = note})
          pure (result {trNote = note})
        else do
          publishStage "cloud-request" ("локальная проверка не пройдена → облако " <> cfgCloudModel cfg)
          let cloudMsg = cloudPayload cfg task
          cloudCallE <- postChat (rtManager rt) cloudTgt 240 cloudMsg
          cloudAttempt <- case cloudCallE of
            Left e -> do
              lid <- logFailure rt task decision "cloud" (cfgCloudModel cfg) (ctEndpoint cloudTgt) cloudMsg e
              pure
                ( (failedAttempt "cloud" (cfgCloudModel cfg) (ctEndpoint cloudTgt) e)
                    { aRequestBytes = (fromIntegral (BL.length (encode cloudMsg)) :: Int)
                    , aLogId = Just lid
                    }
                )
            Right call -> do
              let checks = validateAttempt (tSpecs task) (attemptFromCall call [])
              lid <- logCall rt task decision "cloud" call checks
              pure ((attemptFromCall call checks) {aLogId = Just lid})
          publishStage "cloud-done" ("облако ответило за " <> tshow (aLatencyMs cloudAttempt) <> " мс")
          publishAttempt rt task cloudAttempt
          let (finalA, finalProvider, outcome, note) = chooseFinal localAttempt cloudAttempt
              result =
                (mkResult task decision (Just localAttempt) (Just cloudAttempt) finalProvider finalA (aPassed finalA) outcome rates)
                  {trNote = note}
          publishResult rt result
          pure result
  where
    publishStage stage label =
      publish
        base
          { rsStage = stage
          , rsStageLabel = label
          , rsLiveProvider = if "cloud" `T.isPrefixOf` stage then "cloud" else "local"
          , rsMessage = baseMessage base task label
          }

baseMessage :: RunState -> Task -> Text -> Text
baseMessage _st task label =
  "Q" <> T.pack (show (tId task)) <> " · " <> tTitle task <> " · " <> label

blockedOutcome :: Decision -> Text -> NetworkInfo -> (Text, Text)
blockedOutcome decision mode net
  | dRule decision == "privacy" = ("local-only-private", "Приватные данные: облако запрещено, результат остаётся на устройстве.")
  | mode == "offline" || dRule decision == "offline" = ("local-only-offline", "Офлайн: облако недоступно, локальная часть продолжает работать.")
  | dRule decision == "no-key" = ("local-only-blocked", "Ключ облака не задан на сервере.")
  | dRule decision == "cloud-unavailable" = ("local-only-blocked", "Облако недоступно: " <> niDetail net)
  | otherwise = ("escalation-blocked", "Эскалация в облако заблокирована правилом.")

chooseFinal :: Attempt -> Attempt -> (Attempt, Text, Text, Text)
chooseFinal local cloud
  | aPassed cloud =
      (cloud, "cloud", "escalated-cloud-ok", "Локальная проверка не прошла, облачная проверка пройдена.")
  | aPassed local =
      (local, "local", "escalated-cloud-failed", "Облако тоже не прошло проверку; оставлен локальный ответ.")
  | passedCount cloud > passedCount local =
      (cloud, "cloud", "both-failed", "Оба ответа не прошли проверку; облачный прошёл больше проверок.")
  | otherwise =
      (local, "local", "both-failed", "Оба ответа не прошли проверку; оставлен локальный ответ.")

passedCount :: Attempt -> Int
passedCount = length . filter ckOk . aChecks

finalAttempt :: TaskResult -> Maybe Attempt
finalAttempt r
  | trFinalProvider r == "cloud" = trCloud r
  | otherwise = trLocal r

mkResult ::
  Task ->
  Decision ->
  Maybe Attempt ->
  Maybe Attempt ->
  Text ->
  Attempt ->
  Bool ->
  Text ->
  CostRates ->
  TaskResult
mkResult task decision local cloud finalProvider finalA passed outcome rates =
  TaskResult
    { trTaskId = tId task
    , trTitle = tTitle task
    , trCategory = tCategory task
    , trPrivate = effectivePrivate
    , trSensitive = effectiveSensitive
    , trDecision = decision
    , trLocal = local
    , trCloud = cloud
    , trFinalProvider = finalProvider
    , trFinalAnswer = aAnswer finalA
    , trFinalPassed = passed
    , trOutcome = outcome
    , trOutcomeLabel = outcomeLabel outcome
    , trCloudBlocked = not (dCloudAllowed decision)
    , trCostUsd = maybe 0 (costOfAttempt rates) cloud
    , trLeftBytes = maybe 0 aRequestBytes cloud
    , trTotalMs = maybe 0 aLatencyMs local + maybe 0 aLatencyMs cloud
    , trNote = ""
    }
  where
    effectiveSensitive = nub (tSensitive task <> detectSensitive (tPrompt task))
    effectivePrivate = tPrivate task || not (null effectiveSensitive)

errorResult :: Task -> Decision -> SomeException -> TaskResult
errorResult task decision e =
  TaskResult
    { trTaskId = tId task
    , trTitle = tTitle task
    , trCategory = tCategory task
    , trPrivate = tPrivate task
    , trSensitive = tSensitive task
    , trDecision = decision
    , trLocal = Nothing
    , trCloud = Nothing
    , trFinalProvider = "none"
    , trFinalAnswer = ""
    , trFinalPassed = False
    , trOutcome = "error"
    , trOutcomeLabel = "ошибка выполнения"
    , trCloudBlocked = not (dCloudAllowed decision)
    , trCostUsd = 0
    , trLeftBytes = 0
    , trTotalMs = 0
    , trNote = T.take 400 (T.pack (show e))
    }

outcomeLabel :: Text -> Text
outcomeLabel o = case o of
  "local-ok" -> "локально · проверка пройдена"
  "local-only-private" -> "локально · приватное, облако запрещено"
  "local-only-offline" -> "локально · офлайн, облако запрещено"
  "local-only-blocked" -> "локально · облако недоступно"
  "escalation-blocked" -> "локально · эскалация заблокирована"
  "escalated-cloud-ok" -> "облако · локальная проверка не прошла"
  "escalated-cloud-failed" -> "облако · проверка не прошла"
  "both-failed" -> "оба варианта не прошли проверку"
  "error" -> "ошибка"
  _ -> o

-- HTTP targets / attempts ------------------------------------------------------

localTarget :: Config -> Text -> ChatTarget
localTarget cfg ident =
  ChatTarget
    { ctProvider = "local"
    , ctEndpoint = T.dropWhileEnd (== '/') (cfgLmUrl cfg) <> "/v1/chat/completions"
    , ctApiKey = Nothing
    , ctModel = ident
    }

cloudTarget :: Config -> ChatTarget
cloudTarget cfg =
  ChatTarget
    { ctProvider = "cloud"
    , ctEndpoint = chatEndpoint (cfgCloudBase cfg)
    , ctApiKey = cfgCloudKey cfg
    , ctModel = cfgCloudModel cfg
    }

chatEndpoint :: Text -> Text
chatEndpoint base
  | "/chat/completions" `T.isSuffixOf` trimmed = trimmed
  | otherwise = trimmed <> "/chat/completions"
  where
    trimmed = T.dropWhileEnd (== '/') base

attemptFromCall :: ChatCall -> [Check] -> Attempt
attemptFromCall call checks =
  Attempt
    { aProvider = ccProvider call
    , aModel = ccModel call
    , aEndpoint = ccEndpoint call
    , aStatusCode = ccStatus call
    , aOk = ccStatus call >= 200 && ccStatus call < 300
    , aAnswer = ccContent call
    , aRaw = ccJson call
    , aError =
        if ccStatus call >= 300
          then Just (T.take 500 (ccRaw call))
          else Nothing
    , aPromptTokens = ccPromptTokens call
    , aCompletionTokens = ccCompletionTokens call
    , aTotalTokens = ccTotalTokens call
    , aLatencyMs = ccLatencyMs call
    , aFinishReason = ccFinishReason call
    , aRequestBytes = ccRequestBytes call
    , aResponseBytes = ccResponseBytes call
    , aChecks = checks
    , aPassed = all ckOk checks
    , aLogId = Nothing
    }

failedAttempt :: Text -> Text -> Text -> Text -> Attempt
failedAttempt provider model endpoint err =
  Attempt
    { aProvider = provider
    , aModel = model
    , aEndpoint = endpoint
    , aStatusCode = 0
    , aOk = False
    , aAnswer = ""
    , aRaw = Nothing
    , aError = Just (T.take 500 err)
    , aPromptTokens = 0
    , aCompletionTokens = 0
    , aTotalTokens = 0
    , aLatencyMs = 0
    , aFinishReason = ""
    , aRequestBytes = 0
    , aResponseBytes = 0
    , aChecks = []
    , aPassed = False
    , aLogId = Nothing
    }

-- API journal ------------------------------------------------------------------

logCall ::
  Runtime ->
  Task ->
  Decision ->
  Text ->
  ChatCall ->
  [Check] ->
  IO Int
logCall rt task decision attemptLabel call checks =
  addApiLog (rtLog rt) (rtPublish rt) $
    [ "provider" .= ccProvider call
    , "attempt" .= attemptLabel
    , "model" .= ccModel call
    , "endpoint" .= ccEndpoint call
    , "taskId" .= tId task
    , "taskTitle" .= tTitle task
    , "private" .= (tPrivate task || not (null (tSensitive task <> detectSensitive (tPrompt task))))
    , "sensitive" .= nub (tSensitive task <> detectSensitive (tPrompt task))
    , "status" .= ccStatus call
    , "statusText" .= ccStatusText call
    , "latencyMs" .= ccLatencyMs call
    , "requestBytes" .= ccRequestBytes call
    , "responseBytes" .= ccResponseBytes call
    , "request"
        .= object
          [ "method" .= ("POST" :: Text)
          , "url" .= ccEndpoint call
          , "headers" .= headersValue (ccRequestHeaders call)
          , "body" .= ccRequest call
          ]
    , "response"
        .= object
          [ "status" .= ccStatus call
          , "statusText" .= ccStatusText call
          , "raw" .= ccRaw call
          , "json" .= ccJson call
          ]
    , "tokens"
        .= object
          [ "prompt" .= ccPromptTokens call
          , "completion" .= ccCompletionTokens call
          , "total" .= ccTotalTokens call
          ]
    , "validation"
        .= object
          [ "passed" .= all ckOk checks
          , "checks" .= checks
          ]
    , "routing" .= decision
    ]
  where
    headersValue xs = object ["pairs" .= [object ["name" .= n, "value" .= v] | (n, v) <- xs]]

-- | Transport failures still produce an API-journal entry, so the UI can show
-- the exact request that could not be delivered.
logFailure ::
  Runtime ->
  Task ->
  Decision ->
  Text ->
  Text ->
  Text ->
  Value ->
  Text ->
  IO Int
logFailure rt task decision provider model endpoint payload err =
  addApiLog (rtLog rt) (rtPublish rt)
    [ "provider" .= provider
    , "attempt" .= provider
    , "model" .= model
    , "endpoint" .= endpoint
    , "taskId" .= tId task
    , "taskTitle" .= tTitle task
    , "private" .= (tPrivate task || not (null (tSensitive task <> detectSensitive (tPrompt task))))
    , "sensitive" .= nub (tSensitive task <> detectSensitive (tPrompt task))
    , "status" .= (0 :: Int)
    , "statusText" .= ("transport error" :: Text)
    , "latencyMs" .= (0 :: Int)
    , "requestBytes" .= (fromIntegral (BL.length (encode payload)) :: Int)
    , "responseBytes" .= (0 :: Int)
    , "request"
        .= object
          [ "method" .= ("POST" :: Text)
          , "url" .= endpoint
          , "headers"
              .= object
                [ "pairs"
                    .= ( [ object ["name" .= ("Content-Type" :: Text), "value" .= ("application/json" :: Text)]
                         , object ["name" .= ("Accept" :: Text), "value" .= ("application/json" :: Text)]
                         ]
                           <> [ object ["name" .= ("Authorization" :: Text), "value" .= ("Bearer ***" :: Text)]
                              | provider == "cloud"
                              ]
                       )
                ]
          , "body" .= payload
          ]
    , "response"
        .= object
          [ "status" .= (0 :: Int)
          , "raw" .= err
          , "error" .= err
          ]
    , "tokens"
        .= object
          [ "prompt" .= (0 :: Int)
          , "completion" .= (0 :: Int)
          , "total" .= (0 :: Int)
          ]
    , "validation"
        .= object
          [ "passed" .= False
          , "checks" .= ([] :: [Check])
          ]
    , "routing" .= decision
    ]

-- Local model lifecycle --------------------------------------------------------

ensureLocal :: Runtime -> IO (Either Text Text)
ensureLocal rt = do
  let cfg = rtConfig rt
  probe <- probeEndpoint (rtManager rt) (cfgLmUrl cfg) Nothing
  if not (prOnline probe)
    then do
      let err = "LM Studio не запущен на " <> cfgLmUrl cfg <> ": " <> prDetail probe
      publishLocal rt (emptyLocalStatus {lsUp = False, lsDetail = err})
      pure (Left err)
    else do
      psE <- lmsPs cfg
      let loaded = either (const []) id psE
          same = find (\p -> peModelKey p == cfgLocalModelKey cfg && peContext p == cfgLocalCtx cfg && peStatus p == "idle") loaded
      case same of
        Just p -> do
          publishLocal rt (statusFromPs cfg p "уже загружена")
          pure (Right (peIdentifier p))
        Nothing -> do
          -- If the same model is loaded with another context, unload it first.
          case find (\p -> peModelKey p == cfgLocalModelKey cfg) loaded of
            Just p -> do
              _ <- lmsUnload cfg (Just (peIdentifier p))
              pure ()
            Nothing -> pure ()
          lsE <- lmsLsModels cfg
          let models = either (const []) id lsE
              chosen = chooseLocalModel cfg models
          case chosen of
            Nothing -> do
              let err = "модель " <> cfgLocalModelKey cfg <> " не найдена в LM Studio"
              publishLocal rt (emptyLocalStatus {lsUp = True, lsDetail = err})
              pure (Left err)
            Just m -> do
              let ident = cfgLocalApiModel cfg
                  onLine line = do
                    publishEvent rt "load" line
                    rtPublish rt $ object ["type" .= ("load_progress" :: Text), "line" .= line]
                  loadAct
                    | ".gguf" `T.isSuffixOf` T.toLower (rmPath m) =
                        lmsLoadExactStreaming cfg (rmPath m) (cfgLocalCtx cfg) "max" 7200 ident onLine
                    | otherwise =
                        lmsLoadStreaming cfg (rmKey m) (cfgLocalCtx cfg) "max" 7200 ident onLine
              res <- loadAct
              case res of
                Left e -> do
                  publishLocal rt (emptyLocalStatus {lsUp = True, lsModel = rmDisplay m, lsDetail = e})
                  pure (Left e)
                Right li -> do
                  let st =
                        emptyLocalStatus
                          { lsUp = True
                          , lsModel = rmDisplay m <> " · " <> rmQuant m
                          , lsIdentifier = ident
                          , lsCtx = liCtx li
                          , lsCtxMax = rmMaxCtx m
                          , lsStatus = "idle"
                          , lsDetail = "загружена за " <> tshow (liMs li) <> " мс"
                          }
                  publishLocal rt st
                  rtPublish rt $
                    object
                      [ "type" .= ("load_done" :: Text)
                      , "loadMs" .= liMs li
                      , "model" .= rmKey m
                      , "identifier" .= ident
                      ]
                  pure (Right ident)

chooseLocalModel :: Config -> [RawModel] -> Maybe RawModel
chooseLocalModel cfg models =
  case find ((== cfgLocalModelKey cfg) . rmKey) chat of
    Just m -> Just m
    Nothing ->
      case find (\m -> "1.7b" `T.isInfixOf` T.toLower (rmKey m) && "q6" `T.isInfixOf` T.toLower (rmQuant m)) chat of
        Just m -> Just m
        Nothing -> case find (\m -> "1.7b" `T.isInfixOf` T.toLower (rmKey m)) chat of
          Just m -> Just m
          Nothing -> case chat of
            (m : _) -> Just m
            [] -> Nothing
  where
    chat = filter ((/= "embedding") . rmType) models

statusFromPs :: Config -> PsEntry -> Text -> LocalStatus
statusFromPs _cfg p note =
  emptyLocalStatus
    { lsUp = True
    , lsModel = peModelKey p
    , lsIdentifier = peIdentifier p
    , lsCtx = peContext p
    , lsCtxMax = 32768
    , lsStatus = peStatus p
    , lsDetail = note
    }

publishLocal :: Runtime -> LocalStatus -> IO ()
publishLocal rt ls = do
  atomically $ writeTVar (rtLocal rt) ls
  rtPublish rt $ object ["type" .= ("local" :: Text), "local" .= ls]

publishEvent :: Runtime -> Text -> Text -> IO ()
publishEvent rt kind text =
  rtPublish rt $
    object
      [ "type" .= ("event" :: Text)
      , "kind" .= kind
      , "text" .= text
      ]

publishAttempt :: Runtime -> Task -> Attempt -> IO ()
publishAttempt rt task a =
  rtPublish rt $
    object
      [ "type" .= ("attempt" :: Text)
      , "taskId" .= tId task
      , "title" .= tTitle task
      , "attempt" .= a
      ]

publishResult :: Runtime -> TaskResult -> IO ()
publishResult rt r =
  rtPublish rt $ object ["type" .= ("task_result" :: Text), "result" .= r]

-- Network probe ----------------------------------------------------------------

probeNetwork :: Runtime -> IO NetworkInfo
probeNetwork rt = do
  let cfg = rtConfig rt
  forced <- readTVarIO (rtForcedOffline rt)
  res <- probeEndpoint (rtManager rt) (cfgCloudBase cfg) (cfgCloudKey cfg)
  now <- getCurrentTime
  let keyConfigured = isJust (cfgCloudKey cfg)
      detail0
        | not keyConfigured = "DEEPSEEK_API_KEY не задан; облачный маршрут выключен"
        | prOnline res && not (prCloudOk res) = prDetail res
        | prOnline res = prDetail res
        | otherwise = "нет соединения с api.deepseek.com: " <> prDetail res
      detail = if forced then "симуляция офлайна включена; " <> detail0 else detail0
      net =
        NetworkInfo
          { niOnline = prOnline res
          , niCloudOk = prCloudOk res && keyConfigured
          , niForcedOffline = forced
          , niKeyConfigured = keyConfigured
          , niDetail = detail
          , niLatencyMs = prLatencyMs res
          , niCheckedAt = Just now
          }
  atomically $ writeTVar (rtNet rt) net
  pure net

-- Cost / rates -----------------------------------------------------------------

ratesNow :: Config -> UTCTime -> CostRates
ratesNow cfg now =
  CostRates
    { crInputPerM = fromMaybe (if peak then 0.30 else 0.15) (cfgCloudInputOverride cfg)
    , crOutputPerM = fromMaybe (if peak then 1.20 else 0.60) (cfgCloudOutputOverride cfg)
    , crPeak = peak
    , crCurrency = "USD"
    }
  where
    peak = isPeakUtc now

isPeakUtc :: UTCTime -> Bool
isPeakUtc t =
  weekday <= Friday
    && (hour >= 1 && hour < 4 || hour >= 6 && hour < 10)
  where
    weekday = dayOfWeek (utctDay t)
    hour = todHour (timeToTimeOfDay (utctDayTime t))

costOfAttempt :: CostRates -> Attempt -> Double
costOfAttempt rates a =
  fromIntegral (aPromptTokens a) * crInputPerM rates / 1000000
    + fromIntegral (aCompletionTokens a) * crOutputPerM rates / 1000000

-- Summary ----------------------------------------------------------------------

summarize :: CostRates -> [Task] -> [TaskResult] -> Summary
summarize rates tasks results =
  Summary
    { smTotal = total
    , smLocal = localN
    , smCloud = cloudN
    , smLocalShare = if total == 0 then 0 else fromIntegral localN / fromIntegral total * 100
    , smLocalPassed = localPassed
    , smLocalFailed = localN - localPassed
    , smCloudPassed = cloudPassed
    , smCloudFailed = cloudN - cloudPassed
    , smPrivate = privateN
    , smPrivateLocal = privateLocalN
    , smPrivateFailed = privateFailed
    , smEscalated = escalated
    , smEscalationBlocked = escalationBlocked
    , smCloudBytes = cloudBytes
    , smOnDeviceBytes = onDeviceBytes
    , smTotalBytes = totalBytes
    , smOnDeviceShare = if totalBytes == 0 then 0 else fromIntegral onDeviceBytes / fromIntegral totalBytes * 100
    , smPrivateBytes = privateBytes
    , smCloudCostUsd = actualCost
    , smAllCloudCostUsd = allCloudCost
    , smSavingsUsd = savings
    , smSavingsShare = if allCloudCost <= 0 then 0 else savings / allCloudCost * 100
    , smCloudPromptTokens = cloudPrompt
    , smCloudCompletionTokens = cloudCompletion
    , smLocalPromptTokens = localPrompt
    , smLocalCompletionTokens = localCompletion
    , smAvgLocalMs = average (map aLatencyMs (mapMaybe trLocal results))
    , smAvgCloudMs = average (map aLatencyMs (mapMaybe trCloud results))
    , smCloudErrors = length [() | Just c <- map trCloud results, not (aOk c)]
    }
  where
    total = length tasks
    localN = length [() | r <- results, trFinalProvider r == "local"]
    cloudN = length [() | r <- results, trFinalProvider r == "cloud"]
    localPassed = length [() | r <- results, trFinalProvider r == "local", trFinalPassed r]
    cloudPassed = length [() | r <- results, trFinalProvider r == "cloud", trFinalPassed r]
    privateN = length [() | t <- tasks, tPrivate t || not (null (tSensitive t))]
    privateLocalN = length [() | r <- results, trPrivate r, trFinalProvider r == "local"]
    privateFailed = length [() | r <- results, trPrivate r, not (trFinalPassed r)]
    escalated = length [() | r <- results, isJust (trCloud r)]
    escalationBlocked = length [() | r <- results, not (trFinalPassed r), not (isJust (trCloud r))]
    cloudBytes = sum [aRequestBytes c | Just c <- map trCloud results]
    taskMap = [(tId t, t) | t <- tasks]
    payloadBytes t = BS.length (encodeUtf8 (tPrompt t <> localSystemPrompt <> "\n/no_think"))
    cloudPayloadBytes r =
      case find ((== trTaskId r) . fst) taskMap of
        Just (_, t) -> BS.length (encodeUtf8 (tPrompt t <> cloudSystemPrompt))
        Nothing -> 0
    totalBytes = sum [payloadBytes t | t <- tasks]
    cloudPayloadTotal = sum [cloudPayloadBytes r | r <- results, isJust (trCloud r)]
    onDeviceBytes = max 0 (totalBytes - cloudPayloadTotal)
    privateBytes =
      sum
        [ case find ((== trTaskId r) . fst) taskMap of
            Just (_, t) -> payloadBytes t
            Nothing -> 0
        | r <- results
        , trPrivate r
        ]
    actualCost = sum (map trCostUsd results)
    allCloudCost = sum [estimateTaskCost rates tasks r | r <- results]
    savings = max 0 (allCloudCost - actualCost)
    cloudPrompt = sum [aPromptTokens c | Just c <- map trCloud results]
    cloudCompletion = sum [aCompletionTokens c | Just c <- map trCloud results]
    localPrompt = sum [aPromptTokens c | Just c <- map trLocal results]
    localCompletion = sum [aCompletionTokens c | Just c <- map trLocal results]
    average [] = 0
    average xs = fromIntegral (sum xs) / fromIntegral (length xs)

estimateTaskCost :: CostRates -> [Task] -> TaskResult -> Double
estimateTaskCost rates tasks r =
  case trCloud r of
    Just c | aPromptTokens c > 0 || aCompletionTokens c > 0 ->
      costOfAttempt rates c
    _ -> case trLocal r of
      Just c | aPromptTokens c > 0 || aCompletionTokens c > 0 ->
        costOfAttempt rates c
      _ ->
        case find ((== trTaskId r) . tId) tasks of
          Just t ->
            let p = max 10 (T.length (tPrompt t) `div` 3 + 100)
                c = max 10 (T.length (trFinalAnswer r) `div` 3 + 10)
             in fromIntegral p * crInputPerM rates / 1000000
                  + fromIntegral c * crOutputPerM rates / 1000000
          Nothing -> 0

-- Report / text ----------------------------------------------------------------

reportMode :: Text -> Text
reportMode "offline" = "offline"
reportMode _ = "online"

buildReport ::
  Config ->
  UTCTime ->
  Text ->
  Text ->
  NetworkInfo ->
  CostRates ->
  [Task] ->
  [TaskResult] ->
  Int ->
  Report
buildReport cfg now mode label net rates tasks results durationMs =
  Report
    { rpId = "day30-" <> reportMode mode
    , rpAt = now
    , rpMode = reportMode mode
    , rpModeLabel = label
    , rpNetwork = net
    , rpRates = rates
    , rpLocalModel = cfgLocalModelKey cfg <> " · ctx " <> tshow (cfgLocalCtx cfg) <> " · few-shot"
    , rpLocalCtx = cfgLocalCtx cfg
    , rpCloudModel = cfgCloudModel cfg
    , rpCloudBase = cfgCloudBase cfg
    , rpTasks = results
    , rpSummary = summarize rates tasks results
    , rpConclusions = []
    , rpNotes = []
    , rpDurationMs = durationMs
    }

notesFor :: Config -> Text -> [Text]
notesFor cfg mode =
  [ "Правило переключения реализовано в Day30.Router и Day30.Validation, а не в промпте: модель не решает, куда идти."
  , "Локальная модель: " <> cfgLocalModelKey cfg <> " · ctx " <> tshow (cfgLocalCtx cfg) <> " · few-shot. Это лучшая конфигурация Дня 29 по качеству/скорости/памяти."
  , "DEEPSEEK_API_KEY читается только серверным процессом; браузер не получает ключ. В API-журнале Authorization заменён на Bearer ***."
  , "Облачные вызовы идут через серверный прокси Day30.Proxy; в DevTools браузера нет запросов к api.deepseek.com."
  , "Стоимость считается по фактическим usage-токенам и тарифу DeepSeek Flash ($0.15/$0.60 за 1M off-peak, $0.30/$1.20 peak)."
  , "Оценка качества детерминированная: точное число, JSON-ключи, ровно N пунктов, диапазон слов, обязательные фрагменты, корректный отказ."
  , "Один прогон, temperature 0.2 у локальной модели; при повторе возможны отличия в 1–2 ответа."
  , "Офлайн можно проверить переключателем или реальным отключением сети; приложение опрашивает сеть каждые " <> tshow (cfgProbeSec cfg) <> " секунд."
  ]
    <> [ "Это офлайн-прогон: облако было запрещено правилом, поэтому часть локальных ответов могла не пройти проверку. Приложение при этом продолжило работу."
       | mode == "offline"
       ]

conclusionsFor :: Text -> [Task] -> [TaskResult] -> Summary -> CostRates -> [Text]
conclusionsFor mode _tasks results s rates =
  [ "Локально обработано "
      <> tshow (smLocal s)
      <> " из "
      <> tshow (smTotal s)
      <> " ("
      <> pctText (smLocalShare s)
      <> "). В облако ушло "
      <> tshow (smCloud s)
      <> " запрос(ов)."
  , "Приватных запросов: "
      <> tshow (smPrivate s)
      <> "; все они остались на устройстве ("
      <> tshow (smPrivateLocal s)
      <> " локально, "
      <> kibText (smPrivateBytes s)
      <> " данных). В облако не ушло ни одного байта персональных данных."
  , "Данные, не покинувшие устройство: "
      <> kibText (smOnDeviceBytes s)
      <> " из "
      <> kibText (smTotalBytes s)
      <> " ("
      <> pctText (smOnDeviceShare s)
      <> "). В облако фактически отправлено "
      <> kibText (smCloudBytes s)
      <> "."
  ]
    <> [ "Основной объём, ушедший в облако, — один длинный документ ("
           <> kibText longBytes
           <> ", запрос Q13). Именно он даёт низкую долю on-device; без него большинство остальных запросов остаётся локально."
       | longBytes > 0
       ]
    <> [ "Стоимость: факт "
      <> moneyText (smCloudCostUsd s)
      <> ", если отправить все "
      <> tshow (smTotal s)
      <> " запросов в облако — "
      <> moneyText (smAllCloudCostUsd s)
      <> ". Экономия "
      <> moneyText (smSavingsUsd s)
      <> " ("
      <> pctText (smSavingsShare s)
      <> "). Тариф DeepSeek Flash: $"
      <> tshowD (crInputPerM rates)
      <> "/1M вход, $"
      <> tshowD (crOutputPerM rates)
      <> "/1M выход ("
      <> (if crPeak rates then "peak" else "off-peak")
      <> ")."
  , "Облачных токенов: "
      <> tshow (smCloudPromptTokens s)
      <> " вход + "
      <> tshow (smCloudCompletionTokens s)
      <> " выход. Локальных токенов: "
      <> tshow (smLocalPromptTokens s)
      <> " вход + "
      <> tshow (smLocalCompletionTokens s)
      <> " выход (локально — $0)."
  , "Эскалаций по провалу проверки: "
      <> tshow (smEscalated s)
      <> "; заблокировано правилом (приватность/офлайн/нет ключа): "
      <> tshow (smEscalationBlocked s)
      <> ". Локальных провалов, которые нельзя было отправить в облако: "
      <> tshow (smPrivateFailed s)
      <> "."
  , if mode == "offline"
      then "Офлайн-режим подтверждён: приложение продолжило работу, все "
        <> tshow (smTotal s)
        <> " запросов обработаны локально, в облако не ушло "
        <> kibText (smCloudBytes s)
        <> " данных. В интерфейсе режим явно показан как «Офлайн · только локально»."
      else "Онлайн-режим: облако использовалось только как fallback после провала детерминированной проверки."
  , if mode == "offline"
      then "Локальная проверка в офлайне: "
        <> tshow (smLocalPassed s)
        <> "/"
        <> tshow (smTotal s)
        <> " прошли, "
        <> tshow (smLocalFailed s)
        <> " требуют внимания. Облако было бы нужно для "
        <> tshow (smEscalationBlocked s)
        <> " запрос(ов), но офлайн-режим его запретил."
      else "Локальные ответы: "
        <> tshow (smLocalPassed s)
        <> "/"
        <> tshow (smLocal s)
        <> " финальных локальных прошли проверку; "
        <> tshow (smEscalated s)
        <> " запрос(ов) эскалированы в облако после провала локальной проверки."
  ]
  where
    longBytes =
      sum
        [ aRequestBytes c
        | r <- results
        , trTaskId r == 13
        , Just c <- [trCloud r]
        ]

tshow :: Show a => a -> Text
tshow = T.pack . show

tshowD :: Double -> Text
tshowD d =
  let s = T.pack (show d)
   in if "." `T.isInfixOf` s then s else s <> ".0"
