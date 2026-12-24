@echo off
setlocal
rem Avoid resolving a same-name executable from the downloads folder.
pushd "%SystemRoot%\System32" || goto missing
"%SystemRoot%\System32\where.exe" py >nul 2>nul
if errorlevel 1 goto python
py -3 -I -c "import sys; sys.exit(sys.version_info < (3, 10))" >nul 2>nul
if errorlevel 1 goto python
py -3 -E -s -B "%~dp0main.py"
goto done
:python
"%SystemRoot%\System32\where.exe" python >nul 2>nul
if errorlevel 1 goto managed
python -I -c "import sys; sys.exit(sys.version_info < (3, 10))" >nul 2>nul
if errorlevel 1 goto managed
python -E -s -B "%~dp0main.py"
goto done
:managed
rem Python install manager fallback when its standard WindowsApps aliases are disabled.
set "MANAGED_PY=%LOCALAPPDATA%\Python\pythoncore-3.14-64\python.exe"
if not exist "%MANAGED_PY%" goto no_python
"%MANAGED_PY%" -I -c "import sys; sys.exit(sys.version_info < (3, 10))" >nul 2>nul
if errorlevel 1 goto no_python
"%MANAGED_PY%" -E -s -B "%~dp0main.py"
goto done
:done
if errorlevel 1 goto failed
popd
exit /b 0
:no_python
popd
:missing
echo Python 3.10 or later is required. Install it from https://www.python.org/downloads/windows/
pause
exit /b 1
:failed
popd
echo Save Vault could not continue. See the message above.
pause
exit /b 1
