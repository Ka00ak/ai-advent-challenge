{-# LANGUAGE OverloadedStrings #-}

module Day28.Web (mkApp) where

import Control.Concurrent (forkIO, threadDelay)
import Control.Concurrent.Async (Async, AsyncCancelled (..), async, cancel)
import Control.Concurrent.MVar (MVar, newMVar, withMVar)
import Control.Concurrent.STM
import Control.Exception (SomeException, finally, fromException, try)
import Control.Monad (forever, void, when)
import Data.Aeson
import Data.Aeson.Types (parseMaybe)
import qualified Data.ByteString as BS
import qualified Data.ByteString.Lazy as BL
import Data.List (find)
import Data.Map.Strict (Map)
import qualified Data.Map.Strict as Map
import Data.Maybe (fromMaybe, isJust)
import Data.Text (Text)
import qualified Data.Text as T
import qualified Data.Text.Lazy as TL
import Data.Time
import Data.Time.Clock.POSIX (utcTimeToPOSIXSeconds)
import Day28.ApiLog
import Day28.Bench
import Day28.Config
import Day28.Hardware
import Day28.Lms
import Day28.LMStudio
import Day28.OpenAI
import Day28.Page
import Day28.Rag
import Day28.RagFlow
import Day28.Types
import Lucid (renderText)
import Network.HTTP.Types.Status (status204, status404)
import Network.Wai (Application)
import Network.Wai.Handler.WebSockets (websocketsOr)
import qualified Network.WebSockets as WS
import System.Directory (doesFileExist)
import System.FilePath ((</>))
import Text.Printf (printf)
import Web.Scotty

data Bus = Bus (TVar [TChan Value])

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

data Env = Env
  { envCfg :: Config
  , envLm :: LmClient
  , envIndex :: RagIndex
  , envLog :: ApiLog
  , envBus :: Bus
  , envModels :: TVar [ModelInfo]
  , envLmUp :: TVar Bool
  , envLoaded :: TVar [PsEntry]
  , envGpu :: GpuPaths
  , envBench :: TVar BenchState
  , envLock :: MVar ()
  , envJobs :: TVar (Map Text (Async ()))
  , envCounter :: TVar Int
  }

mkApp :: Config -> IO Application
mkApp cfg = do
  lm <- newLmClient cfg
  gpu <- detectGpu
  bus <- newBus
  idx <- loadRagIndex (cfgIndexDir cfg)
  logStore <- newApiLog
  modelsTv <- newTVarIO []
  upTv <- newTVarIO False
  loadedTv <- newTVarIO []
  benchTv <- newTVarIO idleBenchState
  lock <- newMVar ()
  jobs <- newTVarIO Map.empty
  counter <- newTVarIO 0
  let env =
        Env
          { envCfg = cfg
          , envLm = lm
          , envIndex = idx
          , envLog = logStore
          , envBus = bus
          , envModels = modelsTv
          , envLmUp = upTv
          , envLoaded = loadedTv
          , envGpu = gpu
          , envBench = benchTv
          , envLock = lock
          , envJobs = jobs
          , envCounter = counter
          }
  let summary = ragIndexSummary idx
      chunksText =
        case isStrategies summary of
          [] -> "нет данных"
          xs -> T.intercalate ", " [ssName s <> ": " <> T.pack (show (ssChunks s)) | s <- xs]
  putStrLn $ " index     " <> cfgIndexDir cfg <> " (" <> T.unpack chunksText <> ", " <> show (isLoadMs summary) <> " ms)"
  refreshModels env
  _ <- forkIO $ statusLoop env
  _ <- forkIO $ modelsLoop env
  app <- scottyApp (routes env)
  pure $ websocketsOr WS.defaultConnectionOptions (wsApp env) app

refreshModels :: Env -> IO ()
refreshModels env = do
  r <- listModels (envCfg env)
  case r of
    Right ms -> atomically $ writeTVar (envModels env) ms
    Left _ -> pure ()

statusLoop :: Env -> IO ()
statusLoop env = forever $ do
  hw <- sampleHardware (envGpu env)
  up <- lmHealthy (envLm env)
  ps <- lmsPs (envCfg env)
  let loaded = either (const []) id ps
  atomically $ do
    writeTVar (envLmUp env) up
    writeTVar (envLoaded env) loaded
  publish (envBus env) $
    object
      [ "type" .= ("state" :: Text)
      , "lmUp" .= up
      , "hardware" .= hw
      , "loaded" .= loaded
      ]
  threadDelay 2000000

modelsLoop :: Env -> IO ()
modelsLoop env = forever $ do
  threadDelay 15000000
  r <- listModels (envCfg env)
  case r of
    Right ms -> do
      atomically $ writeTVar (envModels env) ms
      publish (envBus env) (object ["type" .= ("models" :: Text), "models" .= ms])
    Left _ -> pure ()

routes :: Env -> ScottyM ()
routes env = do
  get "/" $ do
    hw <- liftIO $ sampleHardware (envGpu env)
    ms <- liftIO $ readTVarIO (envModels env)
    up <- liftIO $ readTVarIO (envLmUp env)
    loaded <- liftIO $ readTVarIO (envLoaded env)
    let cfg = envCfg env
    html $
      renderText $
        chatPage
          ms
          hw
          up
          loaded
          (ragIndexSummary (envIndex env))
          (isJust (cfgCloudKey cfg))
          (cfgCloudModel cfg)
          (cfgCloudBase cfg)

  get "/api/health" $ do
    up <- liftIO $ readTVarIO (envLmUp env)
    json $ object ["ok" .= True, "lmUp" .= up, "index" .= ragIndexSummary (envIndex env)]
  get "/api/index" $ json (ragIndexSummary (envIndex env))
  get "/api/log" $ do
    logs <- liftIO $ listApiLog (envLog env)
    json logs
  get "/api/log/export" $ do
    logs <- liftIO $ listApiLog (envLog env)
    setHeader "Content-Disposition" "attachment; filename=day28-api-log.json"
    json logs
  get "/api/bench" $ do
    st <- liftIO $ readTVarIO (envBench env)
    json st
  get "/api/search" $ do
    q <- fromMaybe "" <$> queryParamMaybe "q"
    strategy <- fromMaybe "structural" <$> queryParamMaybe "strategy"
    topK <- fromMaybe 5 <$> queryParamMaybe "topK"
    t0 <- liftIO getCurrentTime
    let hitsE = searchIndex (envIndex env) strategy q topK
    t1 <- liftIO getCurrentTime
    let ms = round (diffUTCTime t1 t0 * 1000) :: Int
    case hitsE of
      Left err -> json $ object ["ok" .= False, "error" .= err, "hits" .= ([] :: [Hit]), "elapsedMs" .= ms]
      Right hits -> json $ object ["ok" .= True, "hits" .= hits, "elapsedMs" .= ms]

  post "/api/rag" $ do
    req <- jsonData
    r <- liftIO $ withMVar (envLock env) $ \_ -> runRagPipeline (ragRuntime env) (req :: RagRequest)
    liftIO $ publish (envBus env) $ object ["type" .= ("rag_result" :: Text), "result" .= r]
    json r
  post "/api/benchmark" $ do
    req <- jsonData
    st <- liftIO $ readTVarIO (envBench env)
    if bsStatus st == "running"
      then json $ object ["ok" .= False, "error" .= ("бенчмарк уже выполняется" :: Text)]
      else do
        jid <- liftIO $ startBenchmarkJob env (req :: BenchRequest)
        json $ object ["ok" .= True, "jobId" .= jid]

  get "/styles.css" $ serveAsset env "styles.css" "text/css; charset=utf-8"
  get "/app.js" $ serveAsset env "app.js" "application/javascript; charset=utf-8"
  get "/vendor/:name" $ do
    name <- (pathParam "name" :: ActionM Text)
    case name of
      "alpine.min.js" -> serveAsset env "vendor/alpine.min.js" "application/javascript; charset=utf-8"
      "chart.umd.min.js" -> serveAsset env "vendor/chart.umd.min.js" "application/javascript; charset=utf-8"
      "htmx.min.js" -> serveAsset env "vendor/htmx.min.js" "application/javascript; charset=utf-8"
      _ -> status status404 >> text "not found"
  get "/favicon.ico" $ status status204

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

-- Websocket -------------------------------------------------------------------

wsApp :: Env -> WS.ServerApp
wsApp env pending = do
  conn <- WS.acceptRequest pending
  connId <- newConnId env
  out <- newTChanIO
  (cin, unsub) <- subscribe (envBus env)
  writer <- async $ forever $ do
    v <- atomically (readTChan out)
    WS.sendTextData conn (BL.toStrict (encode v))
  relay <- async $ forever $ do
    v <- atomically (readTChan cin)
    atomically (writeTChan out v)
  let send v = atomically $ writeTChan out v
  sendHello env send
  let loop = do
        msg <- WS.receiveData conn
        case eitherDecodeStrict' msg of
          Left _ -> pure ()
          Right v -> handleMessage env connId send v
        loop
  WS.withPingThread conn 30 (pure ()) $ do
    loop
      `finally` ( do
                    cancel writer
                    cancel relay
                    unsub
                    cleanupConn env connId
                )

newConnId :: Env -> IO Text
newConnId env = do
  n <- atomically $ do
    c <- readTVar (envCounter env)
    writeTVar (envCounter env) (c + 1)
    pure c
  now <- getCurrentTime
  pure $
    "c"
      <> T.pack (show n)
      <> "-"
      <> T.pack (show (round (utcTimeToPOSIXSeconds now * 1000) :: Integer))

sendHello :: Env -> (Value -> IO ()) -> IO ()
sendHello env send = do
  ms <- readTVarIO (envModels env)
  up <- readTVarIO (envLmUp env)
  loaded <- readTVarIO (envLoaded env)
  hw <- sampleHardware (envGpu env)
  logs <- listApiLog (envLog env)
  bench <- readTVarIO (envBench env)
  let cfg = envCfg env
  send $
    object
      [ "type" .= ("hello" :: Text)
      , "models" .= ms
      , "lmUp" .= up
      , "loaded" .= loaded
      , "hardware" .= hw
      , "index" .= ragIndexSummary (envIndex env)
      , "logs" .= logs
      , "bench" .= bench
      , "cloud"
          .= object
            [ "configured" .= isJust (cfgCloudKey cfg)
            , "model" .= cfgCloudModel cfg
            , "base" .= cfgCloudBase cfg
            ]
      , "defaults"
          .= object
            [ "strategy" .= ("structural" :: Text)
            , "topK" .= (5 :: Int)
            , "mode" .= ("full" :: Text)
            , "maxTokens" .= (700 :: Int)
            , "strict" .= True
            , "maxRetries" .= (2 :: Int)
            , "provider" .= ("local" :: Text)
            , "ctx" .= (4096 :: Int)
            , "gpu" .= ("max" :: Text)
            ]
      ]

cleanupConn :: Env -> Text -> IO ()
cleanupConn env _connId = do
  n <- cancelAllJobs env
  when (n > 0) $ publishEvent env "cancel" "клиент отключился — активные задачи остановлены"

data LoadReq = LoadReq
  { lrModel :: Text
  , lrCtx :: Int
  , lrGpu :: Text
  }

instance FromJSON LoadReq where
  parseJSON = withObject "LoadReq" $ \o ->
    LoadReq
      <$> o .:? "model" .!= ""
      <*> o .:? "ctx" .!= 4096
      <*> o .:? "gpu" .!= "max"

data SearchReq = SearchReq
  { sqQuery :: Text
  , sqStrategy :: Text
  , sqTopK :: Int
  }

instance FromJSON SearchReq where
  parseJSON = withObject "SearchReq" $ \o ->
    SearchReq
      <$> o .: "query"
      <*> o .:? "strategy" .!= "structural"
      <*> o .:? "topK" .!= 5

handleMessage :: Env -> Text -> (Value -> IO ()) -> Value -> IO ()
handleMessage env _connId send v =
  case v of
    Object o ->
      case parseMaybe (.: "action") o :: Maybe Text of
        Just "rag" -> withReq handleRag
        Just "benchmark" -> withReq handleBench
        Just "search" -> withReq handleSearch
        Just "load" -> withReq handleLoad
        Just "unload" -> handleUnload
        Just "cancel" -> handleCancel
        Just "clearLog" -> handleClearLog
        _ -> pure ()
    _ -> pure ()
  where
    withReq f = case fromJSON v of
      Success req -> f req
      Error e -> send $ object ["type" .= ("protocol_error" :: Text), "message" .= e]

    handleRag req = do
      jid <- newJobId env
      let request = req :: RagRequest
      publish (envBus env) $
        object
          [ "type" .= ("rag_start" :: Text)
          , "jobId" .= jid
          , "question" .= rqQuestion request
          , "provider" .= rqProvider request
          ]
      a <- async $ do
        r <- try (withMVar (envLock env) $ \_ -> runRagPipeline (ragRuntime env) request)
        case r of
          Right res -> publish (envBus env) $ object ["type" .= ("rag_result" :: Text), "jobId" .= jid, "result" .= res]
          Left e -> publish (envBus env) $ object ["type" .= ("rag_error" :: Text), "jobId" .= jid, "error" .= describeException e]
        untrackJob env jid
      trackJob env jid a

    handleBench req = do
      st <- readTVarIO (envBench env)
      if bsStatus st == "running"
        then send $ object ["type" .= ("protocol_error" :: Text), "message" .= ("бенчмарк уже выполняется" :: Text)]
        else do
          jid <- startBenchmarkJob env (req :: BenchRequest)
          send $ object ["type" .= ("bench_started" :: Text), "jobId" .= jid]

    handleSearch req = do
      t0 <- getCurrentTime
      let hitsE = searchIndex (envIndex env) (sqStrategy req) (sqQuery req) (sqTopK req)
      t1 <- getCurrentTime
      let ms = round (diffUTCTime t1 t0 * 1000) :: Int
      case hitsE of
        Left err -> send $ object ["type" .= ("search_result" :: Text), "ok" .= False, "error" .= err, "elapsedMs" .= ms]
        Right hits -> send $ object ["type" .= ("search_result" :: Text), "ok" .= True, "hits" .= hits, "elapsedMs" .= ms]

    handleLoad req = do
      _ <- launchJob env $ withMVar (envLock env) $ \_ -> void (ensureLocalModel env (lrModel req) (lrCtx req) (lrGpu req))
      pure ()

    handleUnload = do
      _ <- launchJob env $ withMVar (envLock env) $ \_ -> do
        res <- lmsUnload (envCfg env) Nothing
        publish (envBus env) $
          object
            [ "type" .= ("unloaded" :: Text)
            , "ok" .= either (const False) (const True) res
            , "message" .= either id (const "все модели выгружены") res
            ]
      pure ()

    handleCancel = do
      n <- cancelAllJobs env
      publishEvent env "cancel" ("остановлено пользователем (задач: " <> T.pack (show n) <> ")")
      send $ object ["type" .= ("cancelled" :: Text), "jobs" .= n]

    handleClearLog = do
      clearApiLog (envLog env) (publish (envBus env))
      publishEvent env "log" "API-журнал очищен"

publishEvent :: Env -> Text -> Text -> IO ()
publishEvent env kind text = do
  now <- getCurrentTime
  publish (envBus env) $
    object
      [ "type" .= ("event" :: Text)
      , "at" .= now
      , "kind" .= kind
      , "text" .= text
      ]

newJobId :: Env -> IO Text
newJobId env = do
  n <- atomically $ do
    c <- readTVar (envCounter env)
    writeTVar (envCounter env) (c + 1)
    pure c
  pure ("j" <> T.pack (show n))

trackJob :: Env -> Text -> Async () -> IO ()
trackJob env jid a = atomically $ modifyTVar' (envJobs env) (Map.insert jid a)

untrackJob :: Env -> Text -> IO ()
untrackJob env jid = atomically $ modifyTVar' (envJobs env) (Map.delete jid)

launchJob :: Env -> IO () -> IO Text
launchJob env action = do
  jid <- newJobId env
  a <- async $ action `finally` untrackJob env jid
  trackJob env jid a
  pure jid

cancelAllJobs :: Env -> IO Int
cancelAllJobs env = do
  jobs <- readTVarIO (envJobs env)
  atomically $ writeTVar (envJobs env) Map.empty
  mapM_ cancel (Map.elems jobs)
  pure (Map.size jobs)

startBenchmarkJob :: Env -> BenchRequest -> IO Text
startBenchmarkJob env req = do
  now <- getCurrentTime
  let queued = idleBenchState {bsStatus = "running", bsMessage = "в очереди", bsStarted = Just now}
  publishBench env queued
  launchJob env $ do
    r <- try (withMVar (envLock env) $ \_ -> runBenchmark (ragRuntime env) req (publishBench env))
    case r of
      Right _ -> pure ()
      Left e -> do
        now2 <- getCurrentTime
        cur <- readTVarIO (envBench env)
        let reason = describeException e
            status = if isAsyncCancelled e then "cancelled" else "error"
        publishBench env cur {bsStatus = status, bsMessage = reason, bsError = Just reason, bsFinished = Just now2}

isAsyncCancelled :: SomeException -> Bool
isAsyncCancelled e = case fromException e :: Maybe AsyncCancelled of
  Just _ -> True
  Nothing -> False

publishBench :: Env -> BenchState -> IO ()
publishBench env st = do
  atomically $ writeTVar (envBench env) st
  publish (envBus env) $ object ["type" .= ("bench_state" :: Text), "bench" .= st]

ragRuntime :: Env -> RagRuntime
ragRuntime env =
  RagRuntime
    { rtManager = lcManager (envLm env)
    , rtLocalEndpoint = cfgLmUrl (envCfg env) <> "/v1/chat/completions"
    , rtIndex = envIndex env
    , rtLog = envLog env
    , rtStage = publish (envBus env)
    , rtLogPublish = publish (envBus env)
    , rtModels = envModels env
    , rtEnsureLoaded = ensureLocalModel env
    , rtCloud = cloudTarget (envCfg env)
    , rtCounter = envCounter env
    }

cloudTarget :: Config -> Maybe ChatTarget
cloudTarget cfg =
  case cfgCloudKey cfg of
    Nothing -> Nothing
    Just key ->
      Just
        ChatTarget
          { ctProvider = "cloud"
          , ctEndpoint = cloudEndpoint (cfgCloudBase cfg)
          , ctApiKey = Just key
          , ctModel = cfgCloudModel cfg
          }

cloudEndpoint :: Text -> Text
cloudEndpoint base
  | "/chat/completions" `T.isSuffixOf` base = base
  | otherwise = T.dropWhileEnd (== '/') base <> "/chat/completions"

ensureLocalModel :: Env -> Text -> Int -> Text -> IO (Either Text (Text, Int))
ensureLocalModel env model ctx gpu = do
  up <- lmHealthy (envLm env)
  if not up
    then do
      let err = "LM Studio не запущен на " <> cfgLmUrl (envCfg env)
      publish (envBus env) $ object ["type" .= ("load_error" :: Text), "error" .= err]
      pure (Left err)
    else do
      ps <- lmsPs (envCfg env)
      let loaded = either (const []) id ps
      case find (\p -> peModelKey p == model && peContext p == ctx && peStatus p == "idle") loaded of
        Just p -> pure (Right (peIdentifier p, 0))
        Nothing -> do
          ms0 <- readTVarIO (envModels env)
          m <- case find ((== model) . mKey) ms0 of
            Just m -> pure (Just m)
            Nothing -> do
              r <- listModels (envCfg env)
              case r of
                Left _ -> pure Nothing
                Right ms -> do
                  atomically $ writeTVar (envModels env) ms
                  pure (find ((== model) . mKey) ms)
          case m of
            Nothing -> do
              let err = "Модель не найдена в LM Studio: " <> model
              publish (envBus env) $ object ["type" .= ("load_error" :: Text), "error" .= err]
              pure (Left err)
            Just info -> do
              let ident = makeIdent model ctx gpu
              publish (envBus env) $
                object
                  [ "type" .= ("load_start" :: Text)
                  , "model" .= model
                  , "display" .= mDisplay info
                  , "ctx" .= ctx
                  , "gpu" .= gpu
                  , "sizeBytes" .= mSizeBytes info
                  , "phase" .= ("load" :: Text)
                  ]
              _ <- lmsUnload (envCfg env) Nothing
              t0 <- getCurrentTime
              publish (envBus env) $
                object
                  [ "type" .= ("load_progress" :: Text)
                  , "line" .= ("Загружаю " <> mDisplay info <> " (" <> sizeText (mSizeBytes info) <> ")…" :: Text)
                  , "elapsedMs" .= (0 :: Int)
                  ]
              res <-
                lmsLoadStreaming
                  (envCfg env)
                  model
                  ctx
                  gpu
                  3600
                  ident
                  ( \line -> do
                      now <- getCurrentTime
                      publish (envBus env) $
                        object
                          [ "type" .= ("load_progress" :: Text)
                          , "line" .= line
                          , "elapsedMs" .= (round (diffUTCTime now t0 * 1000) :: Int)
                          ]
                  )
              case res of
                Left e -> do
                  publish (envBus env) $ object ["type" .= ("load_error" :: Text), "error" .= e]
                  pure (Left e)
                Right li -> do
                  publish (envBus env) $
                    object
                      [ "type" .= ("load_done" :: Text)
                      , "loadMs" .= liMs li
                      , "model" .= model
                      , "ctx" .= ctx
                      , "identifier" .= ident
                      ]
                  pure (Right (ident, liMs li))

sizeText :: Integer -> Text
sizeText n = T.pack (printf "%.1f" (fromIntegral n / (1024 * 1024 * 1024 :: Double))) <> " GiB"

describeException :: SomeException -> Text
describeException e =
  case fromException e of
    Just AsyncCancelled -> "остановлено пользователем"
    Nothing -> T.pack (show e)
