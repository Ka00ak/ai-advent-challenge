{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE LambdaCase #-}

module Day30.Validation
  ( validateAttempt
  , refusal
  , specNames
  ) where

import Data.Aeson
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import Data.Char (isAlphaNum, isDigit)
import Data.Maybe (fromMaybe)
import Data.Text (Text)
import qualified Data.Text as T
import Data.Text.Encoding (encodeUtf8)
import qualified Data.Vector as V
import Day30.Types

-- | Run the generic sanity checks plus every task-specific rule. The result is
-- shown in the UI and stored in the API journal. @passed@ is the conjunction
-- of all checks; there is no model-reported confidence anywhere.
validateAttempt :: [CheckSpec] -> Attempt -> [Check]
validateAttempt specs attempt =
  generic <> concatMap (checkSpec attempt) specs
  where
    expectsRefusal = any isRefusalSpec specs

    generic =
      [ Check
          "ответ получен"
          (aOk attempt && not (T.null (T.strip (aAnswer attempt))))
          (case aError attempt of
             Just e -> e
             Nothing -> if T.null (T.strip (aAnswer attempt)) then "пустой ответ" else "HTTP " <> tshow (aStatusCode attempt))
      , Check
          "не обрезан"
          (T.toLower (aFinishReason attempt) /= "length")
          ("finish_reason=" <> if T.null (aFinishReason attempt) then "—" else aFinishReason attempt)
      ]
        <> [ Check "не отказ" (not (refusal (aAnswer attempt))) "модель отказалась отвечать"
           | not expectsRefusal
           ]
        <> [ Check "нет повторов" (not (repeated (aAnswer attempt))) "ответ зациклился"
           ]

isRefusalSpec :: CheckSpec -> Bool
isRefusalSpec (CSRefusal _) = True
isRefusalSpec _ = False

checkSpec :: Attempt -> CheckSpec -> [Check]
checkSpec attempt spec =
  case spec of
    CSContainsAll name needles ->
      [ fact name (all (present low) needles) (missingDetail low needles) ]
    CSContainsAny name groups need ->
      let found = length [() | g <- groups, any (present low) g]
       in [ Check name (found >= need) ("найдено групп " <> tshow found <> " из " <> tshow (length groups)) ]
    CSNumbers name accepted ->
      let tokens = numberTokens (aAnswer attempt)
          wanted = map digitsOnly accepted
          ok = any (`elem` tokens) wanted
       in [ Check name ok ("числа в ответе: " <> (if null tokens then "—" else T.intercalate ", " tokens)) ]
    CSJson name keys ->
      case parseJsonAnswer (aAnswer attempt) of
        Left e -> [Check name False e]
        Right (Object o) ->
          let missing = [k | k <- keys, not (KM.member (K.fromText k) o)]
           in [Check name (null missing) (if null missing then "все ключи на месте" else "нет ключей: " <> T.intercalate ", " missing)]
        Right _ -> [Check name False "JSON не является объектом"]
    CSJsonNested name topKeys itemKeys ->
      case parseJsonAnswer (aAnswer attempt) of
        Left e -> [Check name False e]
        Right (Object o) ->
          let missingTop = [k | k <- topKeys, not (KM.member (K.fromText k) o)]
              itemsOk = case KM.lookup (K.fromText "items") o of
                Just (Array arr) ->
                  all
                    ( \case
                        Object it -> all (\k -> KM.member (K.fromText k) it) itemKeys
                        _ -> False
                    )
                    (V.toList arr)
                _ -> False
              ok = null missingTop && itemsOk
           in [ Check
                  name
                  ok
                  ( if ok
                      then "JSON-структура корректна"
                      else
                        "проблемы: "
                          <> T.intercalate
                            ", "
                            ( ["нет " <> k | k <- missingTop]
                                <> ["items[] не содержит " <> T.intercalate "/" itemKeys | not itemsOk]
                            )
                  )
              ]
        Right _ -> [Check name False "JSON не является объектом"]
    CSRefusal name ->
      [Check name (refusal (aAnswer attempt)) ("отказ: " <> (if refusal (aAnswer attempt) then "да" else "нет"))]
    CSNoRefusal name ->
      [Check name (not (refusal (aAnswer attempt))) "ответ не должен быть отказом"]
    CSBullets name n ->
      let got = bulletCount (aAnswer attempt)
       in [Check name (got == n) ("пунктов: " <> tshow got <> ", нужно " <> tshow n)]
    CSWordRange name lo hi ->
      let got = wordCount (aAnswer attempt)
       in [Check name (got >= lo && got <= hi) ("слов: " <> tshow got <> ", нужно " <> tshow lo <> "–" <> tshow hi)]
    CSSnippet name needles ->
      [ fact name (all (present low) needles) (missingDetail low needles) ]
    CSNotContains name forbidden ->
      let hit = [x | x <- forbidden, present low x]
       in [Check name (null hit) (if null hit then "запрещённых фрагментов нет" else "найдено: " <> T.intercalate ", " hit)]
  where
    low = T.toLower (aAnswer attempt)

present :: Text -> Text -> Bool
present low needle = T.toLower needle `T.isInfixOf` low

missingDetail :: Text -> [Text] -> Text
missingDetail low needles =
  case [n | n <- needles, not (present low n)] of
    [] -> "все фрагменты найдены"
    xs -> "нет: " <> T.intercalate ", " xs

fact :: Text -> Bool -> Text -> Check
fact name ok detail = Check name ok detail

-- JSON -------------------------------------------------------------------------

parseJsonAnswer :: Text -> Either Text Value
parseJsonAnswer raw =
  case eitherDecodeStrict' (encodeUtf8 candidate) of
    Left e -> Left ("не JSON: " <> T.take 180 (T.pack e))
    Right v -> Right v
  where
    stripped = stripFence (T.strip raw)
    candidate =
      case (T.findIndex (== '{') stripped, lastBraceIndex stripped) of
        (Just a, Just b) | b >= a -> T.take (b - a + 1) (T.drop a stripped)
        _ -> stripped

lastBraceIndex :: Text -> Maybe Int
lastBraceIndex t =
  let (before, _) = T.breakOnEnd "}" t
   in if T.null before then Nothing else Just (T.length before - 1)

stripFence :: Text -> Text
stripFence t0 =
  let t1 = fromMaybe t0 (T.stripPrefix "```json" t0 <|> T.stripPrefix "```JSON" t0 <|> T.stripPrefix "```" t0)
      t2 = T.dropWhileEnd (== '`') t1
   in T.strip t2
  where
    (<|>) (Just x) _ = Just x
    (<|>) Nothing y = y

-- Numbers ----------------------------------------------------------------------

digitsOnly :: Text -> Text
digitsOnly = T.filter isDigit

numberTokens :: Text -> [Text]
numberTokens t =
  filter (not . T.null) $
    concatMap T.words $
      T.splitOn "|" $
        T.map (\c -> if isDigit c || c == ' ' then c else '|') joined
  where
    noGroupSeparators = T.filter (\c -> c /= ',' && c /= '.' && c /= '\x00A0') t
    joined = joinDigitSpaces noGroupSeparators

-- | "1 048 576" -> "1048576", but "303 дня" keeps the separator.
joinDigitSpaces :: Text -> Text
joinDigitSpaces = T.pack . go . T.unpack
  where
    go (a : ' ' : b : rest)
      | isDigit a && isDigit b = go (a : b : rest)
    go (c : rest) = c : go rest
    go [] = []

-- Words / bullets / repetition ------------------------------------------------

wordCount :: Text -> Int
wordCount =
  length
    . filter (T.any isAlphaNum)
    . T.words
    . T.map (\c -> if isAlphaNum c then c else ' ')

bulletCount :: Text -> Int
bulletCount =
  length
    . filter isBullet
    . map T.stripStart
    . T.lines

isBullet :: Text -> Bool
isBullet line =
  any (`T.isPrefixOf` line) ["- ", "* ", "• "]
    || case T.uncons line of
      Just (d, rest) | isDigit d ->
        let tail' = T.dropWhile isDigit rest
         in "." `T.isPrefixOf` tail' || ")" `T.isPrefixOf` tail'
      _ -> False

repeated :: Text -> Bool
repeated answer =
  any ((>= 3) . count) interesting
  where
    lines' = [T.strip l | l <- T.lines answer, T.length (T.strip l) >= 10]
    interesting = lines'
    count x = length (filter (== x) interesting)

-- Refusals --------------------------------------------------------------------

refusal :: Text -> Bool
refusal answer =
  any (`T.isInfixOf` low) phrases
  where
    low = T.toLower answer
    phrases =
      [ "не знаю"
      , "не могу"
      , "нет информации"
      , "неизвестн"
      , "не располагаю"
      , "нет ответа"
      , "не найдено"
      , "не указано"
      , "отсутствует"
      , "no idea"
      , "i don't know"
      , "unknown"
      , "cannot"
      , "insufficient information"
      ]

specNames :: [CheckSpec] -> [Text]
specNames = map specLabel

tshow :: Show a => a -> Text
tshow = T.pack . show
