{-# LANGUAGE OverloadedStrings #-}

module Day30.Router
  ( detectSensitive
  , decide
  , sensitiveSummary
  ) where

import Data.Char (isDigit)
import Data.List (nub)
import Data.Text (Text)
import qualified Data.Text as T
import Day30.Types

-- | A deliberately simple, auditable privacy gate. It is not a replacement
-- for a DLP system, but it is the code rule that makes private requests
-- local-only even if the local answer fails validation.
detectSensitive :: Text -> [Text]
detectSensitive prompt =
  nub $
    concat
      [ ["email" | hasEmail low]
      , ["телефон" | hasPhone low]
      , ["секрет/ключ" | any (`T.isInfixOf` low) secretWords]
      , ["персональные данные" | any (`T.isInfixOf` low) personalWords]
      ]
  where
    low = T.toLower prompt
    hasEmail t =
      any
        ( \w ->
            let (_, afterAt) = T.breakOn "@" w
             in not (T.null afterAt)
                  && "." `T.isInfixOf` T.drop 1 afterAt
        )
        (T.words (T.map cleanPunct t))
    hasPhone t =
      any phoneChunk (T.splitOn "#" cleaned)
      where
        -- Keep phone-ish characters; all other characters become separators.
        -- A phone candidate is a single run of 10–15 digits with at least one
        -- +, (, ) or - inside. Dates (8 digits) and codes (3 digits) do not
        -- match, and ordinary number lists separated by words are split apart.
        cleaned =
          T.map
            (\c -> if isDigit c || c `elem` ("+()- ." :: String) then c else '#')
            t
        phoneChunk ch =
          let digits = T.length (T.filter isDigit ch)
           in digits >= 10
                && digits <= 15
                && T.any (`elem` ("+()-" :: String)) ch
    cleanPunct c
      | c `elem` (",;:!?()[]{}<>\"'" :: String) = ' '
      | otherwise = c

secretWords :: [Text]
secretWords =
  [ "пароль"
  , "password"
  , "api_key"
  , "api-ключ"
  , "api ключ"
  , "секрет"
  , "token"
  , "токен"
  , "sk-live"
  , "sk-"
  ]

personalWords :: [Text]
personalWords =
  [ "меня зовут"
  , "мой email"
  , "мой телефон"
  , "моя почта"
  , "персональн"
  , "паспорт"
  , "снилс"
  , "инн "
  , "инн:"
  , "номер карты"
  , "cvv"
  , "пин-код"
  , "адрес проживания"
  , "дата рождения"
  ]

sensitiveSummary :: [Text] -> Text
sensitiveSummary [] = "не найдено"
sensitiveSummary xs = T.intercalate ", " xs

-- | The whole switching policy lives here, not in a prompt. The model is never
-- asked to decide whether it is confident enough; the validator is.
decide :: Task -> Bool -> NetworkInfo -> Decision
decide task hasKey net
  | private =
      Decision
        { dRule = "privacy"
        , dLabel = "Только локально · приватные данные"
        , dReason =
            "В запросе найдены приватные данные ("
              <> sensitiveSummary labels
              <> "). Облако запрещено правилом, даже если локальная проверка не пройдена."
        , dCloudAllowed = False
        , dExpectEscalation = False
        }
  | forcedOffline =
      Decision
        { dRule = "offline"
        , dLabel = "Только локально · офлайн"
        , dReason = "Сеть отключена или включена симуляция офлайна: облачный маршрут недоступен, локальная часть продолжает работать."
        , dCloudAllowed = False
        , dExpectEscalation = False
        }
  | not online =
      Decision
        { dRule = "offline"
        , dLabel = "Только локально · нет сети"
        , dReason = "Проверка сети показала, что интернет недоступен: запрос остаётся на устройстве."
        , dCloudAllowed = False
        , dExpectEscalation = False
        }
  | not hasKey =
      Decision
        { dRule = "no-key"
        , dLabel = "Только локально · нет ключа облака"
        , dReason = "DEEPSEEK_API_KEY не задан на сервере: облачный маршрут отключён."
        , dCloudAllowed = False
        , dExpectEscalation = False
        }
  | not (niCloudOk net) =
      Decision
        { dRule = "cloud-unavailable"
        , dLabel = "Только локально · облако недоступно"
        , dReason =
            "Сеть есть, но облачный прокси не подтвердил доступ: "
              <> niDetail net
              <> ". Эскалация заблокирована."
        , dCloudAllowed = False
        , dExpectEscalation = False
        }
  | tLongContext task =
      Decision
        { dRule = "long-context"
        , dLabel = "Локально → проверка → облако"
        , dReason =
            "Длинный контекст: локальная модель получает только начало документа (ctx 4096). Если проверка не найдёт факт из конца документа — облако."
        , dCloudAllowed = True
        , dExpectEscalation = True
        }
  | tCategory task `elem` ["сложное", "высокая точность"] =
      Decision
        { dRule = "complex"
        , dLabel = "Локально → проверка → облако"
        , dReason =
            "Задача класса «"
              <> tCategory task
              <> "»: сначала локальная модель, затем детерминированная проверка; при провале — облако."
        , dCloudAllowed = True
        , dExpectEscalation = True
        }
  | otherwise =
      Decision
        { dRule = "simple"
        , dLabel = "Локально → облако при провале"
        , dReason = "Простая задача: пробуем локально; облако только если проверка не пройдена."
        , dCloudAllowed = True
        , dExpectEscalation = False
        }
  where
    labels = nub (tSensitive task <> detectSensitive (tPrompt task))
    private = tPrivate task || not (null labels)
    forcedOffline = niForcedOffline net
    online = niOnline net
