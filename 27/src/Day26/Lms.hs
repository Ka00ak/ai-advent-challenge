{-# LANGUAGE OverloadedStrings #-}

module Day26.Lms
  ( listModels
  , lmsLoad
  , lmsUnload
  , lmsPs
  , PsEntry (..)
  ) where

import Data.Aeson
import Data.Maybe (fromMaybe)
import Data.Text (Text)
import qualified Data.Text as T
import Data.Text.Encoding (encodeUtf8)
import Day26.Config (Config (..))
import Day26.Process (parseLoadedMs, runCmd, runCmdTimeout, tshow)
import Day26.Types
import GHC.Clock (getMonotonicTimeNSec)
import System.Exit (ExitCode (..))

data RawModel = RawModel
  { rmKey :: Text
  , rmDisplay :: Text
  , rmSize :: Integer
  , rmParams :: Text
  , rmArch :: Text
  , rmQuant :: Text
  , rmMaxCtx :: Int
  , rmVision :: Bool
  , rmType :: Text
  }

instance FromJSON RawModel where
  parseJSON = withObject "lms-model" $ \o -> do
    key <- o .: "modelKey"
    disp <- o .:? "displayName" .!= key
    size <- o .:? "sizeBytes" .!= 0
    params <- o .:? "paramsString" .!= ""
    archV <- o .:? "architecture" .!= String ""
    arch <- case archV of
      String s -> pure s
      _ -> pure ""
    quantV <- o .:? "quantization"
    quant <- case quantV of
      Just (Object q) -> q .: "name"
      _ -> pure ""
    maxCtx <- o .:? "maxContextLength" .!= 0
    vision <- o .:? "vision" .!= False
    typ <- o .:? "type" .!= "llm"
    pure (RawModel key disp size params arch quant maxCtx vision typ)

data PsEntry = PsEntry
  { peIdentifier :: Text
  , peModelKey :: Text
  , peContext :: Int
  , peStatus :: Text
  , peSize :: Integer
  , peDevice :: Maybe Text
  }

instance FromJSON PsEntry where
  parseJSON = withObject "lms-ps" $ \o -> do
    key <- o .: "modelKey"
    ident <- o .:? "identifier" >>= maybe (pure key) pure
    ctx <- o .:? "contextLength" .!= 0
    st <- o .:? "status" .!= "idle"
    size <- o .:? "sizeBytes" .!= 0
    dev <- o .:? "deviceIdentifier"
    pure (PsEntry ident key ctx st size dev)

instance ToJSON PsEntry where
  toJSON p =
    object
      [ "identifier" .= peIdentifier p
      , "modelKey" .= peModelKey p
      , "contextLength" .= peContext p
      , "status" .= peStatus p
      , "sizeBytes" .= peSize p
      , "device" .= peDevice p
      ]

decodeList :: FromJSON a => Text -> Either Text [a]
decodeList t =
  case eitherDecodeStrict' (encodeUtf8 t) of
    Left e -> Left (T.pack e)
    Right xs -> Right xs

lmsLsRaw :: Config -> IO (Either Text [RawModel])
lmsLsRaw cfg = do
  (ec, out, err) <- runCmd (cfgLmsBin cfg) ["ls", "--json"]
  pure $ case ec of
    ExitSuccess -> decodeList out
    _ -> Left ("lms ls failed: " <> err <> out)

lmsPs :: Config -> IO (Either Text [PsEntry])
lmsPs cfg = do
  (ec, out, err) <- runCmd (cfgLmsBin cfg) ["ps", "--json"]
  pure $ case ec of
    ExitSuccess -> decodeList out
    _ -> Left ("lms ps failed: " <> err <> out)

-- | All chat models, with loaded/not-loaded state taken from @lms ps@.
listModels :: Config -> IO (Either Text [ModelInfo])
listModels cfg = do
  lsE <- lmsLsRaw cfg
  psE <- lmsPs cfg
  pure $ do
    models <- lsE
    let loaded = either (const []) id psE
        enrich m =
          let hit = findLoaded (rmKey m) loaded
           in ModelInfo
                { mKey = rmKey m
                , mDisplay = rmDisplay m
                , mSizeBytes = rmSize m
                , mParams = rmParams m
                , mArch = rmArch m
                , mQuant = rmQuant m
                , mMaxCtx = rmMaxCtx m
                , mVision = rmVision m
                , mState = maybe "not-loaded" (const "loaded") hit
                , mCtxLoaded = peContext <$> hit
                , mIdentifier = peIdentifier <$> hit
                }
    pure (map enrich (filter ((/= "embedding") . rmType) models))
  where
    findLoaded key = go
      where
        go [] = Nothing
        go (p : ps)
          | peModelKey p == key = Just p
          | otherwise = go ps

lmsLoad :: Config -> Text -> Int -> Text -> Int -> Text -> IO (Either Text LoadInfo)
lmsLoad cfg model ctx gpu ttl ident = do
  known <- lmsLsRaw cfg
  case known of
    Right ms
      | not (any ((== model) . rmKey) ms) ->
          pure (Left ("модель не найдена в LM Studio: " <> model))
    _ -> do
      t0 <- getMonotonicTimeNSec
      (ec, out, err) <-
        runCmd
          (cfgLmsBin cfg)
          [ "load"
          , T.unpack model
          , "--gpu"
          , T.unpack gpu
          , "-c"
          , show ctx
          , "--ttl"
          , show ttl
          , "--identifier"
          , T.unpack ident
          ]
      t1 <- getMonotonicTimeNSec
      let wallMs = fromIntegral ((t1 - t0) `div` 1000000) :: Int
          logText = T.strip (out <> "\n" <> err)
          reported = fromMaybe wallMs (parseLoadedMs logText)
          failed =
            ec /= ExitSuccess
              || "Error" `T.isInfixOf` logText
              || "not found" `T.isInfixOf` logText
          info =
            LoadInfo
              { liOk = not failed
              , liMs = reported
              , liIdentifier = ident
              , liModel = model
              , liCtx = ctx
              , liGpu = gpu
              , liLog = logText
              }
      pure $ if failed then Left (tshow ec <> ": " <> logText) else Right info

lmsUnload :: Config -> Maybe Text -> IO (Either Text Text)
lmsUnload cfg target = do
  let args = case target of
        Nothing -> ["unload", "--all"]
        Just i -> ["unload", T.unpack i]
  (ec, out, err) <- runCmdTimeout 120 (cfgLmsBin cfg) args
  pure $ case ec of
    ExitSuccess -> Right (T.strip (out <> "\n" <> err))
    _ -> Left (T.strip (out <> "\n" <> err))
