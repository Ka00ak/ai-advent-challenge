{-# LANGUAGE OverloadedStrings #-}

module Day29.Web (mkApp) where

import Control.Concurrent (forkIO, threadDelay)
import Control.Concurrent.Async (Async, AsyncCancelled (..), async, cancel)
import Control.Concurrent.MVar (MVar, newMVar, withMVar)
import Control.Concurrent.STM
import Control.Exception (SomeException, finally, fromException, try)
import Control.Monad (forM_, forever, void, when)
import Data.Aeson
import Data.Aeson.Types (parseMaybe)
import qualified Data.ByteString as BS
import qualified Data.ByteString.Lazy as BL
import Data.List (find)
import Data.Map.Strict (Map)
import qualified Data.Map.Strict as Map
import Data.Text (Text)
import qualified Data.Text as T
import qualified Data.Text.Lazy as TL
import Data.Time
import Data.Time.Clock.POSIX (utcTimeToPOSIXSeconds)
import Day29.Bench
import Day29.Config
import Day29.Hardware
import Day29.Lms
import Day29.LMStudio
import Day29.Page
import Day29.Process (runCmdTimeout)
import Day29.Rag
import Day29.Store (saveReport)
import Day29.Types
import Lucid (renderText)
import Network.HTTP.Types.Status (status204, status404)
import Network.Wai (Application)
import Network.Wai.Handler.WebSockets (websocketsOr)
import qualified Network.WebSockets as WS
import System.Directory (doesFileExist)
import System.Exit (ExitCode (..))
import System.FilePath ((</>))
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
  , envGpu :: GpuPaths
  , envIndex :: RagIndex
  , envBus :: Bus
  , envModels :: TVar [ModelInfo]
  , envPlan :: TVar [VariantPlan]
  , envLoaded :: TVar [PsEntry]
  , envLmUp :: TVar Bool
  , envBench :: TVar BenchState
  , envLastReport :: TVar (Maybe Value)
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
  modelsTv <- newTVarIO []
  planTv <- newTVarIO []
  loadedTv <- newTVarIO []
  upTv <- newTVarIO False
  benchTv <- newTVarIO idleBenchState
  lastReport <- loadLastReport (cfgResultsDir cfg)
  lastReportTv <- newTVarIO lastReport
  lock <- newMVar ()
  jobs <- newTVarIO Map.empty
  counter <- newTVarIO 0
  let env =
        Env
          { envCfg = cfg
          , envLm = lm
          , envGpu = gpu
          , envIndex = idx
          , envBus = bus
          , envModels = modelsTv
          , envPlan = planTv
          , envLoaded = loadedTv
          , envLmUp = upTv
          , envBench = benchTv
          , envLastReport = lastReportTv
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
    Right ms -> do
      let plan = buildPlan (envCfg env) ms
      atomically $ do
        writeTVar (envModels env) ms
        writeTVar (envPlan env) plan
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
      let plan = buildPlan (envCfg env) ms
      atomically $ do
        writeTVar (envModels env) ms
        writeTVar (envPlan env) plan
      publish (envBus env) (object ["type" .= ("models" :: Text), "models" .= ms, "plan" .= plan])
    Left _ -> pure ()

routes :: Env -> ScottyM ()
routes env = do
  get "/" $ do
    hw <- liftIO $ sampleHardware (envGpu env)
    ms <- liftIO $ readTVarIO (envModels env)
    plan <- liftIO $ readTVarIO (envPlan env)
    up <- liftIO $ readTVarIO (envLmUp env)
    loaded <- liftIO $ readTVarIO (envLoaded env)
    bench <- liftIO $ readTVarIO (envBench env)
    let cfg = envCfg env
    html $
      renderText $
        labPage
          ms
          plan
          hw
          up
          loaded
          (ragIndexSummary (envIndex env))
          bench
          (cfgMaxTokens cfg)
          (cfgTopK cfg)
          (cfgRamBudgetMb cfg)
          (cfgQuestions cfg)

  get "/api/health" $ do
    up <- liftIO $ readTVarIO (envLmUp env)
    json $ object ["ok" .= True, "lmUp" .= up, "index" .= ragIndexSummary (envIndex env)]
  get "/api/models" $ do
    ms <- liftIO $ readTVarIO (envModels env)
    json ms
  get "/api/plan" $ do
    plan <- liftIO $ readTVarIO (envPlan env)
    json plan
  get "/api/bench" $ do
    st <- liftIO $ readTVarIO (envBench env)
    json st
  get "/api/results.json" $ do
    rep <- liftIO $ readTVarIO (envLastReport env)
    case rep of
      Nothing -> json (object ["ok" .= False, "error" .= ("отчёта пока нет" :: Text)])
      Just r -> json r
  get "/api/results/summary.csv" $ serveResultFile env "day29-summary.csv"
  get "/api/results/questions.csv" $ serveResultFile env "day29-questions.csv"

  post "/api/benchmark" $ do
    req <- jsonData
    st <- liftIO $ readTVarIO (envBench env)
    if bsStatus st == "running"
      then json $ object ["ok" .= False, "error" .= ("прогон уже выполняется" :: Text)]
      else do
        jid <- liftIO $ startBenchmarkJob env (req :: BenchRequest)
        json $ object ["ok" .= True, "jobId" .= jid]

  post "/api/cancel" $ do
    n <- liftIO $ cancelAllJobs env
    _ <- liftIO $ lmsUnload (envCfg env) Nothing
    now <- liftIO getCurrentTime
    cur <- liftIO $ readTVarIO (envBench env)
    let st = cur {bsStatus = "cancelled", bsPhase = "cancelled", bsError = Nothing, bsMessage = "остановлено через API", bsFinished = Just now}
    liftIO $ publishBench env st
    json $ object ["ok" .= True, "jobs" .= n]

  get "/styles.css" $ serveAsset env "styles.css" "text/css; charset=utf-8"
  get "/app.js" $ serveAsset env "app.js" "application/javascript; charset=utf-8"
  get "/vendor/:name" $ do
    name <- (pathParam "name" :: ActionM Text)
    case name of
      "alpine.min.js" -> serveAsset env "vendor/alpine.min.js" "application/javascript; charset=utf-8"
      "chart.umd.min.js" -> serveAsset env "vendor/chart.umd.min.js" "application/javascript; charset=utf-8"
      _ -> status status404 >> text "not found"
  get "/favicon.ico" $ status status204

serveResultFile :: Env -> FilePath -> ActionM ()
serveResultFile env name = do
  let p = cfgResultsDir (envCfg env) </> name
  exists <- liftIO $ doesFileExist p
  if exists
    then do
      bs <- liftIO $ BS.readFile p
      setHeader "Content-Type" "text/csv; charset=utf-8"
      setHeader "Content-Disposition" (TL.fromStrict ("attachment; filename=" <> T.pack name))
      raw (BL.fromStrict bs)
    else text "отчёта пока нет"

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
  plan <- readTVarIO (envPlan env)
  up <- readTVarIO (envLmUp env)
  loaded <- readTVarIO (envLoaded env)
  hw <- sampleHardware (envGpu env)
  bench <- readTVarIO (envBench env)
  lastRep <- readTVarIO (envLastReport env)
  let cfg = envCfg env
  send $
    object
      [ "type" .= ("hello" :: Text)
      , "models" .= ms
      , "plan" .= plan
      , "lmUp" .= up
      , "loaded" .= loaded
      , "hardware" .= hw
      , "index" .= ragIndexSummary (envIndex env)
      , "bench" .= bench
      , "lastReport" .= lastRep
      , "defaults"
          .= object
            [ "maxTokens" .= cfgMaxTokens cfg
            , "topK" .= cfgTopK cfg
            , "gpu" .= ("max" :: Text)
            , "ramBudgetMb" .= cfgRamBudgetMb cfg
            , "questions" .= cfgQuestions cfg
            , "profile" .= ("full" :: Text)
            ]
      ]

cleanupConn :: Env -> Text -> IO ()
cleanupConn env _connId = do
  n <- cancelAllJobs env
  when (n > 0) $ publishEvent env "cancel" "клиент отключился — активные задачи остановлены"

data LoadReq = LoadReq
  { lrKey :: Text
  }

instance FromJSON LoadReq where
  parseJSON = withObject "LoadReq" $ \o -> LoadReq <$> o .: "key"

handleMessage :: Env -> Text -> (Value -> IO ()) -> Value -> IO ()
handleMessage env _connId send v =
  case v of
    Object o ->
      case parseMaybe (.: "action") o :: Maybe Text of
        Just "benchmark" -> withReq handleBench
        Just "cancel" -> handleCancel
        Just "load" -> withReq handleLoad
        Just "unload" -> handleUnload
        Just "download" -> handleDownload
        Just "refresh" -> do
          refreshModels env
          ms <- readTVarIO (envModels env)
          plan <- readTVarIO (envPlan env)
          publish (envBus env) (object ["type" .= ("models" :: Text), "models" .= ms, "plan" .= plan])
        Just "reset" -> do
          atomically $ writeTVar (envBench env) idleBenchState
          atomically $ writeTVar (envLastReport env) Nothing
          publishBench env idleBenchState
        _ -> pure ()
    _ -> pure ()
  where
    withReq f = case fromJSON v of
      Success req -> f req
      Error e -> send $ object ["type" .= ("protocol_error" :: Text), "message" .= e]

    handleBench req = do
      st <- readTVarIO (envBench env)
      if bsStatus st == "running"
        then send $ object ["type" .= ("protocol_error" :: Text), "message" .= ("прогон уже выполняется" :: Text)]
        else do
          jid <- startBenchmarkJob env (req :: BenchRequest)
          send $ object ["type" .= ("bench_started" :: Text), "jobId" .= jid]

    handleLoad req = do
      plan <- readTVarIO (envPlan env)
      case find ((== lrKey req) . vpKey) plan of
        Nothing -> send $ object ["type" .= ("protocol_error" :: Text), "message" .= ("вариант не найден" :: Text)]
        Just vp -> do
          _ <- launchJob env $ withMVar (envLock env) $ \_ -> void (ensureVariantLoaded env vp)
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
      _ <- lmsUnload (envCfg env) Nothing
      publishEvent env "cancel" ("остановлено пользователем (задач: " <> T.pack (show n) <> ")")
      now <- getCurrentTime
      cur <- readTVarIO (envBench env)
      let st = cur {bsStatus = "cancelled", bsPhase = "cancelled", bsError = Nothing, bsMessage = "остановлено пользователем", bsFinished = Just now}
      publishBench env st
      send $ object ["type" .= ("cancelled" :: Text), "jobs" .= n]

    handleDownload = do
      plan <- readTVarIO (envPlan env)
      let missing = [p | p <- plan, not (vpAvailable p), not (T.null (vpModelKey p))]
      _ <- launchJob env $ do
        forM_ missing $ \p -> do
          publishEvent env "download" ("скачиваю " <> vpModelKey p)
          r <- (try (runCmdTimeout 1800 (cfgLmsBin (envCfg env)) ["get", T.unpack (vpModelKey p), "-y"]) :: IO (Either SomeException (ExitCode, Text, Text)))
          case r of
            Left e -> publishEvent env "download-error" (T.take 300 (T.pack (show e)))
            Right (ec, out, err) ->
              publishEvent env "download" (T.take 300 (if ec == ExitSuccess then "готово: " <> vpModelKey p else "ошибка: " <> err <> out))
        refreshModels env
        ms <- readTVarIO (envModels env)
        plan' <- readTVarIO (envPlan env)
        publish (envBus env) (object ["type" .= ("models" :: Text), "models" .= ms, "plan" .= plan'])
      pure ()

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
  let queued = idleBenchState {bsStatus = "running", bsPhase = "queued", bsMessage = "в очереди", bsStarted = Just now}
  publishBench env queued
  launchJob env $ do
    r <- (try (withMVar (envLock env) $ \_ -> do
      -- Refresh availability right before the run: the user may have just
      -- downloaded a quantization.
      refreshModels env
      ms <- readTVarIO (envModels env)
      let rt =
            BenchRuntime
              { rtConfig = envCfg env
              , rtLm = envLm env
              , rtGpu = envGpu env
              , rtIndex = envIndex env
              , rtPublish = publish (envBus env)
              }
      runBenchmark rt ms req (publishBench env)
      ) :: IO (Either SomeException BenchState))
    case r of
      Right _ -> pure ()
      Left e -> do
        now2 <- getCurrentTime
        cur <- readTVarIO (envBench env)
        let reason = describeException e
            status = if isAsyncCancelled e then "cancelled" else "error"
        _ <- lmsUnload (envCfg env) Nothing
        publishBench env cur {bsStatus = status, bsPhase = status, bsMessage = reason, bsError = Just reason, bsFinished = Just now2}
    -- Persist the last completed report.
    st <- readTVarIO (envBench env)
    case bsReport st of
      Just rep | bsStatus st == "done" -> do
        atomically $ writeTVar (envLastReport env) (Just (toJSON rep))
        r <- try (saveReport (cfgResultsDir (envCfg env)) rep) :: IO (Either SomeException ())
        case r of
          Left e -> publishEvent env "store" ("не удалось сохранить отчёт: " <> T.take 300 (T.pack (show e)))
          Right _ -> publishEvent env "store" ("отчёт сохранён в " <> T.pack (cfgResultsDir (envCfg env)))
      _ -> pure ()

isAsyncCancelled :: SomeException -> Bool
isAsyncCancelled e = case fromException e :: Maybe AsyncCancelled of
  Just _ -> True
  Nothing -> False

publishBench :: Env -> BenchState -> IO ()
publishBench env st = do
  atomically $ writeTVar (envBench env) st
  publish (envBus env) $ object ["type" .= ("bench_state" :: Text), "bench" .= st]

loadLastReport :: FilePath -> IO (Maybe Value)
loadLastReport dir = do
  let p = dir </> "day29-bench.json"
  exists <- doesFileExist p
  if not exists
    then pure Nothing
    else do
      r <- try (BL.readFile p) :: IO (Either SomeException BL.ByteString)
      pure $ case r of
        Left _ -> Nothing
        Right bs -> either (const Nothing) Just (eitherDecode bs)

ensureVariantLoaded :: Env -> VariantPlan -> IO (Either Text (Text, Int))
ensureVariantLoaded env vp = do
  let cfg = envCfg env
      ident = makeIdent (vpModelKey vp) (vpCtx vp) "max" <> "-" <> sanitize (vpTemplate vp)
  up <- lmHealthy (envLm env)
  if not up
    then do
      publishEvent env "load" "LM Studio offline"
      pure (Left "LM Studio не запущен")
    else do
      _ <- lmsUnload cfg Nothing
      publishEvent env "load" ("загружаю " <> vpModelKey vp <> " · ctx " <> T.pack (show (vpCtx vp)))
      t0 <- getCurrentTime
      let onLine line = do
            now <- getCurrentTime
            publish (envBus env) $
              object
                [ "type" .= ("load_progress" :: Text)
                , "line" .= line
                , "elapsedMs" .= (round (diffUTCTime now t0 * 1000) :: Int)
                ]
          doLoad
            | T.null (vpModelPath vp) =
                lmsLoadStreaming cfg (vpModelKey vp) (vpCtx vp) "max" 1800 ident onLine
            | otherwise =
                lmsLoadExactStreaming cfg (vpModelPath vp) (vpCtx vp) "max" 1800 ident onLine
      res <- doLoad
      case res of
        Left e -> do
          publishEvent env "load-error" e
          pure (Left e)
        Right li -> do
          publish (envBus env) $
            object
              [ "type" .= ("load_done" :: Text)
              , "loadMs" .= liMs li
              , "model" .= vpModelKey vp
              , "ctx" .= vpCtx vp
              , "identifier" .= ident
              , "label" .= vpLabel vp
              ]
          pure (Right (ident, liMs li))

sanitize :: Text -> Text
sanitize = T.map (\c -> if c `elem` ("abcdefghijklmnopqrstuvwxyz0123456789" :: String) then c else '-') . T.toLower

describeException :: SomeException -> Text
describeException e =
  case fromException e of
    Just AsyncCancelled -> "остановлено пользователем"
    Nothing -> T.take 400 (T.pack (show e))

