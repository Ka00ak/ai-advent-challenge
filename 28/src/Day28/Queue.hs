{-# LANGUAGE OverloadedStrings #-}

module Day27.Queue
  ( Queue
  , QueueEnv (..)
  , Pending (..)
  , CancelResult (..)
  , newQueue
  , startWorker
  , enqueue
  , cancelById
  , cancelForConn
  , clearAll
  , queueValue
  , broadcastQueue
  , publishEvent
  , publishStatus
  , cancelledMessage
  , buildTurns
  , makeIdent
  ) where

import Control.Concurrent (forkIO, threadDelay)
import Control.Concurrent.Async (Async, AsyncCancelled (..), async, cancel, waitCatch)
import Control.Concurrent.STM
import Control.Exception
  ( SomeException
  , fromException
  , try
  )
import Control.Monad (forM_, forever, unless, void, when)
import Data.Aeson
import Data.IORef
import Data.List (find, partition)
import Data.Set (Set)
import qualified Data.Set as Set
import Data.Text (Text)
import qualified Data.Text as T
import Data.Time
import Text.Printf (printf)
import Day27.ChatStore
import Day27.Config
import Day27.Lms
import Day27.LMStudio
import Day27.Types
import GHC.Clock (getMonotonicTimeNSec)

data QueueEnv = QueueEnv
  { qeConfig :: Config
  , qeLm :: LmClient
  , qeStore :: ChatStore
  , qeGpu :: GpuPaths
  , qeModels :: TVar [ModelInfo]
  , qePublish :: Value -> IO ()
  }

data Pending = Pending
  { pId :: Text
  , pKind :: Text
  , pConn :: Text
  , pAssistantId :: Text
  , pUser :: Maybe ChatMessage
  , pModel :: Text
  , pCtx :: Int
  , pGpu :: Text
  , pTurns :: [ChatTurn]
  , pMaxTokens :: Int
  , pSimulateCrash :: Bool
  , pNote :: Text
  , pQueuedAt :: UTCTime
  }
  deriving (Show)

data Abort
  = AbortCancel Text
  | AbortError Text

data Active = Active
  { aPending :: Pending
  , aPhase :: TVar Text
  , aStarted :: UTCTime
  , aAsync :: TVar (Maybe (Async ()))
  , aAbort :: TVar (Maybe Abort)
  }

data Queue = Queue
  { qPending :: TVar [Pending]
  , qActive :: TVar (Maybe Active)
  , qWake :: TChan ()
  , qCancelled :: TVar (Set Text)
  }

data CancelResult
  = CancelActive
  | CancelQueued Pending
  | CancelNotFound
  deriving (Show)

newQueue :: IO Queue
newQueue =
  Queue
    <$> newTVarIO []
    <*> newTVarIO Nothing
    <*> newTChanIO
    <*> newTVarIO Set.empty

startWorker :: QueueEnv -> Queue -> IO ()
startWorker env q = void $ forkIO loop
  where
    loop = do
      mp <- atomically $ do
        xs <- readTVar (qPending q)
        case xs of
          [] -> pure Nothing
          (p : rest) -> do
            writeTVar (qPending q) rest
            pure (Just p)
      case mp of
        Nothing -> atomically (readTChan (qWake q)) >> loop
        Just p -> do
          cancelled <- atomically $ do
            s <- readTVar (qCancelled q)
            writeTVar (qCancelled q) (Set.delete (pId p) s)
            pure (Set.member (pId p) s)
          unless cancelled $ runOne env q p
          loop

enqueue :: Queue -> Pending -> IO Int
enqueue q p = atomically $ do
  modifyTVar' (qPending q) (<> [p])
  writeTChan (qWake q) ()
  length <$> readTVar (qPending q)

queueValue :: Queue -> IO Value
queueValue q = do
  ma <- readTVarIO (qActive q)
  ps <- readTVarIO (qPending q)
  activeJson <- case ma of
    Nothing -> pure Null
    Just a -> do
      phase <- readTVarIO (aPhase a)
      pure $
        object
          [ "id" .= pId (aPending a)
          , "assistantId" .= pAssistantId (aPending a)
          , "kind" .= pKind (aPending a)
          , "model" .= pModel (aPending a)
          , "ctx" .= pCtx (aPending a)
          , "phase" .= phase
          , "started" .= aStarted a
          , "user" .= pUser (aPending a)
          ]
  pure $
    object
      [ "active" .= activeJson
      , "pending" .= zipWith pendingJson [1 ..] ps
      ]
  where
    pendingJson i p =
      object
        [ "id" .= pId p
        , "kind" .= pKind p
        , "assistantId" .= pAssistantId p
        , "model" .= pModel p
        , "position" .= (i :: Int)
        , "queuedAt" .= pQueuedAt p
        , "phase" .= ("queued" :: Text)
        , "user" .= pUser p
        ]

broadcastQueue :: QueueEnv -> Queue -> IO ()
broadcastQueue env q = do
  v <- queueValue q
  qePublish env (object ["type" .= ("queue" :: Text), "queue" .= v])

publishEvent :: QueueEnv -> Text -> Text -> IO ()
publishEvent env kind text = do
  now <- getCurrentTime
  qePublish env $
    object
      [ "type" .= ("event" :: Text)
      , "at" .= now
      , "kind" .= kind
      , "text" .= text
      ]

publishStatus :: QueueEnv -> Pending -> Text -> Text -> IO ()
publishStatus env p status phase =
  when (not (T.null (pAssistantId p))) $
    qePublish env $
      object
        [ "type" .= ("message_status" :: Text)
        , "assistantId" .= pAssistantId p
        , "status" .= status
        , "phase" .= phase
        ]

cancelById :: Queue -> Text -> IO CancelResult
cancelById q assistantId = do
  ma <- readTVarIO (qActive q)
  case ma of
    Just a
      | pAssistantId (aPending a) == assistantId || pId (aPending a) == assistantId -> do
          setAbort a (AbortCancel "остановлено пользователем")
          cancelAsync a
          pure CancelActive
    _ -> do
      xs <- readTVarIO (qPending q)
      case break (\p -> pAssistantId p == assistantId || pId p == assistantId) xs of
        (_, []) -> pure CancelNotFound
        (before, p : after) -> do
          atomically $ do
            writeTVar (qPending q) (before <> after)
            modifyTVar' (qCancelled q) (Set.insert (pId p))
          pure (CancelQueued p)

cancelForConn :: Queue -> Text -> IO (Bool, [Pending])
cancelForConn q connId = do
  ma <- readTVarIO (qActive q)
  activeCancelled <- case ma of
    Just a
      | pConn (aPending a) == connId -> do
          setAbort a (AbortCancel "клиент отключился — генерация остановлена")
          cancelAsync a
          pure True
    _ -> pure False
  removed <- atomically $ do
    xs <- readTVar (qPending q)
    let (hit, rest) = partition ((== connId) . pConn) xs
    writeTVar (qPending q) rest
    modifyTVar' (qCancelled q) (Set.union (Set.fromList (map pId hit)))
    pure hit
  pure (activeCancelled, removed)

clearAll :: QueueEnv -> Queue -> IO ()
clearAll env q = do
  ma <- readTVarIO (qActive q)
  forM_ ma $ \a -> do
    setAbort a (AbortCancel "чат очищен")
    cancelAsync a
  waitIdle 100
  atomically $ writeTVar (qPending q) []
  clearMessages (qeStore env)
  v <- listMessages (qeStore env)
  qePublish env (object ["type" .= ("history" :: Text), "messages" .= v])
  broadcastQueue env q
  where
    waitIdle :: Int -> IO ()
    waitIdle 0 = pure ()
    waitIdle n = do
      ma <- readTVarIO (qActive q)
      case ma of
        Just _ -> threadDelay 50000 >> waitIdle (n - 1)
        Nothing -> pure ()

-- Worker ----------------------------------------------------------------------

runOne :: QueueEnv -> Queue -> Pending -> IO ()
runOne env q p = do
  now <- getCurrentTime
  phase <- newTVarIO "queued"
  abort <- newTVarIO Nothing
  asyncTv <- newTVarIO Nothing
  let active = Active p phase now asyncTv abort
  atomically $ writeTVar (qActive q) (Just active)
  broadcastQueue env q
  a <- async (runPending env q active)
  atomically $ writeTVar asyncTv (Just a)
  _ <- waitCatch a
  atomically $ writeTVar (qActive q) Nothing
  broadcastQueue env q
  atomically $ do
    xs <- readTVar (qPending q)
    unless (null xs) $ writeTChan (qWake q) ()

runPending :: QueueEnv -> Queue -> Active -> IO ()
runPending env q active = do
  r <- try actual
  case r of
    Right () -> pure ()
    Left e ->
      finalize
        env
        p
        "error"
        ""
        ""
        (Just (describeException e))
        Nothing
        0
  where
    p = aPending active
    actual = do
      ma <- readTVarIO (aAbort active)
      case ma of
        Just ab -> finalizeAbort env p ab 0
        Nothing -> case pKind p of
          "load" -> runLoadJob env active
          "unload" -> runUnloadJob env active
          _ -> runChat env q active

runLoadJob :: QueueEnv -> Active -> IO ()
runLoadJob env active = void (ensureLoaded env active)

runUnloadJob :: QueueEnv -> Active -> IO ()
runUnloadJob env _active = do
  res <- lmsUnload (qeConfig env) Nothing
  qePublish env $
    object
      [ "type" .= ("unloaded" :: Text)
      , "ok" .= either (const False) (const True) res
      , "message" .= either id (const "все модели выгружены") res
      ]

ensureLoaded :: QueueEnv -> Active -> IO (Either Text Int)
ensureLoaded env active = do
  let p = aPending active
      cfg = qeConfig env
      ident = makeIdent (pModel p) (pCtx p) (pGpu p)
  ps <- lmsPs cfg
  let hit = any (\e -> peIdentifier e == ident && peStatus e == "idle") (either (const []) id ps)
  if hit
    then pure (Right 0)
    else do
      models <- readTVarIO (qeModels env)
      case find ((== pModel p) . mKey) models of
        Nothing -> do
          let err = "Модель не найдена в LM Studio: " <> pModel p
          qePublish env $
            object
              [ "type" .= ("load_error" :: Text)
              , "assistantId" .= pAssistantId p
              , "error" .= err
              ]
          pure (Left err)
        Just m -> do
          setPhase active "unload"
          qePublish env $
            object
              [ "type" .= ("load_start" :: Text)
              , "assistantId" .= pAssistantId p
              , "model" .= pModel p
              , "display" .= mDisplay m
              , "ctx" .= pCtx p
              , "gpu" .= pGpu p
              , "sizeBytes" .= mSizeBytes m
              , "phase" .= ("unload" :: Text)
              ]
          _ <- lmsUnload cfg Nothing
          setPhase active "load"
          qePublish env $
            object
              [ "type" .= ("load_progress" :: Text)
              , "assistantId" .= pAssistantId p
              , "line" .= ("Загружаю " <> mDisplay m <> " (" <> sizeText (mSizeBytes m) <> ")…" :: Text)
              ]
          t0 <- getCurrentTime
          res <-
            lmsLoadStreaming
              cfg
              (pModel p)
              (pCtx p)
              (pGpu p)
              3600
              ident
              ( \line -> do
                  now <- getCurrentTime
                  qePublish env $
                    object
                      [ "type" .= ("load_progress" :: Text)
                      , "assistantId" .= pAssistantId p
                      , "line" .= line
                      , "elapsedMs" .= (floor (diffUTCTime now t0 * 1000) :: Int)
                      ]
              )
          case res of
            Left e -> do
              qePublish env $
                object
                  [ "type" .= ("load_error" :: Text)
                  , "assistantId" .= pAssistantId p
                  , "error" .= e
                  ]
              pure (Left e)
            Right li -> do
              qePublish env $
                object
                  [ "type" .= ("load_done" :: Text)
                  , "assistantId" .= pAssistantId p
                  , "loadMs" .= liMs li
                  , "model" .= pModel p
                  , "ctx" .= pCtx p
                  ]
              pure (Right (liMs li))

runChat :: QueueEnv -> Queue -> Active -> IO ()
runChat env q active = do
  let p = aPending active
  setPhase active "loading"
  publishStatus env p "loading" "loading"
  publishEvent env "load" ("Загрузка модели " <> pModel p)
  res <- ensureLoaded env active
  case res of
    Left e -> finalize env p "error" "" "" (Just e) Nothing 0
    Right loadMs -> do
      ma <- readTVarIO (aAbort active)
      case ma of
        Just ab -> finalizeAbort env p ab loadMs
        Nothing -> generate env q active loadMs

generate :: QueueEnv -> Queue -> Active -> Int -> IO ()
generate env _q active loadMs = do
  let p = aPending active
      ident = makeIdent (pModel p) (pCtx p) (pGpu p)
  setPhase active "generating"
  publishStatus env p "generating" "generating"
  publishEvent env "generate" "Генерация ответа"
  activity <- newTVarIO =<< nowMs
  contentRef <- newIORef ""
  reasonRef <- newIORef ""
  firstRef <- newIORef True
  start <- getCurrentTime
  let onTok channel txt = do
        case channel of
          "content" -> modifyIORef' contentRef (<> txt)
          "reasoning" -> modifyIORef' reasonRef (<> txt)
          _ -> pure ()
        ms <- nowMs
        atomically $ writeTVar activity ms
        first <- readIORef firstRef
        when first $ do
          writeIORef firstRef False
          publishEvent env "first_token" "Первый токен"
        qePublish env $
          object
            [ "type" .= ("token" :: Text)
            , "assistantId" .= pAssistantId p
            , "channel" .= channel
            , "text" .= txt
            ]
  watcher <- async $ watch active activity start
  when (pSimulateCrash p) $
    void $
      forkIO $ do
        threadDelay 900000
        setAbort active (AbortError "соединение с моделью прервано (симуляция)")
        cancelAsync active
  r <-
    try
      ( chatStreamMessages
          (qeLm env)
          ident
          (pTurns p)
          (pMaxTokens p)
          0.4
          onTok
      ) ::
      IO (Either SomeException ChatStats)
  cancel watcher
  case r of
    Right st -> do
      let genMs = csTotalMs st - csTtftMs st
          tps =
            if genMs < 20
              then fromIntegral (csCompletionTokens st) * 1000 / fromIntegral (max 1 (csTotalMs st))
              else fromIntegral (csCompletionTokens st) * 1000 / fromIntegral genMs
          meta =
            Just
              ChatMeta
                { metaModel = pModel p
                , metaCtx = pCtx p
                , metaTtftMs = csTtftMs st
                , metaTotalMs = csTotalMs st
                , metaTokPerSec = tps
                , metaPromptTokens = csPromptTokens st
                , metaCompletionTokens = csCompletionTokens st
                , metaLoadMs = loadMs
                , metaNote = pNote p
                }
      finalize env p "done" (csText st) (csReasoning st) Nothing meta loadMs
    Left e -> do
      content <- readIORef contentRef
      reasoning <- readIORef reasonRef
      ab <- readTVarIO (aAbort active)
      case (fromException e, ab) of
        (Just AsyncCancelled, Just (AbortCancel reason)) ->
          finalize env p "cancelled" content reasoning (Just reason) Nothing loadMs
        (Just AsyncCancelled, Just (AbortError reason)) ->
          finalize env p "error" content reasoning (Just reason) Nothing loadMs
        (Just AsyncCancelled, Nothing) ->
          finalize env p "cancelled" content reasoning (Just "остановлено") Nothing loadMs
        _ ->
          finalize env p "error" content reasoning (Just (describeException e)) Nothing loadMs
  where
    watch act activity start = forever $ do
      threadDelay 2000000
      lastAct <- readTVarIO activity
      now <- nowMs
      nowUtc <- getCurrentTime
      ab <- readTVarIO (aAbort act)
      case ab of
        Just _ -> pure ()
        Nothing
          | now - lastAct > 60000 -> do
              setAbort act (AbortError "нет новых токенов 60 секунд")
              cancelAsync act
          | diffUTCTime nowUtc start > 600 -> do
              setAbort act (AbortError "превышено время генерации (10 минут)")
              cancelAsync act
          | otherwise -> pure ()

finalize ::
  QueueEnv ->
  Pending ->
  Text ->
  Text ->
  Text ->
  Maybe Text ->
  Maybe ChatMeta ->
  Int ->
  IO ()
finalize env p status content reasoning err meta loadMs = do
  when (not (T.null (pAssistantId p))) $ do
    now <- getCurrentTime
    let fallbackMeta =
          Just
            ChatMeta
              { metaModel = pModel p
              , metaCtx = pCtx p
              , metaTtftMs = 0
              , metaTotalMs = 0
              , metaTokPerSec = 0
              , metaPromptTokens = 0
              , metaCompletionTokens = 0
              , metaLoadMs = loadMs
              , metaNote = pNote p
              }
        finalMeta = maybe fallbackMeta Just meta
        msg =
          ChatMessage
            (pAssistantId p)
            "assistant"
            content
            reasoning
            now
            status
            err
            finalMeta
    upsertMessage (qeStore env) msg
    let eventType = case status of
          "done" -> "message_done" :: Text
          "cancelled" -> "message_cancelled"
          _ -> "message_error"
    qePublish env $
      object
        [ "type" .= eventType
        , "message" .= msg
        ]
    publishEvent env eventType (status <> maybe "" (": " <>) err)

finalizeAbort :: QueueEnv -> Pending -> Abort -> Int -> IO ()
finalizeAbort env p ab loadMs =
  case ab of
    AbortCancel reason -> finalize env p "cancelled" "" "" (Just reason) Nothing loadMs
    AbortError reason -> finalize env p "error" "" "" (Just reason) Nothing loadMs

cancelledMessage :: Text -> Pending -> IO ChatMessage
cancelledMessage reason p = do
  now <- getCurrentTime
  pure $
    ChatMessage
      (pAssistantId p)
      "assistant"
      ""
      ""
      now
      "cancelled"
      (Just reason)
      Nothing

setPhase :: Active -> Text -> IO ()
setPhase active phase = atomically $ writeTVar (aPhase active) phase

setAbort :: Active -> Abort -> IO ()
setAbort active ab =
  atomically $ modifyTVar' (aAbort active) $ \old -> case old of
    Just _ -> old
    Nothing -> Just ab

cancelAsync :: Active -> IO ()
cancelAsync active = do
  ma <- readTVarIO (aAsync active)
  mapM_ cancel ma

nowMs :: IO Int
nowMs = fromIntegral . (`div` 1000000) <$> getMonotonicTimeNSec

describeException :: SomeException -> Text
describeException e =
  case fromException e of
    Just (LmHttpError st body)
      | st == 200 -> T.take 500 body
      | otherwise -> "HTTP " <> T.pack (show st) <> ": " <> T.take 400 body
    Nothing -> T.take 400 (T.pack (show e))

makeIdent :: Text -> Int -> Text -> Text
makeIdent model ctx gpu =
  "d27-"
    <> sanitize model
    <> "-c"
    <> T.pack (show ctx)
    <> "-g"
    <> sanitize gpu
  where
    sanitize = T.map (\c -> if c `elem` ("abcdefghijklmnopqrstuvwxyz0123456789" :: String) then c else '-') . T.toLower

sizeText :: Integer -> Text
sizeText n =
  T.pack (printf "%.1f" (fromIntegral n / (1024 * 1024 * 1024 :: Double))) <> " GiB"

-- | Build the model input: system prompt + as much recent history as fits.
buildTurns :: Int -> Int -> Bool -> [ChatMessage] -> ([ChatTurn], Bool)
buildTurns ctx maxTokens think messages =
  (ChatTurn "system" systemPrompt : map toTurn selectedFinal, truncated)
  where
    systemPrompt :: Text
    systemPrompt =
      "Ты — локальный ассистент, работающий без облака. Отвечай по-русски, кратко и по делу. "
        <> "Если не уверен в ответе — честно скажи об этом."

    usable =
      [ m
      | m <- messages
      , msgRole m == "user" || msgStatus m `elem` ["done", "cancelled", "error"]
      ]
    budgetChars = max 600 ((ctx - maxTokens - 500) * 3)
    (selected, _) = foldl step ([], (0 :: Int)) (reverse usable)
    step (acc, used) m =
      let n = T.length (msgContent m) + 16
       in if used + n <= budgetChars
            then (m : acc, used + n)
            else (acc, used)
    lastUser = case filter ((== "user") . msgRole) usable of
      [] -> Nothing
      xs -> Just (last xs)
    selected' =
      case lastUser of
        Just u
          | not (any ((== msgId u) . msgId) selected) -> selected <> [u]
        _ -> selected
    selectedFinal =
      case lastUser of
        Nothing -> selected'
        Just u ->
          map
            ( \m ->
                if msgId m == msgId u && not think
                  then m {msgContent = msgContent m <> "\n/no_think"}
                  else m
            )
            selected'
    truncated = length selected < length usable
    toTurn m = ChatTurn (msgRole m) (msgContent m)
