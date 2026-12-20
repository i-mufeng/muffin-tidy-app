# PowerShell 7.4+ on Windows x64, Docker Desktop with Linux containers.
# Requires only a clean CLI checkout and an independently downloaded Restic.
param(
    [Parameter(Mandatory)][string]$Cli,
    [Parameter(Mandatory)][string]$Restic
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$Restic = (Resolve-Path -LiteralPath $Restic).Path
$Cli = (Resolve-Path -LiteralPath $Cli).Path
if ((Get-FileHash -Algorithm SHA256 -LiteralPath $Restic).Hash -ne '2683eb2b061f11568b9132ac0242f183ba4b3a0ed7630f1186a57e889c82a0e2') {
    throw 'Expected official restic 0.20.0 windows-amd64 executable.'
}
$image = 'restic/rest-server@sha256:5922067eb6f1ed8a632bc56101677ab4968a3b88a28806423e95ebb5eeecdebb'
$dir = [IO.Directory]::CreateTempSubdirectory("mtidy-https-")
$rsa = [Security.Cryptography.RSA]::Create(2048)
$cert = $null
$container = $null
Push-Location -LiteralPath $Cli
try {
    $request = [Security.Cryptography.X509Certificates.CertificateRequest]::new(
        "CN=Muffin-Tidy-Loopback", $rsa,
        [Security.Cryptography.HashAlgorithmName]::SHA256,
        [Security.Cryptography.RSASignaturePadding]::Pkcs1
    )
    $san = [Security.Cryptography.X509Certificates.SubjectAlternativeNameBuilder]::new()
    $san.AddIpAddress([Net.IPAddress]::Loopback)
    $request.CertificateExtensions.Add($san.Build())
    $cert = $request.CreateSelfSigned([DateTimeOffset]::UtcNow.AddMinutes(-2),[DateTimeOffset]::UtcNow.AddHours(2))
    $pem = Join-Path $dir.FullName 'cert.pem'
    [IO.File]::WriteAllText($pem, $cert.ExportCertificatePem())
    [IO.File]::WriteAllText((Join-Path $dir.FullName 'key.pem'), $rsa.ExportPkcs8PrivateKeyPem())
    $secret = [Guid]::NewGuid().ToString('N')
    $entry = $secret | docker run --rm -i $image sh -c 'tr -d "\r" | htpasswd -niB qa'
    if ($entry -notmatch '^qa:\$2') { throw 'Test login creation failed.' }
    [IO.File]::WriteAllText((Join-Path $dir.FullName 'htpasswd'), "$entry" + [char]10)
    $container = docker run -d --rm -p 127.0.0.1::8000 --tmpfs /data:rw,nosuid,size=128m --mount "type=bind,source=$($dir.FullName),target=/tls,readonly" $image rest-server --path /data --htpasswd-file /tls/htpasswd --tls --tls-cert /tls/cert.pem --tls-key /tls/key.pem
    if ($container -notmatch '^[0-9a-f]{64}$') { throw 'Missing container ID.' }
    $address = docker port $container 8000/tcp
    if ($address -notmatch '^127\.0\.0\.1:(\d+)$') { throw 'Expected loopback-only test endpoint.' }
    # Copy the test executable so that the long-running Windows job does not
    # lock the development build directory or inherit unrelated test filters.
    $artifacts = cargo test --locked -p tidy-catalog --lib --no-run --message-format=json |
        ForEach-Object { $_ | ConvertFrom-Json -AsHashtable }
    $testExe = @($artifacts | Where-Object { $_.target.name -eq 'tidy_catalog' -and $_.executable })
    if ($testExe.Count -ne 1) { throw 'Could not identify the tidy-catalog test binary.' }
    $copy = Join-Path $dir.FullName 'test.exe'
    Copy-Item -LiteralPath $testExe[0].executable -Destination $copy
    $proc = [Diagnostics.ProcessStartInfo]::new($copy)
    $proc.WorkingDirectory = $Cli
    $proc.UseShellExecute = $false
    $proc.Arguments = 'protection::tests::https::authenticated_loopback_roundtrip --ignored --exact --nocapture'
    $proc.Environment['MTIDY_TEST_RESTIC'] = $Restic
    $proc.Environment['MTIDY_QA_AUTH'] = $secret
    $proc.Environment['MTIDY_QA_CA'] = $pem
    $proc.Environment['MTIDY_QA_PORT'] = $Matches[1]
    $child = [Diagnostics.Process]::Start($proc)
    $child.WaitForExit()
    if ($child.ExitCode -ne 0) { throw 'HTTPS recovery trial failed.' }
} finally {
    Pop-Location
    if ($container -match '^[0-9a-f]{64}$') { docker stop -t 3 $container | Out-Null }
    if ($cert) { $cert.Dispose() }
    $rsa.Dispose()
    foreach ($name in @('cert.pem', 'key.pem', 'htpasswd', 'test.exe')) {
        $file = Join-Path $dir.FullName $name
        if (Test-Path -LiteralPath $file -PathType Leaf) { Remove-Item -LiteralPath $file }
    }
    $dir.Delete()
}
