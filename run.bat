@echo off
setlocal
set PATH=H:\.dev\vcpkg\installed\x64-windows\bin;%PATH%
cd /d "%~dp0"

set MODE=%~1
if "%MODE%"=="" set MODE=d

if /i "%MODE%"=="r" (
    cargo build --release
    if errorlevel 1 exit /b 1
    "target\release\argusub.exe" %2 %3 %4 %5 %6 %7 %8 %9
) else if /i "%MODE%"=="d" (
    cargo build
    if errorlevel 1 exit /b 1
    "target\debug\argusub.exe" %2 %3 %4 %5 %6 %7 %8 %9
) else (
    echo Usage: run.bat [d^|r]
    echo   d  build and run debug ^(default^)
    echo   r  build and run release
    exit /b 1
)
