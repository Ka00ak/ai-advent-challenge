{-# LANGUAGE OverloadedStrings #-}

module Day28.Types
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
  ) where

import Data.Aeson
import Data.Text (Text)
import Data.Time (UTCTime)

-- | One model known to LM Studio, enriched with the current runtime state.
data ModelInfo = ModelInfo
  { mKey :: Text
  , mDisplay :: Text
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
