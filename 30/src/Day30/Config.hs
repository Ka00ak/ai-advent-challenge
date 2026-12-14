{-# LANGUAGE OverloadedStrings #-}

module Day30.Config
  ( Config (..)
  , loadConfig
  ) where

import Data.Maybe (fromMaybe)
import Data.Text (Text)
import qualified Data.Text as T
import System.Directory (getHomeDirectory)
import System.Environment (lookupEnv)
import Text.Read (readMaybe)

data Config = Config
  { cfgLmUrl :: Text
  , cfgLmsBin :: FilePath
  , cfgPort :: Int
  , cfgWebDir :: FilePath
  , cfgResultsDir :: FilePath
  , cfgLocalModelKey :: Text
  , cfgLocalApiModel :: Text
  , cfgLocalCtx :: Int
  , cfgLocalMaxTokens :: Int
  , cfgLocalLongChars :: Int
  , cfgCloudKey :: Maybe Text
  , cfgCloudBase :: Text
  , cfgCloudModel :: Text
  , cfgCloudMaxTokens :: Int
  , cfgCloudInputOverride :: Maybe Double
  , cfgCloudOutputOverride :: Maybe Double
  , cfgForceOffline :: Bool
  , cfgQuestions :: Int
  , cfgProbeSec :: Int
  }
  deriving (Show)

loadConfig :: IO Config
loadConfig = do
  home <- getHomeDirectory
  lmUrl <- envText "LMSTUDIO_URL" "http://127.0.0.1:1234"
  lmsBin <- fromMaybe (home <> "/.lmstudio/bin/lms") <$> lookupEnv "LMS_BIN"
  port <- envInt "DAY30_PORT" 8300
  resultsDir <- envString "DAY30_RESULTS_DIR" "results"
  localKey <- envText "DAY30_LOCAL_MODEL" "qwen3-1.7b-k@q6_k"
  localApi <- envText "DAY30_LOCAL_API_MODEL" "day30-local"
  localCtx <- envInt "DAY30_LOCAL_CTX" 4096
  localMax <- envInt "DAY30_LOCAL_MAX_TOKENS" 280
  longChars <- envInt "DAY30_LOCAL_LONG_CHARS" 9000
  cloudKey <- cleanEnv <$> lookupEnv "DEEPSEEK_API_KEY"
  cloudBase <- envText "DEEPSEEK_BASE_URL" "https://api.deepseek.com"
  cloudModel <- envText "DEEPSEEK_MODEL" "deepseek-flash"
  cloudMax <- envInt "DAY30_CLOUD_MAX_TOKENS" 400
  inRate <- envDouble "DAY30_CLOUD_INPUT_PER_M"
  outRate <- envDouble "DAY30_CLOUD_OUTPUT_PER_M"
  forced <- envBool "DAY30_FORCE_OFFLINE" False
  questions <- envInt "DAY30_QUESTIONS" 20
  probe <- envInt "DAY30_PROBE_SEC" 15
  pure
    Config
      { cfgLmUrl = lmUrl
      , cfgLmsBin = lmsBin
      , cfgPort = port
      , cfgWebDir = "web"
      , cfgResultsDir = resultsDir
      , cfgLocalModelKey = localKey
      , cfgLocalApiModel = localApi
      , cfgLocalCtx = localCtx
      , cfgLocalMaxTokens = localMax
      , cfgLocalLongChars = longChars
      , cfgCloudKey = cloudKey
      , cfgCloudBase = cloudBase
      , cfgCloudModel = cloudModel
      , cfgCloudMaxTokens = cloudMax
      , cfgCloudInputOverride = inRate
      , cfgCloudOutputOverride = outRate
      , cfgForceOffline = forced
      , cfgQuestions = questions
      , cfgProbeSec = probe
      }

envString :: String -> String -> IO String
envString name def = fromMaybe def <$> lookupEnv name

envText :: String -> Text -> IO Text
envText name def = maybe def T.strip . cleanEnv <$> lookupEnv name

envInt :: String -> Int -> IO Int
envInt name def = maybe def id . (>>= readMaybe) <$> lookupEnv name

envDouble :: String -> IO (Maybe Double)
envDouble name = fmap (>>= readMaybe) (lookupEnv name)

envBool :: String -> Bool -> IO Bool
envBool name def = do
  v <- lookupEnv name
  pure $ case fmap (T.toLower . T.pack) v of
    Just x | x `elem` ["1", "true", "yes", "on"] -> True
    Just x | x `elem` ["0", "false", "no", "off"] -> False
    _ -> def

cleanEnv :: Maybe String -> Maybe Text
cleanEnv Nothing = Nothing
cleanEnv (Just s)
  | T.null (T.strip (T.pack s)) = Nothing
  | otherwise = Just (T.strip (T.pack s))
