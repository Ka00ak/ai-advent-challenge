{-# LANGUAGE OverloadedStrings #-}

module Day28.Rag
  ( RagIndex
  , loadRagIndex
  , ragIndexSummary
  , searchIndex
  , planContext
  , tokenize
  , features
  ) where

import Control.Exception (SomeException, try)
import Data.Aeson
import Data.Bits (shiftR, (.&.), xor)
import qualified Data.ByteString as BS
import qualified Data.ByteString.Lazy as BL
import Data.Char (isAlphaNum, isDigit, toLower)
import Data.IntMap.Strict (IntMap)
import qualified Data.IntMap.Strict as IntMap
import Data.List (foldl', sortOn)
import Data.Map.Strict (Map)
import qualified Data.Map.Strict as Map
import Data.Maybe (fromMaybe)
import Data.Ord (Down (..))
import Data.Set (Set)
import qualified Data.Set as Set
import Data.Text (Text)
import qualified Data.Text as T
import Data.Text.Encoding (encodeUtf8)
import Data.Word (Word64)
import Day28.Types
import GHC.Clock (getMonotonicTimeNSec)
import System.FilePath ((</>))

data StrategyIndex = StrategyIndex
  { siName :: Text
  , siLabel :: Text
  , siChunks :: [RagChunk]
  , siIdf :: Map Text Double
  , siSummary :: StrategySummary
  }

data RagIndex = RagIndex
  { riStrategies :: Map Text StrategyIndex
  , riSummary :: IndexSummary
  }

ragIndexSummary :: RagIndex -> IndexSummary
ragIndexSummary = riSummary

-- Loading ---------------------------------------------------------------------

data RawIndexFile = RawIndexFile
  { rifStrategy :: Text
  , rifLabel :: Text
  , rifStats :: Maybe RawStats
  , rifChunks :: [RagChunk]
  }

instance FromJSON RawIndexFile where
  parseJSON = withObject "index" $ \o ->
    RawIndexFile
      <$> o .:? "strategy" .!= "structural"
      <*> o .:? "label" .!= ""
      <*> o .:? "stats"
      <*> o .: "chunks"

data RawStats = RawStats
  { rsSentenceSplits :: Int
  , rsFunctionSplits :: Int
  , rsTableSplits :: Int
  , rsListSplits :: Int
  , rsCodeChunks :: Int
  , rsOversize :: Int
  }

instance FromJSON RawStats where
  parseJSON = withObject "stats" $ \o ->
    RawStats
      <$> o .:? "sentence_splits" .!= 0
      <*> o .:? "function_splits" .!= 0
      <*> o .:? "table_splits" .!= 0
      <*> o .:? "list_splits" .!= 0
      <*> o .:? "code_chunks" .!= 0
      <*> o .:? "oversize" .!= 0

data RawManifest = RawManifest
  { rmGeneratedAt :: Text
  , rmCounts :: Maybe RawCounts
  , rmEmbedding :: Maybe RawEmbedding
  }

data RawCounts = RawCounts
  { mcDocuments :: Int
  , mcChars :: Int
  }

data RawEmbedding = RawEmbedding
  { reModel :: Text
  }

instance FromJSON RawManifest where
  parseJSON = withObject "manifest" $ \o ->
    RawManifest
      <$> o .:? "generated_at" .!= ""
      <*> o .:? "counts"
      <*> o .:? "embedding"

instance FromJSON RawCounts where
  parseJSON = withObject "counts" $ \o ->
    RawCounts
      <$> o .:? "documents" .!= 0
      <*> o .:? "chars" .!= 0

instance FromJSON RawEmbedding where
  parseJSON = withObject "embedding" $ \o ->
    RawEmbedding <$> o .:? "model" .!= ""

loadRagIndex :: FilePath -> IO RagIndex
loadRagIndex dir = do
  t0 <- getMonotonicTimeNSec
  manifest <- readJsonMaybe (dir </> "manifest.json") :: IO (Maybe RawManifest)
  fixed <- loadStrategy (dir </> "fixed.json")
  structural <- loadStrategy (dir </> "structural.json")
  t1 <- getMonotonicTimeNSec
  let loaded = [si | Right si <- [fixed, structural]]
      errs = [e | Left e <- [fixed, structural]]
      loadMs = fromIntegral ((t1 - t0) `div` 1000000)
      strategies = Map.fromList [(siName si, si) | si <- loaded]
      summary =
        IndexSummary
          { isPath = dir
          , isError = if null errs then Nothing else Just (T.intercalate "; " errs)
          , isLoadMs = loadMs
          , isGeneratedAt = maybe "" rmGeneratedAt manifest
          , isCorpusDocuments = maybe 0 (maybe 0 mcDocuments . rmCounts) manifest
          , isCorpusChars = maybe 0 (maybe 0 mcChars . rmCounts) manifest
          , isEmbeddingModel = fromMaybe "" (manifest >>= rmEmbedding >>= Just . reModel)
          , isStrategies = map siSummary loaded
          }
  pure (RagIndex strategies summary)

loadStrategy :: FilePath -> IO (Either Text StrategyIndex)
loadStrategy path = do
  r <- try (BL.readFile path) :: IO (Either SomeException BL.ByteString)
  case r of
    Left e -> pure (Left (T.pack path <> ": " <> T.pack (show e)))
    Right bs ->
      case eitherDecode bs of
        Left e -> pure (Left (T.pack path <> ": " <> T.pack e))
        Right raw ->
          let chunks = rifChunks raw
              name = rifStrategy raw
              idf = fitIdf chunks
              stats = rifStats raw
              summary =
                StrategySummary
                  { ssName = name
                  , ssLabel = if T.null (rifLabel raw) then name else rifLabel raw
                  , ssChunks = length chunks
                  , ssAvgChars = avgChars chunks
                  , ssTotalTokens = sum (map rcTokens chunks)
                  , ssSentenceSplits = maybe 0 rsSentenceSplits stats
                  , ssFunctionSplits = maybe 0 rsFunctionSplits stats
                  , ssTableSplits = maybe 0 rsTableSplits stats
                  , ssListSplits = maybe 0 rsListSplits stats
                  , ssCodeChunks = maybe 0 rsCodeChunks stats
                  , ssOversize = maybe 0 rsOversize stats
                  }
           in if null chunks
                then pure (Left (T.pack path <> ": пустой индекс"))
                else pure (Right (StrategyIndex name (ssLabel summary) chunks idf summary))

readJsonMaybe :: FromJSON a => FilePath -> IO (Maybe a)
readJsonMaybe path = do
  r <- try (BL.readFile path) :: IO (Either SomeException BL.ByteString)
  pure $ case r of
    Left _ -> Nothing
    Right bs -> either (const Nothing) Just (eitherDecode bs)

avgChars :: [RagChunk] -> Double
avgChars [] = 0
avgChars cs = fromIntegral (sum (map rcChars cs)) / fromIntegral (length cs)

-- Local hashed TF-IDF ----------------------------------------------------------

fitIdf :: [RagChunk] -> Map Text Double
fitIdf chunks =
  let n = length chunks
      df = foldl' addChunk Map.empty chunks
   in Map.map (\count -> log ((fromIntegral n + 1) / (fromIntegral count + 1)) + 1) df
  where
    addChunk acc c =
      let fs = Set.toList (Set.fromList (features (tokenize (rcEmbeddedText c))))
       in foldl' (\m f -> Map.insertWith (+) f (1 :: Int) m) acc fs

embedText :: Map Text Double -> Text -> [Double]
embedText idf text =
  normalize
    [ IntMap.findWithDefault 0 i acc
    | i <- [0 .. dimension - 1]
    ]
  where
    counts = Map.fromListWith (+) [(f, 1 :: Int) | f <- features (tokenize text)]
    acc =
      foldl'
        ( \m (feature, count) ->
            let tf = 1 + log (fromIntegral count)
                weight = tf * Map.findWithDefault 1 feature idf
                (index, sign) = hashFeature feature
             in IntMap.insertWith (+) index (sign * weight) m
        )
        IntMap.empty
        (Map.toList counts)

dimension :: Int
dimension = 384

normalize :: [Double] -> [Double]
normalize v =
  let norm = sqrt (sum [x * x | x <- v])
   in if norm > 1e-8 then map (/ norm) v else v

cosine :: [Double] -> [Double] -> Double
cosine a b
  | length a /= length b = 0
  | otherwise = max (-1) (min 1 (sum (zipWith (*) a b)))

hashFeature :: Text -> (Int, Double)
hashFeature feature =
  let h = BS.foldl' step fnvOffset (encodeUtf8 feature)
      index = fromIntegral (h `mod` fromIntegral dimension)
      sign = if (h `shiftR` 63) .&. 1 == 0 then 1 else -1
   in (index, sign)
  where
    fnvOffset :: Word64
    fnvOffset = 1469598103934665603
    step acc b = (acc `xor` fromIntegral b) * 1099511628211

tokenize :: Text -> [Text]
tokenize text = finish (foldl' step ([], "") (T.unpack text))
  where
    step (acc, cur) c
      | isAlphaNum c || c == '_' = (acc, cur <> T.singleton (toLower c))
      | T.null cur = (acc, "")
      | otherwise = (pushToken cur acc, "")
    finish (acc, cur) = if T.null cur then reverse acc else reverse (pushToken cur acc)

pushToken :: Text -> [Text] -> [Text]
pushToken t acc
  | T.length t < 2 = acc
  | T.all (\c -> c >= '0' && c <= '9') t = acc
  | Set.member t stopwords = acc
  | otherwise = t : acc

features :: [Text] -> [Text]
features tokens =
  [ "b:" <> a <> "\x1f" <> b
  | (a, b) <- zip tokens (drop 1 tokens)
  ]
    <> concatMap tokenFeatures tokens

tokenFeatures :: Text -> [Text]
tokenFeatures token =
  ("u:" <> token)
    : [ "p:" <> prefix
      | let prefix = T.take 6 token
      , prefix /= token
      ]
    <> triFeatures
  where
    chars = T.unpack token
    len = length chars
    triFeatures
      | len < 6 = []
      | otherwise =
          [ "c:" <> T.pack (take 3 (drop start chars))
          | start <- [0 .. min (len - 3) 3]
          ]

stopwords :: Set Text
stopwords =
  Set.fromList
    [ "а", "без", "более", "бы", "был", "была", "были", "было", "быть", "в", "вам", "вас", "весь", "во", "вот"
    , "все", "всего", "вы", "где", "да", "даже", "для", "до", "его", "ее", "если", "есть", "еще", "же", "за"
    , "здесь", "и", "из", "или", "им", "их", "к", "как", "ко", "когда", "кто", "ли", "либо", "мне", "может"
    , "мы", "на", "над", "надо", "наш", "не", "него", "нее", "нет", "ни", "них", "но", "ну", "о", "об"
    , "однако", "он", "она", "они", "оно", "от", "по", "под", "при", "с", "со", "так", "также", "такой", "там"
    , "те", "тем", "то", "того", "тоже", "той", "только", "том", "ты", "у", "уже", "хотя", "чего", "чей"
    , "чем", "что", "чтобы", "чье", "эта", "эти", "это", "этого", "этой", "этом", "этот", "я"
    , "the", "and", "are", "as", "at", "be", "by", "for", "from", "has", "have", "in", "is", "it", "its"
    , "of", "on", "or", "that", "this", "to", "was", "were", "will", "with", "you", "your"
    ]

-- Search -----------------------------------------------------------------------

searchIndex :: RagIndex -> Text -> Text -> Int -> Either Text [Hit]
searchIndex idx strategy query topK
  | T.null (T.strip query) = Right []
  | otherwise =
      case Map.lookup strategy (riStrategies idx) of
        Nothing -> Left ("неизвестная стратегия: " <> strategy)
        Just si ->
          let qv = embedText (siIdf si) query
              k = max 1 (min 20 topK)
              scored =
                [ Hit rank (round4 score) (matchedTerms query (rcEmbeddedText (hChunk hit0))) (hChunk hit0)
                | (rank, (score, hit0)) <- zip [1 ..] sorted
                ]
              sorted =
                take k
                  ( sortOn
                      (Down . fst)
                      [ (cosine qv (rcEmbedding c), Hit 0 0 [] c)
                      | c <- siChunks si
                      ]
                  )
           in Right scored
  where
    round4 x = fromIntegral (round (x * 10000) :: Int) / 10000

matchedTerms :: Text -> Text -> [Text]
matchedTerms query text =
  take 8 (go (tokenize query) [])
  where
    textTokens = Set.fromList (tokenize text)
    go [] acc = reverse acc
    go (t : ts) acc
      | t `Set.member` textTokens = go ts (t : acc)
      | T.length (T.take 6 t) >= 4 && any (prefixHit t) (Set.toList textTokens) = go ts (t : acc)
      | otherwise = go ts acc
    prefixHit t candidate =
      let p = T.take 6 t
       in p == T.take 6 candidate || p `T.isPrefixOf` candidate

-- Context planning -------------------------------------------------------------

planContext :: ContextMode -> Int -> Int -> Int -> Text -> [Hit] -> ([PromptSource], ContextInfo)
planContext mode ctx maxTokens topK query hits =
  (sources, info)
  where
    contextLimit = max 512 ctx
    budgetTokens = max 256 (contextLimit - maxTokens - 700)
    budgetChars = budgetTokens * 3
    rawChars = sum [T.length (rcText (hChunk h)) | h <- hits]
    (sources, chars, compressed) = case mode of
      ContextFull -> fullPlan budgetChars hits
      ContextCompact -> compactPlan budgetChars query hits
    used = length sources
    tokensEst = (chars + 2) `div` 3
    fits = tokensEst + maxTokens <= contextLimit
    note
      | null hits = "по запросу не найдено чанков"
      | mode == ContextCompact = "сжатие: оставлены ключевые строки, отброшено " <> tshow (length hits - used) <> " чанк(ов)"
      | used < length hits = "полный контекст: не все чанки поместились, отброшено " <> tshow (length hits - used)
      | compressed = "полный контекст: часть чанка обрезана по бюджету"
      | otherwise = "полный контекст: все найденные чанки поместились"
    info =
      ContextInfo
        { ciRequestedChunks = length hits
        , ciUsedChunks = used
        , ciDroppedChunks = length hits - used
        , ciRawChars = rawChars
        , ciChars = chars
        , ciTokensEst = tokensEst
        , ciBudgetChars = budgetChars
        , ciBudgetTokens = budgetTokens
        , ciContextLimit = contextLimit
        , ciFits = fits
        , ciCompressed = compressed
        , ciNote =
            note
              <> if fits
                then " · оценка контекста " <> tshow tokensEst <> " токенов + ответ " <> tshow maxTokens
                else " · НЕ ПОМЕЩАЕТСЯ: " <> tshow tokensEst <> " + " <> tshow maxTokens <> " > " <> tshow contextLimit
        }

fullPlan :: Int -> [Hit] -> ([PromptSource], Int, Bool)
fullPlan budget hits = go budget hits [] 0 False
  where
    go remaining [] acc chars compressed = (reverse acc, chars, compressed)
    go remaining (h : hs) acc chars compressed
      | remaining <= 120 = (reverse acc, chars, compressed)
      | otherwise =
          let full = rcText (hChunk h)
              limit = min remaining 2200
              (piece, cut) = truncateNice limit full
              pieceLen = T.length piece
           in if pieceLen <= 0
                then go remaining hs acc chars compressed
                else go (remaining - pieceLen) hs (PromptSource h piece : acc) (chars + pieceLen) (compressed || cut)

compactPlan :: Int -> Text -> [Hit] -> ([PromptSource], Int, Bool)
compactPlan budget query hits = go budget selected [] 0
  where
    selected = take 3 hits
    go _ [] acc chars = (reverse acc, chars, True)
    go remaining (h : hs) acc chars
      | remaining <= 120 = (reverse acc, chars, True)
      | otherwise =
          let full = rcText (hChunk h)
              limit = min 700 remaining
              piece = compressText query full limit
              pieceLen = T.length piece
           in if pieceLen <= 0
                then go remaining hs acc chars
                else go (remaining - pieceLen) hs (PromptSource h piece : acc) (chars + pieceLen)

truncateNice :: Int -> Text -> (Text, Bool)
truncateNice limit t
  | T.length t <= limit = (t, False)
  | otherwise =
      let cut = T.take limit t
          atNewline = lastIndex '\n' cut
          atSentence = lastIndex '.' cut
          boundary = max atNewline atSentence
          piece =
            if boundary > limit `div` 2
              then T.stripEnd (T.take boundary cut)
              else T.stripEnd cut
       in (piece <> " …", True)

lastIndex :: Char -> Text -> Int
lastIndex c t =
  case [i | (i, ch) <- zip [0 ..] (T.unpack t), ch == c] of
    [] -> -1
    xs -> last xs

-- | Cheap extractive compression: keep lines/sentences with the strongest
-- lexical overlap with the question, preserving their original order.
compressText :: Text -> Text -> Int -> Text
compressText query text limit
  | T.length text <= limit = text
  | otherwise =
      let units = splitUnits text
          scored = [(i, scoreUnit query u, u) | (i, u) <- zip [0 :: Int ..] units]
          ranked = sortOn (\(_, s, _) -> Down s) scored
          chosen = pick limit ranked []
          out =
            if null chosen
              then T.take limit text
              else T.intercalate "\n" [u | (_, u) <- sortOn fst chosen]
       in T.stripEnd (T.take limit out) <> " …"
  where
    pick _ [] acc = reverse acc
    pick remaining ((i, _, u) : rest) acc
      | remaining <= 0 = reverse acc
      | T.length u + 1 > remaining = pick remaining rest acc
      | otherwise = pick (remaining - T.length u - 1) rest ((i, u) : acc)

splitUnits :: Text -> [Text]
splitUnits text =
  concatMap splitLong (filter (not . T.null . T.strip) (T.lines text))
  where
    splitLong l
      | T.length l <= 360 = [T.strip l]
      | otherwise = chunksOf 360 l

chunksOf :: Int -> Text -> [Text]
chunksOf n t
  | T.length t <= n = [T.strip t]
  | otherwise =
      let cut = T.take n t
          atSpace = lastIndex ' ' cut
          boundary = if atSpace > n `div` 2 then atSpace else n
          (a, b) = T.splitAt boundary t
       in T.strip a : chunksOf n (T.stripStart b)

scoreUnit :: Text -> Text -> Double
scoreUnit query unit =
  let qs = tokenize query
      uts = Set.fromList (tokenize unit)
      hits =
        length
          [ ()
          | q <- qs
          , let p = T.take 6 q
          , p `Set.member` uts || any (prefixHit p) (Set.toList uts)
          ]
   in fromIntegral hits / fromIntegral (max 1 (T.length unit `div` 80 + 1))
  where
    prefixHit p candidate = T.length p >= 4 && (p `T.isPrefixOf` candidate || p == T.take 6 candidate)

tshow :: Show a => a -> Text
tshow = T.pack . show
