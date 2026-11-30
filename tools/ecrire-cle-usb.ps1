# Écrit l'ISO PrivaNAS sur une clé USB, en image brute (équivalent de Rufus en mode DD).
# À lancer en administrateur :
#   powershell -ExecutionPolicy Bypass -File ecrire-cle-usb.ps1 -Disk 1 -Iso C:\chemin\privanas-amd64.hybrid.iso
# TOUT le contenu du disque choisi est effacé.
param(
    [Parameter(Mandatory = $true)][int]$Disk,
    [Parameter(Mandatory = $true)][string]$Iso,
    [string]$Log = "$PSScriptRoot\ecrire-cle-usb.log"
)
$ErrorActionPreference = 'Stop'
function Say($m) { $l = "[{0:HH:mm:ss}] {1}" -f (Get-Date), $m; Write-Host $l; Add-Content -Path $Log -Value $l -Encoding UTF8 }

try {
    Set-Content -Path $Log -Value '' -Encoding UTF8
    $d = Get-Disk -Number $Disk
    $isoFile = Get-Item $Iso
    Say "Disque $Disk : $($d.FriendlyName), $($d.BusType), $([math]::Round($d.Size/1GB,1)) Gio"
    # Garde-fous : jamais un disque interne, système ou de démarrage.
    if ($d.BusType -ne 'USB') { throw "Le disque $Disk n'est pas une clé USB ($($d.BusType)) : arrêt." }
    if ($d.IsBoot -or $d.IsSystem) { throw "Le disque $Disk est un disque système : arrêt." }
    if ($isoFile.Length -gt $d.Size) { throw "L'ISO est plus grosse que la clé." }

    Say "Effacement de la clé…"
    # Une clé déjà vierge (RAW) ne peut pas être « effacée » : on passe directement à l'écriture.
    if ($d.PartitionStyle -ne 'RAW') { Clear-Disk -Number $Disk -RemoveData -RemoveOEM -Confirm:$false }
    Start-Sleep -Seconds 2

    Say "Écriture de $($isoFile.Name) ($([math]::Round($isoFile.Length/1MB)) Mio)…"
    $bufSize = 4MB
    $buf = New-Object byte[] $bufSize
    $src = [IO.File]::OpenRead($isoFile.FullName)
    $dst = New-Object IO.FileStream("\\.\PhysicalDrive$Disk", [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::ReadWrite, $bufSize, [IO.FileOptions]::WriteThrough)
    $done = 0; $lastPct = -1
    try {
        while (($n = $src.Read($buf, 0, $bufSize)) -gt 0) {
            # Les écritures sur un disque brut doivent être des multiples de 512 octets.
            $len = [int]([math]::Ceiling($n / 512) * 512)
            if ($len -ne $n) { [Array]::Clear($buf, $n, $len - $n) }
            $dst.Write($buf, 0, $len)
            $done += $n
            $pct = [int](100 * $done / $isoFile.Length)
            if ($pct -ne $lastPct -and $pct % 5 -eq 0) { Say "  $pct %"; $lastPct = $pct }
        }
        $dst.Flush()
    } finally { $src.Close(); $dst.Close() }

    Say "Vérification (relecture et comparaison SHA-256)…"
    $isoHash = (Get-FileHash -Algorithm SHA256 -Path $isoFile.FullName).Hash
    $sha = [Security.Cryptography.SHA256]::Create()
    $rd = New-Object IO.FileStream("\\.\PhysicalDrive$Disk", [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite, $bufSize)
    try {
        $left = $isoFile.Length
        while ($left -gt 0) {
            $r = $rd.Read($buf, 0, $bufSize)   # lectures alignées sur 4 Mio
            if ($r -le 0) { throw "Lecture de la clé interrompue." }
            $use = [int][math]::Min($r, $left)
            [void]$sha.TransformBlock($buf, 0, $use, $null, 0)
            $left -= $use
        }
        [void]$sha.TransformFinalBlock($buf, 0, 0)
    } finally { $rd.Close() }
    $keyHash = ([BitConverter]::ToString($sha.Hash)).Replace('-', '')
    if ($isoHash -ne $keyHash) { throw "La vérification a échoué : le contenu de la clé ne correspond pas à l'ISO." }
    Update-Disk -Number $Disk -ErrorAction SilentlyContinue
    Say "TERMINÉ : clé bootable PrivaNAS prête (vérifiée). Tu peux la retirer."
} catch {
    Say "ERREUR : $($_.Exception.Message)"
}
