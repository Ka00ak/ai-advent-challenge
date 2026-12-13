{-# LANGUAGE OverloadedStrings #-}

module Day27.Store
  ( Store
  , newStore
  , addResult
  , listResults
  , clearResults
  , resultsCsv
  ) where

import Control.Concurrent.STM
import Control.Exception (SomeException, try)
import Data.Aeson
import qualified Data.ByteString.Lazy as BL
import Data.List (sortOn)
import Data.Ord (Down (..))
import Data.Text (Text)
import qualified Data.Text as T
import Data.Time (UTCTime, defaultTimeLocale, formatTime)
import Day27.Types
import System.Directory (createDirectoryIfMissing, doesFileExist, renameFile)
import System.FilePath (takeDirectory)

data Store = Store
  { stPath :: FilePath
  , stItems :: TVar [RunResult]
  }

newStore :: FilePath -> IO Store
newStore path = do
  createDirectoryIfMissing True (takeDirectory path)
  exists <- doesFileExist path
  items <-
    if not exists
      then pure []
      else do
        r <- try (BL.readFile path) :: IO (Either SomeException BL.ByteString)
        pure $ case r of
          Left _ -> []
          Right bs -> either (const []) id (eitherDecode bs)
  tv <- newTVarIO items
  pure (Store path tv)

persist :: Store -> IO ()
persist st = do
  xs <- readTVarIO (stItems st)
  let tmp = stPath st <> ".tmp"
  BL.writeFile tmp (encode xs)
  renameFile tmp (stPath st)

addResult :: Store -> RunResult -> IO ()
addResult st r = do
  atomically $ modifyTVar' (stItems st) (r :)
  persist st

listResults :: Store -> IO [RunResult]
listResults st = sortOn (Down . rrAt) <$> readTVarIO (stItems st)

clearResults :: Store -> IO ()
clearResults st = do
  atomically $ writeTVar (stItems st) []
  persist st

csvEscape :: Text -> Text
csvEscape t =
  let escaped = T.replace "\"" "\"\"" t
   in if T.any (`elem` [',', '"', '\n', '\r']) escaped
        then "\"" <> escaped <> "\""
        else escaped

csvTime :: UTCTime -> Text
csvTime = T.pack . formatTime defaultTimeLocale "%Y-%m-%d %H:%M:%S"

resultsCsv :: [RunResult] -> Text
resultsCsv rows =
  T.unlines (header : map row rows)
  where
    header =
      T.intercalate
        ","
        [ "time"
        , "kind"
        , "model"
        , "quant"
        , "ctx"
        , "gpu"
        , "prompt"
        , "prompt_tokens"
        , "completion_tokens"
        , "reasoning_tokens"
        , "ttft_ms"
        , "total_ms"
        , "tok_per_sec"
        , "vram_peak_mb"
        , "ram_peak_mb"
        , "load_ms"
        , "note"
        , "error"
        ]
    row r =
      T.intercalate
        ","
        ( map
            csvEscape
            [ csvTime (rrAt r)
            , rrKind r
            , rrModel r
            , rrQuant r
            , T.pack (show (rrCtx r))
            , rrGpu r
            , rrPromptName r
            , T.pack (show (rrPromptTokens r))
            , T.pack (show (rrCompletionTokens r))
            , T.pack (show (rrReasoningTokens r))
            , T.pack (show (rrTtftMs r))
            , T.pack (show (rrTotalMs r))
            , T.pack (show (rrTokPerSec r))
            , T.pack (show (rrVramPeakMb r))
            , T.pack (show (rrRamPeakMb r))
            , T.pack (show (rrLoadMs r))
            , rrNote r
            , maybe "" id (rrError r)
            ]
        )
