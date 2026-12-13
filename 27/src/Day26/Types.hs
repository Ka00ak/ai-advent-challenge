{-# LANGUAGE OverloadedStrings #-}

module Day26.Types
  ( ModelInfo (..)
  , LoadInfo (..)
  , RunResult (..)
  , Hardware (..)
  , GpuPaths (..)
  , maxHardware
  , pct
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
  deriving (Show)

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

-- | Result of one @lms load@ invocation.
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

-- | One measured request / sweep point / boundary attempt.
data RunResult = RunResult
  { rrId :: Text
  , rrAt :: UTCTime
  , rrKind :: Text
  , rrModel :: Text
  , rrQuant :: Text
  , rrCtx :: Int
  , rrGpu :: Text
  , rrPromptName :: Text
  , rrPromptTokens :: Int
  , rrCompletionTokens :: Int
  , rrReasoningTokens :: Int
  , rrTtftMs :: Int
  , rrTotalMs :: Int
  , rrTokPerSec :: Double
  , rrVramPeakMb :: Int
  , rrRamPeakMb :: Int
  , rrLoadMs :: Int
  , rrNote :: Text
  , rrError :: Maybe Text
  }
  deriving (Show)

instance ToJSON RunResult where
  toJSON r =
    object
      [ "id" .= rrId r
      , "at" .= rrAt r
      , "kind" .= rrKind r
      , "model" .= rrModel r
      , "quant" .= rrQuant r
      , "ctx" .= rrCtx r
      , "gpu" .= rrGpu r
      , "promptName" .= rrPromptName r
      , "promptTokens" .= rrPromptTokens r
      , "completionTokens" .= rrCompletionTokens r
      , "reasoningTokens" .= rrReasoningTokens r
      , "ttftMs" .= rrTtftMs r
      , "totalMs" .= rrTotalMs r
      , "tokPerSec" .= rrTokPerSec r
      , "vramPeakMb" .= rrVramPeakMb r
      , "ramPeakMb" .= rrRamPeakMb r
      , "loadMs" .= rrLoadMs r
      , "note" .= rrNote r
      , "error" .= rrError r
      ]

instance FromJSON RunResult where
  parseJSON = withObject "RunResult" $ \o ->
    RunResult
      <$> o .: "id"
      <*> o .: "at"
      <*> o .: "kind"
      <*> o .: "model"
      <*> o .: "quant"
      <*> o .: "ctx"
      <*> o .: "gpu"
      <*> o .: "promptName"
      <*> o .: "promptTokens"
      <*> o .: "completionTokens"
      <*> o .:? "reasoningTokens" .!= 0
      <*> o .: "ttftMs"
      <*> o .: "totalMs"
      <*> o .: "tokPerSec"
      <*> o .: "vramPeakMb"
      <*> o .: "ramPeakMb"
      <*> o .:? "loadMs" .!= 0
      <*> o .:? "note" .!= ""
      <*> o .:? "error"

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
