{-# LANGUAGE OverloadedStrings #-}

module Day26.Jobs
  ( Job (..)
  , Jobs
  , newJobs
  , startJob
  , getJob
  ) where

import Control.Concurrent.Async (async)
import Control.Concurrent.STM
import Control.Exception (SomeException, try)
import Data.Aeson
import Data.Map.Strict (Map)
import qualified Data.Map.Strict as Map
import Data.Text (Text)
import qualified Data.Text as T
import Data.Time
import Data.Time.Clock.POSIX (utcTimeToPOSIXSeconds)

data Job = Job
  { jId :: Text
  , jKind :: Text
  , jStatus :: Text
  , jProgress :: Double
  , jMessage :: Text
  , jStarted :: UTCTime
  , jUpdated :: UTCTime
  , jResult :: Maybe Value
  , jError :: Maybe Text
  }

instance ToJSON Job where
  toJSON j =
    object
      [ "id" .= jId j
      , "kind" .= jKind j
      , "status" .= jStatus j
      , "progress" .= jProgress j
      , "message" .= jMessage j
      , "started" .= jStarted j
      , "updated" .= jUpdated j
      , "result" .= jResult j
      , "error" .= jError j
      ]

data Jobs = Jobs (TVar (Map Text Job)) (TVar Int)

newJobs :: IO Jobs
newJobs = Jobs <$> newTVarIO Map.empty <*> newTVarIO 0

-- | Spawn a background job. The worker gets a progress callback; every state
-- change is pushed through @publish@ so websocket clients see it live.
startJob ::
  Jobs ->
  (Value -> IO ()) ->
  Text ->
  ((Double -> Text -> IO ()) -> IO Value) ->
  IO Text
startJob (Jobs tv counter) publish kind worker = do
  n <- atomically $ do
    c <- readTVar counter
    writeTVar counter (c + 1)
    pure c
  now <- getCurrentTime
  let jid =
        "j"
          <> T.pack (show n)
          <> "-"
          <> T.pack (show (round (utcTimeToPOSIXSeconds now * 1000) :: Integer))
      job0 =
        Job jid kind "running" 0 "старт" now now Nothing Nothing
  atomically $ modifyTVar' tv (Map.insert jid job0)
  publish (jobEvent job0)
  _ <- async $ do
    r <- try (worker (report jid)) :: IO (Either SomeException Value)
    now2 <- getCurrentTime
    case r of
      Right v -> do
        mj <-
          atomically $ do
            m <- readTVar tv
            let m' =
                  Map.adjust
                    ( \j ->
                        j
                          { jStatus = "done"
                          , jProgress = 1
                          , jMessage = "готово"
                          , jUpdated = now2
                          , jResult = Just v
                          }
                    )
                    jid
                    m
            writeTVar tv m'
            pure (Map.lookup jid m')
        mapM_ (publish . jobEvent) mj
      Left e -> do
        let msg = T.pack (show e)
        mj <-
          atomically $ do
            m <- readTVar tv
            let m' =
                  Map.adjust
                    ( \j ->
                        j
                          { jStatus = "failed"
                          , jProgress = 1
                          , jMessage = "ошибка"
                          , jUpdated = now2
                          , jError = Just msg
                          }
                    )
                    jid
                    m
            writeTVar tv m'
            pure (Map.lookup jid m')
        mapM_ (publish . jobEvent) mj
  pure jid
  where
    report jid p msg = do
      now <- getCurrentTime
      mj <-
        atomically $ do
          m <- readTVar tv
          let m' =
                Map.adjust
                  ( \j ->
                      j {jProgress = p, jMessage = msg, jUpdated = now}
                  )
                  jid
                  m
          writeTVar tv m'
          pure (Map.lookup jid m')
      mapM_ (publish . jobEvent) mj

jobEvent :: Job -> Value
jobEvent j = object ["type" .= ("job" :: Text), "job" .= j]

getJob :: Jobs -> Text -> IO (Maybe Job)
getJob (Jobs tv _) jid = Map.lookup jid <$> readTVarIO tv
