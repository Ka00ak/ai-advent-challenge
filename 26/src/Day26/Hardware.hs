{-# LANGUAGE OverloadedStrings #-}

module Day26.Hardware
  ( detectGpu
  , sampleHardware
  , withPeaks
  ) where

import Control.Concurrent (threadDelay)
import Control.Concurrent.Async (async, waitCatch)
import Control.Exception (SomeException, finally, try)
import Control.Monad (unless)
import Data.IORef
import Data.Char (isDigit)
import Data.List (find, sortOn)
import Data.Maybe (fromMaybe)
import Data.Text (Text)
import qualified Data.Text as T
import qualified Data.Text.IO as TIO
import Day26.Types (GpuPaths (..), Hardware (..), maxHardware)
import GHC.Conc (getNumProcessors)
import System.Directory (doesFileExist, listDirectory)
import System.FilePath ((</>))
import System.Exit (ExitCode)
import System.Process (readProcessWithExitCode)

-- | Locate the AMD/NVIDIA card that exposes VRAM counters in sysfs, and read
-- a human-readable GPU name from lspci.
detectGpu :: IO GpuPaths
detectGpu = do
  cards <- safeList "/sys/class/drm"
  let candidates =
        [ c
        | c <- cards
        , "card" `T.isPrefixOf` T.pack c
        , not ("-" `T.isInfixOf` T.pack c)
        ]
  found <- fmap concat $ mapM probe candidates
  name <- gpuName
  pure $ case sortOn (negate . snd) found of
    ((dir, _) : _) ->
      GpuPaths
        { gpName = name
        , gpVramUsed = Just (dir </> "device/mem_info_vram_used")
        , gpVramTotal = Just (dir </> "device/mem_info_vram_total")
        }
    [] -> GpuPaths name Nothing Nothing
  where
    safeList p = do
      r <- try (listDirectory p) :: IO (Either SomeException [FilePath])
      pure (either (const []) id r)
    probe p = do
      let d = "/sys/class/drm" </> p
          totalF = d </> "device/mem_info_vram_total"
      has <- doesFileExist totalF
      if not has
        then pure []
        else do
          mt <- readIntFile totalF
          pure $ maybe [] (\n -> if n > 0 then [(d, n)] else []) mt

gpuName :: IO Text
gpuName = do
  r <-
    try (readProcessWithExitCode "lspci" [] "") ::
      IO (Either SomeException (ExitCode, String, String))
  pure $ case r of
    Right (_, out, _) ->
      let ls = lines out
          hit =
            find
              ( \l ->
                  "VGA compatible controller" `T.isInfixOf` T.pack l
                    || "3D controller" `T.isInfixOf` T.pack l
              )
              ls
       in case hit of
            Nothing -> "GPU"
            Just l ->
              case T.breakOn "controller: " (T.pack l) of
                (_, rest)
                  | T.null rest -> T.strip (T.pack l)
                  | otherwise -> T.strip (T.drop (T.length "controller: ") rest)
    Left _ -> "GPU"

cpuName :: IO Text
cpuName = do
  r <- try (TIO.readFile "/proc/cpuinfo") :: IO (Either SomeException Text)
  pure $ case r of
    Left _ -> "CPU"
    Right t ->
      fromMaybe "CPU" $
        fmap (T.strip . T.drop 1 . T.dropWhile (/= ':'))
          (find ("model name" `T.isPrefixOf`) (T.lines t))

readIntFile :: FilePath -> IO (Maybe Int)
readIntFile p = do
  r <- try (TIO.readFile p) :: IO (Either SomeException Text)
  pure $ case r of
    Left _ -> Nothing
    Right t -> case reads (T.unpack (T.strip t)) of
      [(n, _)] -> Just n
      _ -> Nothing

meminfo :: IO (Int, Int)
meminfo = do
  r <- try (TIO.readFile "/proc/meminfo") :: IO (Either SomeException Text)
  case r of
    Left _ -> pure (0, 0)
    Right t -> do
      let ls = T.lines t
          grab key = do
            l <- find (key `T.isPrefixOf`) ls
            let n = T.takeWhile (\c -> c >= '0' && c <= '9') (T.dropWhile (not . isDigit) (T.drop (T.length key) l))
            case reads (T.unpack n) of
              [(v, _)] -> Just v
              _ -> Nothing
          totalKb = fromMaybe 0 (grab "MemTotal:")
          availKb = fromMaybe 0 (grab "MemAvailable:")
      pure (totalKb `div` 1024, (totalKb - availKb) `div` 1024)

sampleHardware :: GpuPaths -> IO Hardware
sampleHardware gp = do
  vramTotal <- case gpVramTotal gp of
    Nothing -> pure 0
    Just p -> fromMaybe 0 <$> readIntFile p
  vramUsed <- case gpVramUsed gp of
    Nothing -> pure 0
    Just p -> fromMaybe 0 <$> readIntFile p
  (ramTotal, ramUsed) <- meminfo
  cpu <- cpuName
  threads <- getNumProcessors
  pure
    Hardware
      { hwGpuName = gpName gp
      , hwVramUsedMb = vramTotalBytesToMb vramUsed
      , hwVramTotalMb = vramTotalBytesToMb vramTotal
      , hwRamUsedMb = ramUsed
      , hwRamTotalMb = ramTotal
      , hwCpuName = cpu
      , hwThreads = threads
      }
  where
    vramTotalBytesToMb n = n `div` (1024 * 1024)

-- | Run an action while sampling VRAM/RAM; returns the peak snapshot.
withPeaks :: GpuPaths -> IO a -> IO (a, Hardware)
withPeaks gp action = do
  h0 <- sampleHardware gp
  peakRef <- newIORef h0
  stopRef <- newIORef False
  tid <- async $ loop peakRef stopRef
  r <- action `finally` writeIORef stopRef True
  _ <- waitCatch tid
  peak <- readIORef peakRef
  pure (r, peak)
  where
    loop peak stop = do
      h <- sampleHardware gp
      modifyIORef' peak (`maxHardware` h)
      s <- readIORef stop
      unless s $ do
        threadDelay 150000
        loop peak stop
