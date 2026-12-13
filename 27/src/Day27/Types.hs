{-# LANGUAGE OverloadedStrings #-}

module Day27.Types
  ( ModelInfo (..)
  , LoadInfo (..)
  , Hardware (..)
  , GpuPaths (..)
  , ChatMessage (..)
  , ChatMeta (..)
  , ChatTurn (..)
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

-- | One persisted chat message.
data ChatMessage = ChatMessage
  { msgId :: Text
  , msgRole :: Text
  , msgContent :: Text
  , msgReasoning :: Text
  , msgAt :: UTCTime
  , msgStatus :: Text
  , msgError :: Maybe Text
  , msgMeta :: Maybe ChatMeta
  }
  deriving (Show, Eq)

instance ToJSON ChatMessage where
  toJSON m =
    object
      [ "id" .= msgId m
      , "role" .= msgRole m
      , "content" .= msgContent m
      , "reasoning" .= msgReasoning m
      , "at" .= msgAt m
      , "status" .= msgStatus m
      , "error" .= msgError m
      , "meta" .= msgMeta m
      ]

instance FromJSON ChatMessage where
  parseJSON = withObject "ChatMessage" $ \o ->
    ChatMessage
      <$> o .: "id"
      <*> o .: "role"
      <*> o .:? "content" .!= ""
      <*> o .:? "reasoning" .!= ""
      <*> o .: "at"
      <*> o .:? "status" .!= "done"
      <*> o .:? "error"
      <*> o .:? "meta"

data ChatMeta = ChatMeta
  { metaModel :: Text
  , metaCtx :: Int
  , metaTtftMs :: Int
  , metaTotalMs :: Int
  , metaTokPerSec :: Double
  , metaPromptTokens :: Int
  , metaCompletionTokens :: Int
  , metaLoadMs :: Int
  , metaNote :: Text
  }
  deriving (Show, Eq)

instance ToJSON ChatMeta where
  toJSON m =
    object
      [ "model" .= metaModel m
      , "ctx" .= metaCtx m
      , "ttftMs" .= metaTtftMs m
      , "totalMs" .= metaTotalMs m
      , "tokPerSec" .= metaTokPerSec m
      , "promptTokens" .= metaPromptTokens m
      , "completionTokens" .= metaCompletionTokens m
      , "loadMs" .= metaLoadMs m
      , "note" .= metaNote m
      ]

instance FromJSON ChatMeta where
  parseJSON = withObject "ChatMeta" $ \o ->
    ChatMeta
      <$> o .:? "model" .!= ""
      <*> o .:? "ctx" .!= 0
      <*> o .:? "ttftMs" .!= 0
      <*> o .:? "totalMs" .!= 0
      <*> o .:? "tokPerSec" .!= 0
      <*> o .:? "promptTokens" .!= 0
      <*> o .:? "completionTokens" .!= 0
      <*> o .:? "loadMs" .!= 0
      <*> o .:? "note" .!= ""

data ChatTurn = ChatTurn
  { turnRole :: Text
  , turnContent :: Text
  }
  deriving (Show)

instance ToJSON ChatTurn where
  toJSON t = object ["role" .= turnRole t, "content" .= turnContent t]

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
