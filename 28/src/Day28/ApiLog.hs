{-# LANGUAGE OverloadedStrings #-}

module Day28.ApiLog
  ( ApiLog
  , newApiLog
  , addApiLog
  , listApiLog
  , clearApiLog
  ) where

import Control.Concurrent.STM
import Data.Aeson
import Data.Aeson.Types (Pair)
import Data.Text (Text)
import Data.Time (getCurrentTime)

data ApiLog = ApiLog
  { alItems :: TVar [Value]
  , alCounter :: TVar Int
  }

newApiLog :: IO ApiLog
newApiLog = ApiLog <$> newTVarIO [] <*> newTVarIO 0

-- | Record one real HTTP exchange with a model. Entries are kept newest-first
-- and capped so a long demo session does not grow without bound.
addApiLog :: ApiLog -> (Value -> IO ()) -> [Pair] -> IO Int
addApiLog logStore publish fields = do
  n <- atomically $ do
    c <- readTVar (alCounter logStore)
    writeTVar (alCounter logStore) (c + 1)
    pure c
  now <- getCurrentTime
  let entry = object (("id" .= n) : ("at" .= now) : fields)
  atomically $ modifyTVar' (alItems logStore) (take 300 . (entry :))
  publish (object ["type" .= ("api_log" :: Text), "entry" .= entry])
  pure n

listApiLog :: ApiLog -> IO [Value]
listApiLog = readTVarIO . alItems

clearApiLog :: ApiLog -> (Value -> IO ()) -> IO ()
clearApiLog logStore publish = do
  atomically $ writeTVar (alItems logStore) []
  publish (object ["type" .= ("api_cleared" :: Text)])
