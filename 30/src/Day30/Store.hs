{-# LANGUAGE OverloadedStrings #-}

module Day30.Store
  ( saveReport
  , loadReportValue
  , loadLastReports
  , reportToCSV
  ) where

import Data.Aeson
import qualified Data.ByteString.Lazy as BL
import Data.Text (Text)
import qualified Data.Text as T
import Data.Text.Encoding (encodeUtf8)
import Day30.Types
import System.Directory (createDirectoryIfMissing, doesFileExist, renameFile)
import System.FilePath ((</>))

saveReport :: FilePath -> Report -> IO ()
saveReport dir report = do
  createDirectoryIfMissing True dir
  let suffix = T.unpack (rpMode report)
      jsonPath = dir </> ("day30-" <> suffix <> "-report.json")
      csvPath = dir </> ("day30-" <> suffix <> "-tasks.csv")
  writeAtomic jsonPath (encode report)
  writeAtomic (dir </> "day30-report.json") (encode report)
  writeAtomic csvPath (BL.fromStrict (encodeUtf8 (reportToCSV report)))

writeAtomic :: FilePath -> BL.ByteString -> IO ()
writeAtomic path bytes = do
  let tmp = path <> ".tmp"
  BL.writeFile tmp bytes
  renameFile tmp path

loadReportValue :: FilePath -> Text -> IO (Maybe Value)
loadReportValue dir mode = do
  let p = dir </> ("day30-" <> T.unpack mode <> "-report.json")
  exists <- doesFileExist p
  if not exists
    then pure Nothing
    else do
      r <- BL.readFile p
      pure (either (const Nothing) Just (eitherDecode r))

loadLastReports :: FilePath -> IO (Maybe Value, Maybe Value)
loadLastReports dir = do
  on <- loadReportValue dir "online"
  off <- loadReportValue dir "offline"
  case (on, off) of
    (Nothing, Nothing) -> do
      only <- loadReportValue dir "report"
      pure (only, Nothing)
    _ -> pure (on, off)

reportToCSV :: Report -> Text
reportToCSV report =
  T.intercalate "\n" (header : map row (rpTasks report)) <> "\n"
  where
    header =
      T.intercalate
        ","
        [ "id"
        , "title"
        , "category"
        , "private"
        , "sensitive"
        , "rule"
        , "cloud_allowed"
        , "local_http_ok"
        , "local_passed"
        , "local_checks"
        , "local_prompt_tokens"
        , "local_completion_tokens"
        , "local_ms"
        , "cloud_called"
        , "cloud_http_ok"
        , "cloud_passed"
        , "cloud_prompt_tokens"
        , "cloud_completion_tokens"
        , "cloud_ms"
        , "final_provider"
        , "outcome"
        , "final_passed"
        , "cost_usd"
        , "left_bytes"
        , "total_ms"
        , "note"
        ]
    row r =
      T.intercalate
        ","
        [ csvInt (trTaskId r)
        , csvText (trTitle r)
        , csvText (trCategory r)
        , csvBool (trPrivate r)
        , csvText (T.intercalate ";" (trSensitive r))
        , csvText (dRule (trDecision r))
        , csvBool (dCloudAllowed (trDecision r))
        , csvMaybeBool (aOk <$> trLocal r)
        , csvMaybeBool (aPassed <$> trLocal r)
        , csvText (checksText (trLocal r))
        , csvMaybeInt (aPromptTokens <$> trLocal r)
        , csvMaybeInt (aCompletionTokens <$> trLocal r)
        , csvMaybeInt (aLatencyMs <$> trLocal r)
        , csvBool (maybe False (const True) (trCloud r))
        , csvMaybeBool (aOk <$> trCloud r)
        , csvMaybeBool (aPassed <$> trCloud r)
        , csvMaybeInt (aPromptTokens <$> trCloud r)
        , csvMaybeInt (aCompletionTokens <$> trCloud r)
        , csvMaybeInt (aLatencyMs <$> trCloud r)
        , csvText (trFinalProvider r)
        , csvText (trOutcome r)
        , csvBool (trFinalPassed r)
        , T.pack (show (trCostUsd r))
        , csvInt (trLeftBytes r)
        , csvInt (trTotalMs r)
        , csvText (trNote r)
        ]
    checksText Nothing = ""
    checksText (Just a) =
      T.intercalate " | " [ckName c <> "=" <> (if ckOk c then "ok" else "fail") | c <- aChecks a]

csvText :: Text -> Text
csvText t = "\"" <> T.replace "\"" "\"\"" t <> "\""

csvInt :: Int -> Text
csvInt = T.pack . show

csvBool :: Bool -> Text
csvBool b = if b then "true" else "false"

csvMaybeInt :: Maybe Int -> Text
csvMaybeInt = maybe "" csvInt

csvMaybeBool :: Maybe Bool -> Text
csvMaybeBool = maybe "" csvBool
