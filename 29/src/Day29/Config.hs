{-# LANGUAGE OverloadedStrings #-}

module Day29.Config
  ( Config (..)
  , loadConfig
  , resolveIndexDir
  ) where

import Control.Monad (filterM)
import Data.Maybe (fromMaybe)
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
  , cfgResultsDir :: FilePath
  , cfgBaseModel :: Maybe Text
  , cfgLargeModel :: Maybe Text
  , cfgQuants :: [Text]
  , cfgContexts :: [Int]
  , cfgTemplates :: [Text]
  , cfgMaxTokens :: Int
  , cfgTopK :: Int
  , cfgRamBudgetMb :: Int
  , cfgQuestions :: Int
  , cfgAutoDownload :: Bool
  }
  deriving (Show)

loadConfig :: IO Config
loadConfig = do
  home <- getHomeDirectory
  lmUrl <- maybe "http://127.0.0.1:1234" T.pack <$> lookupEnv "LMSTUDIO_URL"
  lmsBin <- fromMaybe (home <> "/.lmstudio/bin/lms") <$> lookupEnv "LMS_BIN"
  portEnv <- lookupEnv "DAY29_PORT"
  indexDir <- resolveIndexDir
  resultsDir <- resolveResultsDir
  base <- cleanEnv <$> lookupEnv "DAY29_BASE_MODEL"
  large <- cleanEnv <$> lookupEnv "DAY29_LARGE_MODEL"
  quants <- splitList <$> lookupEnv "DAY29_QUANTS"
  ctxs <- mapMaybeRead <$> lookupEnv "DAY29_CTXS"
  tmpls <- splitList <$> lookupEnv "DAY29_TEMPLATES"
  maxTok <- lookupEnv "DAY29_MAX_TOKENS"
  topK <- lookupEnv "DAY29_TOP_K"
  budget <- lookupEnv "DAY29_RAM_BUDGET_MB"
  questions <- lookupEnv "DAY29_QUESTIONS"
  autoDl <- lookupEnv "DAY29_AUTO_DOWNLOAD"
  pure
    Config
      { cfgLmUrl = lmUrl
      , cfgLmsBin = lmsBin
      , cfgPort = fromMaybe 8290 (portEnv >>= readMaybe)
      , cfgWebDir = "web"
      , cfgIndexDir = indexDir
      , cfgResultsDir = resultsDir
      , cfgBaseModel = base
      , cfgLargeModel = large
      , cfgQuants = if null quants then ["Q4_K_M", "Q6_K", "Q8_0"] else quants
      , cfgContexts = if null ctxs then [2048, 4096, 8192] else ctxs
      , cfgTemplates = if null tmpls then ["plain", "strict", "fewshot", "concise"] else tmpls
      , cfgMaxTokens = fromMaybe 220 (maxTok >>= readMaybe)
      , cfgTopK = fromMaybe 5 (topK >>= readMaybe)
      , cfgRamBudgetMb = fromMaybe 8192 (budget >>= readMaybe)
      , cfgQuestions = fromMaybe 10 (questions >>= readMaybe)
      , cfgAutoDownload = maybe False ((`elem` ["1", "true", "yes"]) . T.toLower . T.pack) autoDl
      }

resolveIndexDir :: IO FilePath
resolveIndexDir = resolveExisting "DAY29_INDEX_DIR" ["../21/index", "21/index", "index"] "../21/index"

resolveResultsDir :: IO FilePath
resolveResultsDir = do
  explicit <- lookupEnv "DAY29_RESULTS_DIR"
  case explicit of
    Just p -> pure p
    Nothing -> pure "results"

resolveExisting :: String -> [FilePath] -> FilePath -> IO FilePath
resolveExisting var candidates fallback = do
  explicit <- lookupEnv var
  case explicit of
    Just p -> pure p
    Nothing -> do
      existing <- filterM doesDirectoryExist candidates
      pure $ case existing of
        (p : _) -> p
        [] -> fallback

cleanEnv :: Maybe String -> Maybe Text
cleanEnv Nothing = Nothing
cleanEnv (Just s)
  | T.null (T.strip (T.pack s)) = Nothing
  | otherwise = Just (T.strip (T.pack s))

splitList :: Maybe String -> [Text]
splitList Nothing = []
splitList (Just s) =
  [ x
  | part <- T.split (`elem` (",;" :: String)) (T.pack s)
  , let x = T.strip part
  , not (T.null x)
  ]

mapMaybeRead :: Maybe String -> [Int]
mapMaybeRead Nothing = []
mapMaybeRead (Just s) =
  [ n
  | part <- splitList (Just s)
  , Just n <- [readMaybe (T.unpack part)]
  ]
