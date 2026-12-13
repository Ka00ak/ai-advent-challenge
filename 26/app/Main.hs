{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Day26.Config (Config (..), loadConfig)
import Day26.Web (mkApp)
import Network.Wai.Handler.Warp (run)
import System.IO (BufferMode (..), hSetBuffering, stdout)

main :: IO ()
main = do
  hSetBuffering stdout LineBuffering
  cfg <- loadConfig
  putStrLn "──────────────────────────────────────────────"
  putStrLn " Day 26 · Local LLM & hardware budget lab"
  putStrLn $ " UI        http://127.0.0.1:" <> show (cfgPort cfg)
  putStrLn $ " LM Studio " <> show (cfgLmUrl cfg)
  putStrLn $ " lms CLI   " <> cfgLmsBin cfg
  putStrLn "──────────────────────────────────────────────"
  app <- mkApp cfg
  run (cfgPort cfg) app
