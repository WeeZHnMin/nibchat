# Submit landing page URLs to search engines that support IndexNow (Bing, Yandex, Seznam).
#
# Usage:
#   powershell -File scripts/indexnow.ps1
#   powershell -File scripts/indexnow.ps1 -Urls "https://x/a","https://x/b"
#
# Requirement: https://{host}/{key}.txt must return exactly the key (no BOM, no newline).
#
# Notes:
#   - Uses curl.exe rather than Invoke-WebRequest: Windows PowerShell 5.1's
#     Invoke-WebRequest ignores HTTP_PROXY/HTTPS_PROXY env vars and ignores curl-style
#     proxies, so on a machine behind a local proxy it fails with 401 while curl works.
#   - curl.exe respects HTTP_PROXY / HTTPS_PROXY / NO_PROXY.

param(
  [string]$SiteHost = "ethical-pink-h0m9qez5.edgeone.dev",
  [string]$Key = "1355d28a4085dffa02eb42cc1dc62576",
  [string[]]$Urls = @("https://ethical-pink-h0m9qez5.edgeone.dev/"),
  [string]$Endpoint = "https://api.indexnow.org/indexnow"
)

$keyLocation = "https://$SiteHost/$Key.txt"

Write-Host "Checking key file: $keyLocation"
$probe = & curl.exe -s -L --max-time 20 -w "%{http_code}" -o "$env:TEMP\indexnow-key.txt" $keyLocation
if ($probe -ne "200") {
  Write-Host "FAILED: key file returned HTTP $probe. Deploy first; $keyLocation must return 200." -ForegroundColor Red
  exit 1
}

$remoteKey = ((Get-Content "$env:TEMP\indexnow-key.txt" -Raw) -replace '\s', '')
Remove-Item "$env:TEMP\indexnow-key.txt" -ErrorAction SilentlyContinue
if ($remoteKey -ne $Key) {
  Write-Host "FAILED: key mismatch. Expected '$Key', got '$remoteKey'." -ForegroundColor Red
  Write-Host "Check for a trailing newline or BOM in the deployed file."
  exit 1
}
Write-Host "Key file OK (HTTP 200)." -ForegroundColor Green

$body = @{
  host        = $SiteHost
  key         = $Key
  keyLocation = $keyLocation
  urlList     = $Urls
} | ConvertTo-Json -Depth 4 -Compress

$payloadPath = "$env:TEMP\indexnow-payload.json"
[System.IO.File]::WriteAllText($payloadPath, $body, [System.Text.UTF8Encoding]::new($false))

Write-Host "Submitting $($Urls.Count) URL(s) to $Endpoint"
$code = & curl.exe -s -L --max-time 30 -o "$env:TEMP\indexnow-resp.txt" -w "%{http_code}" `
  -X POST -H "Content-Type: application/json; charset=utf-8" --data-binary "@$payloadPath" $Endpoint

$respBody = ""
if (Test-Path "$env:TEMP\indexnow-resp.txt") {
  $respBody = (Get-Content "$env:TEMP\indexnow-resp.txt" -Raw -ErrorAction SilentlyContinue)
  Remove-Item "$env:TEMP\indexnow-resp.txt" -ErrorAction SilentlyContinue
}
Remove-Item $payloadPath -ErrorAction SilentlyContinue

switch ($code) {
  "200" { Write-Host "HTTP 200: accepted." -ForegroundColor Green }
  "202" { Write-Host "HTTP 202: accepted, queued for processing." -ForegroundColor Green }
  "400" { Write-Host "HTTP 400: malformed request." -ForegroundColor Red; exit 1 }
  "403" { Write-Host "HTTP 403: invalid key. Served key file does not match." -ForegroundColor Red; exit 1 }
  "422" { Write-Host "HTTP 422: URL does not match host, or key validation failed." -ForegroundColor Red; exit 1 }
  "429" { Write-Host "HTTP 429: rate limited. Try again later." -ForegroundColor Red; exit 1 }
  default {
    Write-Host "FAILED: HTTP $code" -ForegroundColor Red
    if ($respBody) { Write-Host $respBody }
    exit 1
  }
}

Write-Host ""
Write-Host "Note: IndexNow only notifies engines. It does not guarantee indexing."
