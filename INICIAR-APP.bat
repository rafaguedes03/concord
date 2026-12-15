@echo off
chcp 65001 >nul
title CONCORD
cd /d "%~dp0"
if exist "target\release\concord.exe" (start "" "target\release\concord.exe" & exit /b) else cargo run --release -p concord
echo.
pause
