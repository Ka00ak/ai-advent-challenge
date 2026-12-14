{-# LANGUAGE OverloadedStrings #-}

module Day30.Web (mkApp) where

import Control.Concurrent (forkIO, threadDelay)
import Control.Concurrent.Async (Async, AsyncCancelled (..), async, cancel)
import Control.Concurrent.MVar (MVar, newMVar, withMVar)
import Control.Concurrent.STM
import Control.Exception (SomeException, finally, fromException, try)
import Control.Monad (forever, when)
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
import Day30.ApiLog
import Day30.Config
import Day30.Hybrid
import Day30.Lms
import Day30.Page
import Day30.Proxy
import Day30.Store
import Day30.Tasks
import Day30.Types
import Lucid (renderText)
import Network.HTTP.Client (Manager)
import Network.HTTP.Types.Status (status204, status404)
import Network.Wai (Application)
import Network.Wai.Handler.WebSockets (websocketsOr)
import qualified Network.WebSockets as WS
import System.Directory (doesFileExist)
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
  , envManager :: ManagerProxy
  , envLog :: ApiLog
  , envBus :: Bus
  , envNet :: TVar NetworkInfo
  , envForced :: TVar Bool
  , envLocal :: TVar LocalStatus
  , envRun :: TVar RunState
  , envLastOnline :: TVar (Maybe Value)
  , envLastOffline :: TVar (Maybe Value)
  , envLock :: MVar ()
  , envJobs :: TVar (Map Text (Async ()))
  , envCounter :: TVar Int
  }

-- | A tiny alias so this module does not expose http-client's Manager in its
-- public API.
type ManagerProxy = Manager

runtimeOf :: Env -> Runtime
runtimeOf env =
  Runtime
    { rtConfig = envCfg env
    , rtManager = envManager env
    , rtLog = envLog env
    , rtPublish = publish (envBus env)
    , rtNet = envNet env
    , rtForcedOffline = envForced env
    , rtLocal = envLocal env
    }

mkApp :: Config -> IO Application
mkApp cfg = do
  manager <- newProxyManager
  bus <- newBus
  logStore <- newApiLog
  netTv <- newTVarIO (emptyNetwork (isJust (cfgCloudKey cfg)))
  forcedTv <- newTVarIO (cfgForceOffline cfg)
  localTv <- newTVarIO emptyLocalStatus
  runTv <- newTVarIO idleRunState
  (lastOn, lastOff) <- loadLastReports (cfgResultsDir cfg)
  lastOnTv <- newTVarIO lastOn
  lastOffTv <- newTVarIO lastOff
  lock <- newMVar ()
  jobs <- newTVarIO Map.empty
  counter <- newTVarIO 0
  let env =
        Env
          { envCfg = cfg
          , envManager = manager
          , envLog = logStore
          , envBus = bus
          , envNet = netTv
          , envForced = forcedTv
          , envLocal = localTv
          , envRun = runTv
          , envLastOnline = lastOnTv
          , envLastOffline = lastOffTv
          , envLock = lock
          , envJobs = jobs
          , envCounter = counter
          }
  putStrLn $ " Day 30 · hybrid router"
  putStrLn $ "   local   " <> T.unpack (cfgLocalModelKey cfg) <> " · ctx " <> show (cfgLocalCtx cfg)
  putStrLn $ "   cloud   " <> T.unpack (cfgCloudModel cfg) <> " via server proxy · key " <> (if isJust (cfgCloudKey cfg) then "configured" else "missing")
  putStrLn $ "   ui      http://127.0.0.1:" <> show (cfgPort cfg)
  _ <- probeNetwork (runtimeOf env)
  refreshLocalStatus env
  _ <- forkIO $ do
    _ <- ensureLocal (runtimeOf env)
    refreshLocalStatus env
    pure ()
  _ <- forkIO $ statusLoop env
  app <- scottyApp (routes env)
  pure $ websocketsOr WS.defaultConnectionOptions (wsApp env) app

-- Status loop ------------------------------------------------------------------

statusLoop :: Env -> IO ()
statusLoop env = forever $ do
  _ <- probeNetwork (runtimeOf env)
  refreshLocalStatus env
  publishState env
  threadDelay (max 3 (cfgProbeSec (envCfg env)) * 1000000)

refreshLocalStatus :: Env -> IO ()
refreshLocalStatus env = do
  let cfg = envCfg env
  probe <- probeEndpoint (envManager env) (cfgLmUrl cfg) Nothing
  if not (prOnline probe)
    then atomically $ writeTVar (envLocal env) emptyLocalStatus {lsUp = False, lsDetail = prDetail probe}
    else do
      psE <- lmsPs cfg
      let loaded = either (const []) id psE
      case find (\p -> peModelKey p == cfgLocalModelKey cfg) loaded of
        Just p ->
          atomically $
            writeTVar
              (envLocal env)
              emptyLocalStatus
                { lsUp = True
                , lsModel = peModelKey p
                , lsIdentifier = peIdentifier p
                , lsCtx = peContext p
                , lsStatus = peStatus p
                , lsDetail = "модель загружена"
                }
        Nothing ->
          atomically $
            writeTVar
              (envLocal env)
              emptyLocalStatus
                { lsUp = True
                , lsDetail = "LM Studio онлайн, модель не загружена"
                }

publishState :: Env -> IO ()
publishState env = do
  net <- readTVarIO (envNet env)
  local <- readTVarIO (envLocal env)
  run <- readTVarIO (envRun env)
  publish (envBus env) $
    object
      [ "type" .= ("state" :: Text)
      , "net" .= net
      , "local" .= local
      , "run" .= run
      ]

publishRun :: Env -> RunState -> IO ()
publishRun env st = do
  atomically $ writeTVar (envRun env) st
  publish (envBus env) $ object ["type" .= ("run_state" :: Text), "run" .= st]

-- Routes -----------------------------------------------------------------------

routes :: Env -> ScottyM ()
routes env = do
  get "/" $ do
    net <- liftIO $ readTVarIO (envNet env)
    local <- liftIO $ readTVarIO (envLocal env)
    run <- liftIO $ readTVarIO (envRun env)
    html $ renderText $ labPage (envCfg env) controlTasks net local run

  get "/api/health" $ do
    net <- liftIO $ readTVarIO (envNet env)
    local <- liftIO $ readTVarIO (envLocal env)
    json $
      object
        [ "ok" .= True
        , "mode" .= currentMode (envCfg env) net
        , "net" .= net
        , "local" .= local
        , "cloud"
            .= object
              [ "configured" .= isJust (cfgCloudKey (envCfg env))
              , "model" .= cfgCloudModel (envCfg env)
              , "base" .= cfgCloudBase (envCfg env)
              , "proxy" .= ("server" :: Text)
              , "keyInBrowser" .= False
              ]
        ]
  get "/api/tasks" $ json controlTasks
  get "/api/reports" $ do
    on <- liftIO $ readTVarIO (envLastOnline env)
    off <- liftIO $ readTVarIO (envLastOffline env)
    json $ object ["online" .= on, "offline" .= off]
  get "/api/report" $ do
    mode <- fromMaybe "online" <$> queryParamMaybe "mode"
    cur <- liftIO $ readTVarIO (envRun env)
    case (mode :: Text, rsReport cur) of
      ("current", Just rep) -> json rep
      ("offline", _) -> do
        off <- liftIO $ readTVarIO (envLastOffline env)
        json $ fromMaybe (object ["ok" .= False, "error" .= ("офлайн-отчёта нет" :: Text)]) off
      _ -> do
        on <- liftIO $ readTVarIO (envLastOnline env)
        json $ fromMaybe (object ["ok" .= False, "error" .= ("онлайн-отчёта нет" :: Text)]) on
  get "/api/log" $ do
    logs <- liftIO $ listApiLog (envLog env)
    json logs
  get "/api/log/export" $ do
    logs <- liftIO $ listApiLog (envLog env)
    setHeader "Content-Disposition" "attachment; filename=day30-api-log.json"
    json logs
  get "/api/results.json" $ do
    on <- liftIO $ readTVarIO (envLastOnline env)
    json $ fromMaybe (object ["ok" .= False, "error" .= ("отчёта пока нет" :: Text)]) on
  get "/api/results/online.json" $ serveResultFile env "day30-online-report.json" "application/json; charset=utf-8"
  get "/api/results/offline.json" $ serveResultFile env "day30-offline-report.json" "application/json; charset=utf-8"
  get "/api/results/online.csv" $ serveResultFile env "day30-online-tasks.csv" "text/csv; charset=utf-8"
  get "/api/results/offline.csv" $ serveResultFile env "day30-offline-tasks.csv" "text/csv; charset=utf-8"

  post "/api/run" $ do
    req <- jsonData :: ActionM RunRequest
    jid <- liftIO $ startRun env req
    json $ object ["ok" .= (jid /= "run-active"), "jobId" .= jid]
  post "/api/cancel" $ do
    n <- liftIO $ cancelAllJobs env
    liftIO $ do
      now <- getCurrentTime
      cur <- readTVarIO (envRun env)
      publishRun env cur {rsStatus = "cancelled", rsPhase = "cancelled", rsMessage = "остановлено пользователем", rsFinished = Just now}
    json $ object ["ok" .= True, "jobs" .= n]
  post "/api/network/offline" $ do
    req <- jsonData :: ActionM OfflineRequest
    liftIO $ setForced env (orOffline req)
    json $ object ["ok" .= True]
  post "/api/network/probe" $ do
    net <- liftIO $ probeAndPublish env
    json net
  post "/api/local/load" $ do
    _ <- liftIO $ startLoadLocal env
    json $ object ["ok" .= True]
  post "/api/log/clear" $ do
    liftIO $ clearApiLog (envLog env) (publish (envBus env))
    json $ object ["ok" .= True]

  get "/styles.css" $ serveAsset env "styles.css" "text/css; charset=utf-8"
  get "/app.js" $ serveAsset env "app.js" "application/javascript; charset=utf-8"
  get "/vendor/:name" $ do
    name <- (pathParam "name" :: ActionM Text)
    case name of
      "alpine.min.js" -> serveAsset env "vendor/alpine.min.js" "application/javascript; charset=utf-8"
      "chart.umd.min.js" -> serveAsset env "vendor/chart.umd.min.js" "application/javascript; charset=utf-8"
      _ -> status status404 >> text "not found"
  get "/favicon.ico" $ status status204

data RunRequest = RunRequest
  { rqScope :: Text
  , rqOffline :: Maybe Bool
  }

instance FromJSON RunRequest where
  parseJSON = withObject "RunRequest" $ \o ->
    RunRequest
      <$> o .:? "scope" .!= "all"
      <*> o .:? "offline"

data OfflineRequest = OfflineRequest
  { ofOffline :: Bool
  }

instance FromJSON OfflineRequest where
  parseJSON = withObject "OfflineRequest" $ \o -> OfflineRequest <$> o .:? "offline" .!= True

orOffline :: OfflineRequest -> Bool
orOffline = ofOffline

setForced :: Env -> Bool -> IO ()
setForced env val = do
  atomically $ writeTVar (envForced env) val
  _ <- probeNetwork (runtimeOf env)
  refreshLocalStatus env
  publishState env
  publish (envBus env) $
    object
      [ "type" .= ("event" :: Text)
      , "kind" .= ("network" :: Text)
      , "text" .= (if val then "включена симуляция офлайна: облако заблокировано" else "симуляция офлайна выключена" :: Text)
      ]

probeAndPublish :: Env -> IO NetworkInfo
probeAndPublish env = do
  net <- probeNetwork (runtimeOf env)
  refreshLocalStatus env
  publishState env
  pure net

startLoadLocal :: Env -> IO Text
startLoadLocal env = do
  st <- readTVarIO (envRun env)
  if rsStatus st == "running"
    then pure "run-active"
    else do
      _ <- launchJob env $ withMVar (envLock env) $ \_ -> do
        r <- ensureLocal (runtimeOf env)
        publish (envBus env) $
          object
            [ "type" .= ("event" :: Text)
            , "kind" .= ("local" :: Text)
            , "text" .= either ("ошибка загрузки: " <> ) (const "локальная модель готова") r
            ]
      pure "queued"

startRun :: Env -> RunRequest -> IO Text
startRun env req = do
  st <- readTVarIO (envRun env)
  if rsStatus st == "running"
    then pure "run-active"
    else do
      when (isJust (rqOffline req)) $ atomically $ writeTVar (envForced env) (fromMaybe False (rqOffline req))
      now <- getCurrentTime
      net <- probeNetwork (runtimeOf env)
      publishState env
      let tasks = pickTasks (rqScope req)
          mode = currentMode (envCfg env) net
      let queued =
            idleRunState
              { rsStatus = "running"
              , rsPhase = "queued"
              , rsTotal = length tasks
              , rsMessage = "в очереди · " <> modeLabelText mode
              , rsMode = mode
              , rsModeLabel = modeLabelText mode
              , rsStarted = Just now
              }
      publishRun env queued
      launchJob env $ do
        r <-
          try (withMVar (envLock env) $ \_ -> do
            let rt = runtimeOf env
            _ <- probeNetwork rt
            runHybrid rt tasks (publishRun env)
            ) :: IO (Either SomeException RunState)
        case r of
          Right _ -> pure ()
          Left e -> do
            now2 <- getCurrentTime
            cur <- readTVarIO (envRun env)
            let reason = describeException e
                runStatus = if isAsyncCancelled e then "cancelled" else "error"
            publishRun env cur {rsStatus = runStatus, rsPhase = runStatus, rsMessage = reason, rsError = Just reason, rsFinished = Just now2}
        cur <- readTVarIO (envRun env)
        case rsReport cur of
          Just rep | rsStatus cur == "done" -> do
            atomically $ case rpMode rep of
              "offline" -> writeTVar (envLastOffline env) (Just (toJSON rep))
              _ -> writeTVar (envLastOnline env) (Just (toJSON rep))
            let saveOnce = saveReport (cfgResultsDir (envCfg env)) rep
                saveRetry 0 = try saveOnce
                saveRetry n = do
                  r <- try saveOnce
                  case r of
                    Left _ -> threadDelay 300000 >> saveRetry (n - 1)
                    Right _ -> pure r
            r2 <- saveRetry (3 :: Int) :: IO (Either SomeException ())
            case r2 of
              Left e -> do
                putStrLn ("save error: " <> show e)
                publishEvent env "store" ("не удалось сохранить отчёт: " <> T.take 300 (T.pack (show e)))
              Right _ -> do
                putStrLn ("saved report: " <> T.unpack (rpMode rep) <> " -> " <> cfgResultsDir (envCfg env))
                publishEvent env "store" ("отчёт сохранён в " <> T.pack (cfgResultsDir (envCfg env)))
                publish (envBus env) $ object ["type" .= ("report_saved" :: Text), "mode" .= rpMode rep]
          _ -> pure ()

modeLabelText :: Text -> Text
modeLabelText m = case m of
  "hybrid" -> "Гибрид · локально + облако"
  "offline" -> "Офлайн · только локально"
  "local-only" -> "Только локально · нет ключа"
  "degraded" -> "Локально · облако недоступно"
  _ -> m

publishEvent :: Env -> Text -> Text -> IO ()
publishEvent env kind msg = do
  now <- getCurrentTime
  publish (envBus env) $
    object
      [ "type" .= ("event" :: Text)
      , "at" .= now
      , "kind" .= kind
      , "text" .= msg
      ]

-- WebSocket --------------------------------------------------------------------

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
  net <- readTVarIO (envNet env)
  local <- readTVarIO (envLocal env)
  run <- readTVarIO (envRun env)
  on <- readTVarIO (envLastOnline env)
  off <- readTVarIO (envLastOffline env)
  logs <- listApiLog (envLog env)
  now <- getCurrentTime
  let cfg = envCfg env
      rates = ratesNow cfg now
  send $
    object
      [ "type" .= ("hello" :: Text)
      , "tasks" .= controlTasks
      , "run" .= run
      , "net" .= net
      , "local" .= local
      , "lastOnline" .= on
      , "lastOffline" .= off
      , "logs" .= logs
      , "cloud"
          .= object
            [ "configured" .= isJust (cfgCloudKey cfg)
            , "model" .= cfgCloudModel cfg
            , "base" .= cfgCloudBase cfg
            , "endpoint" .= (T.dropWhileEnd (== '/') (cfgCloudBase cfg) <> "/chat/completions")
            , "proxy" .= ("server" :: Text)
            , "keyInBrowser" .= False
            ]
      , "defaults"
          .= object
            [ "localCtx" .= cfgLocalCtx cfg
            , "localModel" .= cfgLocalModelKey cfg
            , "localMaxTokens" .= cfgLocalMaxTokens cfg
            , "cloudMaxTokens" .= cfgCloudMaxTokens cfg
            , "probeSec" .= cfgProbeSec cfg
            , "scope" .= ("all" :: Text)
            , "rates" .= rates
            ]
      ]

cleanupConn :: Env -> Text -> IO ()
cleanupConn env _connId = do
  n <- cancelAllJobs env
  when (n > 0) $ publishEvent env "cancel" "клиент отключился — активные задачи остановлены"

handleMessage :: Env -> Text -> (Value -> IO ()) -> Value -> IO ()
handleMessage env _connId send v =
  case v of
    Object o ->
      case parseMaybe (.: "action") o :: Maybe Text of
        Just "run" -> withReq handleRun
        Just "cancel" -> handleCancel
        Just "setOffline" -> withReq handleOffline
        Just "probe" -> handleProbe
        Just "loadLocal" -> handleLoad
        Just "clearLog" -> do
          clearApiLog (envLog env) (publish (envBus env))
          publishEvent env "log" "API-журнал очищен"
        Just "reset" -> do
          atomically $ writeTVar (envRun env) idleRunState
          publishRun env idleRunState
          atomically $ do
            writeTVar (envLastOnline env) Nothing
            writeTVar (envLastOffline env) Nothing
          publishEvent env "reset" "состояние прогона сброшено"
        _ -> pure ()
    _ -> pure ()
  where
    withReq f = case fromJSON v of
      Success req -> f req
      Error e -> send $ object ["type" .= ("protocol_error" :: Text), "message" .= e]

    handleRun req = do
      _ <- startRun env (req :: RunRequest)
      send $ object ["type" .= ("run_started" :: Text)]

    handleOffline req = do
      setForced env (orOffline (req :: OfflineRequest))
      net <- readTVarIO (envNet env)
      send $ object ["type" .= ("net_result" :: Text), "net" .= net]

    handleProbe = do
      net <- probeAndPublish env
      send $ object ["type" .= ("net_result" :: Text), "net" .= net]

    handleLoad = do
      _ <- startLoadLocal env
      send $ object ["type" .= ("event" :: Text), "kind" .= ("local" :: Text), "text" .= ("загрузка поставлена в очередь" :: Text)]

    handleCancel = do
      n <- cancelAllJobs env
      now <- getCurrentTime
      cur <- readTVarIO (envRun env)
      publishRun env cur {rsStatus = "cancelled", rsPhase = "cancelled", rsMessage = "остановлено пользователем", rsFinished = Just now}
      send $ object ["type" .= ("cancelled" :: Text), "jobs" .= n]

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

-- Static files -----------------------------------------------------------------

serveResultFile :: Env -> FilePath -> Text -> ActionM ()
serveResultFile env name ct = do
  let p = cfgResultsDir (envCfg env) </> name
  exists <- liftIO $ doesFileExist p
  if exists
    then do
      bs <- liftIO $ BS.readFile p
      setHeader "Content-Type" (TL.fromStrict ct)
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

describeException :: SomeException -> Text
describeException e =
  case fromException e of
    Just AsyncCancelled -> "остановлено пользователем"
    Nothing -> T.take 400 (T.pack (show e))

isAsyncCancelled :: SomeException -> Bool
isAsyncCancelled e = case fromException e :: Maybe AsyncCancelled of
  Just _ -> True
  Nothing -> False
