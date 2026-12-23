@echo off
cd F:\Auralis OS
C:\Users\user\.cargo\bin\cargo build --target x86_64-unknown-none 2>&1
echo.
echo Build finished.
echo.
REM Try to produce raw binary
C:\Users\user\.cargo\bin\rustc --edition 2021 -o kernel.bin src\kernel.rs --target x86_64-unknown-none
if exist kernel.bin (
    echo kernel.bin created successfully
    dir kernel.bin
) else (
    echo kernel.bin was NOT created
)