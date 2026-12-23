@echo off
set RUST_TARGET=x86_64-unknown-none
set RUSTC_PATH=C:\Users\user\.cargo\bin\rustc
set KERNEL_SRC=F:\Auralis OS\src\kernel.rs
set OUT_BIN=F:\Auralis OS\kernel.bin
echo Building with cargo...
C:\Users\user\.cargo\bin\cargo build --target %RUST_TARGET% >NUL 2>&1
echo Cargo build done, errorlevel: %errorlevel%
echo.
echo Attempting rustc binary production with --target flag...
%RUSTC_PATH% --edition 2021 --target %RUST_TARGET% -o %OUT_BIN% %KERNEL_SRC% 2>&1
echo rustc exit code: %errorlevel%
if %errorlevel% equ 0 (
    if exist %OUT_BIN% (
        echo.
        echo kernel.bin exists!
        dir %OUT_BIN%
    ) else (
        echo.
        echo kernel.bin was NOT created
    )
) else (
    echo rustc binary production failed
)