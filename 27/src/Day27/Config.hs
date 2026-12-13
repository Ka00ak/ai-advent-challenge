{-# LANGUAGE OverloadedStrings #-}

module Day27.Config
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
  , cfgChatFile :: FilePath
  , cfgWebDir :: FilePath
  }
  deriving (Show)

loadConfig :: IO Config
loadConfig = do
  home <- getHomeDirectory
  lmUrl <- maybe "http://127.0.0.1:1234" T.pack <$> lookupEnv "LMSTUDIO_URL"
  lmsBin <- fromMaybe (home <> "/.lmstudio/bin/lms") <$> lookupEnv "LMS_BIN"
  portEnv <- lookupEnv "DAY27_PORT"
  chatEnv <- lookupEnv "DAY27_CHAT"
  pure
    Config
      { cfgLmUrl = lmUrl
      , cfgLmsBin = lmsBin
      , cfgPort = fromMaybe 8270 (portEnv >>= readMaybe)
      , cfgChatFile = fromMaybe "data/chat.json" chatEnv
      , cfgWebDir = "web"
      }
