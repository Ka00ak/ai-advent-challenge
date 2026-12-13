{-# LANGUAGE OverloadedStrings #-}

module Day29.Bench
  ( BenchRuntime (..)
  , buildPlan
  , runBenchmark
  , recommendationFor
  , comparisonsFor
  ) where

import Control.Concurrent (forkIO, threadDelay)
import Control.Concurrent.Async (AsyncCancelled (..))
import Control.Exception (SomeException, finally, fromException, throwIO, try)
import Control.Monad (foldM, forM_, unless)
import Data.Aeson
import Data.IORef
import Data.List (find, foldl', minimumBy, sortOn)
import Data.Maybe (fromMaybe, isJust, mapMaybe)
import Data.Ord (Down (..), comparing)
import Data.Text (Text)
import qualified Data.Text as T
import Data.Time (UTCTime, getCurrentTime)
import Data.Word (Word64)
import Day29.Config
import Day29.Hardware
import Day29.Lms
import Day29.LMStudio
import Day29.Prompts
import Day29.Rag
import Day29.Types
import GHC.Clock (getMonotonicTimeNSec)
import System.Timeout (timeout)
import Text.Printf (printf)

data BenchRuntime = BenchRuntime
  { rtConfig :: Config
  , rtLm :: LmClient
  , rtGpu :: GpuPaths
  , rtIndex :: RagIndex
  , rtPublish :: Value -> IO ()
  }

-- Plan ------------------------------------------------------------------------

buildPlan :: Config -> [ModelInfo] -> [VariantPlan]
buildPlan cfg models =
  case base of
    Nothing -> []
    Just b ->
      dedupe $
        baseRow b
          : quantRows b
          <> largeRows b
          <> contextRows b
          <> promptRows b
  where
    loadable = filter isLoadable models
    base = chooseBase cfg loadable
    large = chooseLarge cfg loadable base
    targetCtx = if 4096 `elem` cfgContexts cfg then 4096 else middleCtx (cfgContexts cfg)

    baseRow m = mkPlan "base" GroupBase (mKey m) targetCtx "plain" True "" m
    quantRows m =
      [ case findQuant (familyKey m) q of
          Just x -> mkPlan ("quant-" <> T.toLower q) GroupQuant (mKey x) targetCtx "plain" True "" x
          Nothing ->
            mkPlan
              ("quant-" <> T.toLower q)
              GroupQuant
              (modelBaseKey (mKey m) <> "@" <> T.toLower q)
              targetCtx
              "plain"
              False
              ("нет на диске: lms get " <> modelBaseKey (mKey m) <> "@" <> T.toLower q)
              m {mKey = modelBaseKey (mKey m) <> "@" <> T.toLower q, mQuant = q, mSizeBytes = 0, mDisplay = mParams m <> " · " <> q}
      | q <- cfgQuants cfg
      , T.toLower (mQuant m) /= T.toLower q
      ]
    largeRows m =
      case large of
        Just l
          | Just (mKey l) /= (mKey <$> base) ->
              [mkPlan "size-large" GroupSize (mKey l) targetCtx "plain" True "" l]
        _ ->
          [ mkPlan
              "size-large"
              GroupSize
              ""
              targetCtx
              "plain"
              False
              "большая модель не найдена: задайте DAY29_LARGE_MODEL"
              m
          ]
    contextRows m =
      [ mkPlan ("ctx-" <> T.pack (show c)) GroupContext (mKey m) c "plain" True "" m
      | c <- cfgContexts cfg
      , c /= targetCtx
      ]
    promptRows m =
      [ mkPlan ("prompt-" <> t) GroupPrompt (mKey m) targetCtx t True "" m
      | t <- cfgTemplates cfg
      , t /= "plain"
      ]
    findQuant fam q =
      case
        [ m
        | m <- loadable
        , familyKey m == fam
        , T.toLower (mQuant m) == T.toLower q
        ] of
        [] -> Nothing
        ms -> Just (preferImported ms)
    dedupe = go []
      where
        go _ [] = []
        go seen (p : ps)
          | planKey p `elem` seen = go seen ps
          | otherwise = p : go (planKey p : seen) ps
        planKey p = vpModelKey p <> "|" <> T.pack (show (vpCtx p)) <> "|" <> vpTemplate p

mkPlan :: Text -> VariantGroup -> Text -> Int -> Text -> Bool -> Text -> ModelInfo -> VariantPlan
mkPlan key grp modelKey ctx template available note m =
  VariantPlan
    { vpKey = key
    , vpLabel = label
    , vpGroup = grp
    , vpModel = modelBaseKey modelKey
    , vpModelKey = modelKey
    , vpModelPath = if available then mPath m else ""
    , vpModelDisplay = if available then mDisplay m else mParams m <> " · " <> mQuant m
    , vpQuant = mQuant m
    , vpCtx = ctx
    , vpTemplate = template
    , vpTemplateLabel = tLabel (findTemplate template)
    , vpSizeBytes = mSizeBytes m
    , vpAvailable = available
    , vpNote = note
    }
  where
    label =
      mParams m <> " · " <> mQuant m <> " · ctx " <> ctxLabel ctx <> " · " <> template

chooseBase :: Config -> [ModelInfo] -> Maybe ModelInfo
chooseBase cfg models =
  case cfgBaseModel cfg >>= \wanted -> find (matches wanted) models of
    Just m -> Just m
    Nothing ->
      let small = filter (\m -> "1.7b" `T.isInfixOf` T.toLower (mKey m)) models
       in case pickQuant "Q6_K" small of
            Just m -> Just m
            Nothing -> case pickQuant "Q4_K_M" small of
              Just m -> Just m
              Nothing -> case small of
                (m : _) -> Just m
                [] -> case sortOn mSizeBytes models of
                  (m : _) -> Just m
                  [] -> Nothing
  where
    matches wanted m = mKey m == wanted || modelBaseKey (mKey m) == modelBaseKey wanted
    pickQuant q xs = case [m | m <- xs, T.toUpper (mQuant m) == q] of
      [] -> Nothing
      ms -> Just (preferImported ms)

chooseLarge :: Config -> [ModelInfo] -> Maybe ModelInfo -> Maybe ModelInfo
chooseLarge cfg models base =
  case cfgLargeModel cfg >>= \wanted -> find (matches wanted) models of
    Just m -> Just m
    Nothing ->
      case sortOn (Down . mSizeBytes) [m | m <- models, maybe True ((/= familyKey m) . familyKey) base] of
        (m : _) -> Just m
        [] -> Nothing
  where
    matches wanted m = mKey m == wanted || modelBaseKey (mKey m) == modelBaseKey wanted

familyKey :: ModelInfo -> Text
familyKey m = T.toLower (mParams m) <> "|" <> T.toLower (mArch m)

isVariantKey :: Text -> Bool
isVariantKey = T.isInfixOf "@"

-- | A model is loadable if it is a base model, or if it is an imported
-- single-file quantization with an exact @.gguf@ path.
isLoadable :: ModelInfo -> Bool
isLoadable m = not (isVariantKey (mKey m)) || ".gguf" `T.isSuffixOf` T.toLower (mPath m)

preferImported :: [ModelInfo] -> ModelInfo
preferImported ms = fromMaybe (head ms) (find ((== "day29") . T.toLower . mPublisher) ms)

modelBaseKey :: Text -> Text
modelBaseKey key = fst (T.breakOn "@" key)

ctxLabel :: Int -> Text
ctxLabel n
  | n >= 1024 = T.pack (show (n `div` 1024)) <> "k"
  | otherwise = T.pack (show n)

middleCtx :: [Int] -> Int
middleCtx [] = 4096
middleCtx xs = xs !! (length xs `div` 2)

-- Running ---------------------------------------------------------------------

runBenchmark :: BenchRuntime -> [ModelInfo] -> BenchRequest -> (BenchState -> IO ()) -> IO BenchState
runBenchmark rt models req publish = do
  now <- getCurrentTime
  hw <- sampleHardware (rtGpu rt)
  let cfg = rtConfig rt
      loadable = filter isLoadable models
      plan = buildPlan cfg models
      selected = pickPlan req plan
      questionCount = clamp 1 10 (if brProfile req == "quick" then min 3 (brQuestions req) else brQuestions req)
      picked = pickQuestions questionCount
      total = length selected * length picked
      baseReport =
        BenchReport
          { bpId = "bench"
          , bpAt = now
          , bpProfile = brProfile req
          , bpQuestions = length picked
          , bpRamBudgetMb = brRamBudgetMb req
          , bpBaseModel = maybe "—" mKey (chooseBase cfg loadable)
          , bpLargeModel = maybe "—" mKey (chooseLarge cfg loadable (chooseBase cfg loadable))
          , bpHardware = hw
          , bpIndex = ragIndexSummary (rtIndex rt)
          , bpPlan = plan
          , bpVariants = map emptyVariantResult selected
          , bpRecommendation = Nothing
          , bpComparisons = []
          , bpNotes = baseNotes cfg plan
          }
      startState =
        idleBenchState
          { bsStatus = "running"
          , bsPhase = "start"
          , bsProgress = 0
          , bsTotal = total
          , bsMessage =
              "старт: "
                <> T.pack (show (length selected))
                <> " вариантов × "
                <> T.pack (show (length picked))
                <> " вопросов"
          , bsReport = Just baseReport
          , bsStarted = Just now
          }
  if null selected
    then do
      let err = "нет доступных вариантов для запуска"
          st =
            startState
              { bsStatus = "error"
              , bsPhase = "error"
              , bsError = Just err
              , bsMessage = err
              , bsFinished = Just now
              }
      publish st
      pure st
    else do
      publish startState
      resultsRef <- newIORef (map emptyVariantResult selected)
      forM_ (zip [1 :: Int ..] selected) $ \(idx, vp) -> do
        r <-
          (try (runVariant rt req picked resultsRef publish startState idx (length selected) vp) ::
            IO (Either SomeException VariantResult))
        vr <- case r of
          Right x -> pure x
          Left e -> case fromException e :: Maybe AsyncCancelled of
            Just _ -> throwIO e
            Nothing -> do
              _ <- lmsUnload (rtConfig rt) Nothing
              pure
                (emptyVariantResult vp)
                  { vrStatus = "error"
                  , vrError = Just (T.take 400 (T.pack (show e)))
                  }
        modifyIORef' resultsRef (replaceResult vr)
        rs <- readIORef resultsRef
        let partial = baseReport {bpVariants = rs}
            st =
              startState
                { bsProgress = sum (map (length . vrRows) rs)
                , bsPhase = "variant-done"
                , bsVariantKey = vpKey vp
                , bsVariantLabel = vpLabel vp
                , bsMessage = "вариант «" <> vpLabel vp <> "» завершён"
                , bsReport = Just partial
                }
        publish st
      end <- getCurrentTime
      rs <- readIORef resultsRef
      let comparisons = comparisonsFor rs
          rec = recommendationFor (brRamBudgetMb req) rs
          finalReport = baseReport {bpVariants = rs, bpRecommendation = rec, bpComparisons = comparisons}
          final =
            startState
              { bsStatus = "done"
              , bsPhase = "done"
              , bsProgress = total
              , bsMessage =
                  "готово: "
                    <> T.pack (show (length rs))
                    <> " вариантов, "
                    <> T.pack (show total)
                    <> " запросов"
              , bsReport = Just finalReport
              , bsFinished = Just end
              }
      publish final
      pure final

pickPlan :: BenchRequest -> [VariantPlan] -> [VariantPlan]
pickPlan req plan
  | null (brSelected req) = filter vpAvailable plan
  | otherwise = filter (\p -> vpAvailable p && vpKey p `elem` brSelected req) plan

pickQuestions :: Int -> [ControlQuestion]
pickQuestions n
  | n >= 10 = controlQuestions
  | otherwise = take n quickPool
  where
    ids = [1, 3, 8, 7, 10, 2, 4, 5, 6, 9]
    quickPool = mapMaybe (\i -> find ((== i) . cqId) controlQuestions) ids

clamp :: Ord a => a -> a -> a -> a
clamp lo hi x = max lo (min hi x)

replaceResult :: VariantResult -> [VariantResult] -> [VariantResult]
replaceResult vr = map (\x -> if vrKey x == vrKey vr then vr else x)

runVariant ::
  BenchRuntime ->
  BenchRequest ->
  [ControlQuestion] ->
  IORef [VariantResult] ->
  (BenchState -> IO ()) ->
  BenchState ->
  Int ->
  Int ->
  VariantPlan ->
  IO VariantResult
runVariant rt req questions resultsRef publish baseState idx totalVariants vp = do
  let cfg = rtConfig rt
      empty = emptyVariantResult vp
      ident =
        makeIdent (vpModelKey vp) (vpCtx vp) (brGpu req)
          <> "-"
          <> sanitize (vpTemplate vp)
      startedState phase message = do
        rs <- readIORef resultsRef
        let report = case bsReport baseState of
              Nothing -> Nothing
              Just rep -> Just rep {bpVariants = rs}
            progress = sum (map (length . vrRows) rs)
        publish
          baseState
            { bsPhase = phase
            , bsVariantKey = vpKey vp
            , bsVariantLabel = vpLabel vp
            , bsMessage = message
            , bsProgress = progress
            , bsReport = report
            }
  startedState "unload" "выгружаю предыдущую модель"
  _ <- lmsUnload cfg Nothing
  threadDelay 800000
  hw0 <- sampleHardware (rtGpu rt)
  publishMem rt vp hw0 "baseline"
  startedState "load" ("загружаю " <> vpModelKey vp <> " · ctx " <> T.pack (show (vpCtx vp)))
  tLoad0 <- getMonotonicTimeNSec
  let onLoadLine line = do
        now <- getMonotonicTimeNSec
        rtPublish rt $
          object
            [ "type" .= ("load_progress" :: Text)
            , "line" .= line
            , "variantKey" .= vpKey vp
            , "elapsedMs" .= elapsedNs tLoad0 now
            ]
      doLoad
        | T.null (vpModelPath vp) =
            lmsLoadStreaming cfg (vpModelKey vp) (vpCtx vp) (brGpu req) 1800 ident onLoadLine
        | otherwise =
            lmsLoadExactStreaming cfg (vpModelPath vp) (vpCtx vp) (brGpu req) 1800 ident onLoadLine
  loadE <- (try doLoad :: IO (Either SomeException (Either Text LoadInfo)))
  case loadE of
    Left e -> do
      rethrowIfAsync e
      _ <- lmsUnload cfg Nothing
      let err = T.take 400 (T.pack (show e))
      startedState "variant-error" ("ошибка загрузки: " <> err)
      pure
        empty
          { vrStatus = "error"
          , vrError = Just err
          , vrBaselineRamMb = hwRamUsedMb hw0
          , vrBaselineVramMb = hwVramUsedMb hw0
          }
    Right (Left e) -> do
      _ <- lmsUnload cfg Nothing
      startedState "variant-error" ("ошибка загрузки: " <> e)
      pure
        empty
          { vrStatus = "error"
          , vrError = Just e
          , vrBaselineRamMb = hwRamUsedMb hw0
          , vrBaselineVramMb = hwVramUsedMb hw0
          }
    Right (Right _li) -> do
      tLoad1 <- getMonotonicTimeNSec
      let loadMs = elapsedNs tLoad0 tLoad1
      threadDelay 300000
      hw1 <- sampleHardware (rtGpu rt)
      -- Warm-up keeps the first measured TTFT from paying model init.
      _ <-
        (try
          ( timeout
              (90 * 1000000)
              ( chatStreamMessages
                  (rtLm rt)
                  ident
                  [ChatTurn "user" "Ответь одним словом: да /no_think"]
                  4
                  0.0
                  (\_ _ -> pure ())
              )
          ) :: IO (Either SomeException (Maybe ChatStats)))
      peakRef <- newIORef hw1
      stopRef <- newIORef False
      _ <- forkIO (sampleLoop rt vp stopRef peakRef)
      tRun0 <- getMonotonicTimeNSec
      let runOne rows q = do
            row <- runQuestion rt req vp ident q
            let rows' = rows <> [row]
                vr' =
                  empty
                    { vrStatus = "running"
                    , vrLoadMs = loadMs
                    , vrBaselineRamMb = hwRamUsedMb hw0
                    , vrBaselineVramMb = hwVramUsedMb hw0
                    , vrRows = rows'
                    , vrSummary = summarize rows'
                    }
            modifyIORef' resultsRef (replaceResult vr')
            rs <- readIORef resultsRef
            let report =
                  case bsReport baseState of
                    Nothing -> Nothing
                    Just rep -> Just rep {bpVariants = rs}
                progress = sum (map (length . vrRows) rs)
                st =
                  baseState
                    { bsProgress = progress
                    , bsPhase = "questions"
                    , bsVariantKey = vpKey vp
                    , bsVariantLabel = vpLabel vp
                    , bsQuestionId = cqId q
                    , bsQuestion = cqQuestion q
                    , bsLiveAnswer = ""
                    , bsLiveTtftMs = 0
                    , bsMessage =
                        "вариант "
                          <> T.pack (show idx)
                          <> "/"
                          <> T.pack (show totalVariants)
                          <> " · вопрос "
                          <> T.pack (show (length rows'))
                          <> "/"
                          <> T.pack (show (length questions))
                    , bsReport = report
                    }
            publish st
            pure rows'
      let runAll = foldM runOne [] questions
      rows <-
        runAll `finally` (writeIORef stopRef True >> threadDelay 400000)
      tRun1 <- getMonotonicTimeNSec
      peak <- readIORef peakRef
      _ <- lmsUnload cfg Nothing
      publishMem rt vp peak "peak"
      let vr =
            empty
              { vrStatus = "done"
              , vrLoadMs = loadMs
              , vrRunMs = elapsedNs tRun0 tRun1
              , vrBaselineRamMb = hwRamUsedMb hw0
              , vrRamPeakMb = hwRamUsedMb peak
              , vrRamDeltaMb = max 0 (hwRamUsedMb peak - hwRamUsedMb hw0)
              , vrBaselineVramMb = hwVramUsedMb hw0
              , vrVramPeakMb = hwVramUsedMb peak
              , vrVramDeltaMb = max 0 (hwVramUsedMb peak - hwVramUsedMb hw0)
              , vrSummary = summarize rows
              , vrRows = rows
              , vrError = Nothing
              }
      pure vr

runQuestion :: BenchRuntime -> BenchRequest -> VariantPlan -> Text -> ControlQuestion -> IO QRow
runQuestion rt req vp ident q = do
  rtPublish rt $
    object
      [ "type" .= ("question_start" :: Text)
      , "variantKey" .= vpKey vp
      , "questionId" .= cqId q
      , "question" .= cqQuestion q
      ]
  let ctx = vpCtx vp
      maxTok = clamp 32 2048 (brMaxTokens req)
      hitsE = searchIndex (rtIndex rt) "structural" (cqQuestion q) (clamp 1 10 (brTopK req))
  case hitsE of
    Left err -> pure (emptyRow q (Just ("retrieval: " <> err)))
    Right hits -> do
      let (sources, ctxChars) = prepareContext ctx maxTok hits
          ctxTokens = max 1 (ctxChars `div` 3)
          tpl = findTemplate (vpTemplate vp)
          parts = buildPrompt tpl True (cqQuestion q) sources
          messages =
            (case ppSystem parts of
              Nothing -> []
              Just s -> [ChatTurn "system" s])
              <> [ChatTurn "user" (ppUser parts)]
          onToken channel txt =
            unless (T.null txt) $
              rtPublish rt $
                object
                  [ "type" .= ("token" :: Text)
                  , "variantKey" .= vpKey vp
                  , "questionId" .= cqId q
                  , "channel" .= channel
                  , "text" .= txt
                  ]
      r <-
        (try
          ( timeout
              (240 * 1000000)
              ( chatStreamMessages
                  (rtLm rt)
                  ident
                  messages
                  maxTok
                  0.2
                  onToken
              )
          ) :: IO (Either SomeException (Maybe ChatStats)))
      case r of
        Left e -> do
          rethrowIfAsync e
          pure
            (emptyRow q (Just (shortException e)))
              { qrContextChunks = length sources
              , qrContextTokens = ctxTokens
              , qrContextChars = ctxChars
              }
        Right Nothing ->
          pure
            (emptyRow q (Just "таймаут 240 с"))
              { qrContextChunks = length sources
              , qrContextTokens = ctxTokens
              , qrContextChars = ctxChars
              }
        Right (Just st) -> do
          let (correct, hallucination, refusal, matched) = scoreAnswer q (csText st)
              genMs = max 1 (csTotalMs st - csTtftMs st)
              tps = fromIntegral (csCompletionTokens st) * 1000 / fromIntegral genMs
          pure
            QRow
              { qrId = cqId q
              , qrQuestion = cqQuestion q
              , qrCategory = cqCategory q
              , qrTrap = cqTrap q
              , qrCorrect = correct
              , qrHallucination = hallucination
              , qrRefusal = refusal
              , qrMatched = matched
              , qrExpected = cqExpectedNote q
              , qrAnswer = csText st
              , qrPromptTokens = csPromptTokens st
              , qrCompletionTokens = csCompletionTokens st
              , qrReasoningTokens = csReasoningTokens st
              , qrTtftMs = csTtftMs st
              , qrTotalMs = csTotalMs st
              , qrTokPerSec = tps
              , qrContextChunks = length sources
              , qrContextTokens = ctxTokens
              , qrContextChars = ctxChars
              , qrError = Nothing
              }

emptyRow :: ControlQuestion -> Maybe Text -> QRow
emptyRow q err =
  QRow
    { qrId = cqId q
    , qrQuestion = cqQuestion q
    , qrCategory = cqCategory q
    , qrTrap = cqTrap q
    , qrCorrect = False
    , qrHallucination = False
    , qrRefusal = False
    , qrMatched = []
    , qrExpected = cqExpectedNote q
    , qrAnswer = ""
    , qrPromptTokens = 0
    , qrCompletionTokens = 0
    , qrReasoningTokens = 0
    , qrTtftMs = 0
    , qrTotalMs = 0
    , qrTokPerSec = 0
    , qrContextChunks = 0
    , qrContextTokens = 0
    , qrContextChars = 0
    , qrError = err
    }

prepareContext :: Int -> Int -> [Hit] -> ([ContextSource], Int)
prepareContext ctx maxTokens hits =
  let budgetTokens = max 256 (ctx - maxTokens - 300)
      budgetChars = max 600 (budgetTokens * 3)
      step (acc, used) (rank, h)
        | used >= budgetChars = (acc, used)
        | otherwise =
            let chunk = hChunk h
                raw = T.strip (rcText chunk)
                room = budgetChars - used - 80
                limit
                  | null acc = max 200 room
                  | otherwise = min 2200 room
                txt = T.take limit raw
                src =
                  ContextSource
                    { csRank = rank
                    , csTitle = if T.null (rcTitle chunk) then rcSource chunk else rcTitle chunk
                    , csSource = rcSource chunk
                    , csSection = rcSection chunk
                    , csChunkText = txt
                    }
                used' = used + T.length txt + 80
             in if used' > budgetChars && not (null acc)
                  then (acc, used)
                  else (src : acc, used')
      (acc, used) = foldl' step ([], 0) (zip [1 ..] hits)
   in (reverse acc, used)

sampleLoop :: BenchRuntime -> VariantPlan -> IORef Bool -> IORef Hardware -> IO ()
sampleLoop rt vp stopRef peakRef = loop
  where
    loop = do
      h <- sampleHardware (rtGpu rt)
      modifyIORef' peakRef (`maxHardware` h)
      publishMem rt vp h "sample"
      stop <- readIORef stopRef
      unless stop $ do
        threadDelay 350000
        loop

publishMem :: BenchRuntime -> VariantPlan -> Hardware -> Text -> IO ()
publishMem rt vp hw phase =
  rtPublish rt $
    object
      [ "type" .= ("mem" :: Text)
      , "variantKey" .= vpKey vp
      , "phase" .= phase
      , "hardware" .= hw
      ]

summarize :: [QRow] -> QSummary
summarize rows =
  QSummary
    { qsCorrect = count qrCorrect
    , qsQuestions = length rows
    , qsTraps = length [() | r <- rows, qrTrap r]
    , qsTrapsCorrect = length [() | r <- rows, qrTrap r, qrCorrect r]
    , qsHallucinations = count qrHallucination
    , qsRefusals = count qrRefusal
    , qsErrors = length [() | r <- rows, isJust (qrError r)]
    , qsAvgTtftMs = average (map qrTtftMs rows)
    , qsAvgTokPerSec = averageD (map qrTokPerSec rows)
    , qsAvgPromptTokens = average (map qrPromptTokens rows)
    , qsAvgCompletionTokens = average (map qrCompletionTokens rows)
    , qsAvgLatencyMs = average (map qrTotalMs rows)
    }
  where
    count f = length [() | r <- rows, f r]
    average [] = 0
    average xs = fromIntegral (sum xs) / fromIntegral (length xs)
    averageD [] = 0
    averageD xs = sum xs / fromIntegral (length xs)

-- Report ----------------------------------------------------------------------

comparisonsFor :: [VariantResult] -> [Comparison]
comparisonsFor results =
  quantComparisons <> sizeComparisons <> contextComparisons <> promptComparisons
  where
    ok = [v | v <- results, vrStatus v == "done", not (null (vrRows v))]
    base = find ((== GroupBase) . vpGroup . vrPlan) ok
    baseQuant = vpQuant . vrPlan <$> base
    quantRows = [v | v <- ok, vpGroup (vrPlan v) == GroupQuant]
    largeRows = [v | v <- ok, vpGroup (vrPlan v) == GroupSize]
    contextRows = [v | v <- ok, vpGroup (vrPlan v) == GroupContext]
    promptRows = [v | v <- ok, vpGroup (vrPlan v) == GroupPrompt]
    quantComparisons =
      [ comp
          ("Квантование: " <> vpQuant (vrPlan v) <> " vs " <> fromMaybe "base" baseQuant)
          base
          v
          ( "верных "
              <> signedCorrect base v
              <> ", ΔRAM "
              <> gibSigned base v
              <> ", скорость "
              <> pctChange base v
          )
      | v <- quantRows
      ]
    sizeComparisons =
      [ let ref =
              maybe
                base
                Just
                ( find
                    ( \x ->
                        vpGroup (vrPlan x) == GroupQuant
                          && vpQuant (vrPlan x) == vpQuant (vrPlan v)
                    )
                    ok
                )
         in comp
              ( "Размер: "
                  <> shortModel (vpModelDisplay (vrPlan v))
                  <> " vs "
                  <> maybe "base" (shortModel . vpModelDisplay . vrPlan) ref
              )
              ref
              v
              ( "верных "
                  <> signedCorrect ref v
                  <> ", ΔRAM "
                  <> gibSigned ref v
                  <> ", скорость "
                  <> pctChange ref v
                  <> " — цена «сильнее сжать большую модель»"
              )
      | v <- largeRows
      ]
    contextComparisons =
      [ comp
          ("Контекст: " <> ctxText (vpCtx (vrPlan v)) <> " vs " <> maybe "—" (ctxText . vpCtx . vrPlan) base)
          base
          v
          ( "верных "
              <> signedCorrect base v
              <> ", ΔRAM "
              <> gibSigned base v
              <> ", TTFT "
              <> signedMs base v
          )
      | v <- contextRows
      ]
    promptComparisons =
      [ comp
          ("Шаблон: " <> vpTemplateLabel (vrPlan v) <> " vs " <> maybe "—" (vpTemplateLabel . vrPlan) base)
          base
          v
          ( "верных "
              <> signedCorrect base v
              <> ", prompt-токенов "
              <> signedInt base v qsAvgPromptTokens
              <> ", TTFT "
              <> signedMs base v
              <> ", скорость "
              <> pctChange base v
          )
      | v <- promptRows
      ]
    comp title mb mv detail =
      Comparison
        { cpTitle = title
        , cpDetail = detail
        , cpTone = case mb of
            Nothing -> "neutral"
            Just b
              | deltaCorrect b mv > 0 -> "good"
              | deltaCorrect b mv < 0 -> "bad"
              | otherwise -> "neutral"
        }

recommendationFor :: Int -> [VariantResult] -> Maybe Recommendation
recommendationFor budget results =
  case pool of
    [] -> Nothing
    _ ->
      let best = minimumBy (comparing key) pool
       in Just
            Recommendation
              { recKey = vrKey best
              , recLabel = vpLabel (vrPlan best)
              , recCorrect = qsCorrect (vrSummary best)
              , recQuestions = qsQuestions (vrSummary best)
              , recRamMb = vrRamDeltaMb best
              , recTokPerSec = qsAvgTokPerSec (vrSummary best)
              , recTtftMs = qsAvgTtftMs (vrSummary best)
              , recWhy =
                  T.pack (show (qsCorrect (vrSummary best)))
                    <> "/"
                    <> T.pack (show (qsQuestions (vrSummary best)))
                    <> " верных, ΔRAM "
                    <> gibText (vrRamDeltaMb best)
                    <> " (бюджет "
                    <> gibText budget
                    <> "), "
                    <> T.pack (show (round (qsAvgTokPerSec (vrSummary best)) :: Int))
                    <> " tok/s, TTFT "
                    <> T.pack (show (round (qsAvgTtftMs (vrSummary best)) :: Int))
                    <> " мс"
              , recRule =
                  if null within
                    then
                      "в бюджет не влез никто — выбран вариант с минимальным ΔRAM; правило: максимум верных, затем скорость, затем RAM и prompt-токены"
                    else
                      "правило: максимум верных при ΔRAM ≤ "
                        <> gibText budget
                        <> "; при равенстве — выше tok/s, затем меньше ΔRAM и prompt-токенов"
              }
  where
    done = [v | v <- results, vrStatus v == "done", not (null (vrRows v))]
    within = [v | v <- done, budget <= 0 || vrRamDeltaMb v <= budget]
    pool = if null within then done else within
    key v =
      ( Down (qsCorrect (vrSummary v))
      , Down (qsAvgTokPerSec (vrSummary v))
      , vrRamDeltaMb v
      , qsAvgPromptTokens (vrSummary v)
      , qsAvgTtftMs (vrSummary v)
      )

baseNotes :: Config -> [VariantPlan] -> [Text]
baseNotes cfg plan =
  [ "Оценка верности эвристическая: для фактов нужно ≥2 группы ключевых слов, для ловушек — явный отказ."
  , "RAM = MemTotal − MemAvailable, пик во время прогона; ΔRAM считается от состояния после unload всех моделей."
  , "tok/s = completion_tokens / (total − TTFT), то есть чистая скорость декодирования; reasoning отключён через /no_think."
  , "10 вопросов взяты из Дня 28 и прогоняются на одном и том же локальном TF-IDF retrieval, поэтому меняется только модель/квант/ctx/шаблон."
  , "Один прогон, temperature 0.2. Модель стохастична: ожидайте ±1–2 верных ответа при повторе."
  ]
    <> [ "Не хватает вариантов: " <> T.intercalate ", " [vpLabel p | p <- plan, not (vpAvailable p)]
       | any (not . vpAvailable) plan
       ]
    <> [ "Бюджет RAM по умолчанию: " <> gibText (cfgRamBudgetMb cfg) <> "; его можно изменить в UI."
       ]

-- Formatting helpers ----------------------------------------------------------

gibText :: Int -> Text
gibText mb = T.pack (printf "%.1f" (fromIntegral mb / 1024 :: Double)) <> " GiB"

gibSigned :: Maybe VariantResult -> VariantResult -> Text
gibSigned mb v =
  case mb of
    Nothing -> "—"
    Just b ->
      let d = vrRamDeltaMb v - vrRamDeltaMb b
       in (if d >= 0 then "+" else "") <> gibText d

signedCorrect :: Maybe VariantResult -> VariantResult -> Text
signedCorrect mb v =
  case mb of
    Nothing -> "—"
    Just b ->
      let d = deltaCorrect b v
       in (if d >= 0 then "+" else "") <> T.pack (show d)

deltaCorrect :: VariantResult -> VariantResult -> Int
deltaCorrect b v = qsCorrect (vrSummary v) - qsCorrect (vrSummary b)

pctChange :: Maybe VariantResult -> VariantResult -> Text
pctChange mb v =
  case mb of
    Nothing -> "—"
    Just b ->
      let baseTps = qsAvgTokPerSec (vrSummary b)
          d = qsAvgTokPerSec (vrSummary v)
          pct = if baseTps <= 0 then 0 else (d - baseTps) / baseTps * 100
       in (if pct >= 0 then "+" else "") <> T.pack (show (round pct :: Int)) <> "%"

signedMs :: Maybe VariantResult -> VariantResult -> Text
signedMs mb v =
  case mb of
    Nothing -> "—"
    Just b ->
      let d = round (qsAvgTtftMs (vrSummary v) - qsAvgTtftMs (vrSummary b)) :: Int
       in (if d >= 0 then "+" else "") <> T.pack (show d) <> " мс"

signedInt :: Maybe VariantResult -> VariantResult -> (QSummary -> Double) -> Text
signedInt mb v f =
  case mb of
    Nothing -> "—"
    Just b ->
      let d = round (f (vrSummary v) - f (vrSummary b)) :: Int
       in (if d >= 0 then "+" else "") <> T.pack (show d)

ctxText :: Int -> Text
ctxText = T.pack . show

shortModel :: Text -> Text
shortModel = T.take 42

elapsedNs :: Word64 -> Word64 -> Int
elapsedNs a b = fromIntegral ((b - a) `div` 1000000)

rethrowIfAsync :: SomeException -> IO ()
rethrowIfAsync e = case fromException e :: Maybe AsyncCancelled of
  Just _ -> throwIO e
  Nothing -> pure ()

shortException :: SomeException -> Text
shortException = T.take 300 . T.pack . show

sanitize :: Text -> Text
sanitize = T.map (\c -> if c `elem` ("abcdefghijklmnopqrstuvwxyz0123456789" :: String) then c else '-') . T.toLower
