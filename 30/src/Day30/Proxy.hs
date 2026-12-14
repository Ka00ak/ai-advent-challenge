{-# LANGUAGE OverloadedStrings #-}

module Day30.Proxy
  ( ChatTarget (..)
  , ChatCall (..)
  , ProbeResult (..)
  , newProxyManager
  , postChat
  , chatContent
  , probeEndpoint
  , modelsEndpoint
  ) where

import Control.Exception (SomeException, try)
import Data.Aeson
import qualified Data.ByteString as BS
import qualified Data.ByteString.Lazy as BL
import Data.Text (Text)
import qualified Data.Text as T
import Data.Text.Encoding (decodeUtf8With, encodeUtf8)
import Data.Text.Encoding.Error (lenientDecode)
import GHC.Clock (getMonotonicTimeNSec)
import Network.HTTP.Client
import Network.HTTP.Client.TLS (newTlsManagerWith, tlsManagerSettings)
import Network.HTTP.Types.Status (statusCode, statusMessage)

-- | The server-side proxy target. The cloud target is constructed from the
-- environment; its key never leaves this process and is always redacted in
-- the API journal.
data ChatTarget = ChatTarget
  { ctProvider :: Text
  , ctEndpoint :: Text
  , ctApiKey :: Maybe Text
  , ctModel :: Text
  }
  deriving (Show)

data ChatCall = ChatCall
  { ccProvider :: Text
  , ccModel :: Text
  , ccEndpoint :: Text
  , ccStatus :: Int
  , ccStatusText :: Text
  , ccLatencyMs :: Int
  , ccRaw :: Text
  , ccJson :: Maybe Value
  , ccRequest :: Value
  , ccRequestHeaders :: [(Text, Text)]
  , ccRequestBytes :: Int
  , ccResponseBytes :: Int
  , ccContent :: Text
  , ccPromptTokens :: Int
  , ccCompletionTokens :: Int
  , ccTotalTokens :: Int
  , ccFinishReason :: Text
  }
  deriving (Show)

newProxyManager :: IO Manager
newProxyManager = newTlsManagerWith tlsManagerSettings

-- | POST an OpenAI-compatible chat completion. A non-2xx response is still a
-- successful HTTP exchange: it is returned with its status and raw body so the
-- API journal can show exactly what the provider said. Only transport errors
-- become @Left@.
postChat :: Manager -> ChatTarget -> Double -> Value -> IO (Either Text ChatCall)
postChat manager target timeoutSec payload = do
  r <- try act
  case r of
    Left e -> pure (Left (T.pack (show (e :: SomeException))))
    Right call -> pure (Right call)
  where
    act = do
      t0 <- getMonotonicTimeNSec
      parsed <- parseRequest (T.unpack (ctEndpoint target))
      let body = encode payload
          authHeaders =
            case ctApiKey target of
              Nothing -> []
              Just _ -> [("Authorization", "Bearer " <> encodeUtf8 (maybe "" id (ctApiKey target)))]
          redactedHeaders =
            [ ("Content-Type", "application/json")
            , ("Accept", "application/json")
            ]
              <> [("Authorization", "Bearer ***") | Just _ <- [ctApiKey target]]
          req =
            parsed
              { method = "POST"
              , requestHeaders =
                  [ ("Content-Type", "application/json")
                  , ("Accept", "application/json")
                  ]
                    <> authHeaders
              , requestBody = RequestBodyLBS body
              , responseTimeout = responseTimeoutMicro (round (timeoutSec * 1000000))
              }
      withResponse req manager $ \res -> do
        respBody <- readAll (responseBody res)
        t1 <- getMonotonicTimeNSec
        let latency = fromIntegral ((t1 - t0) `div` 1000000)
            raw = decodeUtf8With lenientDecode respBody
            parsedBody = eitherDecodeStrict' respBody :: Either String Value
            response = either (const Nothing) Just parsedBody
            (content, promptTokens, completionTokens, totalTokens, finishReason) =
              case response of
                Nothing -> ("", 0, 0, 0, "")
                Just v -> extract v
        pure
          ChatCall
            { ccProvider = ctProvider target
            , ccModel = ctModel target
            , ccEndpoint = ctEndpoint target
            , ccStatus = statusCode (responseStatus res)
            , ccStatusText = decodeUtf8With lenientDecode (statusMessage (responseStatus res))
            , ccLatencyMs = latency
            , ccRaw = raw
            , ccJson = response
            , ccRequest = payload
            , ccRequestHeaders = redactedHeaders
            , ccRequestBytes = fromIntegral (BL.length body)
            , ccResponseBytes = BS.length respBody
            , ccContent = content
            , ccPromptTokens = promptTokens
            , ccCompletionTokens = completionTokens
            , ccTotalTokens = totalTokens
            , ccFinishReason = finishReason
            }

chatContent :: ChatCall -> Text
chatContent = ccContent

-- | A cheap reachability/key check. Any HTTP response means the network is up;
-- only a 2xx on /models means the cloud key is usable.
data ProbeResult = ProbeResult
  { prOnline :: Bool
  , prCloudOk :: Bool
  , prStatus :: Int
  , prLatencyMs :: Int
  , prDetail :: Text
  }
  deriving (Show)

probeEndpoint :: Manager -> Text -> Maybe Text -> IO ProbeResult
probeEndpoint manager base key = do
  r <- try act
  case r of
    Left e -> do
      let msg = T.pack (show (e :: SomeException))
      putStrLn ("probe error: " <> T.unpack (T.take 400 msg))
      pure
        ProbeResult
          { prOnline = False
          , prCloudOk = False
          , prStatus = 0
          , prLatencyMs = 0
          , prDetail = T.take 1200 msg
          }
    Right x -> pure x
  where
    act = do
      t0 <- getMonotonicTimeNSec
      parsed <- parseRequest (T.unpack (modelsEndpoint base))
      let authHeaders =
            case key of
              Nothing -> []
              Just _ -> [("Authorization", "Bearer " <> encodeUtf8 (maybe "" id key))]
          req =
            parsed
              { method = "GET"
              , requestHeaders = [("Accept", "application/json")] <> authHeaders
              , responseTimeout = responseTimeoutMicro 10000000
              }
      withResponse req manager $ \res -> do
        _ <- readAll (responseBody res)
        t1 <- getMonotonicTimeNSec
        let st = statusCode (responseStatus res)
            latency = fromIntegral ((t1 - t0) `div` 1000000)
            detail
              | st >= 200 && st < 300 = "сеть доступна, облачный ключ принят"
              | st == 401 || st == 403 = "сеть доступна, но облачный ключ отклонён"
              | otherwise = "сеть доступна, HTTP " <> T.pack (show st)
        pure
          ProbeResult
            { prOnline = True
            , prCloudOk = st >= 200 && st < 300
            , prStatus = st
            , prLatencyMs = latency
            , prDetail = detail
            }

modelsEndpoint :: Text -> Text
modelsEndpoint base
  | "/models" `T.isSuffixOf` trimmed = trimmed
  | "/chat/completions" `T.isSuffixOf` trimmed =
      T.dropEnd (T.length "/chat/completions") trimmed <> "/models"
  | otherwise = trimmed <> "/models"
  where
    trimmed = T.dropWhileEnd (== '/') base

readAll :: BodyReader -> IO BS.ByteString
readAll body = go BS.empty
  where
    go acc = do
      chunk <- brRead body
      if BS.null chunk then pure acc else go (acc <> chunk)

-- Internal response shape ------------------------------------------------------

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
  parseJSON = withObject "chat-usage" $ \o ->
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
            (choice : _) -> maybe "" cmContent (chMessage choice)
          finish = case crChoices r of
            [] -> ""
            (choice : _) -> chFinish choice
          (p, c, t) = case crUsage r of
            Nothing -> (0, 0, 0)
            Just u -> (cuPrompt u, cuCompletion u, cuTotal u)
       in (content, p, c, t, finish)
