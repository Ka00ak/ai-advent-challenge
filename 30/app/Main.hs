{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Day30.Config (loadConfig, cfgPort)
import Day30.Web (mkApp)
import Network.Wai.Handler.Warp (run)
import System.IO (hSetBuffering, stdout, BufferMode (LineBuffering))

main :: IO ()
main = do
  hSetBuffering stdout LineBuffering
  cfg <- loadConfig
  app <- mkApp cfg
  run (cfgPort cfg) app
