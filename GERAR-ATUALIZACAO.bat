@echo off
chcp 65001 >nul
title GERAR ATUALIZACAO DO CONCORD
cd /d "%~dp0"
set "UPDATE_VERSION="
set "UPDATE_NOTES="
set /p "UPDATE_VERSION=Nova versao (Enter = incrementa o patch): "
set /p "UPDATE_NOTES=Notas da atualizacao: "
cargo xtask bump || goto :eof
cargo xtask dist
echo Envie server\public\ (version.json, concord-windows.exe, concord.exe) para o servidor.
echo.
pause
