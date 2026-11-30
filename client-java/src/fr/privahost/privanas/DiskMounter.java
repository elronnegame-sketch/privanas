package fr.privahost.privanas;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.io.OutputStreamWriter;
import java.io.Writer;
import java.nio.charset.Charset;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.TimeUnit;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Montage des partages SMB d'un NAS PrivaNAS comme des disques du poste.
 *
 * <ul>
 * <li><b>Windows</b> : lecteurs réseau avec lettre (de Z: vers D:), persistants à l'ouverture de
 * session (CONNECT_UPDATE_PROFILE), identifiants enregistrés dans le Gestionnaire d'identifiants
 * (cible = adresse du NAS) pour la reconnexion automatique au démarrage. Le travail est fait par un
 * script PowerShell constant (aucun secret, aucune donnée utilisateur dedans) : toutes les données
 * passent par des variables d'environnement du processus enfant ; le mot de passe (PV_PW) est
 * effacé de l'environnement du script dès sa lecture.</li>
 * <li><b>macOS</b> : {@code osascript} « mount volume … as user name … with password … » avec
 * utilisateur / mot de passe lus dans l'environnement ; montage dans /Volumes/…. Pas de
 * persistance au redémarrage (il faut rappeler {@link #mountAll}).</li>
 * <li><b>Linux</b> : {@code gio mount} (GVFS), mot de passe fourni sur l'entrée standard ;
 * emplacement /run/user/UID/gvfs/smb-share:…. Pas de persistance au redémarrage.</li>
 * </ul>
 *
 * Toutes les méthodes sont bloquantes : à appeler hors de l'EDT. Aucun mot de passe n'apparaît sur
 * une ligne de commande ni dans un fichier. Limite inévitable : sous Windows / macOS le mot de passe
 * doit devenir une {@code String} Java (valeur d'une variable d'environnement), qui ne peut pas être
 * effacée explicitement ; elle n'est visible que des processus du même utilisateur.
 */
final class DiskMounter {

    private DiskMounter() {
    }

    /** Délai d'attente de base pour chaque processus lancé (secondes). */
    static final int TIMEOUT_S = 60;

    /** Domaine (groupe de travail) annoncé à Samba sous Linux. */
    static final String DOMAIN = "WORKGROUP";

    /** Un partage du NAS. */
    static final class Share {
        /** Nom SMB du partage (ex. « photos »). */
        final String name;
        /** Nom affiché (ex. « Photos de famille ») ; = name si vide. */
        final String label;

        Share(String name, String label) {
            this.name = name;
            this.label = label == null || label.trim().isEmpty() ? name : label;
        }

        @Override
        public String toString() {
            return label;
        }
    }

    /** Résultat pour un partage. */
    static final class Result {
        final Share share;
        /** true si le partage est (maintenant) monté et utilisable. */
        final boolean ok;
        /** « Z: » sous Windows, « /Volumes/xxx » sous macOS, chemin GVFS ou URL smb:// sous Linux ; peut être null. */
        final String where;
        /** Message d'erreur en français, null si ok (ou simplement « non monté » pour {@link #mounted}). */
        final String error;

        Result(Share share, boolean ok, String where, String error) {
            this.share = share;
            this.ok = ok;
            this.where = where;
            this.error = error;
        }

        @Override
        public String toString() {
            return share.name + (ok ? " → " + where : " : " + (error == null ? "non monté" : error));
        }
    }

    // =====================================================================================
    // API publique
    // =====================================================================================

    /**
     * Monte chaque partage (bloquant). Le tableau {@code password} est effacé à la fin, dans tous
     * les cas. Renvoie un résultat par partage, dans l'ordre de {@code shares}.
     */
    static List<Result> mountAll(String host, String user, char[] password, List<Share> shares) {
        try {
            if (shares == null || shares.isEmpty()) return new ArrayList<>();
            String bad = checkHost(host);
            if (bad == null && (user == null || user.trim().isEmpty())) bad = "Nom d'utilisateur du NAS manquant.";
            if (bad == null && password == null) bad = "Mot de passe manquant.";
            if (bad != null) return allFailed(shares, bad);
            List<Share> valid = new ArrayList<>();
            Map<Share, Result> invalid = new HashMap<>();
            for (Share s : shares) {
                String e = checkShare(s);
                if (e == null) valid.add(s); else invalid.put(s, new Result(s, false, null, e));
            }
            Map<Share, Result> done = new HashMap<>(invalid);
            if (!valid.isEmpty()) {
                List<Result> rs;
                switch (os()) {
                    case WINDOWS: rs = winMount(host, user.trim(), password, valid); break;
                    case MAC: rs = macMount(host, user.trim(), password, valid); break;
                    default: rs = linuxMount(host, user.trim(), password, valid); break;
                }
                for (Result r : rs) done.put(r.share, r);
            }
            List<Result> out = new ArrayList<>();
            for (Share s : shares) {
                Result r = done.get(s);
                out.add(r != null ? r : new Result(s, false, null, "Erreur interne : aucun résultat."));
            }
            return out;
        } finally {
            if (password != null) Arrays.fill(password, '\0');
        }
    }

    /**
     * État actuel : un résultat par partage, ok=true (avec where) si le partage est monté,
     * ok=false sinon (error=null si simplement non monté, message si mémorisé mais injoignable).
     */
    static List<Result> mounted(String host, List<Share> shares) {
        if (shares == null || shares.isEmpty()) return new ArrayList<>();
        if (checkHost(host) != null) return allFailed(shares, null);
        List<Share> valid = new ArrayList<>();
        for (Share s : shares) if (checkShare(s) == null) valid.add(s);
        Map<Share, Result> found = new HashMap<>();
        switch (os()) {
            case WINDOWS: for (Result r : winList(host, valid)) found.put(r.share, r); break;
            case MAC: for (Share s : valid) { String p = macFind(host, s.name); if (p != null) found.put(s, new Result(s, true, p, null)); } break;
            default: for (Share s : valid) { GvfsMount m = gvfsFind(host, s.name); if (m != null) found.put(s, new Result(s, true, m.path, null)); } break;
        }
        List<Result> out = new ArrayList<>();
        for (Share s : shares) {
            Result r = found.get(s);
            out.add(r != null ? r : new Result(s, false, null, null));
        }
        return out;
    }

    /**
     * Démonte les partages et oublie les identifiants enregistrés (Windows : lettres, connexions et
     * entrée du Gestionnaire d'identifiants ; macOS / Linux : rien n'est enregistré par cette classe).
     * Les erreurs sont ignorées (au mieux).
     */
    static void unmountAll(String host, List<Share> shares) {
        if (checkHost(host) != null || shares == null) return;
        List<Share> valid = new ArrayList<>();
        for (Share s : shares) if (checkShare(s) == null) valid.add(s);
        switch (os()) {
            case WINDOWS:
                runWinScript("unmount", host, "", null, valid, TIMEOUT_S);
                break;
            case MAC:
                for (Share s : valid) {
                    String p = macFind(host, s.name);
                    if (p == null) continue;
                    Proc r = run(Arrays.asList("/usr/sbin/diskutil", "unmount", p), null, null, TIMEOUT_S, UTF8);
                    if (r.code != 0) run(Arrays.asList("/sbin/umount", p), null, null, TIMEOUT_S, UTF8);
                }
                break;
            default:
                String gio = which("gio");
                if (gio == null) return;
                for (Share s : valid) {
                    GvfsMount m = gvfsFind(host, s.name);
                    if (m == null) continue;
                    Proc r = run(Arrays.asList(gio, "mount", "-u", m.uri), cEnv(), null, TIMEOUT_S, UTF8);
                    if (r.code != 0) run(Arrays.asList(gio, "mount", "-u", m.path), cEnv(), null, TIMEOUT_S, UTF8);
                }
                break;
        }
    }

    /** Ouvre le disque dans l'Explorateur / le Finder / le gestionnaire de fichiers. */
    static void open(Result r) {
        if (r == null || !r.ok || r.where == null) return;
        List<String> cmd;
        switch (os()) {
            case WINDOWS:
                String w = r.where.endsWith("\\") ? r.where : r.where + "\\";
                cmd = Arrays.asList(winDir() + "\\explorer.exe", w);
                break;
            case MAC:
                cmd = Arrays.asList("/usr/bin/open", r.where);
                break;
            default:
                String x = which("xdg-open");
                String gio = which("gio");
                cmd = x != null ? Arrays.asList(x, r.where) : gio != null ? Arrays.asList(gio, "open", r.where) : null;
                break;
        }
        try {
            if (cmd == null) throw new IOException("aucun ouvreur");
            ProcessBuilder pb = new ProcessBuilder(cmd);
            pb.redirectErrorStream(true);
            pb.redirectOutput(ProcessBuilder.Redirect.DISCARD);
            pb.start().getOutputStream().close();
        } catch (IOException e) {
            try {
                java.awt.Desktop.getDesktop().open(new File(r.where));
            } catch (Exception ignored) {
                // rien de mieux à faire
            }
        }
    }

    // =====================================================================================
    // Windows
    // =====================================================================================

    private static List<Result> winMount(String host, String user, char[] password, List<Share> shares) {
        Proc p = runWinScript("mount", host, user, password, shares, TIMEOUT_S + 25L * shares.size());
        Map<String, Result> byName = new HashMap<>();
        String fatal = null;
        for (String line : p.out.split("\r?\n")) {
            String[] f = line.split("\t", -1);
            if (f.length >= 3 && "OK".equals(f[0])) {
                Share s = find(shares, unb64(f[1]));
                if (s != null) byName.put(s.name, new Result(s, true, f[2], null));
            } else if (f.length >= 4 && "ERR".equals(f[0])) {
                Share s = find(shares, unb64(f[1]));
                int code = parseInt(f[2]);
                if (s != null) byName.put(s.name, new Result(s, false, null, winError(code, host, s.name, unb64(f[3]))));
            } else if (f.length >= 2 && "FATAL".equals(f[0])) {
                fatal = "Erreur du script Windows : " + unb64(f[1]);
            }
        }
        List<Result> out = new ArrayList<>();
        for (Share s : shares) {
            Result r = byName.get(s.name);
            if (r == null) r = new Result(s, false, null, fatal != null ? fatal : procError(p, "PowerShell"));
            out.add(r);
        }
        return out;
    }

    private static List<Result> winList(String host, List<Share> shares) {
        List<Result> out = new ArrayList<>();
        if (shares.isEmpty()) return out;
        Proc p = runWinScript("list", host, "", null, shares, TIMEOUT_S);
        for (String line : p.out.split("\r?\n")) {
            String[] f = line.split("\t", -1);
            if (f.length < 4 || !"M".equals(f[0])) continue;
            Share s = find(shares, unb64(f[1]));
            if (s == null) continue;
            int st = parseInt(f[3]);
            if (st == 0) out.add(new Result(s, true, f[2], null));
            else out.add(new Result(s, false, f[2], "Lecteur " + f[2] + " mémorisé mais déconnecté (NAS injoignable ?)."));
        }
        return out;
    }

    /** Lance le script PowerShell constant ; données (dont le mot de passe) passées par l'environnement. */
    private static Proc runWinScript(String mode, String host, String user, char[] password, List<Share> shares, long timeoutS) {
        StringBuilder list = new StringBuilder();
        for (Share s : shares) list.append(b64(s.name)).append('\t').append(b64(s.label)).append('\n');
        Map<String, String> env = new LinkedHashMap<>();
        env.put("PV_MODE", mode);
        env.put("PV_HOST", host);
        env.put("PV_USER", user == null ? "" : user);
        env.put("PV_SHARES", list.toString());
        // Inévitable : la valeur d'une variable d'environnement est une String.
        env.put("PV_PW", password == null ? "" : new String(password));
        String enc = Base64.getEncoder().encodeToString(windowsScript().getBytes(StandardCharsets.UTF_16LE));
        String ps = winDir() + "\\System32\\WindowsPowerShell\\v1.0\\powershell.exe";
        if (!new File(ps).isFile()) ps = "powershell.exe";
        List<String> cmd = Arrays.asList(ps, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", enc);
        try {
            return run(cmd, env, null, timeoutS, UTF8);
        } finally {
            env.clear();
        }
    }

    private static String winDir() {
        String w = System.getenv("SystemRoot");
        return w == null || w.isEmpty() ? "C:\\Windows" : w;
    }

    /** Traduit un code d'erreur Win32 (WNetAddConnection2) en message compréhensible. */
    static String winError(int code, String host, String share, String sys) {
        String unc = "\\\\" + host + "\\" + share;
        switch (code) {
            case -1: return "Plus aucune lettre de lecteur libre (D: à Z:) : déconnectez un lecteur réseau inutile.";
            case 5: return "Accès refusé : ce compte n'a pas le droit d'ouvrir le partage « " + share + " ».";
            case 53: case 1222: case 1231:
                return "NAS injoignable (" + host + ") : vérifiez que ce PC est sur le même réseau que le NAS et que le partage de fichiers (SMB, port 445) n'est pas bloqué par un pare-feu.";
            case 64: return "La connexion avec le NAS a été interrompue. Réessayez.";
            case 67: case 2116: return "Le partage « " + share + " » n'existe pas (ou plus) sur le NAS, ou il n'est pas activé en SMB.";
            case 85: case 1202: return "La lettre de lecteur choisie est déjà utilisée.";
            case 86: case 1326: case 2202:
                return MSG_AUTH;
            case 1219:
                return "Windows est déjà connecté à " + host + " avec un autre compte et n'autorise qu'un compte par serveur. Déconnectez les lecteurs réseau vers ce NAS (ou fermez puis rouvrez la session Windows) et réessayez.";
            case 1203: return "Chemin réseau introuvable : " + unc + ".";
            case 1272: return "Windows refuse l'accès invité non sécurisé à ce partage : connectez-vous avec un compte utilisateur du NAS.";
            case 1311: return "Aucun serveur d'authentification disponible pour ce compte.";
            case 1327: case 1385: return "Ce compte n'a pas le droit de se connecter au NAS.";
            case 1330: return "Le mot de passe de ce compte a expiré sur le NAS.";
            case 1331: return "Ce compte est désactivé sur le NAS.";
            case 1907: return "Le mot de passe de ce compte doit être changé sur le NAS avant utilisation.";
            case 1909: return "Ce compte est verrouillé sur le NAS (trop d'essais ?).";
            default:
                return "Erreur Windows " + code + (sys == null || sys.isEmpty() ? "" : " : " + sys.trim()) + " (" + unc + ").";
        }
    }

    /**
     * Script PowerShell (Windows PowerShell 5.1 ou PowerShell 7) : constant, sans aucun secret.
     * Entrées (environnement) : PV_MODE = mount | list | unmount, PV_HOST, PV_USER, PV_PW (effacé
     * dès lecture), PV_SHARES = lignes « base64(nom)TAB base64(libellé) ».
     * Sorties (une ligne par élément, champs séparés par TAB, textes en base64 UTF-8) :
     * OK nom lettre | ERR nom code message | M nom lettre état | U nom | CRED code | FATAL message.
     */
    static String windowsScript() {
        String[] cs = {
            "using System;",
            "using System.Text;",
            "using System.Runtime.InteropServices;",
            "public static class PvNas {",
            "    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]",
            "    public class NETRESOURCE {",
            "        public int dwScope; public int dwType; public int dwDisplayType; public int dwUsage;",
            "        public string lpLocalName; public string lpRemoteName; public string lpComment; public string lpProvider;",
            "    }",
            "    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]",
            "    public struct CREDENTIAL {",
            "        public int Flags; public int Type; public string TargetName; public string Comment;",
            "        public System.Runtime.InteropServices.ComTypes.FILETIME LastWritten;",
            "        public int CredentialBlobSize; public IntPtr CredentialBlob; public int Persist;",
            "        public int AttributeCount; public IntPtr Attributes; public string TargetAlias; public string UserName;",
            "    }",
            "    [DllImport(\"mpr.dll\", CharSet = CharSet.Unicode)]",
            "    static extern int WNetAddConnection2W(NETRESOURCE res, string password, string user, int flags);",
            "    [DllImport(\"mpr.dll\", CharSet = CharSet.Unicode)]",
            "    static extern int WNetCancelConnection2W(string name, int flags, bool force);",
            "    [DllImport(\"mpr.dll\", CharSet = CharSet.Unicode)]",
            "    static extern int WNetGetConnectionW(string local, StringBuilder remote, ref int length);",
            "    [DllImport(\"advapi32.dll\", CharSet = CharSet.Unicode, SetLastError = true)]",
            "    static extern bool CredWriteW(ref CREDENTIAL cred, int flags);",
            "    [DllImport(\"advapi32.dll\", CharSet = CharSet.Unicode, SetLastError = true)]",
            "    static extern bool CredDeleteW(string target, int type, int flags);",
            "    // RESOURCETYPE_DISK = 1, CONNECT_UPDATE_PROFILE = 1",
            "    public static int Add(string local, string remote, string user, string password) {",
            "        NETRESOURCE r = new NETRESOURCE();",
            "        r.dwType = 1; r.lpLocalName = local; r.lpRemoteName = remote;",
            "        return WNetAddConnection2W(r, password, user, 1);",
            "    }",
            "    public static int Cancel(string name, bool updateProfile) {",
            "        return WNetCancelConnection2W(name, updateProfile ? 1 : 0, true);",
            "    }",
            "    // 0 = connecté, 1201 = mémorisé mais déconnecté, 2250 = rien",
            "    public static int Status(string local) {",
            "        StringBuilder sb = new StringBuilder(1024); int len = sb.Capacity;",
            "        return WNetGetConnectionW(local, sb, ref len);",
            "    }",
            "    public static string Remote(string local) {",
            "        StringBuilder sb = new StringBuilder(1024); int len = sb.Capacity;",
            "        int rc = WNetGetConnectionW(local, sb, ref len);",
            "        return (rc == 0 || rc == 1201) ? sb.ToString() : null;",
            "    }",
            "    // CRED_TYPE_DOMAIN_PASSWORD = 2, CRED_PERSIST_LOCAL_MACHINE = 2",
            "    public static int SaveCred(string target, string user, string password) {",
            "        byte[] blob = Encoding.Unicode.GetBytes(password ?? \"\");",
            "        IntPtr p = Marshal.AllocHGlobal(Math.Max(blob.Length, 1));",
            "        try {",
            "            Marshal.Copy(blob, 0, p, blob.Length);",
            "            CREDENTIAL c = new CREDENTIAL();",
            "            c.Type = 2; c.Persist = 2; c.TargetName = target; c.UserName = user; c.Comment = \"PrivaNAS\";",
            "            c.CredentialBlobSize = blob.Length; c.CredentialBlob = p;",
            "            return CredWriteW(ref c, 0) ? 0 : Marshal.GetLastWin32Error();",
            "        } finally {",
            "            Marshal.Copy(new byte[blob.Length], 0, p, blob.Length);",
            "            Array.Clear(blob, 0, blob.Length);",
            "            Marshal.FreeHGlobal(p);",
            "        }",
            "    }",
            "    public static int DeleteCred(string target) {",
            "        return CredDeleteW(target, 2, 0) ? 0 : Marshal.GetLastWin32Error();",
            "    }",
            "}",
        };
        String[] ps = {
            "$ErrorActionPreference = 'Stop'",
            "$ProgressPreference = 'SilentlyContinue'",
            "$pw = [string]$env:PV_PW",
            "[Environment]::SetEnvironmentVariable('PV_PW', $null, 'Process')",
            "try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch { }",
            "$mode = [string]$env:PV_MODE",
            "$nas = [string]$env:PV_HOST",
            "$user = [string]$env:PV_USER",
            "function Out-Line([string[]]$f) { [Console]::Out.WriteLine(($f -join \"`t\")) }",
            "function B64([string]$s) { if ($null -eq $s) { $s = '' }; return [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($s)) }",
            "function UnB64([string]$s) { return [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($s)) }",
            "function SysMsg([int]$rc) { try { return (New-Object ComponentModel.Win32Exception($rc)).Message } catch { return '' } }",
            "$cs = @'",
            String.join("\n", cs),
            "'@",
            "try {",
            "  if (-not ('PvNas' -as [type])) { Add-Type -TypeDefinition $cs -Language CSharp }",
            "  $list = @()",
            "  foreach ($l in ([string]$env:PV_SHARES).Split(\"`n\")) {",
            "    $l = $l.Trim()",
            "    if ($l -eq '') { continue }",
            "    $p = $l.Split(\"`t\")",
            "    $label = ''",
            "    if ($p.Length -gt 1) { $label = UnB64 $p[1] }",
            "    $list += ,@((UnB64 $p[0]), $label)",
            "  }",
            "  $letters = @('ZYXWVUTSRQPONMLKJIHGFED'.ToCharArray() | ForEach-Object { [string]$_ + ':' })",
            "  $taken = @{}",
            "  foreach ($d in [IO.Directory]::GetLogicalDrives()) { if ($d.Length -ge 2) { $taken[$d.Substring(0, 2).ToUpper()] = $true } }",
            "  function Get-Unc([string]$share) { return '\\\\' + $nas + '\\' + $share }",
            "  function Find-Letter([string]$unc) {",
            "    foreach ($d in $letters) {",
            "      $r = [PvNas]::Remote($d)",
            "      if ($r -and ($r.TrimEnd('\\') -ieq $unc)) { return $d }",
            "    }",
            "    return $null",
            "  }",
            "  function Get-FreeLetter {",
            "    foreach ($d in $letters) {",
            "      if ($taken.ContainsKey($d)) { continue }",
            "      if ([PvNas]::Remote($d)) { $taken[$d] = $true; continue }",
            "      return $d",
            "    }",
            "    return $null",
            "  }",
            "  function Set-Label([string]$share, [string]$label) {",
            "    try {",
            "      $path = 'Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\MountPoints2\\##' + $nas + '#' + $share",
            "      if ($label) {",
            "        $k = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($path)",
            "        $k.SetValue('_LabelFromReg', $label + ' (PrivaNAS)')",
            "        $k.Close()",
            "      } else {",
            "        $k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($path, $true)",
            "        if ($k) { $k.DeleteValue('_LabelFromReg', $false); $k.Close() }",
            "      }",
            "    } catch { }",
            "  }",
            "  $script:dead = 0",
            "  function Mount-Share([string]$share, [string]$label) {",
            "    if ($script:dead -ne 0) { return @('ERR', [string]$script:dead) }",
            "    $unc = Get-Unc $share",
            "    $d = Find-Letter $unc",
            "    if ($d) {",
            "      if ([PvNas]::Status($d) -eq 0) { Set-Label $share $label; return @('OK', $d) }",
            "      [void][PvNas]::Cancel($d, $true)",
            "      $taken.Remove($d)",
            "    }",
            "    $retried = $false",
            "    for ($i = 0; $i -lt 10; $i++) {",
            "      if (-not $d) { $d = Get-FreeLetter }",
            "      if (-not $d) { return @('ERR', '-1') }",
            "      $rc = [PvNas]::Add($d, $unc, $user, $pw)",
            "      if ($rc -eq 0) { $taken[$d] = $true; Set-Label $share $label; return @('OK', $d) }",
            "      if ($rc -eq 85 -or $rc -eq 1202) { $taken[$d] = $true; $d = $null; continue }",
            "      if ($rc -eq 1219 -and -not $retried) {",
            "        $retried = $true",
            "        [void][PvNas]::Cancel((Get-Unc 'IPC$'), $false)",
            "        [void][PvNas]::Cancel($unc, $false)",
            "        continue",
            "      }",
            "      # NAS injoignable ou compte refusé : inutile (voire dangereux, verrouillage) d'insister sur les autres partages",
            "      if (@(53, 86, 1222, 1231, 1326, 1327, 1330, 1331, 1385, 1907, 1909, 2202) -contains $rc) { $script:dead = $rc }",
            "      return @('ERR', [string]$rc)",
            "    }",
            "    return @('ERR', '85')",
            "  }",
            "  if ($mode -eq 'mount') {",
            "    Out-Line @('CRED', [string][PvNas]::SaveCred($nas, $user, $pw))",
            "    foreach ($s in $list) {",
            "      $r = @(Mount-Share $s[0] $s[1])",
            "      if ($r[0] -eq 'OK') { Out-Line @('OK', (B64 $s[0]), $r[1]) }",
            "      else { Out-Line @('ERR', (B64 $s[0]), $r[1], (B64 (SysMsg ([int]$r[1])))) }",
            "    }",
            "  } elseif ($mode -eq 'list') {",
            "    foreach ($s in $list) {",
            "      $d = Find-Letter (Get-Unc $s[0])",
            "      if ($d) { Out-Line @('M', (B64 $s[0]), $d, [string][PvNas]::Status($d)) }",
            "    }",
            "  } elseif ($mode -eq 'unmount') {",
            "    foreach ($s in $list) {",
            "      $unc = Get-Unc $s[0]",
            "      foreach ($d in $letters) {",
            "        $r = [PvNas]::Remote($d)",
            "        if ($r -and ($r.TrimEnd('\\') -ieq $unc)) { [void][PvNas]::Cancel($d, $true) }",
            "      }",
            "      [void][PvNas]::Cancel($unc, $false)",
            "      Set-Label $s[0] ''",
            "      Out-Line @('U', (B64 $s[0]))",
            "    }",
            "    [void][PvNas]::Cancel((Get-Unc 'IPC$'), $false)",
            "    Out-Line @('CRED', [string][PvNas]::DeleteCred($nas))",
            "  }",
            "} catch {",
            "  Out-Line @('FATAL', (B64 $_.Exception.Message))",
            "} finally {",
            "  $pw = $null",
            "  [Console]::Out.Flush()",
            "}",
        };
        return String.join("\n", ps) + "\n";
    }

    // =====================================================================================
    // macOS
    // =====================================================================================

    private static final String[] MAC_SCRIPT = {
        "set theURL to system attribute \"PV_URL\"",
        "set theUser to system attribute \"PV_USER\"",
        "set thePw to system attribute \"PV_PW\"",
        "try",
        "set theVol to mount volume theURL as user name theUser with password thePw",
        "set thePw to \"\"",
        "try",
        "return \"OK\" & tab & (POSIX path of (theVol as alias))",
        "on error",
        "return \"OK\" & tab",
        "end try",
        "on error errMsg number errNum",
        "set thePw to \"\"",
        "return \"ERR\" & tab & (errNum as text) & tab & errMsg",
        "end try",
    };

    private static List<Result> macMount(String host, String user, char[] password, List<Share> shares) {
        List<Result> out = new ArrayList<>();
        List<String> cmd = new ArrayList<>();
        cmd.add("/usr/bin/osascript");
        for (String l : MAC_SCRIPT) { cmd.add("-e"); cmd.add(l); }
        String dead = null; // NAS injoignable / compte refusé : on n'insiste pas sur les partages suivants
        for (Share s : shares) {
            String already = macFind(host, s.name);
            if (already != null) { out.add(new Result(s, true, already, null)); continue; }
            if (dead != null) { out.add(new Result(s, false, null, dead)); continue; }
            Map<String, String> env = new HashMap<>();
            env.put("PV_URL", "smb://" + urlHost(host) + "/" + pct(s.name));
            env.put("PV_USER", user);
            env.put("PV_PW", new String(password)); // inévitable : String
            Proc p;
            try {
                p = run(cmd, env, null, TIMEOUT_S, UTF8);
            } finally {
                env.clear();
            }
            String line = p.out.trim();
            if (line.startsWith("OK")) {
                String where = macFind(host, s.name);
                if (where == null) {
                    String[] f = line.split("\t", -1);
                    where = f.length > 1 && !f[1].isEmpty() ? f[1].replaceAll("/+$", "") : "/Volumes/" + s.name;
                }
                out.add(new Result(s, true, where, null));
            } else if (line.startsWith("ERR")) {
                String[] f = line.split("\t", 3);
                String e = macError(parseInt(f.length > 1 ? f[1] : ""), f.length > 2 ? f[2] : "", host, s.name);
                if (e.startsWith(MSG_AUTH) || e.startsWith(MSG_UNREACH)) dead = e;
                out.add(new Result(s, false, null, e));
            } else {
                if (p.timedOut) dead = procError(p, "osascript");
                out.add(new Result(s, false, null, procError(p, "osascript")));
            }
        }
        return out;
    }

    private static final String MSG_AUTH = "Nom d'utilisateur ou mot de passe refusé par le NAS. Utilisez un compte utilisateur du NAS (le compte « admin » de l'interface web n'ouvre pas les partages).";
    private static final String MSG_UNREACH = "NAS injoignable (";

    private static String macError(int code, String msg, String host, String share) {
        String m = msg == null ? "" : msg.toLowerCase(Locale.ROOT);
        if (code == -128) return "Montage annulé.";
        if (m.contains("auth") || m.contains("password") || m.contains("mot de passe") || code == -5000 || code == 13)
            return MSG_AUTH;
        if (m.contains("not found") || m.contains("introuvable") || m.contains("n'existe") || code == -43 || code == 2)
            return "Le partage « " + share + " » est introuvable sur le NAS.";
        if (m.contains("connect") || m.contains("network") || m.contains("réseau") || code == -36 || code == -5014 || code == 60 || code == 64 || code == 65)
            return MSG_UNREACH + host + ") : vérifiez que ce Mac est sur le même réseau que le NAS.";
        return "Échec du montage (code " + code + ")" + (msg == null || msg.isEmpty() ? "." : " : " + msg.trim());
    }

    private static final Pattern MAC_MOUNT = Pattern.compile("^//(?:[^@/]*@)?([^/]+)/(.+?) on (.+) \\((?:smbfs|cifs)\\b.*$");

    /** Point de montage actuel du partage (macOS), ou null. */
    private static String macFind(String host, String share) {
        Proc p = run(Arrays.asList("/sbin/mount"), null, null, 15, UTF8);
        for (String line : p.out.split("\r?\n")) {
            Matcher m = MAC_MOUNT.matcher(line.trim());
            if (!m.matches()) continue;
            if (sameHost(pctDecode(m.group(1)), host) && pctDecode(m.group(2)).equalsIgnoreCase(share)) return m.group(3);
        }
        return null;
    }

    // =====================================================================================
    // Linux (GVFS)
    // =====================================================================================

    private static List<Result> linuxMount(String host, String user, char[] password, List<Share> shares) {
        List<Result> out = new ArrayList<>();
        String gio = which("gio");
        String dead = null; // NAS injoignable / compte refusé : on n'insiste pas sur les partages suivants
        for (Share s : shares) {
            GvfsMount already = gvfsFind(host, s.name);
            if (already != null) { out.add(new Result(s, true, already.path, null)); continue; }
            if (dead != null) { out.add(new Result(s, false, null, dead)); continue; }
            if (gio == null) {
                out.add(new Result(s, false, null, "La commande « gio » est introuvable : installez GVFS (paquets gvfs, gvfs-backends et gvfs-fuse) ou montez le partage avec votre gestionnaire de fichiers."));
                continue;
            }
            // Domaine et utilisateur dans l'URL : gio ne demande alors QUE le mot de passe (lu sur stdin).
            String url = "smb://" + pct(DOMAIN) + ";" + pct(user) + "@" + urlHost(host) + "/" + pct(s.name);
            Proc p = run(Arrays.asList(gio, "mount", url), cEnv(), password, TIMEOUT_S, UTF8);
            String err = (p.err + "\n" + p.out).toLowerCase(Locale.ROOT);
            if (p.code == 0 || err.contains("already mounted")) {
                GvfsMount m = gvfsFind(host, s.name);
                out.add(new Result(s, true, m != null ? m.path : "smb://" + urlHost(host) + "/" + pct(s.name), null));
            } else {
                String e = linuxError(p, host, s.name);
                if (p.timedOut || e.startsWith(MSG_AUTH) || e.startsWith(MSG_UNREACH)) dead = e;
                out.add(new Result(s, false, null, e));
            }
        }
        return out;
    }

    private static String linuxError(Proc p, String host, String share) {
        if (p.startError != null) return "Impossible de lancer gio : " + p.startError.getMessage();
        if (p.timedOut) return "Délai dépassé : le NAS (" + host + ") ne répond pas ou le mot de passe est refusé.";
        String e = p.err.toLowerCase(Locale.ROOT);
        if (e.contains("permission denied") || e.contains("cancel") || e.contains("logon failure") || e.contains("access denied") || e.contains("authentication") || e.contains("aborted"))
            return MSG_AUTH;
        if (e.contains("not supported"))
            return "Le protocole smb:// n'est pas pris en charge : installez le paquet gvfs-backends.";
        if (e.contains("dbus") || e.contains("d-bus"))
            return "Aucune session de bureau (D-Bus) : le montage GVFS n'est possible que depuis une session graphique.";
        if (e.contains("no such file") || e.contains("bad_network_name") || e.contains("not found"))
            return "Le partage « " + share + " » est introuvable sur le NAS.";
        if (e.contains("connection refused") || e.contains("timed out") || e.contains("unreachable") || e.contains("failed to retrieve share list") || e.contains("no route"))
            return MSG_UNREACH + host + ") : vérifiez que ce PC est sur le même réseau que le NAS.";
        return procError(p, "gio");
    }

    /** Montage GVFS trouvé : chemin FUSE et URI exacte (avec domaine / utilisateur) pour le démontage. */
    private static final class GvfsMount {
        final String path;
        final String uri;

        GvfsMount(String path, String uri) {
            this.path = path;
            this.uri = uri;
        }
    }

    private static GvfsMount gvfsFind(String host, String share) {
        Path dir = gvfsDir();
        if (dir == null || !Files.isDirectory(dir)) return null;
        File[] entries = dir.toFile().listFiles();
        if (entries == null) return null;
        for (File f : entries) {
            String n = f.getName();
            if (!n.startsWith("smb-share:")) continue;
            Map<String, String> kv = new HashMap<>();
            for (String part : n.substring("smb-share:".length()).split(",")) {
                int i = part.indexOf('=');
                if (i > 0) kv.put(part.substring(0, i), pctDecode(part.substring(i + 1)));
            }
            String srv = kv.get("server");
            String sh = kv.get("share");
            if (srv == null || sh == null || !sameHost(srv, host) || !sh.equalsIgnoreCase(share)) continue;
            StringBuilder uri = new StringBuilder("smb://");
            String dom = kv.get("domain");
            String usr = kv.get("user");
            if (usr != null) {
                if (dom != null) uri.append(pct(dom)).append(';');
                uri.append(pct(usr)).append('@');
            }
            uri.append(urlHost(srv)).append('/').append(pct(sh));
            if (kv.containsKey("port")) {
                // rare : port non standard, l'URI exacte est reconstruite au mieux
                uri.insert(uri.indexOf("/", 6), ":" + kv.get("port"));
            }
            return new GvfsMount(f.getAbsolutePath(), uri.toString());
        }
        return null;
    }

    private static Path gvfsDir() {
        String rt = System.getenv("XDG_RUNTIME_DIR");
        if (rt != null && !rt.isEmpty()) return Paths.get(rt, "gvfs");
        String uid = null;
        try {
            for (String l : Files.readAllLines(Paths.get("/proc/self/status"), StandardCharsets.UTF_8)) {
                if (l.startsWith("Uid:")) { uid = l.substring(4).trim().split("\\s+")[0]; break; }
            }
        } catch (IOException | RuntimeException e) {
            return null;
        }
        return uid == null ? null : Paths.get("/run/user", uid, "gvfs");
    }

    /** Environnement « C » pour que les messages de gio soient en anglais (analysables). */
    private static Map<String, String> cEnv() {
        Map<String, String> m = new HashMap<>();
        m.put("LC_ALL", "C");
        m.put("LANGUAGE", "C");
        return m;
    }

    // =====================================================================================
    // Exécution de processus
    // =====================================================================================

    private static final Charset UTF8 = StandardCharsets.UTF_8;

    private static final class Proc {
        int code = -1;
        boolean timedOut;
        String out = "";
        String err = "";
        IOException startError;
    }

    /**
     * Lance une commande (jamais via un shell), avec variables d'environnement supplémentaires,
     * entrée standard optionnelle (écrite caractère par caractère, suivie d'un saut de ligne, sans
     * passer par une String) et délai d'attente ; stdout / stderr lus dans des fils séparés.
     */
    private static Proc run(List<String> cmd, Map<String, String> env, char[] stdin, long timeoutS, Charset cs) {
        Proc r = new Proc();
        Process p;
        try {
            ProcessBuilder pb = new ProcessBuilder(cmd);
            if (env != null) pb.environment().putAll(env);
            p = pb.start();
        } catch (IOException e) {
            r.startError = e;
            return r;
        }
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        ByteArrayOutputStream err = new ByteArrayOutputStream();
        Thread to = drain(p.getInputStream(), out);
        Thread te = drain(p.getErrorStream(), err);
        try (OutputStream os = p.getOutputStream()) {
            if (stdin != null) {
                Writer w = new OutputStreamWriter(os, StandardCharsets.UTF_8);
                w.write(stdin);
                w.write('\n');
                w.flush();
            }
        } catch (IOException ignored) {
            // le processus a pu se terminer sans lire son entrée
        }
        try {
            if (p.waitFor(timeoutS, TimeUnit.SECONDS)) {
                r.code = p.exitValue();
            } else {
                r.timedOut = true;
                p.descendants().forEach(ProcessHandle::destroyForcibly);
                p.destroyForcibly();
                p.waitFor(5, TimeUnit.SECONDS);
            }
            to.join(3000);
            te.join(3000);
        } catch (InterruptedException e) {
            p.descendants().forEach(ProcessHandle::destroyForcibly);
            p.destroyForcibly();
            Thread.currentThread().interrupt();
        }
        synchronized (out) { r.out = new String(out.toByteArray(), cs); }
        synchronized (err) { r.err = new String(err.toByteArray(), cs); }
        return r;
    }

    private static Thread drain(InputStream in, ByteArrayOutputStream sink) {
        Thread t = new Thread(() -> {
            byte[] buf = new byte[8192];
            try (InputStream i = in) {
                int n;
                while ((n = i.read(buf)) > 0) {
                    synchronized (sink) {
                        if (sink.size() < 1 << 20) sink.write(buf, 0, n);
                    }
                }
            } catch (IOException ignored) {
                // flux fermé
            }
        }, "DiskMounter-io");
        t.setDaemon(true);
        t.start();
        return t;
    }

    private static String procError(Proc p, String what) {
        if (p.startError != null) return "Impossible de lancer " + what + " : " + p.startError.getMessage();
        if (p.timedOut) return "Délai dépassé (" + what + " ne répond pas).";
        String e = lastLine(p.err);
        if (e.isEmpty()) e = lastLine(p.out);
        return "Échec de " + what + (p.code >= 0 ? " (code " + p.code + ")" : "") + (e.isEmpty() ? "." : " : " + e);
    }

    private static String lastLine(String s) {
        String[] ls = s.trim().split("\r?\n");
        for (int i = ls.length - 1; i >= 0; i--) {
            String l = ls[i].trim();
            if (!l.isEmpty()) return l.length() > 300 ? l.substring(0, 300) + "…" : l;
        }
        return "";
    }

    // =====================================================================================
    // Utilitaires
    // =====================================================================================

    private enum Os { WINDOWS, MAC, LINUX }

    private static Os os() {
        String n = System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
        if (n.contains("win")) return Os.WINDOWS;
        if (n.contains("mac") || n.contains("darwin")) return Os.MAC;
        return Os.LINUX;
    }

    private static final Pattern HOST_OK = Pattern.compile("[A-Za-z0-9._\\-:\\[\\]%]{1,253}");

    private static String checkHost(String host) {
        if (host == null || !HOST_OK.matcher(host).matches()) return "Adresse du NAS invalide.";
        return null;
    }

    private static String checkShare(Share s) {
        if (s == null || s.name == null || s.name.isEmpty()) return "Nom de partage vide.";
        for (char c : s.name.toCharArray()) {
            if (c < 0x20 || c == 0x7f || "\\/:*?\"<>|".indexOf(c) >= 0) return "Nom de partage invalide : « " + s.name + " ».";
        }
        return null;
    }

    private static List<Result> allFailed(List<Share> shares, String msg) {
        List<Result> out = new ArrayList<>();
        for (Share s : shares) out.add(new Result(s, false, null, msg));
        return out;
    }

    private static Share find(List<Share> shares, String name) {
        for (Share s : shares) if (s.name.equals(name)) return s;
        for (Share s : shares) if (s.name.equalsIgnoreCase(name)) return s;
        return null;
    }

    private static boolean sameHost(String a, String b) {
        a = a.toLowerCase(Locale.ROOT).replace("[", "").replace("]", "");
        b = b.toLowerCase(Locale.ROOT).replace("[", "").replace("]", "");
        if (a.equals(b)) return true;
        // « nas » contre « nas.local » / « nas._smb._tcp.local »
        return a.startsWith(b + ".") || b.startsWith(a + ".");
    }

    /** Hôte pour une URL : IPv6 entre crochets. */
    private static String urlHost(String host) {
        return host.indexOf(':') >= 0 && !host.startsWith("[") ? "[" + host + "]" : host;
    }

    /** Encodage pour URL (UTF-8, tout sauf les caractères non réservés). */
    static String pct(String s) {
        StringBuilder sb = new StringBuilder();
        for (byte b : s.getBytes(StandardCharsets.UTF_8)) {
            int c = b & 0xff;
            if ((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-' || c == '.' || c == '_' || c == '~') {
                sb.append((char) c);
            } else {
                sb.append('%').append(Character.toUpperCase(Character.forDigit(c >> 4, 16))).append(Character.toUpperCase(Character.forDigit(c & 15, 16)));
            }
        }
        return sb.toString();
    }

    /** Décodage %XX (UTF-8) ; « + » reste « + ». */
    static String pctDecode(String s) {
        if (s.indexOf('%') < 0) return s;
        ByteArrayOutputStream b = new ByteArrayOutputStream();
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '%' && i + 2 < s.length()) {
                int h = Character.digit(s.charAt(i + 1), 16), l = Character.digit(s.charAt(i + 2), 16);
                if (h >= 0 && l >= 0) { b.write(h * 16 + l); i += 2; continue; }
            }
            byte[] u = String.valueOf(c).getBytes(StandardCharsets.UTF_8);
            b.write(u, 0, u.length);
        }
        return new String(b.toByteArray(), StandardCharsets.UTF_8);
    }

    private static String b64(String s) {
        return Base64.getEncoder().encodeToString((s == null ? "" : s).getBytes(StandardCharsets.UTF_8));
    }

    private static String unb64(String s) {
        try {
            return new String(Base64.getDecoder().decode(s.trim()), StandardCharsets.UTF_8);
        } catch (IllegalArgumentException e) {
            return s;
        }
    }

    private static int parseInt(String s) {
        try {
            return Integer.parseInt(s.trim());
        } catch (NumberFormatException e) {
            return 0;
        }
    }

    /** Cherche un exécutable dans le PATH (puis /usr/bin, /bin). */
    private static String which(String name) {
        String path = System.getenv("PATH");
        List<String> dirs = new ArrayList<>();
        if (path != null) dirs.addAll(Arrays.asList(path.split(File.pathSeparator)));
        dirs.add("/usr/bin");
        dirs.add("/bin");
        for (String d : dirs) {
            if (d.isEmpty()) continue;
            File f = new File(d, name);
            if (f.isFile() && f.canExecute()) return f.getAbsolutePath();
        }
        return null;
    }
}
