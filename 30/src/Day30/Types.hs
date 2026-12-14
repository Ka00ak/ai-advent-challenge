{-# LANGUAGE OverloadedStrings #-}

module Day30.Types
  ( LoadInfo (..)
  , Check (..)
  , CheckSpec (..)
  , specLabel
  , specDetail
  , Task (..)
  , Decision (..)
  , Attempt (..)
  , TaskResult (..)
  , CostRates (..)
  , Summary (..)
  , Report (..)
  , NetworkInfo (..)
  , LocalStatus (..)
  , RunState (..)
  , idleRunState
  , emptyNetwork
  , emptyLocalStatus
  , moneyText
  , kibText
  , pctText
  ) where

import Data.Aeson
import Data.Text (Text)
import qualified Data.Text as T
import Data.Time (UTCTime)
import Text.Printf (printf)

-- | Result of an @lms load@ invocation. Kept in Types so Lms and Web can
-- share it without pulling in the rest of the benchmark types.
data LoadInfo = LoadInfo
  { liOk :: Bool
  , liMs :: Int
  , liIdentifier :: Text
  , liModel :: Text
  , liCtx :: Int
  , liGpu :: Text
  , liLog :: Text
  }
  deriving (Show)

instance ToJSON LoadInfo where
  toJSON l =
    object
      [ "ok" .= liOk l
      , "loadMs" .= liMs l
      , "identifier" .= liIdentifier l
      , "model" .= liModel l
      , "ctx" .= liCtx l
      , "gpu" .= liGpu l
      , "log" .= liLog l
      ]

-- | One deterministic check performed on a model answer.
data Check = Check
  { ckName :: Text
  , ckOk :: Bool
  , ckDetail :: Text
  }
  deriving (Show, Eq)

instance ToJSON Check where
  toJSON c =
    object
      [ "name" .= ckName c
      , "ok" .= ckOk c
      , "detail" .= ckDetail c
      ]

-- | A validation rule. The router never trusts the model to report its own
-- confidence: every rule is evaluated in Haskell.
data CheckSpec
  = CSContainsAll Text [Text]
  | CSContainsAny Text [[Text]] Int
  | CSNumbers Text [Text]
  | CSJson Text [Text]
  | CSJsonNested Text [Text] [Text]
  | CSRefusal Text
  | CSNoRefusal Text
  | CSBullets Text Int
  | CSWordRange Text Int Int
  | CSSnippet Text [Text]
  | CSNotContains Text [Text]
  deriving (Show, Eq)

specLabel :: CheckSpec -> Text
specLabel spec = case spec of
  CSContainsAll n _ -> n
  CSContainsAny n _ _ -> n
  CSNumbers n _ -> n
  CSJson n _ -> n
  CSJsonNested n _ _ -> n
  CSRefusal n -> n
  CSNoRefusal n -> n
  CSBullets n _ -> n
  CSWordRange n _ _ -> n
  CSSnippet n _ -> n
  CSNotContains n _ -> n

specDetail :: CheckSpec -> Text
specDetail spec = case spec of
  CSContainsAll _ xs -> "нужны все: " <> T.intercalate ", " xs
  CSContainsAny _ groups n ->
    "нужно групп: " <> tshow n <> " из " <> tshow (length groups)
      <> " (" <> T.intercalate " · " (map (T.intercalate "/") groups) <> ")"
  CSNumbers _ xs -> "принимается: " <> T.intercalate ", " xs
  CSJson _ keys -> "JSON с ключами: " <> T.intercalate ", " keys
  CSJsonNested _ top item ->
    "JSON: " <> T.intercalate ", " top <> "; items[]: " <> T.intercalate ", " item
  CSRefusal _ -> "ожидается явный отказ (НЕ ЗНАЮ / нет информации)"
  CSNoRefusal _ -> "ответ не должен быть отказом"
  CSBullets _ n -> "ровно " <> tshow n <> " пунктов"
  CSWordRange _ lo hi -> "слов: " <> tshow lo <> "–" <> tshow hi
  CSSnippet _ xs -> "нужны фрагменты: " <> T.intercalate ", " xs
  CSNotContains _ xs -> "запрещено: " <> T.intercalate ", " xs

instance ToJSON CheckSpec where
  toJSON spec =
    object
      [ "name" .= specLabel spec
      , "detail" .= specDetail spec
      ]

-- | One of the 20 control requests. A task carries both the prompt and the
-- expectation used by the validator; the model never sees the expectation.
data Task = Task
  { tId :: Int
  , tTitle :: Text
  , tCategory :: Text
  , tPrompt :: Text
  , tSpecs :: [CheckSpec]
  , tExpectNote :: Text
  , tPrivate :: Bool
  , tSensitive :: [Text]
  , tLongContext :: Bool
  , tMaxTokens :: Int
  , tEstTokens :: Int
  }
  deriving (Show)

instance ToJSON Task where
  toJSON t =
    object
      [ "id" .= tId t
      , "title" .= tTitle t
      , "category" .= tCategory t
      , "prompt" .= tPrompt t
      , "expectNote" .= tExpectNote t
      , "private" .= tPrivate t
      , "sensitive" .= tSensitive t
      , "longContext" .= tLongContext t
      , "maxTokens" .= tMaxTokens t
      , "estTokens" .= tEstTokens t
      , "checks" .= tSpecs t
      ]

-- | What the code decided before the first model call.
data Decision = Decision
  { dRule :: Text
  , dLabel :: Text
  , dReason :: Text
  , dCloudAllowed :: Bool
  , dExpectEscalation :: Bool
  }
  deriving (Show, Eq)

instance ToJSON Decision where
  toJSON d =
    object
      [ "rule" .= dRule d
      , "label" .= dLabel d
      , "reason" .= dReason d
      , "cloudAllowed" .= dCloudAllowed d
      , "expectEscalation" .= dExpectEscalation d
      ]

-- | One real HTTP exchange with a model. The raw response is kept for the
-- API journal; the authorization header is always redacted.
data Attempt = Attempt
  { aProvider :: Text
  , aModel :: Text
  , aEndpoint :: Text
  , aStatusCode :: Int
  , aOk :: Bool
  , aAnswer :: Text
  , aRaw :: Maybe Value
  , aError :: Maybe Text
  , aPromptTokens :: Int
  , aCompletionTokens :: Int
  , aTotalTokens :: Int
  , aLatencyMs :: Int
  , aFinishReason :: Text
  , aRequestBytes :: Int
  , aResponseBytes :: Int
  , aChecks :: [Check]
  , aPassed :: Bool
  , aLogId :: Maybe Int
  }
  deriving (Show)

instance ToJSON Attempt where
  toJSON a =
    object
      [ "provider" .= aProvider a
      , "model" .= aModel a
      , "endpoint" .= aEndpoint a
      , "status" .= aStatusCode a
      , "ok" .= aOk a
      , "answer" .= aAnswer a
      , "raw" .= aRaw a
      , "error" .= aError a
      , "promptTokens" .= aPromptTokens a
      , "completionTokens" .= aCompletionTokens a
      , "totalTokens" .= aTotalTokens a
      , "latencyMs" .= aLatencyMs a
      , "finishReason" .= aFinishReason a
      , "requestBytes" .= aRequestBytes a
      , "responseBytes" .= aResponseBytes a
      , "checks" .= aChecks a
      , "passed" .= aPassed a
      , "logId" .= aLogId a
      ]

data TaskResult = TaskResult
  { trTaskId :: Int
  , trTitle :: Text
  , trCategory :: Text
  , trPrivate :: Bool
  , trSensitive :: [Text]
  , trDecision :: Decision
  , trLocal :: Maybe Attempt
  , trCloud :: Maybe Attempt
  , trFinalProvider :: Text
  , trFinalAnswer :: Text
  , trFinalPassed :: Bool
  , trOutcome :: Text
  , trOutcomeLabel :: Text
  , trCloudBlocked :: Bool
  , trCostUsd :: Double
  , trLeftBytes :: Int
  , trTotalMs :: Int
  , trNote :: Text
  }
  deriving (Show)

instance ToJSON TaskResult where
  toJSON r =
    object
      [ "taskId" .= trTaskId r
      , "title" .= trTitle r
      , "category" .= trCategory r
      , "private" .= trPrivate r
      , "sensitive" .= trSensitive r
      , "decision" .= trDecision r
      , "local" .= trLocal r
      , "cloud" .= trCloud r
      , "finalProvider" .= trFinalProvider r
      , "finalAnswer" .= trFinalAnswer r
      , "finalPassed" .= trFinalPassed r
      , "outcome" .= trOutcome r
      , "outcomeLabel" .= trOutcomeLabel r
      , "cloudBlocked" .= trCloudBlocked r
      , "costUsd" .= trCostUsd r
      , "leftBytes" .= trLeftBytes r
      , "totalMs" .= trTotalMs r
      , "note" .= trNote r
      ]

data CostRates = CostRates
  { crInputPerM :: Double
  , crOutputPerM :: Double
  , crPeak :: Bool
  , crCurrency :: Text
  }
  deriving (Show)

instance ToJSON CostRates where
  toJSON c =
    object
      [ "inputPerM" .= crInputPerM c
      , "outputPerM" .= crOutputPerM c
      , "peak" .= crPeak c
      , "currency" .= crCurrency c
      ]

data Summary = Summary
  { smTotal :: Int
  , smLocal :: Int
  , smCloud :: Int
  , smLocalShare :: Double
  , smLocalPassed :: Int
  , smLocalFailed :: Int
  , smCloudPassed :: Int
  , smCloudFailed :: Int
  , smPrivate :: Int
  , smPrivateLocal :: Int
  , smPrivateFailed :: Int
  , smEscalated :: Int
  , smEscalationBlocked :: Int
  , smCloudBytes :: Int
  , smOnDeviceBytes :: Int
  , smTotalBytes :: Int
  , smOnDeviceShare :: Double
  , smPrivateBytes :: Int
  , smCloudCostUsd :: Double
  , smAllCloudCostUsd :: Double
  , smSavingsUsd :: Double
  , smSavingsShare :: Double
  , smCloudPromptTokens :: Int
  , smCloudCompletionTokens :: Int
  , smLocalPromptTokens :: Int
  , smLocalCompletionTokens :: Int
  , smAvgLocalMs :: Double
  , smAvgCloudMs :: Double
  , smCloudErrors :: Int
  }
  deriving (Show)

instance ToJSON Summary where
  toJSON s =
    object
      [ "total" .= smTotal s
      , "local" .= smLocal s
      , "cloud" .= smCloud s
      , "localShare" .= smLocalShare s
      , "localPassed" .= smLocalPassed s
      , "localFailed" .= smLocalFailed s
      , "cloudPassed" .= smCloudPassed s
      , "cloudFailed" .= smCloudFailed s
      , "private" .= smPrivate s
      , "privateLocal" .= smPrivateLocal s
      , "privateFailed" .= smPrivateFailed s
      , "escalated" .= smEscalated s
      , "escalationBlocked" .= smEscalationBlocked s
      , "cloudBytes" .= smCloudBytes s
      , "onDeviceBytes" .= smOnDeviceBytes s
      , "totalBytes" .= smTotalBytes s
      , "onDeviceShare" .= smOnDeviceShare s
      , "privateBytes" .= smPrivateBytes s
      , "cloudCostUsd" .= smCloudCostUsd s
      , "allCloudCostUsd" .= smAllCloudCostUsd s
      , "savingsUsd" .= smSavingsUsd s
      , "savingsShare" .= smSavingsShare s
      , "cloudPromptTokens" .= smCloudPromptTokens s
      , "cloudCompletionTokens" .= smCloudCompletionTokens s
      , "localPromptTokens" .= smLocalPromptTokens s
      , "localCompletionTokens" .= smLocalCompletionTokens s
      , "avgLocalMs" .= smAvgLocalMs s
      , "avgCloudMs" .= smAvgCloudMs s
      , "cloudErrors" .= smCloudErrors s
      ]

data NetworkInfo = NetworkInfo
  { niOnline :: Bool
  , niCloudOk :: Bool
  , niForcedOffline :: Bool
  , niKeyConfigured :: Bool
  , niDetail :: Text
  , niLatencyMs :: Int
  , niCheckedAt :: Maybe UTCTime
  }
  deriving (Show)

instance ToJSON NetworkInfo where
  toJSON n =
    object
      [ "online" .= niOnline n
      , "cloudOk" .= niCloudOk n
      , "forcedOffline" .= niForcedOffline n
      , "keyConfigured" .= niKeyConfigured n
      , "detail" .= niDetail n
      , "latencyMs" .= niLatencyMs n
      , "checkedAt" .= niCheckedAt n
      ]

emptyNetwork :: Bool -> NetworkInfo
emptyNetwork keyConfigured =
  NetworkInfo
    { niOnline = False
    , niCloudOk = False
    , niForcedOffline = False
    , niKeyConfigured = keyConfigured
    , niDetail = "сеть ещё не проверена"
    , niLatencyMs = 0
    , niCheckedAt = Nothing
    }

data LocalStatus = LocalStatus
  { lsUp :: Bool
  , lsModel :: Text
  , lsIdentifier :: Text
  , lsCtx :: Int
  , lsCtxMax :: Int
  , lsStatus :: Text
  , lsDetail :: Text
  }
  deriving (Show)

instance ToJSON LocalStatus where
  toJSON l =
    object
      [ "up" .= lsUp l
      , "model" .= lsModel l
      , "identifier" .= lsIdentifier l
      , "ctx" .= lsCtx l
      , "ctxMax" .= lsCtxMax l
      , "status" .= lsStatus l
      , "detail" .= lsDetail l
      ]

emptyLocalStatus :: LocalStatus
emptyLocalStatus =
  LocalStatus
    { lsUp = False
    , lsModel = "Qwen3 1.7B · Q6_K"
    , lsIdentifier = "day30-local"
    , lsCtx = 4096
    , lsCtxMax = 32768
    , lsStatus = "not-loaded"
    , lsDetail = "LM Studio ещё не проверен"
    }

data Report = Report
  { rpId :: Text
  , rpAt :: UTCTime
  , rpMode :: Text
  , rpModeLabel :: Text
  , rpNetwork :: NetworkInfo
  , rpRates :: CostRates
  , rpLocalModel :: Text
  , rpLocalCtx :: Int
  , rpCloudModel :: Text
  , rpCloudBase :: Text
  , rpTasks :: [TaskResult]
  , rpSummary :: Summary
  , rpConclusions :: [Text]
  , rpNotes :: [Text]
  , rpDurationMs :: Int
  }
  deriving (Show)

instance ToJSON Report where
  toJSON r =
    object
      [ "id" .= rpId r
      , "at" .= rpAt r
      , "mode" .= rpMode r
      , "modeLabel" .= rpModeLabel r
      , "network" .= rpNetwork r
      , "rates" .= rpRates r
      , "localModel" .= rpLocalModel r
      , "localCtx" .= rpLocalCtx r
      , "cloudModel" .= rpCloudModel r
      , "cloudBase" .= rpCloudBase r
      , "tasks" .= rpTasks r
      , "summary" .= rpSummary r
      , "conclusions" .= rpConclusions r
      , "notes" .= rpNotes r
      , "durationMs" .= rpDurationMs r
      ]

data RunState = RunState
  { rsStatus :: Text
  , rsPhase :: Text
  , rsProgress :: Int
  , rsTotal :: Int
  , rsMessage :: Text
  , rsMode :: Text
  , rsModeLabel :: Text
  , rsTaskId :: Int
  , rsTaskTitle :: Text
  , rsStage :: Text
  , rsStageLabel :: Text
  , rsLiveProvider :: Text
  , rsLiveAnswer :: Text
  , rsLiveChecks :: [Check]
  , rsLivePassed :: Maybe Bool
  , rsReport :: Maybe Report
  , rsError :: Maybe Text
  , rsStarted :: Maybe UTCTime
  , rsFinished :: Maybe UTCTime
  }
  deriving (Show)

instance ToJSON RunState where
  toJSON s =
    object
      [ "status" .= rsStatus s
      , "phase" .= rsPhase s
      , "progress" .= rsProgress s
      , "total" .= rsTotal s
      , "message" .= rsMessage s
      , "mode" .= rsMode s
      , "modeLabel" .= rsModeLabel s
      , "taskId" .= rsTaskId s
      , "taskTitle" .= rsTaskTitle s
      , "stage" .= rsStage s
      , "stageLabel" .= rsStageLabel s
      , "liveProvider" .= rsLiveProvider s
      , "liveAnswer" .= rsLiveAnswer s
      , "liveChecks" .= rsLiveChecks s
      , "livePassed" .= rsLivePassed s
      , "report" .= rsReport s
      , "error" .= rsError s
      , "started" .= rsStarted s
      , "finished" .= rsFinished s
      ]

idleRunState :: RunState
idleRunState =
  RunState
    { rsStatus = "idle"
    , rsPhase = "idle"
    , rsProgress = 0
    , rsTotal = 20
    , rsMessage = "готов к запуску"
    , rsMode = "unknown"
    , rsModeLabel = "режим не определён"
    , rsTaskId = 0
    , rsTaskTitle = ""
    , rsStage = "idle"
    , rsStageLabel = ""
    , rsLiveProvider = ""
    , rsLiveAnswer = ""
    , rsLiveChecks = []
    , rsLivePassed = Nothing
    , rsReport = Nothing
    , rsError = Nothing
    , rsStarted = Nothing
    , rsFinished = Nothing
    }

moneyText :: Double -> Text
moneyText usd
  | usd <= 0 = "$0"
  | usd < 0.0001 = T.pack (printf "$%.8f" usd)
  | usd < 0.01 = T.pack (printf "$%.6f" usd)
  | usd < 1 = T.pack (printf "$%.4f" usd)
  | otherwise = T.pack (printf "$%.2f" usd)

kibText :: Int -> Text
kibText n
  | n < 1024 = tshow n <> " B"
  | n < 1024 * 1024 = T.pack (printf "%.1f KB" (fromIntegral n / 1024 :: Double))
  | otherwise = T.pack (printf "%.1f MB" (fromIntegral n / (1024 * 1024) :: Double))

pctText :: Double -> Text
pctText p = T.pack (printf "%.1f%%" p)

tshow :: Show a => a -> Text
tshow = T.pack . show
