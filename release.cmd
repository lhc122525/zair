@echo off
rem One-click release: launches Git Bash and runs script/release (see RELEASE.md).
rem Double-click releases with push. With args: release.cmd <version | --patch> [--no-push]
setlocal
cd /d "%~dp0"

set "BASH="
for /f "delims=" %%i in ('where git.exe 2^>nul') do (
    if not defined BASH for %%a in ("%%~dpi..\bin\bash.exe") do (
        if exist "%%~fa" set "BASH=%%~fa"
    )
)
if not defined BASH if exist "%ProgramFiles%\Git\bin\bash.exe" set "BASH=%ProgramFiles%\Git\bin\bash.exe"
if not defined BASH if exist "%LOCALAPPDATA%\Programs\Git\bin\bash.exe" set "BASH=%LOCALAPPDATA%\Programs\Git\bin\bash.exe"
if not defined BASH (
    echo error: Git Bash not found, install Git for Windows first.
    pause
    exit /b 1
)

rem script/release needs cargo, which is absent from Git Bash's default PATH.
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

"%BASH%" -l ./script/release %*
pause
