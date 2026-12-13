{-# LANGUAGE OverloadedStrings #-}

module Day27.ChatStore
  ( ChatStore
  , newChatStore
  , listMessages
  , appendMessage
  , updateMessage
  , upsertMessage
  , clearMessages
  , nextMessageId
  ) where

import Control.Concurrent.MVar
import Control.Concurrent.STM
import Control.Exception (SomeException, try)
import Data.Aeson
import qualified Data.ByteString.Lazy as BL
import Data.List (foldl')
import Data.Text (Text)
import qualified Data.Text as T
import Day27.Types
import System.Directory (createDirectoryIfMissing, doesFileExist, renameFile)
import System.FilePath (takeDirectory)
import Text.Read (readMaybe)

data ChatStore = ChatStore
  { csPath :: FilePath
  , csItems :: TVar [ChatMessage]
  , csCounter :: TVar Int
  , csLock :: MVar ()
  }

newChatStore :: FilePath -> IO ChatStore
newChatStore path = do
  createDirectoryIfMissing True (takeDirectory path)
  exists <- doesFileExist path
  raw <-
    if not exists
      then pure []
      else do
        r <- try (BL.readFile path) :: IO (Either SomeException BL.ByteString)
        pure $ case r of
          Left _ -> []
          Right bs -> either (const []) id (eitherDecode bs)
  let recovered =
        map
          ( \m ->
              if msgStatus m `elem` ["queued", "loading", "generating"]
                then
                  m
                    { msgStatus = "error"
                    , msgError = Just "приложение было перезапущено до завершения ответа"
                    }
                else m
          )
          raw
  tv <- newTVarIO recovered
  counter <- newTVarIO (maxId recovered + 1)
  lock <- newMVar ()
  let store = ChatStore path tv counter lock
  if recovered /= raw
    then persist store
    else pure ()
  pure store

maxId :: [ChatMessage] -> Int
maxId ms =
  foldl' (\acc m -> max acc (parseId (msgId m))) 0 ms
  where
    parseId t = case T.stripPrefix "m" t >>= readMaybe . T.unpack of
      Just n -> n
      Nothing -> 0

nextMessageId :: ChatStore -> IO Text
nextMessageId st = do
  n <- atomically $ do
    c <- readTVar (csCounter st)
    writeTVar (csCounter st) (c + 1)
    pure c
  pure ("m" <> T.pack (show n))

listMessages :: ChatStore -> IO [ChatMessage]
listMessages = readTVarIO . csItems

appendMessage :: ChatStore -> ChatMessage -> IO ()
appendMessage st m = do
  atomically $ modifyTVar' (csItems st) (<> [m])
  persist st

updateMessage :: ChatStore -> Text -> (ChatMessage -> ChatMessage) -> IO ()
updateMessage st mid f = do
  atomically $ modifyTVar' (csItems st) (map (\m -> if msgId m == mid then f m else m))
  persist st

upsertMessage :: ChatStore -> ChatMessage -> IO ()
upsertMessage st m = do
  exists <- atomically $ do
    xs <- readTVar (csItems st)
    pure (any ((== msgId m) . msgId) xs)
  if exists
    then updateMessage st (msgId m) (const m)
    else appendMessage st m

clearMessages :: ChatStore -> IO ()
clearMessages st = do
  atomically $ writeTVar (csItems st) []
  persist st

persist :: ChatStore -> IO ()
persist st =
  withMVar (csLock st) $ \_ -> do
    xs <- readTVarIO (csItems st)
    let tmp = csPath st <> ".tmp"
    BL.writeFile tmp (encode xs)
    renameFile tmp (csPath st)
