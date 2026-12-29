@echo off
rem Installs qbt-rs for the current user. No administrator rights needed.
start "" /wait /b "%~dp0qbt-rs.exe" --install
pause
