@echo off
taskkill /im explorer.exe /f >nul 2>&1
timeout /t 2 /nobreak >nul

pushd "%localappdata%\Microsoft\Windows\Explorer"
if errorlevel 1 (
    echo Failed to access Explorer cache folder.
    start %windir%\explorer.exe
    exit /b 1
)

attrib -h -r -s iconcache* thumbcache* >nul 2>&1
del /a /f /q iconcache* thumbcache* >nul 2>&1

if exist "%localappdata%\IconCache.db" (
    attrib -h -r -s "%localappdata%\IconCache.db" >nul 2>&1
    del /a /f /q "%localappdata%\IconCache.db" >nul 2>&1
)

popd
start %windir%\explorer.exe