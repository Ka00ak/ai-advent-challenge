{-# LANGUAGE OverloadedStrings #-}

module Day27.Web (mkApp) where

import Control.Concurrent (forkIO, threadDelay)
import Control.Concurrent.Async (async, cancel)
import Control.Concurrent.STM
import Control.Exception (finally)
import Control.Monad (forM_, forever, when)
import Data.Aeson
import Data.Aeson.Types (parseMaybe)
import qualified Data.ByteString as BS
import qualified Data.ByteString.Lazy as BL
import Data.Text (Text)
import qualified Data.Text as T
import qualified Data.Text.Lazy as TL
import Data.Time
import Data.Time.Clock.POSIX (utcTimeToPOSIXSeconds)
import Day27.ChatStore
import Day27.Config
import Day27.Hardware
import Day27.LMStudio
import Day27.Lms
import Day27.Page
import Day27.Queue
import Day27.Types
import Lucid (renderText)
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
  , envStore :: ChatStore
  , envLm :: LmClient
  , envQueue :: Queue
  , envQueueEnv :: QueueEnv
  , envBus :: Bus
  , envModels :: TVar [ModelInfo]
  , envLmUp :: TVar Bool
  , envLoaded :: TVar [PsEntry]
  , envGpu :: GpuPaths
  , envConnCounter :: TVar Int
  }

mkApp :: Config -> IO Application
mkApp cfg = do
  store <- newChatStore (cfgChatFile cfg)
  lm <- newLmClient cfg
  gpu <- detectGpu
  bus <- newBus
  modelsTv <- newTVarIO []
  upTv <- newTVarIO False
  loadedTv <- newTVarIO []
  connCounter <- newTVarIO 0
  queue <- newQueue
  let qenv =
        QueueEnv
          { qeConfig = cfg
          , qeLm = lm
          , qeStore = store
          , qeGpu = gpu
          , qeModels = modelsTv
          , qePublish = publish bus
          }
      env =
        Env
          { envCfg = cfg
          , envStore = store
          , envLm = lm
          , envQueue = queue
          , envQueueEnv = qenv
          , envBus = bus
          , envModels = modelsTv
          , envLmUp = upTv
          , envLoaded = loadedTv
          , envGpu = gpu
          , envConnCounter = connCounter
          }
  refreshModels env
  startWorker qenv queue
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
    hist <- liftIO $ listMessages (envStore env)
    up <- liftIO $ readTVarIO (envLmUp env)
    loaded <- liftIO $ readTVarIO (envLoaded env)
    html $ renderText $ chatPage ms hist hw up loaded

  get "/api/health" $ json $ object ["ok" .= True]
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
    c <- readTVar (envConnCounter env)
    writeTVar (envConnCounter env) (c + 1)
    pure c
  now <- getCurrentTime
  pure $
    "c"
      <> T.pack (show n)
      <> "-"
      <> T.pack (show (round (utcTimeToPOSIXSeconds now * 1000) :: Integer))

sendHello :: Env -> (Value -> IO ()) -> IO ()
sendHello env send = do
  hist <- listMessages (envStore env)
  qv <- queueValue (envQueue env)
  ms <- readTVarIO (envModels env)
  up <- readTVarIO (envLmUp env)
  loaded <- readTVarIO (envLoaded env)
  hw <- sampleHardware (envGpu env)
  send $
    object
      [ "type" .= ("hello" :: Text)
      , "history" .= hist
      , "queue" .= qv
      , "models" .= ms
      , "lmUp" .= up
      , "loaded" .= loaded
      , "hardware" .= hw
      ]

cleanupConn :: Env -> Text -> IO ()
cleanupConn env connId = do
  (activeCancelled, removed) <- cancelForConn (envQueue env) connId
  forM_ removed $ \p ->
    when (pKind p == "chat" && not (T.null (pAssistantId p))) $ do
      msg <- cancelledMessage "клиент отключился — запрос убран из очереди" p
      upsertMessage (envStore env) msg
      publish (envBus env) $
        object
          [ "type" .= ("message_cancelled" :: Text)
          , "message" .= msg
          ]
  when activeCancelled $ do
    publishEvent (envQueueEnv env) "cancel" "Клиент отключился — активная генерация остановлена"
  broadcastQueue (envQueueEnv env) (envQueue env)

data SendReq = SendReq
  { srClientId :: Text
  , srMessage :: Text
  , srModel :: Text
  , srCtx :: Int
  , srGpu :: Text
  , srMaxTokens :: Int
  , srThink :: Bool
  , srSimulate :: Bool
  }

instance FromJSON SendReq where
  parseJSON = withObject "SendReq" $ \o ->
    SendReq
      <$> o .:? "clientId" .!= ""
      <*> o .: "message"
      <*> o .: "model"
      <*> o .:? "ctx" .!= 4096
      <*> o .:? "gpu" .!= "max"
      <*> o .:? "maxTokens" .!= 512
      <*> o .:? "think" .!= False
      <*> o .:? "simulate" .!= False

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

data CancelReq = CancelReq
  { crAssistantId :: Text
  }

instance FromJSON CancelReq where
  parseJSON = withObject "CancelReq" $ \o ->
    CancelReq <$> o .: "assistantId"

handleMessage :: Env -> Text -> (Value -> IO ()) -> Value -> IO ()
handleMessage env connId send v =
  case v of
    Object o ->
      case parseMaybe (.: "action") o :: Maybe Text of
        Just "send" -> withReq handleSend
        Just "load" -> withReq handleLoad
        Just "unload" -> handleUnload
        Just "cancel" -> withReq handleCancel
        Just "clear" -> handleClear
        _ -> pure ()
    _ -> pure ()
  where
    withReq f = case fromJSON v of
      Success req -> f req
      Error e -> send $ object ["type" .= ("protocol_error" :: Text), "message" .= e]

    handleSend req = do
      up <- readTVarIO (envLmUp env)
      if not up
        then
          send $
            object
              [ "type" .= ("send_error" :: Text)
              , "clientId" .= srClientId req
              , "message" .= ("LM Studio не запущен. Включите локальный сервер на порту 1234." :: Text)
              ]
        else do
          now <- getCurrentTime
          userMid <- nextMessageId (envStore env)
          assistantMid <- nextMessageId (envStore env)
          let userMsg =
                ChatMessage
                  { msgId = userMid
                  , msgRole = "user"
                  , msgContent = srMessage req
                  , msgReasoning = ""
                  , msgAt = now
                  , msgStatus = "done"
                  , msgError = Nothing
                  , msgMeta = Nothing
                  }
          appendMessage (envStore env) userMsg
          let assistant =
                ChatMessage
                  { msgId = assistantMid
                  , msgRole = "assistant"
                  , msgContent = ""
                  , msgReasoning = ""
                  , msgAt = now
                  , msgStatus = "queued"
                  , msgError = Nothing
                  , msgMeta = Nothing
                  }
          appendMessage (envStore env) assistant
          hist <- listMessages (envStore env)
          let (turns, truncated) =
                buildTurns
                  (srCtx req)
                  (srMaxTokens req)
                  (srThink req)
                  hist
              note =
                if truncated
                  then "история обрезана, чтобы уместиться в контекст"
                  else ""
              p =
                Pending
                  { pId = "q-" <> userMid
                  , pKind = "chat"
                  , pConn = connId
                  , pAssistantId = assistantMid
                  , pUser = Just userMsg
                  , pModel = srModel req
                  , pCtx = srCtx req
                  , pGpu = srGpu req
                  , pTurns = turns
                  , pMaxTokens = srMaxTokens req
                  , pSimulateCrash = srSimulate req
                  , pNote = note
                  , pQueuedAt = now
                  }
          pos <- enqueue (envQueue env) p
          publish (envBus env) $
            object
              [ "type" .= ("message_queued" :: Text)
              , "user" .= userMsg
              , "assistant" .= assistant
              , "clientId" .= srClientId req
              , "position" .= (pos :: Int)
              , "truncated" .= truncated
              ]
          broadcastQueue (envQueueEnv env) (envQueue env)
          publishEvent
            (envQueueEnv env)
            "send"
            ("Запрос поставлен в очередь #" <> T.pack (show pos))

    handleLoad req = do
      now <- getCurrentTime
      let p =
            Pending
              { pId = "l-" <> T.pack (show (round (utcTimeToPOSIXSeconds now * 1000) :: Integer))
              , pKind = "load"
              , pConn = connId
              , pAssistantId = ""
              , pUser = Nothing
              , pModel = lrModel req
              , pCtx = lrCtx req
              , pGpu = lrGpu req
              , pTurns = []
              , pMaxTokens = 0
              , pSimulateCrash = False
              , pNote = ""
              , pQueuedAt = now
              }
      _ <- enqueue (envQueue env) p
      broadcastQueue (envQueueEnv env) (envQueue env)
      publishEvent (envQueueEnv env) "load" ("Загрузка модели " <> lrModel req)

    handleUnload = do
      now <- getCurrentTime
      let p =
            Pending
              { pId = "u-" <> T.pack (show (round (utcTimeToPOSIXSeconds now * 1000) :: Integer))
              , pKind = "unload"
              , pConn = connId
              , pAssistantId = ""
              , pUser = Nothing
              , pModel = ""
              , pCtx = 0
              , pGpu = ""
              , pTurns = []
              , pMaxTokens = 0
              , pSimulateCrash = False
              , pNote = ""
              , pQueuedAt = now
              }
      _ <- enqueue (envQueue env) p
      broadcastQueue (envQueueEnv env) (envQueue env)
      publishEvent (envQueueEnv env) "unload" "Выгрузка моделей"

    handleCancel req = do
      r <- cancelById (envQueue env) (crAssistantId req)
      case r of
        CancelActive ->
          publish (envBus env) $
            object
              [ "type" .= ("message_status" :: Text)
              , "assistantId" .= crAssistantId req
              , "status" .= ("cancelling" :: Text)
              , "phase" .= ("stopping" :: Text)
              ]
        CancelQueued p ->
          when (pKind p == "chat" && not (T.null (pAssistantId p))) $ do
            msg <- cancelledMessage "убрано из очереди" p
            upsertMessage (envStore env) msg
            publish (envBus env) $
              object
                [ "type" .= ("message_cancelled" :: Text)
                , "message" .= msg
                ]
        CancelNotFound ->
          send $
            object
              [ "type" .= ("protocol_error" :: Text)
              , "message" .= ("запрос не найден" :: Text)
              ]
      broadcastQueue (envQueueEnv env) (envQueue env)

    handleClear = do
      clearAll (envQueueEnv env) (envQueue env)
      publishEvent (envQueueEnv env) "clear" "История очищена"
