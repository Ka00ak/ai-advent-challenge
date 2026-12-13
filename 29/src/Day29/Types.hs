{-# LANGUAGE OverloadedStrings #-}

module Day29.Types
  ( ModelInfo (..)
  , LoadInfo (..)
  , Hardware (..)
  , GpuPaths (..)
  , ChatTurn (..)
  , maxHardware
  , pct
  , IndexSummary (..)
  , StrategySummary (..)
  , RagChunk (..)
  , Hit (..)
  , ContextMode (..)
  , contextModeText
  , parseContextMode
  , ContextInfo (..)
  , PromptSource (..)
  , RagRequest (..)
  , RagQuote (..)
  , RagParsed (..)
  , RagResult (..)
  , emptyIndexSummary
  , VariantGroup (..)
  , groupLabel
  , VariantPlan (..)
  , BenchRequest (..)
  , QRow (..)
  , QSummary (..)
  , emptyQSummary
  , VariantResult (..)
  , emptyVariantResult
  , Recommendation (..)
  , Comparison (..)
  , BenchReport (..)
  , BenchState (..)
  , idleBenchState
  ) where

import Data.Aeson
import Data.Text (Text)
import Data.Time (UTCTime)

-- | One model known to LM Studio, enriched with the current runtime state.
data ModelInfo = ModelInfo
  { mKey :: Text
  , mDisplay :: Text
  , mPublisher :: Text
  , mPath :: Text
  , mSizeBytes :: Integer
  , mParams :: Text
  , mArch :: Text
  , mQuant :: Text
  , mMaxCtx :: Int
  , mVision :: Bool
  , mState :: Text
  , mCtxLoaded :: Maybe Int
  , mIdentifier :: Maybe Text
  }
  deriving (Show, Eq)

instance ToJSON ModelInfo where
  toJSON m =
    object
      [ "key" .= mKey m
      , "display" .= mDisplay m
      , "publisher" .= mPublisher m
      , "path" .= mPath m
      , "sizeBytes" .= mSizeBytes m
      , "params" .= mParams m
      , "arch" .= mArch m
      , "quant" .= mQuant m
      , "maxCtx" .= mMaxCtx m
      , "vision" .= mVision m
      , "state" .= mState m
      , "ctxLoaded" .= mCtxLoaded m
      , "identifier" .= mIdentifier m
      ]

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

data Hardware = Hardware
  { hwGpuName :: Text
  , hwVramUsedMb :: Int
  , hwVramTotalMb :: Int
  , hwRamUsedMb :: Int
  , hwRamTotalMb :: Int
  , hwCpuName :: Text
  , hwThreads :: Int
  }
  deriving (Show)

instance ToJSON Hardware where
  toJSON h =
    object
      [ "gpuName" .= hwGpuName h
      , "vramUsedMb" .= hwVramUsedMb h
      , "vramTotalMb" .= hwVramTotalMb h
      , "ramUsedMb" .= hwRamUsedMb h
      , "ramTotalMb" .= hwRamTotalMb h
      , "cpuName" .= hwCpuName h
      , "threads" .= hwThreads h
      ]

data GpuPaths = GpuPaths
  { gpName :: Text
  , gpVramUsed :: Maybe FilePath
  , gpVramTotal :: Maybe FilePath
  }
  deriving (Show)

maxHardware :: Hardware -> Hardware -> Hardware
maxHardware a b =
  a
    { hwVramUsedMb = max (hwVramUsedMb a) (hwVramUsedMb b)
    , hwRamUsedMb = max (hwRamUsedMb a) (hwRamUsedMb b)
    }

pct :: Int -> Int -> Double
pct used total
  | total <= 0 = 0
  | otherwise = fromIntegral used / fromIntegral total * 100

data ChatTurn = ChatTurn
  { turnRole :: Text
  , turnContent :: Text
  }
  deriving (Show)

instance ToJSON ChatTurn where
  toJSON t = object ["role" .= turnRole t, "content" .= turnContent t]

-- | Compact public description of the Day 21 index.
data IndexSummary = IndexSummary
  { isPath :: FilePath
  , isError :: Maybe Text
  , isLoadMs :: Int
  , isGeneratedAt :: Text
  , isCorpusDocuments :: Int
  , isCorpusChars :: Int
  , isEmbeddingModel :: Text
  , isStrategies :: [StrategySummary]
  }
  deriving (Show, Eq)

instance ToJSON IndexSummary where
  toJSON s =
    object
      [ "path" .= isPath s
      , "error" .= isError s
      , "loadMs" .= isLoadMs s
      , "generatedAt" .= isGeneratedAt s
      , "corpusDocuments" .= isCorpusDocuments s
      , "corpusChars" .= isCorpusChars s
      , "embeddingModel" .= isEmbeddingModel s
      , "strategies" .= isStrategies s
      ]

emptyIndexSummary :: FilePath -> Text -> IndexSummary
emptyIndexSummary path err =
  IndexSummary
    { isPath = path
    , isError = Just err
    , isLoadMs = 0
    , isGeneratedAt = ""
    , isCorpusDocuments = 0
    , isCorpusChars = 0
    , isEmbeddingModel = ""
    , isStrategies = []
    }

data StrategySummary = StrategySummary
  { ssName :: Text
  , ssLabel :: Text
  , ssChunks :: Int
  , ssAvgChars :: Double
  , ssTotalTokens :: Int
  , ssSentenceSplits :: Int
  , ssFunctionSplits :: Int
  , ssTableSplits :: Int
  , ssListSplits :: Int
  , ssCodeChunks :: Int
  , ssOversize :: Int
  }
  deriving (Show, Eq)

instance ToJSON StrategySummary where
  toJSON s =
    object
      [ "name" .= ssName s
      , "label" .= ssLabel s
      , "chunks" .= ssChunks s
      , "avgChars" .= ssAvgChars s
      , "totalTokens" .= ssTotalTokens s
      , "sentenceSplits" .= ssSentenceSplits s
      , "functionSplits" .= ssFunctionSplits s
      , "tableSplits" .= ssTableSplits s
      , "listSplits" .= ssListSplits s
      , "codeChunks" .= ssCodeChunks s
      , "oversize" .= ssOversize s
      ]

-- | One chunk from the Day 21 index. The embedding is loaded but not sent to
-- the browser; the UI only needs text and metadata.
data RagChunk = RagChunk
  { rcId :: Text
  , rcStrategy :: Text
  , rcSource :: Text
  , rcTitle :: Text
  , rcSection :: Text
  , rcSectionPath :: [Text]
  , rcIndex :: Int
  , rcText :: Text
  , rcEmbeddedText :: Text
  , rcContextPrefix :: Text
  , rcKind :: Text
  , rcChars :: Int
  , rcWords :: Int
  , rcTokens :: Int
  , rcEmbedding :: [Double]
  }
  deriving (Show, Eq)

instance ToJSON RagChunk where
  toJSON c =
    object
      [ "chunk_id" .= rcId c
      , "strategy" .= rcStrategy c
      , "source" .= rcSource c
      , "title" .= rcTitle c
      , "section" .= rcSection c
      , "section_path" .= rcSectionPath c
      , "chunk_index" .= rcIndex c
      , "text" .= rcText c
      , "context_prefix" .= rcContextPrefix c
      , "kind" .= rcKind c
      , "chars" .= rcChars c
      , "words" .= rcWords c
      , "estimated_tokens" .= rcTokens c
      ]

instance FromJSON RagChunk where
  parseJSON = withObject "chunk" $ \o ->
    RagChunk
      <$> o .: "chunk_id"
      <*> o .:? "strategy" .!= "structural"
      <*> o .: "source"
      <*> o .:? "title" .!= ""
      <*> o .:? "section" .!= ""
      <*> o .:? "section_path" .!= []
      <*> o .:? "chunk_index" .!= 0
      <*> o .: "text"
      <*> o .: "embedded_text"
      <*> o .:? "context_prefix" .!= ""
      <*> o .:? "kind" .!= "prose"
      <*> o .:? "chars" .!= 0
      <*> o .:? "words" .!= 0
      <*> o .:? "estimated_tokens" .!= 0
      <*> o .:? "embedding" .!= []

data Hit = Hit
  { hRank :: Int
  , hScore :: Double
  , hMatched :: [Text]
  , hChunk :: RagChunk
  }
  deriving (Show, Eq)

instance ToJSON Hit where
  toJSON h =
    object
      [ "rank" .= hRank h
      , "score" .= hScore h
      , "matched_terms" .= hMatched h
      , "chunk" .= hChunk h
      ]

data ContextMode = ContextFull | ContextCompact
  deriving (Show, Eq)

contextModeText :: ContextMode -> Text
contextModeText ContextFull = "full"
contextModeText ContextCompact = "compact"

parseContextMode :: Text -> Maybe ContextMode
parseContextMode "full" = Just ContextFull
parseContextMode "compact" = Just ContextCompact
parseContextMode _ = Nothing

instance ToJSON ContextMode where
  toJSON = String . contextModeText

data ContextInfo = ContextInfo
  { ciRequestedChunks :: Int
  , ciUsedChunks :: Int
  , ciDroppedChunks :: Int
  , ciRawChars :: Int
  , ciChars :: Int
  , ciTokensEst :: Int
  , ciBudgetChars :: Int
  , ciBudgetTokens :: Int
  , ciContextLimit :: Int
  , ciFits :: Bool
  , ciCompressed :: Bool
  , ciNote :: Text
  }
  deriving (Show, Eq)

instance ToJSON ContextInfo where
  toJSON c =
    object
      [ "requestedChunks" .= ciRequestedChunks c
      , "usedChunks" .= ciUsedChunks c
      , "droppedChunks" .= ciDroppedChunks c
      , "rawChars" .= ciRawChars c
      , "chars" .= ciChars c
      , "tokensEst" .= ciTokensEst c
      , "budgetChars" .= ciBudgetChars c
      , "budgetTokens" .= ciBudgetTokens c
      , "contextLimit" .= ciContextLimit c
      , "fits" .= ciFits c
      , "compressed" .= ciCompressed c
      , "note" .= ciNote c
      ]

-- | A hit together with the exact text placed in the prompt.
data PromptSource = PromptSource
  { psHit :: Hit
  , psText :: Text
  }
  deriving (Show, Eq)

data RagRequest = RagRequest
  { rqQuestion :: Text
  , rqProvider :: Text
  , rqModel :: Text
  , rqCtx :: Int
  , rqGpu :: Text
  , rqStrategy :: Text
  , rqTopK :: Int
  , rqMode :: ContextMode
  , rqMaxTokens :: Int
  , rqStrict :: Bool
  , rqMaxRetries :: Int
  , rqTag :: Text
  }
  deriving (Show, Eq)

instance FromJSON RagRequest where
  parseJSON = withObject "RagRequest" $ \o ->
    RagRequest
      <$> o .: "question"
      <*> o .:? "provider" .!= "local"
      <*> o .:? "model" .!= ""
      <*> o .:? "ctx" .!= 4096
      <*> o .:? "gpu" .!= "max"
      <*> o .:? "strategy" .!= "structural"
      <*> o .:? "topK" .!= 5
      <*> (o .:? "mode" .!= "full" >>= maybe (fail "mode must be full or compact") pure . parseContextMode)
      <*> o .:? "maxTokens" .!= 700
      <*> o .:? "strict" .!= True
      <*> o .:? "maxRetries" .!= 2
      <*> o .:? "tag" .!= ""

data RagQuote = RagQuote
  { rqSourceId :: Int
  , rqQuote :: Text
  }
  deriving (Show, Eq)

instance ToJSON RagQuote where
  toJSON q = object ["source_id" .= rqSourceId q, "quote" .= rqQuote q]

instance FromJSON RagQuote where
  parseJSON = withObject "RagQuote" $ \o ->
    RagQuote
      <$> o .: "source_id"
      <*> o .: "quote"

data RagParsed = RagParsed
  { rpAnswer :: Text
  , rpCitationIds :: [Int]
  , rpQuotes :: [RagQuote]
  , rpConfidence :: Text
  , rpNotFound :: Bool
  }
  deriving (Show, Eq)

instance ToJSON RagParsed where
  toJSON p =
    object
      [ "answer" .= rpAnswer p
      , "citation_ids" .= rpCitationIds p
      , "quotes" .= rpQuotes p
      , "confidence" .= rpConfidence p
      , "not_found" .= rpNotFound p
      ]

data RagResult = RagResult
  { rrId :: Text
  , rrAt :: UTCTime
  , rrQuestion :: Text
  , rrProvider :: Text
  , rrModel :: Text
  , rrStrategy :: Text
  , rrMode :: ContextMode
  , rrTopK :: Int
  , rrMaxTokens :: Int
  , rrStrict :: Bool
  , rrRetrievalMs :: Int
  , rrHits :: [Hit]
  , rrContext :: ContextInfo
  , rrAnswer :: Maybe RagParsed
  , rrAttempts :: Int
  , rrRetries :: Int
  , rrValidationErrors :: [Text]
  , rrLatencyMs :: Int
  , rrModelMs :: Int
  , rrPromptTokens :: Int
  , rrCompletionTokens :: Int
  , rrFinishReason :: Text
  , rrError :: Maybe Text
  , rrApiLogIds :: [Int]
  }
  deriving (Show, Eq)

instance ToJSON RagResult where
  toJSON r =
    object
      [ "id" .= rrId r
      , "at" .= rrAt r
      , "question" .= rrQuestion r
      , "provider" .= rrProvider r
      , "model" .= rrModel r
      , "strategy" .= rrStrategy r
      , "mode" .= rrMode r
      , "topK" .= rrTopK r
      , "maxTokens" .= rrMaxTokens r
      , "strict" .= rrStrict r
      , "retrievalMs" .= rrRetrievalMs r
      , "hits" .= rrHits r
      , "context" .= rrContext r
      , "answer" .= rrAnswer r
      , "attempts" .= rrAttempts r
      , "retries" .= rrRetries r
      , "validationErrors" .= rrValidationErrors r
      , "latencyMs" .= rrLatencyMs r
      , "modelMs" .= rrModelMs r
      , "tokPerSec" .= tokPerSec r
      , "promptTokens" .= rrPromptTokens r
      , "completionTokens" .= rrCompletionTokens r
      , "finishReason" .= rrFinishReason r
      , "error" .= rrError r
      , "apiLogIds" .= rrApiLogIds r
      ]
    where
      tokPerSec :: RagResult -> Double
      tokPerSec x
        | rrModelMs x <= 0 = 0
        | otherwise = fromIntegral (rrCompletionTokens x) * 1000 / fromIntegral (rrModelMs x)

-- Day 29 ----------------------------------------------------------------------

data VariantGroup = GroupBase | GroupQuant | GroupSize | GroupContext | GroupPrompt
  deriving (Show, Eq)

groupLabel :: VariantGroup -> Text
groupLabel GroupBase = "базовая"
groupLabel GroupQuant = "квантование"
groupLabel GroupSize = "размер модели"
groupLabel GroupContext = "контекст"
groupLabel GroupPrompt = "prompt-шаблон"

instance ToJSON VariantGroup where
  toJSON = String . groupLabel

-- | One configuration in the comparison matrix. A plan is built from the
-- installed LM Studio variants, so unavailable rows are visible but skipped.
data VariantPlan = VariantPlan
  { vpKey :: Text
  , vpLabel :: Text
  , vpGroup :: VariantGroup
  , vpModel :: Text
  , vpModelKey :: Text
  , vpModelPath :: Text
  , vpModelDisplay :: Text
  , vpQuant :: Text
  , vpCtx :: Int
  , vpTemplate :: Text
  , vpTemplateLabel :: Text
  , vpSizeBytes :: Integer
  , vpAvailable :: Bool
  , vpNote :: Text
  }
  deriving (Show, Eq)

instance ToJSON VariantPlan where
  toJSON p =
    object
      [ "key" .= vpKey p
      , "label" .= vpLabel p
      , "group" .= vpGroup p
      , "model" .= vpModel p
      , "modelKey" .= vpModelKey p
      , "modelPath" .= vpModelPath p
      , "modelDisplay" .= vpModelDisplay p
      , "quant" .= vpQuant p
      , "ctx" .= vpCtx p
      , "template" .= vpTemplate p
      , "templateLabel" .= vpTemplateLabel p
      , "sizeBytes" .= vpSizeBytes p
      , "available" .= vpAvailable p
      , "note" .= vpNote p
      ]

data BenchRequest = BenchRequest
  { brProfile :: Text
  , brQuestions :: Int
  , brMaxTokens :: Int
  , brTopK :: Int
  , brGpu :: Text
  , brRamBudgetMb :: Int
  , brSelected :: [Text]
  }
  deriving (Show)

instance FromJSON BenchRequest where
  parseJSON = withObject "BenchRequest" $ \o ->
    BenchRequest
      <$> o .:? "profile" .!= "full"
      <*> o .:? "questions" .!= 10
      <*> o .:? "maxTokens" .!= 220
      <*> o .:? "topK" .!= 5
      <*> o .:? "gpu" .!= "max"
      <*> o .:? "ramBudgetMb" .!= 8192
      <*> o .:? "selected" .!= []

data QRow = QRow
  { qrId :: Int
  , qrQuestion :: Text
  , qrCategory :: Text
  , qrTrap :: Bool
  , qrCorrect :: Bool
  , qrHallucination :: Bool
  , qrRefusal :: Bool
  , qrMatched :: [Text]
  , qrExpected :: Text
  , qrAnswer :: Text
  , qrPromptTokens :: Int
  , qrCompletionTokens :: Int
  , qrReasoningTokens :: Int
  , qrTtftMs :: Int
  , qrTotalMs :: Int
  , qrTokPerSec :: Double
  , qrContextChunks :: Int
  , qrContextTokens :: Int
  , qrContextChars :: Int
  , qrError :: Maybe Text
  }
  deriving (Show)

instance ToJSON QRow where
  toJSON r =
    object
      [ "id" .= qrId r
      , "question" .= qrQuestion r
      , "category" .= qrCategory r
      , "trap" .= qrTrap r
      , "correct" .= qrCorrect r
      , "hallucination" .= qrHallucination r
      , "refusal" .= qrRefusal r
      , "matched" .= qrMatched r
      , "expected" .= qrExpected r
      , "answer" .= qrAnswer r
      , "promptTokens" .= qrPromptTokens r
      , "completionTokens" .= qrCompletionTokens r
      , "reasoningTokens" .= qrReasoningTokens r
      , "ttftMs" .= qrTtftMs r
      , "totalMs" .= qrTotalMs r
      , "tokPerSec" .= qrTokPerSec r
      , "contextChunks" .= qrContextChunks r
      , "contextTokens" .= qrContextTokens r
      , "contextChars" .= qrContextChars r
      , "error" .= qrError r
      ]

data QSummary = QSummary
  { qsCorrect :: Int
  , qsQuestions :: Int
  , qsTraps :: Int
  , qsTrapsCorrect :: Int
  , qsHallucinations :: Int
  , qsRefusals :: Int
  , qsErrors :: Int
  , qsAvgTtftMs :: Double
  , qsAvgTokPerSec :: Double
  , qsAvgPromptTokens :: Double
  , qsAvgCompletionTokens :: Double
  , qsAvgLatencyMs :: Double
  }
  deriving (Show)

emptyQSummary :: QSummary
emptyQSummary = QSummary 0 0 0 0 0 0 0 0 0 0 0 0

instance ToJSON QSummary where
  toJSON s =
    object
      [ "correct" .= qsCorrect s
      , "questions" .= qsQuestions s
      , "traps" .= qsTraps s
      , "trapsCorrect" .= qsTrapsCorrect s
      , "hallucinations" .= qsHallucinations s
      , "refusals" .= qsRefusals s
      , "errors" .= qsErrors s
      , "avgTtftMs" .= qsAvgTtftMs s
      , "avgTokPerSec" .= qsAvgTokPerSec s
      , "avgPromptTokens" .= qsAvgPromptTokens s
      , "avgCompletionTokens" .= qsAvgCompletionTokens s
      , "avgLatencyMs" .= qsAvgLatencyMs s
      ]

data VariantResult = VariantResult
  { vrKey :: Text
  , vrPlan :: VariantPlan
  , vrStatus :: Text
  , vrLoadMs :: Int
  , vrRunMs :: Int
  , vrBaselineRamMb :: Int
  , vrRamPeakMb :: Int
  , vrRamDeltaMb :: Int
  , vrBaselineVramMb :: Int
  , vrVramPeakMb :: Int
  , vrVramDeltaMb :: Int
  , vrSummary :: QSummary
  , vrRows :: [QRow]
  , vrError :: Maybe Text
  }
  deriving (Show)

emptyVariantResult :: VariantPlan -> VariantResult
emptyVariantResult p =
  VariantResult
    { vrKey = vpKey p
    , vrPlan = p
    , vrStatus = "pending"
    , vrLoadMs = 0
    , vrRunMs = 0
    , vrBaselineRamMb = 0
    , vrRamPeakMb = 0
    , vrRamDeltaMb = 0
    , vrBaselineVramMb = 0
    , vrVramPeakMb = 0
    , vrVramDeltaMb = 0
    , vrSummary = emptyQSummary
    , vrRows = []
    , vrError = Nothing
    }

instance ToJSON VariantResult where
  toJSON v =
    object
      [ "key" .= vrKey v
      , "plan" .= vrPlan v
      , "status" .= vrStatus v
      , "loadMs" .= vrLoadMs v
      , "runMs" .= vrRunMs v
      , "baselineRamMb" .= vrBaselineRamMb v
      , "ramPeakMb" .= vrRamPeakMb v
      , "ramDeltaMb" .= vrRamDeltaMb v
      , "baselineVramMb" .= vrBaselineVramMb v
      , "vramPeakMb" .= vrVramPeakMb v
      , "vramDeltaMb" .= vrVramDeltaMb v
      , "summary" .= vrSummary v
      , "rows" .= vrRows v
      , "error" .= vrError v
      ]

data Recommendation = Recommendation
  { recKey :: Text
  , recLabel :: Text
  , recCorrect :: Int
  , recQuestions :: Int
  , recRamMb :: Int
  , recTokPerSec :: Double
  , recTtftMs :: Double
  , recWhy :: Text
  , recRule :: Text
  }
  deriving (Show)

instance ToJSON Recommendation where
  toJSON r =
    object
      [ "key" .= recKey r
      , "label" .= recLabel r
      , "correct" .= recCorrect r
      , "questions" .= recQuestions r
      , "ramMb" .= recRamMb r
      , "tokPerSec" .= recTokPerSec r
      , "ttftMs" .= recTtftMs r
      , "why" .= recWhy r
      , "rule" .= recRule r
      ]

data Comparison = Comparison
  { cpTitle :: Text
  , cpDetail :: Text
  , cpTone :: Text
  }
  deriving (Show)

instance ToJSON Comparison where
  toJSON c =
    object
      [ "title" .= cpTitle c
      , "detail" .= cpDetail c
      , "tone" .= cpTone c
      ]

data BenchReport = BenchReport
  { bpId :: Text
  , bpAt :: UTCTime
  , bpProfile :: Text
  , bpQuestions :: Int
  , bpRamBudgetMb :: Int
  , bpBaseModel :: Text
  , bpLargeModel :: Text
  , bpHardware :: Hardware
  , bpIndex :: IndexSummary
  , bpPlan :: [VariantPlan]
  , bpVariants :: [VariantResult]
  , bpRecommendation :: Maybe Recommendation
  , bpComparisons :: [Comparison]
  , bpNotes :: [Text]
  }
  deriving (Show)

instance ToJSON BenchReport where
  toJSON r =
    object
      [ "id" .= bpId r
      , "at" .= bpAt r
      , "profile" .= bpProfile r
      , "questions" .= bpQuestions r
      , "ramBudgetMb" .= bpRamBudgetMb r
      , "baseModel" .= bpBaseModel r
      , "largeModel" .= bpLargeModel r
      , "hardware" .= bpHardware r
      , "index" .= bpIndex r
      , "plan" .= bpPlan r
      , "variants" .= bpVariants r
      , "recommendation" .= bpRecommendation r
      , "comparisons" .= bpComparisons r
      , "notes" .= bpNotes r
      ]

data BenchState = BenchState
  { bsStatus :: Text
  , bsPhase :: Text
  , bsProgress :: Int
  , bsTotal :: Int
  , bsMessage :: Text
  , bsVariantKey :: Text
  , bsVariantLabel :: Text
  , bsQuestionId :: Int
  , bsQuestion :: Text
  , bsLiveAnswer :: Text
  , bsLiveTtftMs :: Int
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
      , "phase" .= bsPhase s
      , "progress" .= bsProgress s
      , "total" .= bsTotal s
      , "message" .= bsMessage s
      , "variantKey" .= bsVariantKey s
      , "variantLabel" .= bsVariantLabel s
      , "questionId" .= bsQuestionId s
      , "question" .= bsQuestion s
      , "liveAnswer" .= bsLiveAnswer s
      , "liveTtftMs" .= bsLiveTtftMs s
      , "report" .= bsReport s
      , "error" .= bsError s
      , "started" .= bsStarted s
      , "finished" .= bsFinished s
      ]

idleBenchState :: BenchState
idleBenchState =
  BenchState
    { bsStatus = "idle"
    , bsPhase = "idle"
    , bsProgress = 0
    , bsTotal = 0
    , bsMessage = "готов к запуску"
    , bsVariantKey = ""
    , bsVariantLabel = ""
    , bsQuestionId = 0
    , bsQuestion = ""
    , bsLiveAnswer = ""
    , bsLiveTtftMs = 0
    , bsReport = Nothing
    , bsError = Nothing
    , bsStarted = Nothing
    , bsFinished = Nothing
    }
