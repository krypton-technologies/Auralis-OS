@echo off
setlocal
cd F:\Auralis OS
set RUST_TARGET=x86_64-unknown-none
echo Building kernel...
C:\Users\user\.cargo\bin\cargo build --target %RUST_TARGET% > NUL 2>&1
echo Build return code: %errorlevel%
echo.
REM Try direct rustc binary production
echo Attempting rustc raw-binary emission...
C:\Users\user\.cargo\bin\rustc --edition 2021 -target %RUST_TARGET% -o kernel.bin src\kernel.rs 2>&1
set RESULT=%ERRORLEVEL%
echo rustc return code: %RESULT%
if %RESULT% equ 0 (
    echo.
    echo kernel.bin exists:
    if exist kernel.bin (
        dir kernel.bin
    ) else (
        echo kernel.bin not found
    )
) else (
    echo rustc binary production failed
    echo.
    echo Attempting with full path...
    C:\Users\user\.cargo\bin\rustc --edition 2021 -o "F:\Auralis OS\kernel.bin" "F:\Auralis OS\src\kernel.rs" --target x86_64-unknown-none 2>&1
    set RESULT2=%ERRORLEVEL%
    echo rustc return code2: %RESULT2%
    if %RESULT2% equ 0 (
        echo kernel.bin created
        dir "F:\Auralis OS\kernel.bin"
    ) else (
        echo kernel.bin still not created
    )
)
endlocal