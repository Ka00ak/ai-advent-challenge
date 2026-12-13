{-# LANGUAGE OverloadedStrings #-}

module Day26.Web (mkApp) where

import Control.Concurrent (MVar, forkIO, isEmptyMVar, newMVar, putMVar, threadDelay, tryTakeMVar)
import Control.Concurrent.Async (Async, async, cancel)
import Control.Concurrent.STM
import Control.Exception
import Control.Monad (forM, forever)
import Data.Aeson
import Data.Aeson.Types (parseMaybe)
import qualified Data.ByteString as BS
import qualified Data.ByteString.Lazy as BL
import Data.Char (isAlphaNum)
import Data.List (find)
import Data.Text (Text)
import qualified Data.Text as T
import qualified Data.Text.Lazy as TL
import Data.Text.Encoding (decodeUtf8, encodeUtf8)
import Data.Time
import Data.Time.Clock.POSIX (utcTimeToPOSIXSeconds)
import Day26.Config
import Day26.Hardware
import Day26.Jobs
import Day26.LMStudio
import Day26.Lms
import Day26.Page
import Day26.Store
import Day26.Types
import Lucid (renderText)
import Network.HTTP.Types.Status (status204, status404)
import Network.Wai (Application)
import Network.Wai.Handler.WebSockets (websocketsOr)
import qualified Network.WebSockets as WS
import System.Directory (doesFileExist)
import System.FilePath ((</>))
import Web.Scotty

-- ---------------------------------------------------------------------------
-- Environment

data Env = Env
  { envCfg :: Config
  , envStore :: Store
  , envJobs :: Jobs
  , envLm :: LmClient
  , envGpu :: GpuPaths
  , envBusy :: MVar ()
  , envBus :: Bus
  , envModels :: TVar [ModelInfo]
  , envLoaded :: TVar [PsEntry]
  , envLmUp :: TVar Bool
  , envLastLoad :: TVar (Maybe LoadInfo)
  , envRuns :: TVar Int
  , envStarted :: UTCTime
  }

newtype Bus = Bus (TVar [TChan Value])

newBus :: IO Bus
newBus = Bus <$> newTVarIO []

subscribe :: Bus -> IO (TChan Value, IO ())
subscribe (Bus tv) = do
  ch <- newTChanIO
  atomically $ modifyTVar' tv (ch :)
  let unsub = atomically $ modifyTVar' tv (filter (/= ch))
  pure (ch, unsub)

publish :: Bus -> Value -> IO ()
publish (Bus tv) v = do
  chans <- readTVarIO tv
  atomically $ mapM_ (`writeTChan` v) chans

mkApp :: Config -> IO Application
mkApp cfg = do
  store <- newStore (cfgResultsFile cfg)
  jobs <- newJobs
  lm <- newLmClient cfg
  gpu <- detectGpu
  bus <- newBus
  busy <- newMVar ()
  modelsTv <- newTVarIO []
  loadedTv <- newTVarIO []
  upTv <- newTVarIO False
  lastLoadTv <- newTVarIO Nothing
  runsTv <- newTVarIO 0
  started <- getCurrentTime
  let env =
        Env
          { envCfg = cfg
          , envStore = store
          , envJobs = jobs
          , envLm = lm
          , envGpu = gpu
          , envBusy = busy
          , envBus = bus
          , envModels = modelsTv
          , envLoaded = loadedTv
          , envLmUp = upTv
          , envLastLoad = lastLoadTv
          , envRuns = runsTv
          , envStarted = started
          }
  refreshRuntime env
  _ <- forkIO $ hardwareLoop env
  _ <- forkIO $ runtimeLoop env
  _ <- forkIO $ healthLoop env
  app <- scottyApp (routes env)
  pure $ websocketsOr WS.defaultConnectionOptions (wsApp env) app

hardwareLoop :: Env -> IO ()
hardwareLoop env = forever $ do
  hw <- sampleHardware (envGpu env)
  publish (envBus env) (object ["type" .= ("hw" :: Text), "hardware" .= hw])
  threadDelay 1000000

runtimeLoop :: Env -> IO ()
runtimeLoop env = forever $ do
  refreshRuntime env
  threadDelay 10000000

healthLoop :: Env -> IO ()
healthLoop env = forever $ do
  up <- lmHealthy (envLm env)
  atomically $ writeTVar (envLmUp env) up
  threadDelay 4000000

refreshRuntime :: Env -> IO ()
refreshRuntime env = do
  m <- listModels (envCfg env)
  case m of
    Right ms -> atomically $ writeTVar (envModels env) ms
    Left _ -> pure ()
  ps <- lmsPs (envCfg env)
  case ps of
    Right xs -> atomically $ writeTVar (envLoaded env) xs
    Left _ -> pure ()

-- ---------------------------------------------------------------------------
-- Routes

routes :: Env -> ScottyM ()
routes env = do
  get "/" $ do
    hw <- liftIO $ sampleHardware (envGpu env)
    ms <- liftIO $ readTVarIO (envModels env)
    rs <- liftIO $ listResults (envStore env)
    up <- liftIO $ readTVarIO (envLmUp env)
    ps <- liftIO $ readTVarIO (envLoaded env)
    let initial =
          decodeUtf8 . BL.toStrict . encode $
            object
              [ "hardware" .= hw
              , "lmUp" .= up
              , "models" .= ms
              , "loaded" .= ps
              , "results" .= take 200 rs
              ]
    html $ renderText $ labPage ms (take 200 rs) hw up initial

  get "/partials/models" $ do
    ms <- liftIO $ readTVarIO (envModels env)
    html $ renderText $ modelsTable ms

  get "/partials/results" $ do
    rs <- liftIO $ listResults (envStore env)
    html $ renderText $ resultsTable (take 300 rs)

  get "/styles.css" $ serveAsset env "styles.css" "text/css; charset=utf-8"
  get "/app.js" $ serveAsset env "app.js" "application/javascript; charset=utf-8"
  get "/vendor/:name" $ do
    name <- (pathParam "name" :: ActionM Text)
    case name of
      "htmx.min.js" -> serveAsset env "vendor/htmx.min.js" "application/javascript; charset=utf-8"
      "alpine.min.js" -> serveAsset env "vendor/alpine.min.js" "application/javascript; charset=utf-8"
      "chart.umd.min.js" -> serveAsset env "vendor/chart.umd.min.js" "application/javascript; charset=utf-8"
      _ -> status status404 >> text "not found"
  get "/favicon.ico" $ status status204

  get "/api/health" $ json $ object ["ok" .= True]

  get "/api/state" $ do
    v <- liftIO $ apiState env
    json v

  post "/api/load" $ do
    req <- jsonData :: ActionM LoadReq
    v <- liftIO $ loadAction env req
    json v

  post "/api/unload" $ do
    v <- liftIO $ unloadAction env
    json v

  post "/api/sweep/context" $ do
    req <- jsonData :: ActionM SweepReq
    jid <- liftIO $ startJob (envJobs env) (publish (envBus env)) "ctx-sweep" (contextSweep env req)
    json $ object ["jobId" .= jid]

  post "/api/sweep/offload" $ do
    req <- jsonData :: ActionM OffloadReq
    jid <- liftIO $ startJob (envJobs env) (publish (envBus env)) "offload-sweep" (offloadSweep env req)
    json $ object ["jobId" .= jid]

  post "/api/boundary/context" $ do
    req <- jsonData :: ActionM BoundaryReq
    jid <- liftIO $ startJob (envJobs env) (publish (envBus env)) "boundary-ctx" (boundaryContext env req)
    json $ object ["jobId" .= jid]

  post "/api/boundary/model" $ do
    req <- jsonData :: ActionM BigModelReq
    jid <- liftIO $ startJob (envJobs env) (publish (envBus env)) "boundary-model" (boundaryBigModel env req)
    json $ object ["jobId" .= jid]

  get "/api/jobs/:id" $ do
    jid <- (pathParam "id" :: ActionM Text)
    mj <- liftIO $ getJob (envJobs env) jid
    case mj of
      Nothing -> status status404 >> json (object ["error" .= ("no such job" :: Text)])
      Just j -> json j

  get "/api/results" $ do
    rs <- liftIO $ listResults (envStore env)
    json rs

  delete "/api/results" $ do
    liftIO $ clearResults (envStore env)
    json $ object ["ok" .= True]

  get "/results.csv" $ do
    rs <- liftIO $ listResults (envStore env)
    setHeader "Content-Type" "text/csv; charset=utf-8"
    setHeader "Content-Disposition" "attachment; filename=day26-results.csv"
    raw (BL.fromStrict (encodeUtf8 (resultsCsv rs)))

serveAsset :: Env -> FilePath -> Text -> ActionM ()
serveAsset env rel ct = do
  let p = cfgWebDir (envCfg env) </> rel
  exists <- liftIO $ doesFileExist p
  if exists
    then do
      bs <- liftIO $ BS.readFile p
      setHeader "Content-Type" (TL.fromStrict ct)
      setHeader "Cache-Control" "no-cache"
      raw (BL.fromStrict bs)
    else status status404 >> text "missing asset"

-- ---------------------------------------------------------------------------
-- State

apiState :: Env -> IO Value
apiState env = do
  hw <- sampleHardware (envGpu env)
  ms <- readTVarIO (envModels env)
  ps <- readTVarIO (envLoaded env)
  busy <- isEmptyMVar (envBusy env)
  up <- readTVarIO (envLmUp env)
  rs <- listResults (envStore env)
  ll <- readTVarIO (envLastLoad env)
  pure $
    object
      [ "hardware" .= hw
      , "models" .= ms
      , "loaded" .= ps
      , "busy" .= busy
      , "lmUp" .= up
      , "results" .= length rs
      , "lastLoad" .= ll
      , "started" .= envStarted env
      , "lmsBin" .= cfgLmsBin (envCfg env)
      , "lmUrl" .= cfgLmUrl (envCfg env)
      ]

-- ---------------------------------------------------------------------------
-- Load / unload

data LoadReq = LoadReq
  { lqModel :: Text
  , lqCtx :: Int
  , lqGpu :: Text
  , lqTtl :: Int
  }

instance FromJSON LoadReq where
  parseJSON = withObject "LoadReq" $ \o ->
    LoadReq
      <$> o .: "model"
      <*> o .:? "context" .!= 4096
      <*> o .:? "gpu" .!= "max"
      <*> o .:? "ttl" .!= 1800

loadAction :: Env -> LoadReq -> IO Value
loadAction env req = do
  got <- tryTakeMVar (envBusy env)
  case got of
    Nothing -> pure $ object ["ok" .= False, "error" .= ("занято: дождитесь завершения операции" :: Text)]
    Just () ->
      ( do
          ps <- either (const []) id <$> lmsPs (envCfg env)
          let ident = makeIdent (lqModel req) (lqCtx req) (lqGpu req)
          if any ((== ident) . peIdentifier) ps
            then do
              hw <- sampleHardware (envGpu env)
              pure $
                object
                  [ "ok" .= True
                  , "alreadyLoaded" .= True
                  , "identifier" .= ident
                  , "loadMs" .= (0 :: Int)
                  , "hardware" .= hw
                  ]
            else do
              _ <- lmsUnload (envCfg env) Nothing
              lr <- lmsLoad (envCfg env) (lqModel req) (lqCtx req) (lqGpu req) (lqTtl req) ident
              case lr of
                Left e ->
                  pure $ object ["ok" .= False, "error" .= e, "identifier" .= ident]
                Right li -> do
                  atomically $ writeTVar (envLastLoad env) (Just li)
                  refreshRuntime env
                  publish (envBus env) (object ["type" .= ("log" :: Text), "line" .= T.take 600 (liLog li)])
                  hw <- sampleHardware (envGpu env)
                  pure $
                    object
                      [ "ok" .= True
                      , "alreadyLoaded" .= False
                      , "identifier" .= ident
                      , "loadMs" .= liMs li
                      , "log" .= liLog li
                      , "hardware" .= hw
                      ]
      )
        `finally` putMVar (envBusy env) ()

unloadAction :: Env -> IO Value
unloadAction env = do
  got <- tryTakeMVar (envBusy env)
  case got of
    Nothing -> pure $ object ["ok" .= False, "error" .= ("занято" :: Text)]
    Just () ->
      ( do
          r <- lmsUnload (envCfg env) Nothing
          atomically $ writeTVar (envLastLoad env) Nothing
          refreshRuntime env
          pure $ case r of
            Left e -> object ["ok" .= False, "error" .= e]
            Right _ -> object ["ok" .= True]
      )
        `finally` putMVar (envBusy env) ()

-- ---------------------------------------------------------------------------
-- Websocket

wsApp :: Env -> WS.ServerApp
wsApp env pending = do
  conn <- WS.acceptRequest pending
  out <- newTChanIO
  (cin, unsub) <- subscribe (envBus env)
  writer <- async $ forever $ do
    v <- atomically (readTChan out)
    WS.sendTextData conn (BL.toStrict (encode v))
  relay <- async $ forever $ do
    v <- atomically (readTChan cin)
    atomically (writeTChan out v)
  connRuns <- newTVarIO ([] :: [Async ()])
  let send v = atomically $ writeTChan out v
      loop = do
        msg <- WS.receiveData conn
        case eitherDecodeStrict' msg of
          Left _ -> pure ()
          Right v ->
            case parseMaybe parseJSON v :: Maybe RunReq of
              Nothing -> pure ()
              Just req -> handleRun env connRuns send req
        loop
  loop `finally` (do
    cancel writer
    cancel relay
    unsub
    rs <- readTVarIO connRuns
    mapM_ cancel rs)

data RunReq = RunReq
  { rqId :: Text
  , rqIdentifier :: Text
  , rqModel :: Text
  , rqPrompt :: Text
  , rqPromptName :: Text
  , rqMaxTokens :: Int
  , rqCtx :: Int
  , rqGpu :: Text
  , rqThink :: Bool
  }

instance FromJSON RunReq where
  parseJSON = withObject "RunReq" $ \o ->
    RunReq
      <$> o .: "id"
      <*> o .:? "identifier" .!= ("" :: Text)
      <*> o .: "model"
      <*> o .: "prompt"
      <*> o .:? "promptName" .!= ("manual" :: Text)
      <*> o .:? "maxTokens" .!= 256
      <*> o .:? "ctx" .!= 0
      <*> o .:? "gpu" .!= "max"
      <*> o .:? "think" .!= False

handleRun :: Env -> TVar [Async ()] -> (Value -> IO ()) -> RunReq -> IO ()
handleRun env connRuns send req = do
  got <- tryTakeMVar (envBusy env)
  case got of
    Nothing ->
      send $
        object
          [ "type" .= ("run_error" :: Text)
          , "id" .= rqId req
          , "message" .= ("занято: дождитесь завершения текущей операции" :: Text)
          ]
    Just () -> do
      tid <- async $ runTask env send req `finally` putMVar (envBusy env) ()
      atomically $ modifyTVar' connRuns (tid :)

runTask :: Env -> (Value -> IO ()) -> RunReq -> IO ()
runTask env send req = do
  let prompt =
        if rqThink req
          then rqPrompt req
          else rqPrompt req <> "\n/no_think"
      ident =
        if T.null (rqIdentifier req)
          then rqModel req
          else rqIdentifier req
  send $ object ["type" .= ("run_start" :: Text), "id" .= rqId req]
  quant <- quantFor env (rqModel req)
  ll <- readTVarIO (envLastLoad env)
  let loadMs = case ll of
        Just l | liIdentifier l == ident -> liMs l
        _ -> 0
  r <-
    try
      ( withPeaks (envGpu env) $
          chatStream (envLm env) ident prompt (rqMaxTokens req) $ \ch txt ->
            send $
              object
                [ "type" .= ("token" :: Text)
                , "id" .= rqId req
                , "channel" .= ch
                , "text" .= txt
                ]
      ) ::
      IO (Either SomeException (ChatStats, Hardware))
  case r of
    Left e -> do
      let msg = describeException e
      rr <-
        mkErrorResult
          env
          "run"
          (rqModel req)
          quant
          (rqCtx req)
          (rqGpu req)
          (rqPromptName req)
          loadMs
          "ошибка запроса"
          msg
      addResult (envStore env) rr
      publishResult env rr
      send $
        object
          [ "type" .= ("run_error" :: Text)
          , "id" .= rqId req
          , "message" .= msg
          , "result" .= rr
          ]
    Right (st, peaks) -> do
      rr <-
        mkStatsResult
          env
          "run"
          (rqModel req)
          quant
          (rqCtx req)
          (rqGpu req)
          (rqPromptName req)
          st
          peaks
          loadMs
          "стриминг"
      addResult (envStore env) rr
      publishResult env rr
      send $
        object
          [ "type" .= ("run_done" :: Text)
          , "id" .= rqId req
          , "result" .= rr
          , "text" .= csText st
          ]

-- ---------------------------------------------------------------------------
-- Sweeps

data SweepReq = SweepReq
  { srModel :: Text
  , srContexts :: [Int]
  , srGpu :: Text
  , srPrompt :: Text
  , srMaxTokens :: Int
  }

instance FromJSON SweepReq where
  parseJSON = withObject "SweepReq" $ \o ->
    SweepReq
      <$> o .: "model"
      <*> o .:? "contexts" .!= [2048, 4096, 8192, 16384, 32768]
      <*> o .:? "gpu" .!= "max"
      <*> o .:? "prompt" .!= ""
      <*> o .:? "maxTokens" .!= 128

data OffloadReq = OffloadReq
  { orModel :: Text
  , orRatios :: [Double]
  , orCtx :: Int
  , orMaxTokens :: Int
  }

instance FromJSON OffloadReq where
  parseJSON = withObject "OffloadReq" $ \o ->
    OffloadReq
      <$> o .: "model"
      <*> o .:? "ratios" .!= [0, 0.5, 1]
      <*> o .:? "ctx" .!= 4096
      <*> o .:? "maxTokens" .!= 128

data BoundaryReq = BoundaryReq
  { brModel :: Text
  , brCtx :: Int
  , brSizes :: [Int]
  }

instance FromJSON BoundaryReq where
  parseJSON = withObject "BoundaryReq" $ \o ->
    BoundaryReq
      <$> o .: "model"
      <*> o .:? "ctx" .!= 4096
      <*> o .:? "sizes" .!= [500, 1000, 2000, 3500, 5000]

data BigModelReq = BigModelReq
  { bgModel :: Text
  , bgCtx :: Int
  , bgGpu :: Text
  }

instance FromJSON BigModelReq where
  parseJSON = withObject "BigModelReq" $ \o ->
    BigModelReq
      <$> o .: "model"
      <*> o .:? "ctx" .!= 4096
      <*> o .:? "gpu" .!= "max"

defaultPrompt :: Text
defaultPrompt =
  "Объясни в 5 пунктах разницу между MoE и dense моделью, приведи примеры."

data BusyError = BusyError

instance Show BusyError where
  show _ = "занято: дождитесь завершения текущей операции"

instance Exception BusyError

withBusy :: Env -> IO a -> IO a
withBusy env act = do
  got <- tryTakeMVar (envBusy env)
  case got of
    Nothing -> throwIO BusyError
    Just () -> act `finally` putMVar (envBusy env) ()

contextSweep :: Env -> SweepReq -> (Double -> Text -> IO ()) -> IO Value
contextSweep env req report = withBusy env $ do
  let cfg = envCfg env
      model = srModel req
      ctxs = srContexts req
      gpu = srGpu req
      prompt =
        (if T.null (srPrompt req) then defaultPrompt else srPrompt req)
          <> "\n/no_think"
      n = max 1 (length ctxs)
  quant <- quantFor env model
  rs <- forM (zip [1 :: Int ..] ctxs) $ \(i, ctx) -> do
    report (fromIntegral (i - 1) / fromIntegral n :: Double) ("ctx=" <> ctxText ctx <> ": выгрузка")
    _ <- lmsUnload cfg Nothing
    let ident = makeIdent model ctx gpu
    lr <- lmsLoad cfg model ctx gpu 900 ident
    case lr of
      Left e -> do
        rr <- mkErrorResult env "ctx" model quant ctx gpu "ctx-sweep" 0 "загрузка не удалась" e
        addAndPublish env rr
        report (fromIntegral i / fromIntegral n :: Double) ("ctx=" <> ctxText ctx <> ": ошибка")
        pure rr
      Right li -> do
        report (fromIntegral i / fromIntegral n :: Double) ("ctx=" <> ctxText ctx <> ": запрос")
        r <-
          try (withPeaks (envGpu env) (chatOnce (envLm env) ident prompt (srMaxTokens req))) ::
            IO (Either SomeException (ChatStats, Hardware))
        case r of
          Left e -> do
            rr <-
              mkErrorResult
                env
                "ctx"
                model
                quant
                ctx
                gpu
                ("ctx=" <> ctxText ctx)
                (liMs li)
                "запрос не удался"
                (describeException e)
            addAndPublish env rr
            pure rr
          Right (st, peaks) -> do
            rr <-
              mkStatsResult
                env
                "ctx"
                model
                quant
                ctx
                gpu
                ("ctx=" <> ctxText ctx)
                st
                peaks
                (liMs li)
                "context sweep"
            addAndPublish env rr
            pure rr
  pure $ object ["results" .= rs]

offloadSweep :: Env -> OffloadReq -> (Double -> Text -> IO ()) -> IO Value
offloadSweep env req report = withBusy env $ do
  let cfg = envCfg env
      model = orModel req
      ratios = orRatios req
      ctx = orCtx req
      n = max 1 (length ratios)
  quant <- quantFor env model
  rs <- forM (zip [1 :: Int ..] ratios) $ \(i, ratio) -> do
    let gpu = gpuText ratio
        ident = makeIdent model ctx ("r" <> gpu)
    report (fromIntegral (i - 1) / fromIntegral n :: Double) ("gpu=" <> gpu <> ": выгрузка")
    _ <- lmsUnload cfg Nothing
    lr <- lmsLoad cfg model ctx gpu 900 ident
    case lr of
      Left e -> do
        rr <- mkErrorResult env "offload" model quant ctx gpu "offload-sweep" 0 "загрузка не удалась" e
        addAndPublish env rr
        pure rr
      Right li -> do
        report (fromIntegral i / fromIntegral n :: Double) ("gpu=" <> gpu <> ": запрос")
        r <-
          try
            ( withPeaks
                (envGpu env)
                (chatOnce (envLm env) ident (defaultPrompt <> "\n/no_think") (orMaxTokens req))
            ) ::
            IO (Either SomeException (ChatStats, Hardware))
        case r of
          Left e -> do
            rr <-
              mkErrorResult
                env
                "offload"
                model
                quant
                ctx
                gpu
                ("gpu=" <> gpu)
                (liMs li)
                "запрос не удался"
                (describeException e)
            addAndPublish env rr
            pure rr
          Right (st, peaks) -> do
            rr <-
              mkStatsResult
                env
                "offload"
                model
                quant
                ctx
                gpu
                ("gpu=" <> gpu)
                st
                peaks
                (liMs li)
                "offload sweep"
            addAndPublish env rr
            pure rr
  pure $ object ["results" .= rs]

boundaryContext :: Env -> BoundaryReq -> (Double -> Text -> IO ()) -> IO Value
boundaryContext env req report = withBusy env $ do
  let cfg = envCfg env
      model = brModel req
      ctx = max 1024 (brCtx req)
      sizes = brSizes req
      gpu = "max"
      ident = makeIdent model ctx gpu
      n = max 1 (length sizes)
  quant <- quantFor env model
  _ <- lmsUnload cfg Nothing
  lr <- lmsLoad cfg model ctx gpu 600 ident
  case lr of
    Left e -> do
      rr <- mkErrorResult env "boundary-ctx" model quant ctx gpu "контекст" 0 "не удалось загрузить модель" e
      addAndPublish env rr
      pure $ object ["results" .= [rr]]
    Right li -> do
      rs <- forM (zip [1 :: Int ..] sizes) $ \(i, size) -> do
        report (fromIntegral (i - 1) / fromIntegral n :: Double) ("промпт ≈" <> T.pack (show size) <> " токенов")
        r <-
          try (withPeaks (envGpu env) (chatOnce (envLm env) ident (fillerPrompt size) 8)) ::
            IO (Either SomeException (ChatStats, Hardware))
        case r of
          Left e -> do
            rr <-
              mkErrorResult
                env
                "boundary-ctx"
                model
                quant
                ctx
                gpu
                ("prompt≈" <> T.pack (show size))
                (liMs li)
                "граница: отказ"
                (describeException e)
            addAndPublish env rr
            pure rr
          Right (st, peaks) -> do
            rr <-
              mkStatsResult
                env
                "boundary-ctx"
                model
                quant
                ctx
                gpu
                ("prompt≈" <> T.pack (show size))
                st
                peaks
                (liMs li)
                "граница: ответ"
            addAndPublish env rr
            pure rr
      pure $ object ["results" .= rs]

boundaryBigModel :: Env -> BigModelReq -> (Double -> Text -> IO ()) -> IO Value
boundaryBigModel env req report = withBusy env $ do
  let cfg = envCfg env
      model = bgModel req
      ctx = bgCtx req
      gpu = bgGpu req
      ident = makeIdent model ctx gpu
  quant <- quantFor env model
  report 0.05 "выгрузка"
  _ <- lmsUnload cfg Nothing
  report 0.15 ("загрузка " <> model)
  lr <- lmsLoad cfg model ctx gpu 600 ident
  case lr of
    Left e -> do
      rr <- mkErrorResult env "boundary-model" model quant ctx gpu "большая модель" 0 "загрузка не удалась" e
      addAndPublish env rr
      pure $ object ["results" .= [rr]]
    Right li -> do
      report 0.7 "запрос"
      r <-
        try
          ( withPeaks (envGpu env) $
              chatOnce (envLm env) ident "Скажи одним предложением, что такое MoE.\n/no_think" 64
          ) ::
          IO (Either SomeException (ChatStats, Hardware))
      case r of
        Left e -> do
          rr <-
            mkErrorResult
              env
              "boundary-model"
              model
              quant
              ctx
              gpu
              "большая модель"
              (liMs li)
              "запрос не удался"
              (describeException e)
          addAndPublish env rr
          pure $ object ["results" .= [rr]]
        Right (st, peaks) -> do
          rr <-
            mkStatsResult
              env
              "boundary-model"
              model
              quant
              ctx
              gpu
              "большая модель"
              st
              peaks
              (liMs li)
              "модель больше VRAM: частичный offload"
          addAndPublish env rr
          pure $ object ["results" .= [rr]]

-- ---------------------------------------------------------------------------
-- Helpers

quantFor :: Env -> Text -> IO Text
quantFor env model = do
  ms <- readTVarIO (envModels env)
  pure $ maybe "" mQuant (find ((== model) . mKey) ms)

tokensPerSecond :: ChatStats -> Double
tokensPerSecond st
  | csCompletionTokens st <= 0 = 0
  | genMs < 20 = fromIntegral (csCompletionTokens st) * 1000 / fromIntegral (max 1 (csTotalMs st))
  | otherwise = fromIntegral (csCompletionTokens st) * 1000 / fromIntegral genMs
  where
    genMs = csTotalMs st - csTtftMs st

mkStatsResult ::
  Env ->
  Text ->
  Text ->
  Text ->
  Int ->
  Text ->
  Text ->
  ChatStats ->
  Hardware ->
  Int ->
  Text ->
  IO RunResult
mkStatsResult env kind model quant ctx gpu pname st peaks loadMs note = do
  rid <- newRunId env
  now <- getCurrentTime
  let tps = tokensPerSecond st
  pure
    RunResult
      { rrId = rid
      , rrAt = now
      , rrKind = kind
      , rrModel = model
      , rrQuant = quant
      , rrCtx = ctx
      , rrGpu = gpu
      , rrPromptName = pname
      , rrPromptTokens = csPromptTokens st
      , rrCompletionTokens = csCompletionTokens st
      , rrReasoningTokens = csReasoningTokens st
      , rrTtftMs = csTtftMs st
      , rrTotalMs = csTotalMs st
      , rrTokPerSec = tps
      , rrVramPeakMb = hwVramUsedMb peaks
      , rrRamPeakMb = hwRamUsedMb peaks
      , rrLoadMs = loadMs
      , rrNote = note
      , rrError = Nothing
      }

mkErrorResult ::
  Env ->
  Text ->
  Text ->
  Text ->
  Int ->
  Text ->
  Text ->
  Int ->
  Text ->
  Text ->
  IO RunResult
mkErrorResult env kind model quant ctx gpu pname loadMs note err = do
  rid <- newRunId env
  now <- getCurrentTime
  pure
    RunResult
      { rrId = rid
      , rrAt = now
      , rrKind = kind
      , rrModel = model
      , rrQuant = quant
      , rrCtx = ctx
      , rrGpu = gpu
      , rrPromptName = pname
      , rrPromptTokens = 0
      , rrCompletionTokens = 0
      , rrReasoningTokens = 0
      , rrTtftMs = 0
      , rrTotalMs = 0
      , rrTokPerSec = 0
      , rrVramPeakMb = 0
      , rrRamPeakMb = 0
      , rrLoadMs = loadMs
      , rrNote = note
      , rrError = Just err
      }

newRunId :: Env -> IO Text
newRunId env = do
  n <- atomically $ do
    c <- readTVar (envRuns env)
    writeTVar (envRuns env) (c + 1)
    pure c
  now <- getCurrentTime
  pure $
    "r"
      <> T.pack (show n)
      <> "-"
      <> T.pack (show (round (utcTimeToPOSIXSeconds now * 1000) :: Integer))

addAndPublish :: Env -> RunResult -> IO ()
addAndPublish env rr = do
  addResult (envStore env) rr
  publishResult env rr

publishResult :: Env -> RunResult -> IO ()
publishResult env rr =
  publish (envBus env) (object ["type" .= ("result_added" :: Text), "result" .= rr])

describeException :: SomeException -> Text
describeException e =
  case fromException e of
    Just (LmHttpError st msgBody)
      | st == 200 -> T.take 400 msgBody
      | otherwise -> "HTTP " <> T.pack (show st) <> ": " <> T.take 300 msgBody
    Nothing -> T.take 300 (T.pack (show e))

makeIdent :: Text -> Int -> Text -> Text
makeIdent model ctx gpu =
  "d26-"
    <> sanitize model
    <> "-c"
    <> T.pack (show ctx)
    <> "-g"
    <> sanitize gpu
  where
    sanitize = T.map (\c -> if isAlphaNum c then c else '-') . T.toLower

gpuText :: Double -> Text
gpuText r
  | r >= 1 = "max"
  | r <= 0 = "off"
  | otherwise = T.pack (show r)

ctxText :: Int -> Text
ctxText n
  | n >= 1024 = T.pack (show (n `div` 1024)) <> "k"
  | otherwise = T.pack (show n)

fillerPrompt :: Int -> Text
fillerPrompt n =
  "Прочитай текст и ответь одним словом: сколько раз в нём встречается слово «токен»?\n/no_think\n\n"
    <> T.replicate (max 1 (n `div` 6)) "Локальная модель считает токены. "
