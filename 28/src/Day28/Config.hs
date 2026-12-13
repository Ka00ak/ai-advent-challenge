{-# LANGUAGE OverloadedStrings #-}

module Day28.Config
  ( Config (..)
  , loadConfig
  , resolveIndexDir
  ) where

import Control.Monad (filterM)
import Data.Maybe (catMaybes, fromMaybe, listToMaybe)
import Data.Text (Text)
import qualified Data.Text as T
import System.Directory (doesDirectoryExist, getHomeDirectory)
import System.Environment (lookupEnv)
import Text.Read (readMaybe)

data Config = Config
  { cfgLmUrl :: Text
  , cfgLmsBin :: FilePath
  , cfgPort :: Int
  , cfgWebDir :: FilePath
  , cfgIndexDir :: FilePath
  , cfgCloudKey :: Maybe Text
  , cfgCloudBase :: Text
  , cfgCloudModel :: Text
  , cfgCloudName :: Text
  }
  deriving (Show)

loadConfig :: IO Config
loadConfig = do
  home <- getHomeDirectory
  lmUrl <- maybe "http://127.0.0.1:1234" T.pack <$> lookupEnv "LMSTUDIO_URL"
  lmsBin <- fromMaybe (home <> "/.lmstudio/bin/lms") <$> lookupEnv "LMS_BIN"
  portEnv <- lookupEnv "DAY28_PORT"
  indexDir <- resolveIndexDir
  key1 <- lookupEnv "DEEPSEEK_API_KEY"
  key2 <- lookupEnv "DAY28_CLOUD_KEY"
  base1 <- lookupEnv "DEEPSEEK_BASE_URL"
  base2 <- lookupEnv "DAY28_CLOUD_URL"
  model1 <- lookupEnv "DEEPSEEK_MODEL"
  model2 <- lookupEnv "DAY28_CLOUD_MODEL"
  pure
    Config
      { cfgLmUrl = lmUrl
      , cfgLmsBin = lmsBin
      , cfgPort = fromMaybe 8280 (portEnv >>= readMaybe)
      , cfgWebDir = "web"
      , cfgIndexDir = indexDir
      , cfgCloudKey = T.pack <$> choose [key2, key1]
      , cfgCloudBase = T.pack (fromMaybe "https://api.deepseek.com" (choose [base2, base1]))
      , cfgCloudModel = T.pack (fromMaybe "deepseek-chat" (choose [model2, model1]))
      , cfgCloudName = "DeepSeek"
      }
  where
    choose :: [Maybe String] -> Maybe String
    choose xs = listToMaybe (filter (not . null . T.unpack . T.strip . T.pack) (catMaybes xs))

-- | The index lives in Day 21. Support running from both the repository root
-- and the Day 28 directory.
resolveIndexDir :: IO FilePath
resolveIndexDir = do
  explicit <- lookupEnv "DAY28_INDEX_DIR"
  case explicit of
    Just p -> pure p
    Nothing -> do
      let candidates = ["../21/index", "21/index", "index"]
      existing <- filterM doesDirectoryExist candidates
      pure $ case existing of
        (p : _) -> p
        [] -> "../21/index"
