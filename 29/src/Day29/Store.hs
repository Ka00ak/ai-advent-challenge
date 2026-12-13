{-# LANGUAGE OverloadedStrings #-}

module Day29.Store
  ( saveReport
  , summaryCsv
  , questionsCsv
  ) where

import Data.Aeson (encode)
import qualified Data.ByteString.Lazy as BL
import Data.Text (Text)
import qualified Data.Text as T
import qualified Data.Text.IO as TIO
import Day29.Types
import System.Directory (createDirectoryIfMissing)
import System.FilePath ((</>))

saveReport :: FilePath -> BenchReport -> IO ()
saveReport dir rep = do
  createDirectoryIfMissing True dir
  BL.writeFile (dir </> "day29-bench.json") (encode rep)
  TIO.writeFile (dir </> "day29-summary.csv") (summaryCsv rep)
  TIO.writeFile (dir </> "day29-questions.csv") (questionsCsv rep)

csvEscape :: Text -> Text
csvEscape t =
  let escaped = T.replace "\"" "\"\"" t
   in if T.any (`elem` [',', '"', '\n', '\r']) escaped
        then "\"" <> escaped <> "\""
        else escaped

summaryCsv :: BenchReport -> Text
summaryCsv rep =
  T.unlines (header : map row (bpVariants rep))
  where
    header =
      T.intercalate
        ","
        [ "variant"
        , "group"
        , "model"
        , "quant"
        , "ctx"
        , "template"
        , "status"
        , "correct"
        , "questions"
        , "traps_correct"
        , "traps"
        , "hallucinations"
        , "ram_delta_mb"
        , "ram_peak_mb"
        , "vram_delta_mb"
        , "vram_peak_mb"
        , "load_ms"
        , "run_ms"
        , "avg_ttft_ms"
        , "avg_tok_per_sec"
        , "avg_prompt_tokens"
        , "avg_completion_tokens"
        , "error"
        ]
    row v =
      T.intercalate
        ","
        ( map
            csvEscape
            [ vpLabel (vrPlan v)
            , groupLabel (vpGroup (vrPlan v))
            , vpModelKey (vrPlan v)
            , vpQuant (vrPlan v)
            , T.pack (show (vpCtx (vrPlan v)))
            , vpTemplate (vrPlan v)
            , vrStatus v
            , T.pack (show (qsCorrect (vrSummary v)))
            , T.pack (show (qsQuestions (vrSummary v)))
            , T.pack (show (qsTrapsCorrect (vrSummary v)))
            , T.pack (show (qsTraps (vrSummary v)))
            , T.pack (show (qsHallucinations (vrSummary v)))
            , T.pack (show (vrRamDeltaMb v))
            , T.pack (show (vrRamPeakMb v))
            , T.pack (show (vrVramDeltaMb v))
            , T.pack (show (vrVramPeakMb v))
            , T.pack (show (vrLoadMs v))
            , T.pack (show (vrRunMs v))
            , T.pack (show (round (qsAvgTtftMs (vrSummary v)) :: Int))
            , T.pack (show (round (qsAvgTokPerSec (vrSummary v)) :: Int))
            , T.pack (show (round (qsAvgPromptTokens (vrSummary v)) :: Int))
            , T.pack (show (round (qsAvgCompletionTokens (vrSummary v)) :: Int))
            , maybe "" id (vrError v)
            ]
        )

questionsCsv :: BenchReport -> Text
questionsCsv rep =
  T.unlines (header : concatMap rows (bpVariants rep))
  where
    header =
      T.intercalate
        ","
        [ "variant"
        , "question_id"
        , "trap"
        , "correct"
        , "hallucination"
        , "refusal"
        , "matched"
        , "ttft_ms"
        , "total_ms"
        , "tok_per_sec"
        , "prompt_tokens"
        , "completion_tokens"
        , "context_chunks"
        , "context_tokens"
        , "answer"
        , "error"
        ]
    rows v =
      [ T.intercalate
          ","
          ( map
              csvEscape
              [ vpLabel (vrPlan v)
              , T.pack (show (qrId r))
              , boolText (qrTrap r)
              , boolText (qrCorrect r)
              , boolText (qrHallucination r)
              , boolText (qrRefusal r)
              , T.intercalate "|" (qrMatched r)
              , T.pack (show (qrTtftMs r))
              , T.pack (show (qrTotalMs r))
              , T.pack (show (round (qrTokPerSec r) :: Int))
              , T.pack (show (qrPromptTokens r))
              , T.pack (show (qrCompletionTokens r))
              , T.pack (show (qrContextChunks r))
              , T.pack (show (qrContextTokens r))
              , T.replace "\n" " " (qrAnswer r)
              , maybe "" id (qrError r)
              ]
          )
      | r <- vrRows v
      ]
    boolText True = "yes"
    boolText False = "no"
