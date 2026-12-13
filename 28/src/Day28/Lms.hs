{-# LANGUAGE OverloadedStrings #-}

module Day28.Lms
  ( listModels
  , lmsLoad
  , lmsLoadStreaming
  , lmsUnload
  , lmsPs
  , PsEntry (..)
  , makeIdent
  ) where

import Control.Concurrent (threadDelay)
import Control.Concurrent.Async (async, cancel, waitCatch)
import Control.Exception (finally)
import Control.Monad (unless, void, when)
import Data.Aeson
import Data.IORef
import Data.Maybe (fromMaybe)
import Data.Text (Text)
import qualified Data.Text as T
import Data.Text.Encoding (decodeUtf8With, encodeUtf8)
import Data.Text.Encoding.Error (lenientDecode)
import qualified Data.ByteString as BS
import Day28.Config (Config (..))
import Day28.Process (parseLoadedMs, runCmd, runCmdTimeout, stripAnsi, tshow)
import Day28.Types
import GHC.Clock (getMonotonicTimeNSec)
import System.Exit (ExitCode (..))
import System.IO (hClose)
import System.Process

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

-- | Load a model while streaming CLI output, so the UI can show what is
-- happening instead of a silent spinner.
lmsLoadStreaming ::
  Config ->
  Text ->
  Int ->
  Text ->
  Int ->
  Text ->
  (Text -> IO ()) ->
  IO (Either Text LoadInfo)
lmsLoadStreaming cfg model ctx gpu ttl ident onLine = do
  known <- lmsLsRaw cfg
  case known of
    Right ms
      | not (any ((== model) . rmKey) ms) ->
          pure (Left ("Модель не найдена в LM Studio: " <> model))
    _ -> do
      t0 <- getMonotonicTimeNSec
      (_, mout, merr, ph) <-
        createProcess
          (proc (cfgLmsBin cfg) args)
            { std_in = NoStream
            , std_out = CreatePipe
            , std_err = CreatePipe
            }
      linesRef <- newIORef []
      lastRef <- newIORef ""
      let emitLine rawLine = do
            let line = T.strip (stripAnsi (decodeUtf8With lenientDecode rawLine))
                line' = T.strip (T.filter (not . isSpinner) line)
            unless (T.null line') $ do
              prev <- readIORef lastRef
              when (line' /= prev) $ do
                writeIORef lastRef line'
                modifyIORef' linesRef (<> [line'])
                onLine line'
      let pump Nothing = pure ()
          pump (Just h) = loop h BS.empty
          loop h buf = do
            chunk <- BS.hGetSome h 4096
            if BS.null chunk
              then unless (BS.null buf) (emitLine buf)
              else do
                let parts = BS.splitWith (\b -> b == 10 || b == 13) (buf <> chunk)
                mapM_ emitLine (init parts)
                loop h (last parts)
      outT <- async (pump mout)
      errT <- async (pump merr)
      tStart <- getMonotonicTimeNSec
      let finish ec = do
            _ <- waitCatch outT
            _ <- waitCatch errT
            t1 <- getMonotonicTimeNSec
            ls <- readIORef linesRef
            let wallMs = fromIntegral ((t1 - t0) `div` 1000000) :: Int
                logText = T.intercalate "\n" ls
                reported = fromMaybe wallMs (parseLoadedMs logText)
                failed =
                  ec /= ExitSuccess
                    || "Error" `T.isInfixOf` logText
                    || "not found" `T.isInfixOf` logText
                    || "Unable" `T.isInfixOf` logText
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
          loopProc = do
            now <- getMonotonicTimeNSec
            when (now - tStart > 300 * 1000000000) $ terminateProcess ph
            mec <- getProcessExitCode ph
            case mec of
              Just ec -> finish ec
              Nothing -> threadDelay 100000 >> loopProc
      loopProc
        `finally` ( do
                      terminateProcess ph
                      void (waitForProcess ph)
                      cancel outT
                      cancel errT
                      mapM_ (mapM_ hClose) [mout, merr]
                  )
  where
    args =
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
    isSpinner c =
      let n = fromEnum c
       in (n >= 0x2800 && n <= 0x28FF) || n == 0x25A0

lmsLoad :: Config -> Text -> Int -> Text -> Int -> Text -> IO (Either Text LoadInfo)
lmsLoad cfg model ctx gpu ttl ident =
  lmsLoadStreaming cfg model ctx gpu ttl ident (\_ -> pure ())

lmsUnload :: Config -> Maybe Text -> IO (Either Text Text)
lmsUnload cfg target = do
  let args = case target of
        Nothing -> ["unload", "--all"]
        Just i -> ["unload", T.unpack i]
  (ec, out, err) <- runCmdTimeout 120 (cfgLmsBin cfg) args
  pure $ case ec of
    ExitSuccess -> Right (T.strip (out <> "\n" <> err))
    _ -> Left (T.strip (out <> "\n" <> err))

-- | Stable LM Studio identifier for a model + context + GPU-offload choice.
makeIdent :: Text -> Int -> Text -> Text
makeIdent model ctx gpu =
  "d28-"
    <> sanitize model
    <> "-c"
    <> T.pack (show ctx)
    <> "-g"
    <> sanitize gpu
  where
    sanitize = T.map (\c -> if c `elem` ("abcdefghijklmnopqrstuvwxyz0123456789" :: String) then c else '-') . T.toLower
