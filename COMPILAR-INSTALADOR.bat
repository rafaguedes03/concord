@echo off
chcp 65001 >nul
title COMPILAR INSTALADOR DO CONCORD
cd /d "%~dp0"
rem Instalador que baixa o app do servidor (server\public\concord.exe)
cargo xtask dist
echo.
pause
