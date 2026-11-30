# Test de fumée de l'API PrivaNAS, à lancer contre une instance en MODE SIMULATION.
#
#   powershell -ExecutionPolicy Bypass -File tools\smoke-test.ps1 -User admin -Password '...'
#   powershell -ExecutionPolicy Bypass -File tools\smoke-test.ps1 -BaseUrl http://localhost:3020 -User admin -Password '...'
#
# Vérifie : connexion par cookie, routes principales en lecture, quelques écritures sans danger
# (dossier + fichier dans un partage, utilisateur de test), et les protections (401, 421, 403, 409,
# terminal refusé à un jeton, limitation des connexions ratées → 429).
#
# Garde-fou : si /api/auth/status annonce dry_run = false (vrai système), le script s'arrête avant
# toute écriture, sauf -AllowRealSystem.
#
# Code de sortie : 0 si tout est OK, 1 si au moins un test est KO, 2 si la connexion est impossible.
param(
    [string]$BaseUrl = 'http://localhost:3020',
    [Parameter(Mandatory = $true)][string]$User,
    [Parameter(Mandatory = $true)][string]$Password,
    # Partage utilisé pour les essais de fichiers (doit exister et être inscriptible).
    [string]$Share = 'Films',
    [int]$TimeoutSec = 30,
    # Dossier dev-root de l'instance locale : sert seulement à retirer le dossier personnel
    # de l'utilisateur de test (l'API le conserve volontairement après suppression).
    [string]$DevRoot = '',
    [switch]$AllowRealSystem,
    [switch]$SkipBruteForce
)

$ErrorActionPreference = 'Stop'
if (-not $DevRoot) {
    $here = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
    $DevRoot = Join-Path $here '..\dev-root'
}
$BaseUrl = $BaseUrl.TrimEnd('/')
$Origin = $BaseUrl
$script:Session = $null
$script:Results = New-Object System.Collections.Generic.List[object]
$Utf8 = New-Object System.Text.UTF8Encoding $false
$Rand = -join ((1..6) | ForEach-Object { '{0:x}' -f (Get-Random -Maximum 16) })

# ---------------------------------------------------------------------------------------------
# Requête HTTP brute (HttpWebRequest) : maîtrise du Host, de l'Origin et du cookie, et lecture
# du code de statut sans exception.
# ---------------------------------------------------------------------------------------------
function Invoke-Api {
    param(
        [string]$Method = 'GET',
        [Parameter(Mandatory = $true)][string]$Path,
        [string]$Body = $null,
        [string]$ContentType = 'application/json',
        [switch]$NoCookie,
        [switch]$NoOrigin,
        [string]$HostHeader,
        [string]$OriginHeader,
        [hashtable]$Headers = @{}
    )
    $req = [System.Net.HttpWebRequest]::Create($BaseUrl + $Path)
    $req.Method = $Method
    $req.Proxy = $null
    $req.Timeout = $TimeoutSec * 1000
    $req.ReadWriteTimeout = $TimeoutSec * 1000
    $req.AllowAutoRedirect = $false
    $req.KeepAlive = $false
    if ($HostHeader) { $req.Host = $HostHeader }
    $changes = $Method -notin @('GET', 'HEAD', 'OPTIONS')
    if ($OriginHeader) { $req.Headers.Add('Origin', $OriginHeader) }
    elseif ($changes -and -not $NoOrigin) { $req.Headers.Add('Origin', $Origin) }
    if (-not $NoCookie -and $script:Session) { $req.Headers.Add('Cookie', "privanas_session=$($script:Session)") }
    foreach ($k in $Headers.Keys) { $req.Headers.Add($k, $Headers[$k]) }

    if ($null -ne $Body -and $Body -ne '') {
        $req.ContentType = $ContentType
        $req.ContentLength = $Utf8.GetByteCount($Body)
        $sw = New-Object System.IO.StreamWriter($req.GetRequestStream(), $Utf8)
        $sw.Write($Body)
        $sw.Close()
    } elseif ($changes) {
        $req.ContentLength = 0
    }

    $resp = $null
    try {
        $resp = $req.GetResponse()
    } catch {
        $ex = $_.Exception
        while ($ex -and -not ($ex -is [System.Net.WebException])) { $ex = $ex.InnerException }
        if ($ex -and $ex.Response) { $resp = $ex.Response }
        else {
            $msg = if ($ex) { $ex.Message } else { $_.Exception.Message }
            return [pscustomobject]@{ Status = 0; Body = $msg; Json = $null; SetCookie = $null }
        }
    }
    try {
        $sr = New-Object System.IO.StreamReader($resp.GetResponseStream(), $Utf8)
        $text = $sr.ReadToEnd()
        $sr.Close()
        $json = $null
        if ($text -and ($text.TrimStart().StartsWith('{') -or $text.TrimStart().StartsWith('['))) {
            try { $json = $text | ConvertFrom-Json } catch { $json = $null }
        }
        return [pscustomobject]@{
            Status    = [int]$resp.StatusCode
            Body      = $text
            Json      = $json
            SetCookie = $resp.Headers['Set-Cookie']
        }
    } finally {
        $resp.Close()
    }
}

function Add-Result {
    param([string]$Group, [string]$Name, [string]$Expected, [string]$Got, [bool]$Ok, [string]$Detail = '')
    $script:Results.Add([pscustomobject]@{
        Statut  = $(if ($Ok) { 'OK' } else { 'KO' })
        Groupe  = $Group
        Test    = $Name
        Attendu = $Expected
        Obtenu  = $Got
        Detail  = $Detail
    })
    $color = if ($Ok) { 'Green' } else { 'Red' }
    Write-Host ("  [{0}] {1,-10} {2}  ({3})" -f $(if ($Ok) { 'OK' } else { 'KO' }), $Group, $Name, $Got) -ForegroundColor $color
}

# Message d'erreur renvoyé par l'API (champ "error"), tronqué.
function Get-ApiMessage($r) {
    $m = $null
    if ($r.Json -and ($r.Json.PSObject.Properties.Name -contains 'error')) { $m = [string]$r.Json.error }
    elseif ($r.Body) { $m = [string]$r.Body }
    if ($m -and $m.Length -gt 90) { $m = $m.Substring(0, 90) + '…' }
    return $m
}

# Appelle une route et compare le code obtenu aux codes attendus.
function Test-Endpoint {
    param(
        [string]$Group, [string]$Name, [string]$Method = 'GET', [string]$Path,
        [int[]]$Expect = @(200), [string]$Body = $null, [string]$ContentType = 'application/json',
        [switch]$NoCookie, [string]$HostHeader, [string]$OriginHeader, [hashtable]$Headers = @{},
        [scriptblock]$Check
    )
    $r = Invoke-Api -Method $Method -Path $Path -Body $Body -ContentType $ContentType -NoCookie:$NoCookie `
        -HostHeader $HostHeader -OriginHeader $OriginHeader -Headers $Headers
    $ok = $Expect -contains $r.Status
    $detail = ''
    if ($ok -and $Check) {
        try {
            $c = & $Check $r
            if ($c -is [string] -and $c) { $ok = $false; $detail = $c }
            elseif ($c -eq $false) { $ok = $false; $detail = 'contenu inattendu' }
        } catch { $ok = $false; $detail = "vérification : $($_.Exception.Message)" }
    }
    if (-not $ok -and -not $detail) { $detail = Get-ApiMessage $r }
    Add-Result $Group $Name ($Expect -join '/') ([string]$r.Status) $ok $detail
    return $r
}

function Enc([string]$s) { [uri]::EscapeDataString($s) }

Write-Host "PrivaNAS - test de fumée contre $BaseUrl" -ForegroundColor Cyan

# ---------------------------------------------------------------------------------------------
# 1. Avant connexion
# ---------------------------------------------------------------------------------------------
Write-Host "`n== Avant connexion ==" -ForegroundColor Cyan
$st = Test-Endpoint 'public' 'GET /api/auth/status' -Path '/api/auth/status' -NoCookie -Check {
    param($r)
    if ($r.Json.product -ne 'privanas') { return "product = '$($r.Json.product)'" }
    if ($r.Json.logged_in) { return 'logged_in = true sans cookie' }
    if ($r.Json.username) { return "le nom de l'admin est divulgué sans session : $($r.Json.username)" }
}
if ($st.Status -eq 0) {
    Write-Host "Serveur injoignable : $($st.Body)" -ForegroundColor Red
    exit 2
}
$dryRun = [bool]$st.Json.dry_run
Write-Host ("  version {0}, hôte '{1}', simulation = {2}" -f $st.Json.version, $st.Json.hostname, $dryRun)
if (-not $dryRun -and -not $AllowRealSystem) {
    Write-Host "L'instance n'est PAS en mode simulation : arrêt avant toute écriture (-AllowRealSystem pour forcer)." -ForegroundColor Red
    exit 2
}

Test-Endpoint 'securite' 'GET /api/disks sans cookie -> 401' -Path '/api/disks' -NoCookie -Expect 401 | Out-Null
Test-Endpoint 'securite' 'GET /api/files sans cookie -> 401' -Path "/api/files?path=$(Enc '/')" -NoCookie -Expect 401 | Out-Null
Test-Endpoint 'securite' 'POST /api/users sans cookie -> 401' -Method POST -Path '/api/users' -NoCookie -Expect 401 `
    -Body '{"username":"smokenope","password":"pas-de-session-123"}' | Out-Null
Test-Endpoint 'securite' 'Host evil.example (API) -> 421' -Path '/api/auth/status' -NoCookie -HostHeader 'evil.example' -Expect 421 | Out-Null
Test-Endpoint 'securite' 'Host evil.example (page /) -> 421' -Path '/' -NoCookie -HostHeader 'evil.example:3020' -Expect 421 | Out-Null
Test-Endpoint 'securite' 'Login avec Origin étranger -> 403' -Method POST -Path '/api/auth/login' -NoCookie `
    -OriginHeader 'http://evil.example' -Expect 403 -Body '{"username":"x","password":"y"}' | Out-Null

# ---------------------------------------------------------------------------------------------
# 2. Connexion
# ---------------------------------------------------------------------------------------------
Write-Host "`n== Connexion ==" -ForegroundColor Cyan
$loginBody = (@{ username = $User; password = $Password } | ConvertTo-Json -Compress)
$lr = Invoke-Api -Method POST -Path '/api/auth/login' -Body $loginBody -NoCookie
if ($lr.Status -eq 200 -and $lr.SetCookie -match 'privanas_session=([0-9a-f]+)') {
    $script:Session = $Matches[1]
    $flags = @()
    foreach ($f in 'HttpOnly', 'SameSite=Strict') { if ($lr.SetCookie -notmatch [regex]::Escape($f)) { $flags += $f } }
    $detail = if ($flags) { "cookie sans : $($flags -join ', ')" } else { '' }
    Add-Result 'auth' 'POST /api/auth/login' '200 + cookie' '200' ($flags.Count -eq 0) $detail
} else {
    Add-Result 'auth' 'POST /api/auth/login' '200 + cookie' ([string]$lr.Status) $false (Get-ApiMessage $lr)
    Write-Host "Connexion impossible : arrêt." -ForegroundColor Red
    $script:Results | Format-Table -AutoSize -Wrap | Out-String -Width 220 | Write-Host
    exit 2
}
Test-Endpoint 'auth' 'GET /api/auth/status (connecté)' -Path '/api/auth/status' -Check {
    param($r)
    if (-not $r.Json.logged_in) { return 'logged_in = false avec cookie' }
    if ($r.Json.username -ne $User) { return "username = '$($r.Json.username)'" }
} | Out-Null

# ---------------------------------------------------------------------------------------------
# 3. Routes en lecture
# ---------------------------------------------------------------------------------------------
Write-Host "`n== Lecture ==" -ForegroundColor Cyan
$isArray = { param($r) if ($null -eq $r.Json -and $r.Body.Trim() -ne '[]') { 'réponse non JSON' } }
$reads = @(
    @('/api/system', $null),
    @('/api/system/updates', $null),
    @('/api/system/ssh-keys', $null),
    @('/api/metrics', $null),
    @('/api/disks', $isArray),
    @('/api/storage', $null),
    @('/api/shares', $isArray),
    @('/api/users', $isArray),
    @('/api/users/details', $isArray),
    @('/api/services', $null),
    @('/api/jobs', $null),
    @('/api/containers', $null),
    @('/api/containers/images', $null),
    @('/api/containers/interfaces', $null),
    @('/api/templates', $null),
    @('/api/vms', $null),
    @('/api/vms/isos', $null),
    @('/api/proxmox', $null),
    @('/api/network', $null),
    @('/api/devices', $null)
)
foreach ($rd in $reads) {
    $chk = if ($rd[1]) { $rd[1] } else { { param($r) if ($null -eq $r.Json -and $r.Body.Trim() -notin @('[]', '{}')) { 'réponse non JSON' } } }
    Test-Endpoint 'lecture' "GET $($rd[0])" -Path $rd[0] -Check $chk | Out-Null
}
Test-Endpoint 'lecture' 'GET /api/files?path=/' -Path "/api/files?path=$(Enc '/')" -Check {
    param($r)
    $names = @($r.Json.entries | ForEach-Object { $_.name })
    if ($names -notcontains $Share) { return "partage '$Share' absent de la racine ($($names -join ', '))" }
} | Out-Null
Test-Endpoint 'lecture' "GET /api/files?path=/$Share" -Path "/api/files?path=$(Enc "/$Share")" -Check {
    param($r) if ($null -eq $r.Json.entries) { 'pas de champ entries' }
} | Out-Null
Test-Endpoint 'securite' 'Chemin avec .. -> 400' -Path "/api/files?path=$(Enc "/$Share/../..")" -Expect 400 | Out-Null
Test-Endpoint 'lecture' 'GET page / (HTML)' -Path '/' -NoCookie -Check {
    param($r) if ($r.Body -notmatch '<html') { 'pas de HTML' }
} | Out-Null

# ---------------------------------------------------------------------------------------------
# 4. Écritures sans danger : dossier + fichier dans le partage
# ---------------------------------------------------------------------------------------------
Write-Host "`n== Fichiers ==" -ForegroundColor Cyan
$dir = "/$Share/_smoke-$Rand"
$file = "$dir/essai.txt"
$content1 = "PrivaNAS smoke test $Rand - version 1"
$content2 = "PrivaNAS smoke test $Rand - version 2 (écrasée)"
$mk = Test-Endpoint 'fichiers' 'POST /api/files/mkdir' -Method POST -Path '/api/files/mkdir' `
    -Body (@{ path = $dir } | ConvertTo-Json -Compress)
if ($mk.Status -eq 200) {
    Test-Endpoint 'fichiers' 'mkdir du même nom -> 409' -Method POST -Path '/api/files/mkdir' -Expect 409 `
        -Body (@{ path = $dir } | ConvertTo-Json -Compress) | Out-Null
    Test-Endpoint 'fichiers' 'Dossier visible dans la liste' -Path "/api/files?path=$(Enc "/$Share")" -Check {
        param($r) if (@($r.Json.entries | ForEach-Object { $_.name }) -notcontains "_smoke-$Rand") { 'dossier absent' }
    } | Out-Null
    Test-Endpoint 'fichiers' 'PUT /api/files/upload (nouveau)' -Method PUT -Path "/api/files/upload?path=$(Enc $file)" `
        -Body $content1 -ContentType 'application/octet-stream' | Out-Null
    Test-Endpoint 'securite' 'Upload existant sans overwrite -> 409' -Method PUT -Path "/api/files/upload?path=$(Enc $file)" `
        -Body $content2 -ContentType 'application/octet-stream' -Expect 409 | Out-Null
    Test-Endpoint 'fichiers' 'Contenu inchangé après refus' -Path "/api/files/download?path=$(Enc $file)" -Check {
        param($r) if ($r.Body -ne $content1) { "contenu = '$($r.Body)'" }
    } | Out-Null
    Test-Endpoint 'fichiers' 'Upload avec overwrite=true' -Method PUT -Path "/api/files/upload?path=$(Enc $file)&overwrite=true" `
        -Body $content2 -ContentType 'application/octet-stream' | Out-Null
    Test-Endpoint 'fichiers' 'GET /api/files/download' -Path "/api/files/download?path=$(Enc $file)" -Check {
        param($r) if ($r.Body -ne $content2) { "contenu = '$($r.Body)'" }
    } | Out-Null
    Test-Endpoint 'fichiers' 'POST /api/files/rename' -Method POST -Path '/api/files/rename' `
        -Body (@{ from = $file; to = "$dir/renomme.txt" } | ConvertTo-Json -Compress) | Out-Null
    Test-Endpoint 'fichiers' 'DELETE fichier' -Method DELETE -Path "/api/files?path=$(Enc "$dir/renomme.txt")" | Out-Null
    Test-Endpoint 'fichiers' 'DELETE dossier' -Method DELETE -Path "/api/files?path=$(Enc $dir)" | Out-Null
    Test-Endpoint 'fichiers' 'Dossier absent après suppression' -Path "/api/files?path=$(Enc "/$Share")" -Check {
        param($r) if (@($r.Json.entries | ForEach-Object { $_.name }) -contains "_smoke-$Rand") { 'dossier toujours là' }
    } | Out-Null
}

# Origin étranger sur une écriture authentifiée : doit être refusé AVANT d'agir.
$evilDir = "/$Share/_smoke-evil-$Rand"
Test-Endpoint 'securite' 'mkdir avec Origin étranger -> 403' -Method POST -Path '/api/files/mkdir' -Expect 403 `
    -OriginHeader 'http://evil.example' -Body (@{ path = $evilDir } | ConvertTo-Json -Compress) | Out-Null
$chk = Invoke-Api -Path "/api/files?path=$(Enc "/$Share")"
if (@($chk.Json.entries | ForEach-Object { $_.name }) -contains "_smoke-evil-$Rand") {
    Add-Result 'securite' 'Rien créé malgré Origin étranger' 'absent' 'créé' $false 'dossier créé : nettoyage'
    Invoke-Api -Method DELETE -Path "/api/files?path=$(Enc $evilDir)" | Out-Null
}

# ---------------------------------------------------------------------------------------------
# 5. Utilisateur de test
# ---------------------------------------------------------------------------------------------
Write-Host "`n== Utilisateurs ==" -ForegroundColor Cyan
$tu = "smoke-$Rand"
$tuPw = "Smoke-$Rand-pw!"   # >= 10 caractères
Test-Endpoint 'users' 'Mot de passe trop court -> 400' -Method POST -Path '/api/users' -Expect 400 `
    -Body (@{ username = $tu; password = 'court' } | ConvertTo-Json -Compress) | Out-Null
Test-Endpoint 'users' 'Nom réservé (admin) -> 400' -Method POST -Path '/api/users' -Expect 400 `
    -Body (@{ username = 'admin'; password = $tuPw } | ConvertTo-Json -Compress) | Out-Null
$cu = Test-Endpoint 'users' "POST /api/users ($tu)" -Method POST -Path '/api/users' `
    -Body (@{ username = $tu; password = $tuPw } | ConvertTo-Json -Compress)
if ($cu.Status -eq 200) {
    Test-Endpoint 'users' 'Utilisateur listé' -Path '/api/users' -Check {
        param($r) if (@($r.Json) -notcontains $tu) { 'absent de /api/users' }
    } | Out-Null
    Test-Endpoint 'users' 'Accès appli dans /api/users/details' -Path '/api/users/details' -Check {
        param($r)
        $u = @($r.Json | Where-Object { $_.name -eq $tu })
        if (-not $u) { return 'absent' }
        if (-not $u[0].app_access) { return 'app_access = false' }
    } | Out-Null
    Test-Endpoint 'users' 'Doublon -> 400' -Method POST -Path '/api/users' -Expect 400 `
        -Body (@{ username = $tu; password = $tuPw } | ConvertTo-Json -Compress) | Out-Null
    Test-Endpoint 'users' "DELETE /api/users/$tu" -Method DELETE -Path "/api/users/$tu" | Out-Null
    Test-Endpoint 'users' 'Utilisateur retiré' -Path '/api/users' -Check {
        param($r) if (@($r.Json) -contains $tu) { 'toujours listé' }
    } | Out-Null
    # L'API garde le dossier perso ; en local on le retire pour ne pas encombrer dev-root.
    $isLocal = ([uri]$BaseUrl).Host -in @('localhost', '127.0.0.1', '[::1]')
    $tuHome = Join-Path $DevRoot "srv\pool\homes\$tu"
    if ($dryRun -and $isLocal -and $tu -like 'smoke-*' -and (Test-Path -LiteralPath $tuHome)) {
        Remove-Item -LiteralPath $tuHome -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# ---------------------------------------------------------------------------------------------
# 6. Terminal : jamais par jeton d'appareil
# ---------------------------------------------------------------------------------------------
Write-Host "`n== Terminal ==" -ForegroundColor Cyan
$fakeToken = -join ((1..64) | ForEach-Object { '{0:x}' -f (Get-Random -Maximum 16) })
Test-Endpoint 'securite' '/api/shell avec Bearer -> refusé' -Path '/api/shell' -NoCookie -Expect 401, 403 `
    -Headers @{ Authorization = "Bearer $fakeToken" } | Out-Null

# ---------------------------------------------------------------------------------------------
# 7. Limitation des connexions ratées (nom inexistant : admin n'est pas bloqué)
# ---------------------------------------------------------------------------------------------
if (-not $SkipBruteForce) {
    Write-Host "`n== Connexions ratées (6 essais, ~10 s) ==" -ForegroundColor Cyan
    $ghost = "inconnu-smoke-$Rand"
    $codes = @()
    for ($i = 1; $i -le 6; $i++) {
        $b = (@{ username = $ghost; password = "mauvais-$i-$Rand" } | ConvertTo-Json -Compress)
        $codes += (Invoke-Api -Method POST -Path '/api/auth/login' -Body $b -NoCookie).Status
    }
    $seq = $codes -join ','
    $firstFive = $codes[0..4] | Where-Object { $_ -ne 401 }
    Add-Result 'securite' '5 échecs -> 401' '401 x5' $seq (-not $firstFive) ''
    Add-Result 'securite' '6e connexion ratée -> 429' '429' ([string]$codes[5]) ($codes[5] -eq 429) ''
    # Le compte admin ne doit pas être touché par le blocage d'un autre nom.
    Test-Endpoint 'securite' 'admin pas bloqué (status)' -Path '/api/auth/status' -Check {
        param($r) if (-not $r.Json.logged_in) { 'session perdue' }
    } | Out-Null
}

# ---------------------------------------------------------------------------------------------
# 8. Déconnexion
# ---------------------------------------------------------------------------------------------
Write-Host "`n== Déconnexion ==" -ForegroundColor Cyan
Test-Endpoint 'auth' 'POST /api/auth/logout' -Method POST -Path '/api/auth/logout' | Out-Null
Test-Endpoint 'securite' 'Ancien cookie après logout -> 401' -Path '/api/disks' -Expect 401 | Out-Null

# ---------------------------------------------------------------------------------------------
# Bilan
# ---------------------------------------------------------------------------------------------
$ko = @($script:Results | Where-Object { $_.Statut -eq 'KO' })
$okCount = $script:Results.Count - $ko.Count
Write-Host ''
$script:Results | Format-Table Statut, Groupe, Test, Attendu, Obtenu, Detail -AutoSize -Wrap | Out-String -Width 220 | Write-Host
if ($ko.Count -eq 0) {
    Write-Host "Bilan : $okCount / $($script:Results.Count) OK" -ForegroundColor Green
    exit 0
} else {
    Write-Host "Bilan : $okCount OK, $($ko.Count) KO sur $($script:Results.Count)" -ForegroundColor Red
    exit 1
}
