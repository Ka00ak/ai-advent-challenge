{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import qualified Data.Text as T
import Day29.Config (Config (..), loadConfig)
import Day29.Web (mkApp)
import Network.Wai.Handler.Warp (run)
import System.IO (BufferMode (..), hSetBuffering, stdout)

main :: IO ()
main = do
  hSetBuffering stdout LineBuffering
  cfg <- loadConfig
  putStrLn "──────────────────────────────────────────────"
  putStrLn " Day 29 · Local LLM optimization matrix"
  putStrLn $ " UI        http://127.0.0.1:" <> show (cfgPort cfg)
  putStrLn $ " LM Studio " <> show (cfgLmUrl cfg)
  putStrLn $ " lms CLI   " <> cfgLmsBin cfg
  putStrLn $ " index     " <> cfgIndexDir cfg
  putStrLn $ " results   " <> cfgResultsDir cfg
  putStrLn $ " base      " <> maybe "auto" T.unpack (cfgBaseModel cfg)
  putStrLn $ " large     " <> maybe "auto" T.unpack (cfgLargeModel cfg)
  putStrLn "──────────────────────────────────────────────"
  app <- mkApp cfg
  run (cfgPort cfg) app
