# Run in an x64 Developer PowerShell with the Windows SDK and Rust MSVC.
$ErrorActionPreference = "Stop"
Push-Location (Join-Path $PSScriptRoot "..")
try {
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw "Cannot read Cargo metadata" }
    $version = $metadata.packages[0].version
    $parts = $version.Split(".")
    $target = "x86_64-pc-windows-msvc"
    $output = Join-Path $metadata.target_directory "release/bundle"
    $name = "ait-gpui-$version-windows-x86_64"
    New-Item -ItemType Directory -Force -Path $output | Out-Null

    $resource = Join-Path $output "ait-gpui.res"
    rc.exe /nologo /i assets /d "APP_MAJOR=$($parts[0])" /d "APP_MINOR=$($parts[1])" /d "APP_PATCH=$($parts[2])" /fo $resource assets/windows.rc
    if ($LASTEXITCODE -ne 0) { throw "Cannot build Windows icon and version resources" }
    cargo rustc --release --locked --target $target --bin ait-gpui -- -C "link-arg=$resource"
    if ($LASTEXITCODE -ne 0) { throw "Windows build failed" }

    $exe = Join-Path $metadata.target_directory "$target/release/ait-gpui.exe"
    $archive = Join-Path $output "$name.zip"
    $temporary = Join-Path $output ([System.Guid]::NewGuid().ToString("N"))
    $stage = Join-Path $temporary $name
    New-Item -ItemType Directory -Path $stage | Out-Null
    try {
        $files = @($exe, "LICENSE", "assets/LICENSE-LUCIDE", "assets/LICENSE-STIX")
        Copy-Item -LiteralPath $files -Destination $stage
        Compress-Archive -LiteralPath $stage -DestinationPath $archive -Force
    } finally {
        Remove-Item -LiteralPath $temporary -Recurse -Force
    }
    Write-Output $archive
} finally {
    Pop-Location
}
