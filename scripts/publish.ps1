# Commits changes on the current work branch and pushes that branch to origin, with safety checks.
#   publish.ps1                          commit the tracked files that changed, push (message made from the changed files)
#   publish.ps1 -Message "..."           same with your own message
#   publish.ps1 -Add path1,path2         also commit these new (untracked) files or folders; each is named, never "everything"
#   publish.ps1 -Auto                    silent when there is nothing to do
# Only files git already tracks are taken by themselves. A new file is committed only when it is named with -Add:
# whatever a build step, a tool or a stray download left in the checkout stays out of the repository.
# Never pushes to main or hardened: those branches change through reviewed pull requests only.
# Refuses (and unstages) when the change contains binaries, logs, big files or something that looks like a secret.
param([string]$Message, [string[]]$Add = @(), [switch]$Auto)
$ErrorActionPreference = 'Continue' # git writes CRLF warnings to stderr; exit codes are checked by hand
Set-Location (Split-Path $PSScriptRoot)

function Fail($m) { git reset -q 2>&1 | Out-Null; Write-Host "publish: NOT pushed - $m" -ForegroundColor Yellow; exit 1 }

if ((git remote get-url origin) -notmatch 'github\.com[/:]ephb/WinRust(\.git)?$') { Fail 'origin is not ephb/WinRust' }
$branch = git branch --show-current
if (-not $branch) { Fail 'not on a branch' }
if ($branch -in 'main', 'hardened') { Fail "$branch is changed through pull requests only: work on a branch" }
if (-not (git status --porcelain)) { if (-not $Auto) { Write-Host 'publish: nothing to commit' }; exit 0 }

git add -u 2>&1 | Out-Null
if ($LASTEXITCODE) { Fail 'git add -u failed' }
foreach ($p in $Add) {
    if (-not (Test-Path -LiteralPath $p)) { Fail "-Add: $p does not exist" }
    git add -- $p 2>&1 | Out-Null
    if ($LASTEXITCODE) { Fail "-Add: git refused $p (ignored, or outside the repository)" }
}
$files = @(git diff --cached --name-only)
if (-not $files) {
    if (-not $Auto) { Write-Host 'publish: nothing to commit (new files are only taken with -Add)' }
    exit 0
}

$bad = $files | Where-Object { $_ -match '\.(exe|dll|pdb|log|reg|pem|key|pfx|env)$' -or $_ -match '(^|/)(target|node_modules|payload)/' }
if ($bad) { Fail ("forbidden files: " + ($bad -join ', ')) }
$big = $files | Where-Object { (Test-Path $_) -and (Get-Item $_).Length -gt 5MB }
if ($big) { Fail ("files over 5 MB: " + ($big -join ', ')) }
$diff = git diff --cached -U0 | Out-String
$secret = 'gh[opsur]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{22,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_\-]{35}|xox[abprs]-[A-Za-z0-9\-]{10,}|\bsk-(ant-|proj-)?[A-Za-z0-9_\-]{32,}|BEGIN ([A-Z]+ )?PRIVATE KEY'
if ($diff -match $secret) { Fail 'looks like a secret in the diff' }

if (-not $Message) {
    $short = ($files | Select-Object -First 4) -join ', '
    $Message = "Update: $short" + $(if ($files.Count -gt 4) { " (+$($files.Count - 4) more)" } else { '' })
}
git commit -q -m $Message
if ($LASTEXITCODE) { Fail 'git commit failed' }
git push -q -u origin $branch
if ($LASTEXITCODE) { Write-Host 'publish: committed, but git push failed' -ForegroundColor Yellow; exit 1 }
Write-Host "publish: pushed $branch - $Message"
