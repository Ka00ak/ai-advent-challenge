{-# LANGUAGE OverloadedStrings #-}

module Day27.Process
  ( runCmd
  , runCmdTimeout
  , stripAnsi
  , cleanLog
  , parseLoadedMs
  , tshow
  ) where

import Control.Concurrent.Async (async, wait)
import Control.Exception (SomeException, try)
import Control.Monad (void)
import Data.Char (isAlpha, isDigit)
import Data.List (foldl')
import Data.Text (Text)
import qualified Data.Text as T
import qualified Data.Text.IO as TIO
import System.Exit (ExitCode (..))
import System.IO (Handle, hClose, hSetEncoding, utf8)
import System.Process
import System.Timeout (timeout)
import Text.Read (readMaybe)

tshow :: Show a => a -> Text
tshow = T.pack . show

-- | Run a command with a hard timeout. The @lms@ CLI may decide to ask
-- questions on stdin when a model is unknown, so every call is bounded and
-- stdin is closed.
runCmd :: FilePath -> [String] -> IO (ExitCode, Text, Text)
runCmd cmd args = do
  (ec, out, err) <- runCmdTimeout 600 cmd args
  pure (ec, cleanLog out, cleanLog err)

runCmdTimeout :: Int -> FilePath -> [String] -> IO (ExitCode, Text, Text)
runCmdTimeout secs cmd args = do
  r <-
    try (act) ::
      IO (Either SomeException (ExitCode, Text, Text))
  case r of
    Left e ->
      pure
        ( ExitFailure 127
        , ""
        , "cannot run " <> T.pack cmd <> ": " <> T.pack (show e)
        )
    Right x -> pure x
  where
    act = do
      (_, mout, merr, ph) <-
        createProcess
          (proc cmd args)
            { std_in = NoStream
            , std_out = CreatePipe
            , std_err = CreatePipe
            }
      outA <- async (readHandle mout)
      errA <- async (readHandle merr)
      mec <- timeout (secs * 1000000) (waitForProcess ph)
      case mec of
        Nothing -> do
          terminateProcess ph
          void $ waitForProcess ph
          o <- wait outA
          e <- wait errA
          pure
            ( ExitFailure 124
            , o
            , e <> "\n[timeout after " <> tshow secs <> "s]"
            )
        Just ec -> do
          o <- wait outA
          e <- wait errA
          pure (ec, o, e)
    readHandle :: Maybe Handle -> IO Text
    readHandle Nothing = pure ""
    readHandle (Just h) = do
      hSetEncoding h utf8
      t <- TIO.hGetContents h
      _ <- pure (T.length t)
      hClose h
      pure t

-- | Drop ANSI escape sequences (the @lms@ CLI paints spinners).
stripAnsi :: Text -> Text
stripAnsi = T.pack . go . T.unpack
  where
    go [] = []
    go ('\ESC' : '[' : xs) = go (drop 1 (dropWhile (not . isAlpha) xs))
    go ('\ESC' : _ : xs) = go xs
    go (c : xs) = c : go xs

-- | Turn CR-heavy progress output into a short, readable log tail.
cleanLog :: Text -> Text
cleanLog t =
  let withoutAnsi = stripAnsi t
      ls =
        filter keep $
          T.lines (T.replace "\r" "\n" withoutAnsi)
      interesting = filter isInteresting ls
      tailLines = lastN 8 ls
      merged = dedupe (tailLines <> interesting)
   in T.intercalate "\n" merged
  where
    keep l =
      not (T.null (T.strip l))
        && not ("Loading " `T.isPrefixOf` l)
    isInteresting l =
      any
        (`T.isInfixOf` l)
        [ "loaded successfully"
        , "GiB"
        , "Error"
        , "error"
        , "not found"
        , "failed"
        , "Unable"
        , "timeout"
        ]
    lastN n xs = drop (max 0 (length xs - n)) xs
    dedupe = foldl' (\acc x -> if x `elem` acc then acc else acc <> [x]) []

-- | @Model loaded successfully in 967.00ms.@ -> Just 967
parseLoadedMs :: Text -> Maybe Int
parseLoadedMs t =
  case T.breakOn "loaded successfully in " t of
    (_, rest)
      | T.null rest -> Nothing
      | otherwise ->
          let after = T.drop (T.length "loaded successfully in ") rest
              num = T.takeWhile (\c -> isDigit c || c == '.') after
              unit = T.drop (T.length num) after
           in case readMaybe (T.unpack num) :: Maybe Double of
                Nothing -> Nothing
                Just d
                  | "ms" `T.isPrefixOf` unit -> Just (round d)
                  | otherwise -> Just (round (d * 1000))
