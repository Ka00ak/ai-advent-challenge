{-# LANGUAGE OverloadedStrings #-}

module Day29.LMStudio
  ( LmClient (..)
  , ChatStats (..)
  , LmHttpError (..)
  , newLmClient
  , lmHealthy
  , chatStream
  , chatStreamMessages
  , chatOnce
  ) where

import Control.Exception (Exception, throwIO, try)
import Control.Monad (when)
import Data.Aeson
import Data.IORef
import Data.Maybe (fromMaybe, isNothing)
import Data.Text (Text)
import qualified Data.Text as T
import Data.Text.Encoding (decodeUtf8With, encodeUtf8)
import Data.Text.Encoding.Error (lenientDecode)
import Data.Word (Word64)
import qualified Data.ByteString as BS
import Day29.Config (Config (..))
import Day29.Types (ChatTurn (..))
import GHC.Clock (getMonotonicTimeNSec)
import Network.HTTP.Client
import Network.HTTP.Types.Status (statusCode)

data LmClient = LmClient
  { lcManager :: Manager
  , lcBase :: Text
  }

data LmHttpError = LmHttpError
  { lheStatus :: Int
  , lheBody :: Text
  }
  deriving (Show)

instance Exception LmHttpError

data ChatStats = ChatStats
  { csPromptTokens :: Int
  , csCompletionTokens :: Int
  , csReasoningTokens :: Int
  , csTtftMs :: Int
  , csTotalMs :: Int
  , csText :: Text
  , csReasoning :: Text
  }
  deriving (Show)

newLmClient :: Config -> IO LmClient
newLmClient cfg = do
  mgr <-
    newManager
      defaultManagerSettings
        { managerResponseTimeout = responseTimeoutNone
        }
  pure (LmClient mgr (cfgLmUrl cfg))

msSince :: Word64 -> IO Int
msSince t0 = do
  t1 <- getMonotonicTimeNSec
  pure (fromIntegral ((t1 - t0) `div` 1000000))

lmHealthy :: LmClient -> IO Bool
lmHealthy lc = do
  r <-
    try
      ( do
          req0 <- parseRequest (T.unpack (lcBase lc) <> "/v1/models")
          let req = req0 {responseTimeout = responseTimeoutMicro 2000000}
          withResponse req (lcManager lc) $ \res ->
            pure (statusCode (responseStatus res) < 300)
      ) ::
      IO (Either HttpException Bool)
  pure (either (const False) id r)

-- | Stream an OpenAI-compatible chat completion for a full message list.
-- The callback receives @("content" | "reasoning", chunkText)@.
chatStreamMessages ::
  LmClient ->
  Text ->
  [ChatTurn] ->
  Int ->
  Double ->
  (Text -> Text -> IO ()) ->
  IO ChatStats
chatStreamMessages lc model turns maxTokens temperature onToken = do
  t0 <- getMonotonicTimeNSec
  parsed <- parseRequest (T.unpack (lcBase lc) <> "/v1/chat/completions")
  firstTok <- newIORef Nothing
  usageRef <- newIORef (0, 0, 0)
  textRef <- newIORef ""
  reasonRef <- newIORef ""
  let payload =
        object
          [ "model" .= model
          , "messages"
              .= map
                (\t -> object ["role" .= turnRole t, "content" .= turnContent t])
                turns
          , "max_tokens" .= maxTokens
          , "temperature" .= temperature
          , "stream" .= True
          , "stream_options" .= object ["include_usage" .= True]
          , "reasoning_effort" .= ("none" :: Text)
          ]
      req =
        parsed
          { method = "POST"
          , requestHeaders =
              [ ("Content-Type", "application/json")
              , ("Accept", "text/event-stream")
              ]
          , requestBody = RequestBodyLBS (encode payload)
          , responseTimeout = responseTimeoutNone
          }
  withResponse req (lcManager lc) $ \res ->
    if statusCode (responseStatus res) >= 300
      then do
        errBody <- readAll (responseBody res)
        throwIO
          ( LmHttpError
              (statusCode (responseStatus res))
              (decodeUtf8With lenientDecode errBody)
          )
      else do
        consumeBody
          t0
          firstTok
          usageRef
          textRef
          reasonRef
          onToken
          (responseBody res)
        totalMs <- msSince t0
        ttft <- fromMaybe totalMs <$> readIORef firstTok
        (p, c, r) <- readIORef usageRef
        txt <- readIORef textRef
        reasoning <- readIORef reasonRef
        pure
          ChatStats
            { csPromptTokens = p
            , csCompletionTokens = c
            , csReasoningTokens = r
            , csTtftMs = ttft
            , csTotalMs = totalMs
            , csText = txt
            , csReasoning = reasoning
            }

consumeBody ::
  Word64 ->
  IORef (Maybe Int) ->
  IORef (Int, Int, Int) ->
  IORef Text ->
  IORef Text ->
  (Text -> Text -> IO ()) ->
  BodyReader ->
  IO ()
consumeBody t0 firstTok usageRef textRef reasonRef onToken body = go BS.empty
  where
    emit channel txt = do
      when (not (T.null txt)) $ do
        ms <- msSince t0
        first <- readIORef firstTok
        when (isNothing first) $ writeIORef firstTok (Just ms)
        case channel of
          "content" -> modifyIORef' textRef (<> txt)
          "reasoning" -> modifyIORef' reasonRef (<> txt)
          _ -> pure ()
        onToken channel txt

    handleLine raw =
      let line = T.strip (decodeUtf8With lenientDecode raw)
       in case T.stripPrefix "data:" line of
            Nothing -> pure ()
            Just rest -> do
              let payloadTxt = T.strip rest
              when (payloadTxt /= "[DONE]" && not (T.null payloadTxt)) $
                case eitherDecodeStrict' (encodeUtf8 payloadTxt) of
                  Left _ -> pure ()
                  Right chunk -> do
                    case chError chunk of
                      Just (ApiError msg) -> throwIO (LmHttpError 200 msg)
                      Nothing -> pure ()
                    case chUsage chunk of
                      Just u ->
                        writeIORef
                          usageRef
                          (uPrompt u, uCompletion u, uReasoning u)
                      Nothing -> pure ()
                    mapM_ handleChoice (chChoices chunk)

    handleChoice choice =
      case chDelta choice of
        Nothing -> pure ()
        Just d -> do
          case dReasoning d of
            Just r | not (T.null r) -> emit "reasoning" r
            _ -> pure ()
          case dContent d of
            Just c | not (T.null c) -> emit "content" c
            _ -> pure ()

    go buf = do
      chunk <- brRead body
      if BS.null chunk
        then pure ()
        else do
          let allBytes = buf <> chunk
              pieces = BS.split 10 allBytes
              complete = init pieces
              rest = last pieces
          mapM_ handleLine complete
          go rest

readAll :: BodyReader -> IO BS.ByteString
readAll body = go BS.empty
  where
    go acc = do
      chunk <- brRead body
      if BS.null chunk then pure acc else go (acc <> chunk)

chatStream :: LmClient -> Text -> Text -> Int -> (Text -> Text -> IO ()) -> IO ChatStats
chatStream lc model prompt maxTokens onToken =
  chatStreamMessages
    lc
    model
    [ChatTurn "user" prompt]
    maxTokens
    0.2
    onToken

chatOnce :: LmClient -> Text -> Text -> Int -> IO ChatStats
chatOnce lc model prompt maxTokens =
  chatStream lc model prompt maxTokens (\_ _ -> pure ())

-- Internal streaming JSON shapes ------------------------------------------------

data Chunk = Chunk
  { chChoices :: [Choice]
  , chUsage :: Maybe Usage
  , chError :: Maybe ApiError
  }

instance FromJSON Chunk where
  parseJSON = withObject "chunk" $ \o ->
    Chunk
      <$> o .:? "choices" .!= []
      <*> o .:? "usage"
      <*> o .:? "error"

data ApiError = ApiError Text

instance FromJSON ApiError where
  parseJSON = withObject "api-error" $ \o -> ApiError <$> o .: "message"

data Choice = Choice {chDelta :: Maybe Delta}

instance FromJSON Choice where
  parseJSON = withObject "choice" $ \o -> Choice <$> o .:? "delta"

data Delta = Delta
  { dContent :: Maybe Text
  , dReasoning :: Maybe Text
  }

instance FromJSON Delta where
  parseJSON = withObject "delta" $ \o ->
    Delta
      <$> o .:? "content"
      <*> o .:? "reasoning_content"

data Usage = Usage
  { uPrompt :: Int
  , uCompletion :: Int
  , uReasoning :: Int
  }

instance FromJSON Usage where
  parseJSON = withObject "usage" $ \o -> do
    p <- o .:? "prompt_tokens" .!= 0
    c <- o .:? "completion_tokens" .!= 0
    details <- o .:? "completion_tokens_details"
    r <- case details of
      Nothing -> pure 0
      Just v -> withObject "details" (\d -> d .:? "reasoning_tokens" .!= 0) v
    pure (Usage p c r)
