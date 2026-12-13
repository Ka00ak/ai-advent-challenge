{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Data.Maybe (isJust)
import qualified Data.Text as T
import Day28.Config (Config (..), loadConfig)
import Day28.Web (mkApp)
import Network.Wai.Handler.Warp (run)
import System.IO (BufferMode (..), hSetBuffering, stdout)

main :: IO ()
main = do
  hSetBuffering stdout LineBuffering
  cfg <- loadConfig
  putStrLn "──────────────────────────────────────────────"
  putStrLn " Day 28 · Local RAG (index Day 21 + local LLM)"
  putStrLn $ " UI        http://127.0.0.1:" <> show (cfgPort cfg)
  putStrLn $ " LM Studio " <> show (cfgLmUrl cfg)
  putStrLn $ " lms CLI   " <> cfgLmsBin cfg
  putStrLn $ " index     " <> cfgIndexDir cfg
  putStrLn $ " cloud     " <> cloudText cfg

  putStrLn "──────────────────────────────────────────────"
  app <- mkApp cfg
  run (cfgPort cfg) app

cloudText :: Config -> String
cloudText cfg
  | isJust (cfgCloudKey cfg) = T.unpack (cfgCloudName cfg) <> " / " <> T.unpack (cfgCloudModel cfg)
  | otherwise = "не настроено (DEEPSEEK_API_KEY)"
