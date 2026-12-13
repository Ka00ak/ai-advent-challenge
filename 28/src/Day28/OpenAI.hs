{-# LANGUAGE OverloadedStrings #-}

module Day28.OpenAI
  ( ChatTarget (..)
  , ChatCall (..)
  , postChat
  , chatContent
  ) where

import Control.Exception (SomeException, try)
import Data.Aeson
import qualified Data.ByteString as BS
import Data.Text (Text)
import qualified Data.Text as T
import Data.Text.Encoding (decodeUtf8With, encodeUtf8)
import Data.Text.Encoding.Error (lenientDecode)
import GHC.Clock (getMonotonicTimeNSec)
import Network.HTTP.Client
import Network.HTTP.Types.Status (statusCode)

data ChatTarget = ChatTarget
  { ctProvider :: Text
  , ctEndpoint :: Text
  , ctApiKey :: Maybe Text
  , ctModel :: Text
  }

data ChatCall = ChatCall
  { ccStatus :: Int
  , ccLatencyMs :: Int
  , ccRaw :: Text
  , ccJson :: Maybe Value
  , ccRequest :: Value
  , ccRequestHeaders :: [(Text, Text)]
  , ccContent :: Text
  , ccPromptTokens :: Int
  , ccCompletionTokens :: Int
  , ccTotalTokens :: Int
  , ccFinishReason :: Text
  }
  deriving (Show)

postChat :: Manager -> ChatTarget -> Value -> IO (Either Text ChatCall)
postChat manager target payload = do
  r <- try act
  case r of
    Left e -> pure (Left (T.pack (show (e :: SomeException))))
    Right call -> pure (Right call)
  where
    act = do
      t0 <- getMonotonicTimeNSec
      parsed <- parseRequest (T.unpack (ctEndpoint target))
      let headers =
            [ ("Content-Type", "application/json")
            , ("Accept", "application/json")
            ]
              <> maybe [] (\_ -> [("Authorization", "Bearer " <> encodeUtf8 (maybe "" id (ctApiKey target)))]) (ctApiKey target)
          redactedHeaders =
            [ ("Content-Type", "application/json")
            , ("Accept", "application/json")
            ]
              <> [("Authorization", "Bearer ***") | Just _ <- [ctApiKey target]]
          req =
            parsed
              { method = "POST"
              , requestHeaders = headers
              , requestBody = RequestBodyLBS (encode payload)
              , responseTimeout = responseTimeoutMicro 240000000
              }
      withResponse req manager $ \res -> do
        body <- readAll (responseBody res)
        t1 <- getMonotonicTimeNSec
        let latency = fromIntegral ((t1 - t0) `div` 1000000)
            raw = decodeUtf8With lenientDecode body
            parsedBody = eitherDecodeStrict' body :: Either String Value
            response = case parsedBody of
              Left _ -> Nothing
              Right v -> Just v
            (content, promptTokens, completionTokens, totalTokens, finishReason) =
              case response of
                Nothing -> ("", 0, 0, 0, "")
                Just v -> extract v
        pure
          ChatCall
            { ccStatus = statusCode (responseStatus res)
            , ccLatencyMs = latency
            , ccRaw = raw
            , ccJson = response
            , ccRequest = payload
            , ccRequestHeaders = redactedHeaders
            , ccContent = content
            , ccPromptTokens = promptTokens
            , ccCompletionTokens = completionTokens
            , ccTotalTokens = totalTokens
            , ccFinishReason = finishReason
            }

chatContent :: ChatCall -> Text
chatContent = ccContent

readAll :: BodyReader -> IO BS.ByteString
readAll body = go BS.empty
  where
    go acc = do
      chunk <- brRead body
      if BS.null chunk then pure acc else go (acc <> chunk)

data ChatResponse = ChatResponse
  { crChoices :: [ChatChoice]
  , crUsage :: Maybe ChatUsage
  }

instance FromJSON ChatResponse where
  parseJSON = withObject "chat-response" $ \o ->
    ChatResponse
      <$> o .:? "choices" .!= []
      <*> o .:? "usage"

data ChatChoice = ChatChoice
  { chMessage :: Maybe ChatMessage
  , chFinish :: Text
  }

instance FromJSON ChatChoice where
  parseJSON = withObject "choice" $ \o ->
    ChatChoice
      <$> o .:? "message"
      <*> o .:? "finish_reason" .!= ""

data ChatMessage = ChatMessage
  { cmContent :: Text
  }

instance FromJSON ChatMessage where
  parseJSON = withObject "message" $ \o ->
    ChatMessage <$> o .:? "content" .!= ""

data ChatUsage = ChatUsage
  { cuPrompt :: Int
  , cuCompletion :: Int
  , cuTotal :: Int
  }

instance FromJSON ChatUsage where
  parseJSON = withObject "usage" $ \o ->
    ChatUsage
      <$> o .:? "prompt_tokens" .!= 0
      <*> o .:? "completion_tokens" .!= 0
      <*> o .:? "total_tokens" .!= 0

extract :: Value -> (Text, Int, Int, Int, Text)
extract v =
  case fromJSON v of
    Error _ -> ("", 0, 0, 0, "")
    Success r ->
      let content = case crChoices r of
            [] -> ""
            (c : _) -> maybe "" cmContent (chMessage c)
          finish = case crChoices r of
            [] -> ""
            (c : _) -> chFinish c
          (p, c, t) = case crUsage r of
            Nothing -> (0, 0, 0)
            Just u -> (cuPrompt u, cuCompletion u, cuTotal u)
       in (content, p, c, t, finish)
