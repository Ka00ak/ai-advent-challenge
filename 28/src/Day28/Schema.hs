{-# LANGUAGE OverloadedStrings #-}

module Day28.Schema
  ( systemPrompt
  , buildMessages
  , buildUserPrompt
  , responseFormat
  , validateAnswer
  , extractJsonText
  , repairJsonText
  ) where

import Data.Aeson
import Data.Aeson.Types (parseEither)
import Data.List (foldl', nub)
import qualified Data.Set as Set
import Data.Text (Text)
import qualified Data.Text as T
import Data.Text.Encoding (encodeUtf8)
import Day28.Rag (tokenize)
import Day28.Types

systemPrompt :: Text
systemPrompt =
  T.unlines
    [ "Ты — RAG-ассистент по внутренней базе знаний. Отвечай ТОЛЬКО по предоставленным источникам."
    , "Если в источниках нет ответа, не выдумывай: верни not_found=true и пустые citation_ids/quotes."
    , "Верни ровно один JSON-объект без markdown и без текста вокруг него:"
    , "{\"answer\":\"...\",\"citation_ids\":[1],\"quotes\":[{\"source_id\":1,\"quote\":\"...\"}],\"confidence\":\"high\",\"not_found\":false}"
    , "Правила:"
    , "1. answer — краткий ответ по-русски, не более 80 слов. Ссылки [1], [2] в тексте желательны; citation_ids обязательны."
    , "2. citation_ids — не более 3 номеров источников, на которые ты ссылаешься. Только реально существующие номера."
    , "3. quotes — 1–2 дословные цитаты из источников, каждая не длиннее 200 символов. quote должен быть точной подстрокой текста источника."
    , "4. confidence — одно из high, medium, low."
    , "5. Если источники не содержат ответа: {\"answer\":\"В найденных источниках нет ответа.\",\"citation_ids\":[],\"quotes\":[],\"confidence\":\"low\",\"not_found\":true}."
    , "Не используй знания из памяти модели. Не добавляй поля, которых нет в схеме."
    ]

buildMessages :: Text -> [PromptSource] -> Maybe Text -> [Text] -> [ChatTurn]
buildMessages question sources previous errors =
  [ChatTurn "system" systemPrompt, ChatTurn "user" (buildUserPrompt question sources)]
    <> case previous of
      Nothing -> []
      Just prev ->
        [ ChatTurn "assistant" prev
        , ChatTurn "user" (repairPrompt errors)
        ]

repairPrompt :: [Text] -> Text
repairPrompt errors =
  T.unlines
    [ "Предыдущий ответ не прошёл валидацию схемы:"
    , T.unlines ["- " <> e | e <- errors]
    , "Верни только исправленный JSON по той же схеме. Не добавляй markdown, пояснения или текст вокруг JSON."
    , "Сократи answer до 80 слов и оставь не более 2 цитат по 200 символов."
    , "Цитату скопируй из текста источника дословно, без изменений и без добавления ссылок внутри quote."
    , "Если дословной цитаты нет — не выдумывай: верни not_found=true, citation_ids=[], quotes=[]."
    , "Если not_found=false, citation_ids и quotes не могут быть пустыми."
    , "JSON должен быть завершён: закрой все кавычки, массивы и объекты. Не обрывай ответ на середине."
    ]

buildUserPrompt :: Text -> [PromptSource] -> Text
buildUserPrompt question sources =
  T.unlines
    [ "Вопрос пользователя:"
    , T.strip question
    , ""
    , "Источники (фрагменты индекса):"
    ]
    <> T.unlines (concatMap renderSource sources)
    <> T.unlines
      [ ""
      , "Сформулируй ответ только по этим источникам и верни JSON по схеме из системного сообщения."
      ]
  where
    renderSource ps =
      let h = psHit ps
          c = hChunk h
       in [ ""
          , "[" <> tshow (hRank h) <> "] " <> rcId c <> " · " <> rcTitle c
          , "Документ: " <> rcSource c <> " · раздел: " <> if T.null (rcSection c) then "—" else rcSection c
          , "Тип: " <> rcKind c <> " · " <> tshow (rcChars c) <> " символов · сходство " <> tshowScore (hScore h)
          , "Текст:"
          , psText ps
          ]

tshowScore :: Double -> Text
tshowScore x =
  let n = round (x * 1000) :: Int
      whole = n `div` 1000
      frac = abs (n `mod` 1000)
   in T.pack (show whole) <> "." <> T.justifyRight 3 '0' (T.pack (show frac))

-- | OpenAI-compatible response_format. LM Studio understands json_schema;
-- DeepSeek supports json_object. Both are optional when strict mode is off.
responseFormat :: Text -> Bool -> Maybe Value
responseFormat _ False = Nothing
responseFormat "local" True = Just localSchemaFormat
responseFormat _ True = Just (object ["type" .= ("json_object" :: Text)])

localSchemaFormat :: Value
localSchemaFormat =
  object
    [ "type" .= ("json_schema" :: Text)
    , "json_schema"
        .= object
          [ "name" .= ("rag_answer" :: Text)
          , "strict" .= True
          , "schema" .= answerSchema
          ]
    ]

answerSchema :: Value
answerSchema =
  object
    [ "type" .= ("object" :: Text)
    , "properties"
        .= object
          [ "answer" .= object ["type" .= ("string" :: Text), "maxLength" .= (1600 :: Int)]
          , "citation_ids"
              .= object
                [ "type" .= ("array" :: Text)
                , "maxItems" .= (3 :: Int)
                , "items" .= object ["type" .= ("integer" :: Text)]
                ]
          , "quotes"
              .= object
                [ "type" .= ("array" :: Text)
                , "maxItems" .= (2 :: Int)
                , "items"
                    .= object
                      [ "type" .= ("object" :: Text)
                      , "properties"
                          .= object
                            [ "source_id" .= object ["type" .= ("integer" :: Text)]
                            , "quote" .= object ["type" .= ("string" :: Text)]
                            ]
                      , "required" .= (["source_id", "quote"] :: [Text])
                      , "additionalProperties" .= False
                      ]
                ]
          , "confidence"
              .= object
                [ "type" .= ("string" :: Text)
                , "enum" .= (["high", "medium", "low"] :: [Text])
                ]
          , "not_found" .= object ["type" .= ("boolean" :: Text)]
          ]
    , "required" .= (["answer", "citation_ids", "quotes", "confidence", "not_found"] :: [Text])
    , "additionalProperties" .= False
    ]

data RawAnswer = RawAnswer
  { raAnswer :: Text
  , raCitationIds :: [Int]
  , raQuotes :: [RagQuote]
  , raConfidence :: Text
  , raNotFound :: Bool
  }

instance FromJSON RawAnswer where
  parseJSON = withObject "rag-answer" $ \o ->
    RawAnswer
      <$> o .: "answer"
      <*> o .:? "citation_ids" .!= []
      <*> o .:? "quotes" .!= []
      <*> o .:? "confidence" .!= "low"
      <*> o .:? "not_found" .!= False

validateAnswer :: Int -> [PromptSource] -> Text -> Either [Text] RagParsed
validateAnswer sourceCount sources raw = do
  let candidate = extractJsonText raw
      parseJson t = eitherDecodeStrict' (encodeUtf8 t)
  value <- case parseJson candidate of
    Right v -> Right v
    Left e1 -> case parseJson (repairJsonText candidate) of
      Right v -> Right v
      Left _ -> Left ["JSON не разобран: " <> T.pack e1]
  parsed <- case parseEither parseJSON value of
    Left e -> Left ["схема не разобрана: " <> T.pack e]
    Right p -> Right p
  let answer = T.strip (raAnswer parsed)
      rawCids = raCitationIds parsed
      validRawCids = [cid | cid <- rawCids, cid >= 1, cid <= sourceCount]
      nf = raNotFound parsed
      (repairedQuotes, rawQuoteErrors) = repairQuotes sources (raQuotes parsed)
      -- not_found=true means "no answer in the sources": dropping accidental
      -- citations is the correct repair, not a reason to reject the answer.
      quotes = if nf then [] else repairedQuotes
      cids = if nf then [] else nub (validRawCids <> map rqSourceId repairedQuotes)
      quoteErrors =
        if nf || not (null quotes) then [] else rawQuoteErrors
      errors = concat
        [ [ "поле answer пустое" | T.null answer ]
        , [ "answer слишком длинный (> 4000 символов)" | T.length answer > 4000 ]
        , [ "неизвестный confidence: " <> raConfidence parsed
          | raConfidence parsed `notElem` (["high", "medium", "low"] :: [Text])
          ]
        , [ "not_found=false, но citation_ids пуст" | not nf, null cids ]
        , [ "not_found=false, но quotes пуст" | not nf, null quotes ]
        , quoteErrors
        ]
  if null errors
    then
      Right
        RagParsed
          { rpAnswer = answer
          , rpCitationIds = cids
          , rpQuotes = quotes
          , rpConfidence = raConfidence parsed
          , rpNotFound = nf
          }
    else Left errors

-- | A quote should point at a real source. Small local models often pick the
-- right text but the wrong number; repair that instead of throwing the whole
-- answer away. Quotes that match no source at all still fail validation.
repairQuotes :: [PromptSource] -> [RagQuote] -> ([RagQuote], [Text])
repairQuotes sources = foldr step ([], [])
  where
    step q (qs, errs)
      | T.null (T.strip (rqQuote q)) = (qs, "quotes.quote пустой" : errs)
      | T.length (T.strip (rqQuote q)) < 10 = (qs, "quotes.quote слишком короткий" : errs)
      | otherwise =
          case matchSource (rqQuote q) of
            Just sid -> (q {rqSourceId = sid} : qs, errs)
            Nothing ->
              case repairedQuote (rqQuote q) of
                Just (sid, realQuote) ->
                  (q {rqSourceId = sid, rqQuote = realQuote} : qs, errs)
                Nothing -> (qs, "цитата не найдена ни в одном источнике" : errs)
    matchSource quote =
      case [sid | (sid, ps) <- zip [1 ..] sources, quoteMatches quote (sourceText ps)] of
        [] -> Nothing
        (sid : _) -> Just sid
    repairedQuote quote =
      let candidates =
            [ (overlapRatio quote unit, sid, unit)
            | (sid, ps) <- zip [1 :: Int ..] sources
            , unit <- bestUnits quote (sourceText ps)
            ]
          good = [c | c@(score, _, _) <- candidates, score >= (0.35 :: Double)]
       in case good of
            [] -> Nothing
            (first : rest) ->
              let bestOf a b = if scoreOf a >= scoreOf b then a else b
                  (_, sid, unit) = foldl' bestOf first rest
               in Just (sid, truncateQuote unit)
    scoreOf (score, _, _) = score
    sourceText ps =
      let c = hChunk (psHit ps)
       in rcContextPrefix c <> "\n" <> rcText c

quoteMatches :: Text -> Text -> Bool
quoteMatches quote source =
  exact || overlapOk
  where
    exact = normalizeForQuote quote `T.isInfixOf` normalizeForQuote source
    qTokens = Set.fromList (filter ((>= 3) . T.length) (tokenize quote))
    sTokens = Set.fromList (tokenize source)
    overlapOk
      | Set.null qTokens = False
      | otherwise =
          let common = Set.size (Set.intersection qTokens sTokens)
           in fromIntegral common / fromIntegral (Set.size qTokens) >= (0.8 :: Double)

overlapRatio :: Text -> Text -> Double
overlapRatio quote unit =
  let qTokens = Set.fromList (filter ((>= 3) . T.length) (tokenize quote))
      uTokens = Set.fromList (tokenize unit)
   in if Set.null qTokens
        then 0
        else
          let common = Set.size (Set.intersection qTokens uTokens)
           in fromIntegral common / fromIntegral (Set.size qTokens)

-- | Choose the source sentence/line closest to the model's invented quote.
bestUnits :: Text -> Text -> [Text]
bestUnits quote source =
  let scored =
        [ (overlapRatio quote unit, unit)
        | unit <- concatMap splitLine (T.lines source)
        , T.length (T.strip unit) >= 20
        ]
      good = [u | (score, u) <- scored, score >= (0.30 :: Double)]
   in if null good
        then []
        else
          let (_, best) = foldl' (\a b -> if fst a >= fst b then a else b) (head scored) scored
           in [best]

splitLine :: Text -> [Text]
splitLine line =
  let parts = T.splitOn ". " (T.strip line)
      restore [] = []
      restore [x] = [T.strip x]
      restore (x : xs) = (T.strip x <> ".") : restore xs
   in restore parts

truncateQuote :: Text -> Text
truncateQuote t
  | T.length t <= 300 = T.strip t
  | otherwise =
      let cut = T.take 300 t
          spaces = [i | (i, c) <- zip [0 ..] (T.unpack cut), c == ' ']
          boundary = if null spaces then 300 else last spaces
       in T.stripEnd (T.take boundary cut)

normalizeForQuote :: Text -> Text
normalizeForQuote = T.unwords . T.words . T.toLower

-- | Best-effort repair for a truncated or slightly malformed model answer.
-- It only runs after normal JSON parsing failed, so valid JSON is never changed.
repairJsonText :: Text -> Text
repairJsonText input =
  let cleaned = removeStrayParens input
      scan = scanJson cleaned
      withQuote = if jsInString scan then cleaned <> "\"" else cleaned
      trimmed = T.stripEnd withQuote
      noTrailingComma =
        if T.isSuffixOf "," trimmed then T.dropEnd 1 trimmed else trimmed
      withValue =
        if T.isSuffixOf ":" noTrailingComma
          then noTrailingComma <> "\"\""
          else noTrailingComma
   in T.stripEnd withValue <> T.pack (map jsonCloser (jsStack scan))

data JsonScan = JsonScan
  { jsInString :: Bool
  , jsEscape :: Bool
  , jsStack :: [Char]
  }

scanJson :: Text -> JsonScan
scanJson = foldl' step (JsonScan False False []) . T.unpack
  where
    step st c
      | jsEscape st = st {jsEscape = False}
      | jsInString st && c == '\\' = st {jsEscape = True}
      | c == '"' = st {jsInString = not (jsInString st)}
      | jsInString st = st
      | c == '{' || c == '[' = st {jsStack = c : jsStack st}
      | c == '}' || c == ']' = st {jsStack = drop 1 (jsStack st)}
      | otherwise = st

jsonCloser :: Char -> Char
jsonCloser '{' = '}'
jsonCloser '[' = ']'
jsonCloser c = c

removeStrayParens :: Text -> Text
removeStrayParens = T.pack . go False False [] . T.unpack
  where
    go _ _ acc [] = reverse acc
    go inStr esc acc (c : cs)
      | esc = go inStr False (c : acc) cs
      | inStr && c == '\\' = go inStr True (c : acc) cs
      | c == '"' = go (not inStr) False (c : acc) cs
      | not inStr && (c == ')' || c == '(') = go inStr False acc cs
      | otherwise = go inStr False (c : acc) cs

extractJsonText :: Text -> Text
extractJsonText raw =
  let noFence = stripFences (T.strip raw)
      fromBrace = case T.breakOn "{" noFence of
        (_, rest) | not (T.null rest) ->
          let (upToClose, _) = T.breakOnEnd "}" rest
           in if T.null upToClose then rest else upToClose
        _ -> noFence
   in T.strip fromBrace
  where
    stripFences t
      | "```" `T.isPrefixOf` t =
          let after = T.drop 3 t
              body0 = T.drop 1 (T.dropWhile (/= '\n') after)
              (inner, _) = T.breakOn "```" body0
           in T.strip inner
      | otherwise = t

tshow :: Show a => a -> Text
tshow = T.pack . show
