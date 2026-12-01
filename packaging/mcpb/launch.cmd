@echo off
rem Runs the MCP server of the Detour installed here, so the core it starts knows the
rem Detour window; the detour.exe in this bundle only when Detour is not installed.
rem DETOUR_MCPB_LAUNCHER: this launcher's version (mcp_clients::MCPB_LAUNCHER says which ones
rem still fit); DETOUR_MCPB_OWN: the bundle's own detour runs, so it looks for newer ones.
setlocal
set "DETOUR_MCPB_LAUNCHER=1"
set "D="
if exist "%LOCALAPPDATA%\Detour\detour.exe" set "D=%LOCALAPPDATA%\Detour\detour.exe"
if not defined D if exist "%ProgramFiles%\Detour\detour.exe" set "D=%ProgramFiles%\Detour\detour.exe"
if not defined D for /f "delims=" %%i in ('where detour.exe 2^>nul') do if not defined D set "D=%%i"
rem Two lines, not a ( ) block: a path with parentheses would end the block.
if not defined D set "DETOUR_MCPB_OWN=1"
if not defined D set "D=%~dp0win32\detour.exe"
"%D%" mcp
exit /b %ERRORLEVEL%
