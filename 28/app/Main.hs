{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Day27.Config (Config (..), loadConfig)
import Day27.Web (mkApp)
import Network.Wai.Handler.Warp (run)
import System.IO (BufferMode (..), hSetBuffering, stdout)

main :: IO ()
main = do
  hSetBuffering stdout LineBuffering
  cfg <- loadConfig
  putStrLn "──────────────────────────────────────────────"
  putStrLn " Day 27 · Local LLM chat (lifecycle, queue, failures)"
  putStrLn $ " UI        http://127.0.0.1:" <> show (cfgPort cfg)
  putStrLn $ " LM Studio " <> show (cfgLmUrl cfg)
  putStrLn $ " lms CLI   " <> cfgLmsBin cfg
  putStrLn "──────────────────────────────────────────────"
  app <- mkApp cfg
  run (cfgPort cfg) app
