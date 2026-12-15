@echo off
chcp 65001 >nul
title COMPILAR INSTALADOR OFFLINE DO CONCORD
cd /d "%~dp0"
rem Instalador com o app embutido (nao precisa de internet para instalar)
cargo xtask dist --offline
echo.
pause
