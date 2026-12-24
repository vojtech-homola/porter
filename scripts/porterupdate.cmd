@echo off
"%~dp0porter.exe" update %*
exit /b %errorlevel%
