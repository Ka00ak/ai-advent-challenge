{-# LANGUAGE OverloadedStrings #-}

module Day26.Config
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
  , cfgResultsFile :: FilePath
  , cfgWebDir :: FilePath
  }
  deriving (Show)

loadConfig :: IO Config
loadConfig = do
  home <- getHomeDirectory
  lmUrl <- maybe "http://127.0.0.1:1234" T.pack <$> lookupEnv "LMSTUDIO_URL"
  lmsBin <- fromMaybe (home <> "/.lmstudio/bin/lms") <$> lookupEnv "LMS_BIN"
  portEnv <- lookupEnv "DAY26_PORT"
  resultsEnv <- lookupEnv "DAY26_RESULTS"
  pure
    Config
      { cfgLmUrl = lmUrl
      , cfgLmsBin = lmsBin
      , cfgPort = fromMaybe 8260 (portEnv >>= readMaybe)
      , cfgResultsFile = fromMaybe "results/results.json" resultsEnv
      , cfgWebDir = "web"
      }
