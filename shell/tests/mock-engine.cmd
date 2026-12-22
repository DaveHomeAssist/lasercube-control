@echo off
rem Starts the loopback test double on Windows. No device access.
python "%~dp0mock-engine.py" %*
exit /b %errorlevel%
